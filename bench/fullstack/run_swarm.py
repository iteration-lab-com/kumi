#!/usr/bin/env python3
"""Build a foundation, race independent feature branches, then judge two merge policies."""

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.request import urlopen

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "agents"))
from bench_agents import limits, procs, runners, together, workcopy
from bench_agents.workcopy import copy_tree, git

SLICES = [
    "overview",
    "board",
    "tasks",
    "projects",
    "labels",
    "team",
    "feedback",
    "milestones",
    "activity",
    "settings",
]
STACKS = ["kumi", "nextjs", "rails"]
DEFAULT_MODEL = "claude:claude-sonnet-5-5"
CACHE = Path.home() / ".cache/kumi-bench-fullstack"
clock = time.monotonic
DEPLOY = {
    "kumi": [".kumi/release", "seed.sql"],
    "nextjs": [".next/standalone", "migrations"],
    "rails": [
        "app",
        "bin",
        "config",
        "config.ru",
        "db",
        "lib",
        "public",
        "Gemfile",
        "Gemfile.lock",
        "Rakefile",
        ".bundle/config",
        "vendor/bundle",
        "vendor/javascript",
        "tmp/cache/bootsnap",
    ],
}


def parse_args(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--stacks", default="kumi,nextjs")
    p.add_argument("--models", default=DEFAULT_MODEL)
    p.add_argument("--slices", default="all")
    p.add_argument("--kumi-bin", type=Path)
    p.add_argument("--out", type=Path, default=Path("fullstack-results"))
    for name in ("login", "no-lock", "resume"):
        p.add_argument("--" + name, action="store_true")
    for name, default in [
        ("workers", 10),
        ("cpus", 6),
        ("timeout", 600),
        ("foundation-timeout", 600),
        ("memory-mb", 8192),
        ("cpu-seconds", 1800),
    ]:
        p.add_argument("--" + name, type=int, default=default)
    a = p.parse_args(argv)
    if min(a.workers, a.cpus, a.timeout, a.foundation_timeout, a.memory_mb, a.cpu_seconds) < 1:
        p.error("worker count, CPUs and limits must be positive")
    for key in ("stacks", "models", "slices"):
        items = [s.strip() for s in getattr(a, key).split(",")]
        if not all(items) or len(set(items)) != len(items):
            p.error(f"empty or duplicate entry in --{key}")
        setattr(a, key, items)
    if a.slices == ["all"]:
        a.slices = SLICES.copy()
    if set(a.stacks) - set(STACKS) or set(a.slices) - set(SLICES):
        p.error("unknown stack or slice")
    a.slices = [s for s in SLICES if s in a.slices]
    a.workers = min(a.workers, len(a.slices))
    try:
        for model in a.models:
            r = runners.parse_model(model, a.login)
            if r.builtin or r.id != model or not re.fullmatch(r"[^:@\s]+:[^@\s]+(?:@[^@\s]+)?", model):
                p.error("expected a coding runner:model[@effort]")
    except procs.Fail as e:
        p.error(str(e))
    if len(set(map(together.safe, a.models))) != len(a.models):
        p.error("model IDs would overwrite one another's screenshots")
    a.out = a.out.resolve()
    return a


class Starter(workcopy.Stack):
    def __init__(self, name, binary):
        self.id = name
        self.src = self.app_src = HERE / "starters" / name
        self.cfg = json.loads((self.src / "stack.json").read_text())
        self.name = self.cfg["name"]
        if name == "kumi":
            exe = binary or shutil.which("kumi") or HERE.parents[1] / "target/release/kumi"
            exe = Path(exe).resolve()
            if not os.access(exe, os.X_OK) or not exe.is_file():
                raise procs.Fail("build Kumi first or supply --kumi-bin")
            self.cfg.setdefault("tools", {})["kumi"] = str(exe)
            self.cfg.setdefault("env", {})["KUMI"] = "/work/tools/kumi"

    def tools(self):
        return {k: Path(self.expand(v)) for k, v in self.cfg.get("tools", {}).items()}

    def prepare(self):
        listed = git(["ls-files", "-z", "--cached", "--others", "--exclude-standard"], self.src, check=False)
        names = listed.stdout.split("\0") if not listed.returncode else workcopy.tracked_files(self.src)
        files = [(f, self.src / f) for f in names if f and (self.src / f).is_file()]
        key = workcopy.digest_files(files + list(self.tools().items()))
        root = CACHE / self.id
        root.mkdir(parents=True, exist_ok=True)
        image = root / key
        if not image.exists():
            with tempfile.TemporaryDirectory(dir=root) as tmp:
                app = Path(tmp) / "app"
                for name, src in files:
                    dst = app / name
                    dst.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(src, dst, follow_symlinks=False)
                env = dict(os.environ)
                if self.id == "kumi":
                    env["KUMI"] = str(self.tools()["kumi"])
                    env["KUMI_CACHE"] = str(app / ".cache")
                setup = False
                for step in self.cfg.get("prepare", []):
                    if isinstance(step, str):
                        step = {"cmd": step}
                    cmd = self.expand(step["cmd"])
                    setup |= cmd.strip() in ("./setup.sh", "bash setup.sh", "sh setup.sh")
                    subprocess.run(
                        ["sh", "-ec", cmd],
                        cwd=app / self.expand(step.get("cwd", ".")),
                        env=env,
                        check=True,
                        timeout=3600,
                    )
                if not setup:
                    subprocess.run(["./setup.sh"], cwd=app, env=env, check=True, timeout=3600)
                app.rename(image)
        return image


def head(repo):
    return git(["rev-parse", "HEAD"], repo).stdout.strip()


def merge(repo, slices, gate=None):
    """Use a real two-parent merge even for the first branch. Gates run on disposable copies."""
    results = {}
    for name in slices:
        before = head(repo)
        result = results[name] = {"conflict_files": [], "refused_by_queue": False}
        proc = git(["merge", "--no-edit", "--no-ff", "slice/" + name], repo, check=False)
        if proc.returncode:
            files = git(["diff", "--name-only", "--diff-filter=U", "-z"], repo).stdout
            if not files:
                raise procs.Fail(proc.stderr or proc.stdout)
            result["conflict_files"] = files.rstrip("\0").split("\0")
            git(["merge", "--abort"], repo)
            continue
        if gate:
            result.update(gate(name))
            if not all(result["checks"].values()):
                git(["reset", "--hard", before], repo)
                result["refused_by_queue"] = True
        result["head"] = head(repo)
    return results


def footprint(app, paths):
    """Logical file bytes. Never follow links outside the build."""
    size = 0
    for name in paths:
        path = app / name
        if path.is_symlink() or not path.resolve().is_relative_to(app):
            continue
        if path.is_file():
            size += path.stat().st_size
        for root, dirs, files in os.walk(path):
            if ".git" in dirs:
                dirs.remove(".git")
            size += sum((Path(root) / f).lstat().st_size for f in files)
    return size


def idle_rss(pid):
    total = 0
    for child in procs.session_pids(pid):
        try:
            total += int(Path(f"/proc/{child}/statm").read_text().split()[1])
        except (OSError, IndexError):
            continue
    return total * os.sysconf("SC_PAGE_SIZE")


def browser(run, log, dest, selected):
    dest.mkdir(parents=True, exist_ok=True)
    report = dest / "judge.json"
    report.unlink(missing_ok=True)
    for _ in range(2):
        result = serve_and_judge(run, log, dest, selected, report)
        if result["booted"] or "address already in use" not in procs.tail(log).lower():
            break
    return result


def serve_and_judge(run, log, dest, selected, report):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    server = run.start(["./run.sh"], log, network="host", extra_env={"DB": "/tmp/fresh.sqlite", "PORT": str(port)})
    result = {"booted": False, "passed": 0}
    try:
        deadline = clock() + 60
        while server.poll() is None and clock() < deadline:
            try:
                with urlopen(url + "/health", timeout=1) as response:
                    if response.status == 200 and response.url == url + "/health":
                        break
            except OSError:
                pass
            time.sleep(0.1)
        else:
            return dict(result, error="Server failed to start")
        result.update(booted=True, idle_rss_bytes=idle_rss(server.pid))
        cmd = [
            "node",
            str(HERE / "judge.mjs"),
            "--url",
            url,
            "--slices",
            "all" if selected == SLICES else ",".join(selected),
            "--screenshots",
            str(dest),
            "--json-out",
            str(report),
        ]
        code, _ = procs.run(procs.pinned(cmd, run.cpus), log=log, timeout=600)
        if code not in (0, 1) or not report.exists():
            raise procs.Fail(f"browser judge did not return results (exit {code}), see {log}")
        judge = json.loads(report.read_text())
        for row in judge["slices"].values():
            if row.get("screenshot"):
                row["screenshot"] = str(Path(row["screenshot"]).relative_to(dest.parents[2]))
        result["judge"] = judge
        result["passed"] = sum(bool(judge["slices"].get(k, {}).get("ok")) for k in selected)
        return result
    finally:
        procs.stop(server)


class Round:
    def __init__(self, args, stack, model, image, work, cpus):
        self.args, self.stack, self.model, self.work, self.cpus = args, stack, model, work, cpus
        self.key = stack.id + "_" + together.safe(model)
        self.logs = args.out / "logs" / self.key
        self.logs.mkdir(parents=True, exist_ok=True)
        self.screens = args.out / "screenshots" / self.key
        self.base = work / "base"
        copy_tree(image, self.base)
        git(["init", "-q", "-b", "main"], self.base)
        git(["add", "-A"], self.base)
        git(["commit", "-qm", "bare starter"], self.base)
        self.spec = (HERE / "SPEC.md").read_text()

    def attempt(self, name):
        a = workcopy.Attempt(self.stack, None, self.work / name, self.cpus)
        a.home.mkdir(parents=True)
        copy_tree(self.base, a.app)
        a.meta = self.base / ".git"
        return a

    def edit(self, a, name, start):
        foundation = name == "foundation"
        prompt = HERE / ("foundation.md" if foundation else f"slices/{name}.md")
        task = f"{self.spec}\n\n{prompt.read_text()}\n\nRead AGENTS.md. Run ./check.sh and ./test.sh. "
        task += "Leave edits in the worktree or commit on a feature branch. The harness commits the final tree."
        budget = {
            "seconds": self.args.foundation_timeout if foundation else self.args.timeout,
            "memory_mb": self.args.memory_mb,
            "cpu_seconds": self.args.cpu_seconds,
            "steps": None,
            "turns": None,
            "usd": None,
        }
        runner = runners.parse_model(self.model, self.args.login)
        begin = clock()
        agent = runners.run_agent(runner, a, task, budget, self.logs / f"{name}.jsonl")
        end = clock()
        used = agent["resources"]
        return {
            "start_s": begin - start,
            "edit_end_s": end - start,
            "wall_s": end - begin,
            "runner_version": agent["version"],
            "steps": agent["steps"],
            "tokens": agent["tokens"],
            "cost_usd": together.cost_of(runner, agent),
            "cpu_s": used.get("cpu_seconds"),
            "peak_ram_mb": used.get("memory_peak_mb"),
            "exit": agent["exit"],
            "provider_gap": together.not_served(agent),
        }

    def capture(self, a, name, row):
        # Ignore the agent's Git configuration, history, hooks and index.
        parent = head(self.base)
        commit = together.commit_tree(a.meta, a.app, parent, name, a.dir / "index")
        row["commit"] = commit
        row["touched_files"] = git(["diff", "--name-only", parent, commit], self.base).stdout.splitlines()
        if name == "foundation":
            git(["reset", "--hard", commit], self.base)
        else:
            git(["branch", f"slice/{name}", commit], self.base)
        shutil.rmtree(a.dir)

    def verify(self, repo, name, selected=None, revision=None, build_only=False, start=None, gate=False):
        # A check cannot pollute the next merge, even via ignored build output.
        with tempfile.TemporaryDirectory(dir=self.work) as tmp:
            app = Path(tmp) / "app"
            copy_tree(repo, app)
            if revision:
                git(["reset", "--hard", revision], app)
            run = workcopy.Runner(self.stack, app, Path(tmp) / "home", self.cpus)
            log = self.logs / f"{name}.log"
            checks = {}
            for step in ["build"] if build_only else ["check", "test", "build"]:
                checks[step] = run.run([f"./{step}.sh"], log, timeout=self.args.timeout)[0]
                if gate and not checks[step]:
                    return {"checks": checks}
            result = {"checks": checks, "passed": 0, "booted": False}
            if start is not None:
                result["check_end_s"] = clock() - start
            if checks["build"]:
                paths = self.stack.cfg.get("deploy_paths", DEPLOY[self.stack.id])
                result.update(deploy_bytes=footprint(app, paths), deploy_paths=paths)
                result.update(browser(run, log, self.screens / name, selected))
            else:
                result["error"] = "Build failed"
            return result

    def race(self, record):
        args = self.args
        attempts = {s: self.attempt(s) for s in args.slices}
        rows = record["slices"]
        barrier = threading.Barrier(args.workers)
        start = clock()
        meter = together.SwarmMeter(start)

        def worker(item):
            i, name = item
            if i < args.workers:
                barrier.wait()
            return self.edit(attempts[name], name, start)

        with ThreadPoolExecutor(max_workers=args.workers) as pool:
            meter.start()
            try:
                rows.update(zip(args.slices, pool.map(worker, enumerate(args.slices))))
            finally:
                meter.stop()
            record["swarm"] = meter.summary()
            if record["swarm"]["samples"]:
                record["swarm"]["samples"] = meter.samples
            for s in args.slices:
                self.capture(attempts[s], s, rows[s])

            def judge(s):
                row = rows[s]
                row.update(self.verify(self.base, s, [s], row["commit"], start=start))
                row.update(end_s=clock() - start, solved_alone=bool(row["passed"]))

            list(pool.map(judge, args.slices))

    def run(self):
        args = self.args
        a = self.attempt("foundation")
        start = clock()
        f = self.edit(a, "foundation", start)
        self.capture(a, "foundation", f)
        f.update(self.verify(self.base, "foundation", ["foundation"], start=start))
        f["end_s"] = clock() - start
        r = {
            "stack": self.stack.id,
            "name": self.stack.name,
            "model": self.model,
            "selected": args.slices,
            "workers": args.workers,
            "cpus": self.cpus,
            "foundation": f,
            "slices": {},
            "status": "foundation_failed",
        }
        if f["booted"] and not f["provider_gap"]:
            self.race(r)
            for policy in ("merged", "queue"):
                repo = self.work / policy
                copy_tree(self.base, repo)
                gate = (
                    (lambda s, repo=repo: self.verify(repo, "gate-" + s, [s], gate=True))
                    if policy == "queue"
                    else None
                )
                branches = merge(repo, args.slices, gate)
                r[policy] = dict(branches=branches, **self.verify(repo, policy, args.slices, build_only=True))
            r["status"] = "complete"
        agents = [f, *r["slices"].values()]
        if any(a["provider_gap"] for a in agents):
            r["status"] = "provider_gap"
        for field in ("cost_usd", "cpu_s"):
            values = [a[field] for a in agents]
            r[field] = None if None in values else sum(values)
        peaks = [f["peak_ram_mb"]]
        if r["slices"]:
            peaks.append(r["swarm"].get("peak_ram_mb"))
        r["peak_ram_mb"] = None if None in peaks else max(peaks)
        r["wall_s"] = clock() - start
        r["limits"] = {
            key: getattr(args, key) for key in ("timeout", "foundation_timeout", "memory_mb", "cpu_seconds")
        }
        return r


def publish(out, records):
    lines = [
        "# Full-stack swarm",
        "",
        "| Stack | Model | Status | Alone | Plain | Queue | Conflicts | Wall (s) | USD | CPU (s) | Peak MiB |",
        "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for r in records:
        n = len(r["selected"])
        scores = ["—"] * 4
        if r["slices"]:
            alone = sum(s["solved_alone"] for s in r["slices"].values())
            scores = [f"{v}/{n}" for v in (alone, r["merged"]["passed"], r["queue"]["passed"])]
            scores.append(str(sum(bool(b["conflict_files"]) for b in r["merged"]["branches"].values())))
        metrics = ["—" if r[k] is None else f"{r[k]:.2f}" for k in ("wall_s", "cost_usd", "cpu_s", "peak_ram_mb")]
        lines.append("| " + " | ".join([r["name"], r["model"], r["status"], *scores, *metrics]) + " |")
    (out / "summary.md").write_text("\n".join(lines) + "\n")
    (out / "fullstack-replay.json").write_text(json.dumps({"version": 1, "runs": records}, indent=2) + "\n")


def main(args):
    args.out.mkdir(parents=True, exist_ok=True)
    path = args.out / "swarm.jsonl"
    if path.exists() and not args.resume:
        raise procs.Fail("results exist, choose another --out or pass --resume")
    records = [json.loads(line) for line in path.read_text().splitlines() if line] if path.exists() else []
    done = {(r["stack"], r["model"]) for r in records if r["status"] != "provider_gap"}
    if any(r["selected"] != args.slices for r in records):
        raise procs.Fail("choose the same slices to resume, or use another output directory")
    publish(args.out, records)
    for stack_id in args.stacks:
        image = None
        for model in args.models:
            if (stack_id, model) in done:
                continue
            if not limits.scopes_available():
                raise procs.Fail("a systemd user manager with cgroup v2 is required")
            runner = runners.parse_model(model, args.login)
            runner.auth()
            runner.tools()
            if image is None:
                stack = Starter(stack_id, args.kumi_bin)
                image = stack.prepare()
            procs.say(f"{stack_id} · {model}")
            cpus = procs.choose_cpus(args.cpus)
            if not cpus:
                raise procs.Fail("taskset is required for CPU pinning")
            with tempfile.TemporaryDirectory() as tmp:
                row = Round(args, stack, model, image, Path(tmp), cpus).run()
            with path.open("a") as stream:
                stream.write(json.dumps(row) + "\n")
            records.append(row)
            publish(args.out, records)


if __name__ == "__main__":
    procs.install_signal_handlers()
    try:
        options = parse_args()
        if not options.no_lock:
            procs.take_machine_lock()
        main(options)
    except (procs.Fail, runners.Unavailable) as exc:
        sys.exit(str(exc))
    finally:
        procs.release_machine_lock()
