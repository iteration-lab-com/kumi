"""Working copies: what an agent is given, and how it gets there.

    base image     the app in one stack as a developer of that stack would have it: the
                   implementation from bench/compare, the pieces bench/agents adds (AGENTS.md, a way
                   to migrate an existing database), built once, checked and tested once. Cached.
    start image    the base image plus a task's planted change (a bug, a slow query), rebuilt, and
                   the database every attempt at that task starts from. Cached.
    attempt        a fresh copy of a start image, outside the repository, with a git history of
                   one commit. The harness keeps its own record of that commit where the agent
                   cannot reach it, and takes the diff against it afterwards.
"""

import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

from . import paths, procs, sandbox
from .procs import Fail, say

GIT_ENV = {
    "GIT_AUTHOR_NAME": "dev",
    "GIT_AUTHOR_EMAIL": "dev@example.com",
    "GIT_COMMITTER_NAME": "dev",
    "GIT_COMMITTER_EMAIL": "dev@example.com",
    "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z",
    "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_SYSTEM": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
}

PROJECT_SECTION = """## Working on this project

This section is the same in every implementation of this app.

- [SPEC.md](SPEC.md) says what the app does.
- `./build.sh` builds it, `./check.sh` is the fast check of an edit, `./test.sh` runs the tests, and `./run.sh` starts the server on `127.0.0.1:$PORT` with the database file `$DB`.
- The app is deployed: its database exists and holds data. A change to the tables has to carry that data along. {migrate}
- [AGENTS.md](AGENTS.md) has the conventions of this code base.
- Everything the project needs is installed. There is no access to the network, so no new dependencies.
"""


def git(args, cwd, git_dir=None, work_tree=None, check=True, capture=True):
    cmd = ["git"]
    if git_dir:
        cmd += [f"--git-dir={git_dir}", f"--work-tree={work_tree}"]
    env = {**os.environ, **GIT_ENV}
    r = subprocess.run(cmd + args, cwd=cwd, env=env, capture_output=capture, text=True, errors="replace")
    if check and r.returncode != 0:
        raise Fail(f"git {' '.join(args)} failed in {cwd}:\n{r.stdout}{r.stderr}")
    return r


# Raise this when the way an image is put together or built changes, so that old images are not reused.
IMAGE_VERSION = "1"


def digest_files(files):
    """One hash over (name, bytes) of every file given as (name, path)."""
    h = hashlib.sha256(IMAGE_VERSION.encode())
    for name, path in sorted(files):
        h.update(name.encode() + b"\0")
        h.update(Path(path).read_bytes())
        h.update(b"\0")
    return h.hexdigest()[:16]


def tracked_files(folder):
    """The files of a folder that git tracks (so no build output a developer left there)."""
    r = subprocess.run(["git", "ls-files", "-z", "."], cwd=folder, capture_output=True)
    if r.returncode != 0 or not r.stdout:
        return [str(p.relative_to(folder)) for p in Path(folder).rglob("*") if p.is_file()]
    return [name for name in r.stdout.decode().split("\0") if name]


def copy_tree(src, dst):
    """Copy a folder with its times and links, sharing blocks where the file system can."""
    r = subprocess.run(["cp", "-a", "--reflink=auto", str(src), str(dst)], capture_output=True, text=True)
    if r.returncode != 0:
        raise Fail(f"copying {src} failed: {r.stderr}")


class Stack:
    """One app in one stack: where it comes from and how its sandbox looks."""

    def __init__(self, app, stack):
        self.app, self.id = app, stack
        self.src = paths.locate(app, stack)
        self.app_src = paths.locate(app)
        self.dir = paths.stack_dir(app, stack)
        self.cfg = paths.stack_config(app, stack)
        self.app_cfg = paths.app_config(app)
        self.name = self.cfg.get("name", stack)

    def expand(self, text):
        blood_tools = os.environ.get("KUMI_BENCH_TOOLS") or str(Path.home() / ".cache" / "kumi-bench-tools")
        return text.replace("{repo}", str(paths.REPO)).replace("{compare}", str(self.app_src)).replace("{blood_tools}", blood_tools)

    def tools(self):
        tools = {name: Path(self.expand(path)) for name, path in self.cfg.get("tools", {}).items()}
        kumi_override = os.environ.get("KUMI_BENCH_KUMI_BIN")
        if kumi_override and "kumi" in tools:
            tools["kumi"] = Path(kumi_override).resolve()
        for name in self.cfg.get("which", []):
            found = shutil.which(name)
            if not found:
                raise Fail(f"{self.id}: `{name}` is not installed")
            tools[name] = Path(found).resolve()
        return tools

    def sandbox(self, app_dir, home_dir, extra_home_paths=(), extra_tools=None, extra_env=None):
        tools = self.tools()
        tools.update(extra_tools or {})
        env = dict(self.cfg.get("env", {}))
        env.update(extra_env or {})
        ro_dirs = {inside: self.expand(host) for inside, host in self.cfg.get("ro_dirs", {}).items()}
        overlay_dirs = {inside: self.expand(host) for inside, host in self.cfg.get("overlay_dirs", {}).items()}
        extra_path = [self.expand(p) for p in self.cfg.get("extra_path", [])]
        return sandbox.Sandbox(
            app_dir,
            home_dir,
            home_paths=list(self.cfg.get("home_paths", [])) + list(extra_home_paths),
            tools=tools,
            env=env,
            ro_dirs=ro_dirs,
            overlay_dirs=overlay_dirs,
            extra_path=extra_path,
        )

    def inputs(self):
        """Every file the base image is made from, as (name, path)."""
        files = [(f"impl/{name}", self.src / name) for name in tracked_files(self.src)]
        files += [(f"stack/{p.relative_to(self.dir)}", p) for p in sorted(self.dir.rglob("*")) if p.is_file()]
        files += [(f"app/{name}", self.app_src / name) for name in ("SPEC.md", "schema.sql", "gen_seed.py") if (self.app_src / name).is_file()]
        kumi_override = os.environ.get("KUMI_BENCH_KUMI_BIN")
        for name, tool in self.cfg.get("tools", {}).items():
            path = Path(kumi_override).resolve() if (kumi_override and name == "kumi") else Path(self.expand(tool))
            if path.is_file():
                files.append((f"tool/{name}", path))
        if self.cfg.get("framework_guidance"):
            gp = Path(self.expand(self.cfg["framework_guidance"]))
            if gp.is_file():
                files.append(("framework_guidance", gp))
        return files


class Runner:
    """Runs commands of one working copy in its sandbox, on the run's share of the machine."""

    def __init__(self, stack, app_dir, home_dir, cpus=(), nice=0):
        self.stack, self.app_dir, self.home_dir = stack, Path(app_dir), Path(home_dir)
        self.home_dir.mkdir(parents=True, exist_ok=True)
        self.sb = stack.sandbox(self.app_dir, self.home_dir)
        self.cpus, self.nice = list(cpus), nice

    def cmd(self, cmd, **kw):
        """(argv, environment) of the command in this working copy's sandbox, pinned to the run's threads."""
        argv, env = self.sb.command(cmd, **kw)
        return procs.pinned(argv, self.cpus), env

    def run(self, cmd, log, timeout=1800, **kw):
        """Run to the end. Returns (ok, seconds, exit code or None on timeout)."""
        with open(log, "ab") as f:
            f.write(f"$ {' '.join(cmd)}\n".encode())
        argv, env = self.cmd(cmd, **kw)
        code, seconds = procs.run(argv, env=env, log=log, timeout=timeout, nice=self.nice)
        return code == 0, round(seconds, 2), code

    def start(self, cmd, log, **kw):
        argv, env = self.cmd(cmd, **kw)
        return procs.spawn(argv, env=env, stdout=log, nice=self.nice)


def assemble(stack, dest):
    """The source tree of the base image: the implementation plus what bench/agents adds."""
    dest.mkdir(parents=True)
    for name in tracked_files(stack.src):
        target = dest / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(stack.src / name, target, follow_symlinks=False)
    shutil.copy2(stack.app_src / "SPEC.md", dest / "SPEC.md")
    for src, to in stack.cfg.get("copy", {}).items():
        (dest / to).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(stack.app_src / src, dest / to)
    overlay = stack.dir / "overlay"
    if overlay.is_dir():
        for p in sorted(overlay.rglob("*")):
            if p.is_file():
                target = dest / p.relative_to(overlay)
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(p, target)
    patch = stack.dir / "base.patch"
    if patch.is_file():
        apply_patch(dest, patch, f"{stack.id}: base.patch no longer applies to bench/compare's {stack.id}: bring it up to date")
    # README: links that pointed out of the folder, and the section every stack gets.
    readme = dest / "README.md"
    text = readme.read_text() if readme.is_file() else f"# {stack.name}\n"
    text = text.replace("](../SPEC.md)", "](SPEC.md)")
    text = re.sub(r"\]\((?:\.\./)+AGENTS\.md\)", "](AGENTS.md)", text)
    if "](../" in text:
        raise Fail(f"{stack.id}: its README links out of its folder, to something a working copy does not have: {re.findall(r'\]\((\.\./[^)]*)\)', text)}")
    readme.write_text(text.rstrip("\n") + "\n\n" + PROJECT_SECTION.format(migrate=stack.cfg["migrate"]))
    # AGENTS.md: the project's own, then the framework's where it ships one.
    notes = stack.dir / "AGENTS.md"
    if not notes.is_file():
        raise Fail(f"{stack.id}: apps/{stack.app}/stacks/{stack.id}/AGENTS.md is missing")
    agents = notes.read_text().rstrip("\n") + "\n"
    if stack.cfg.get("framework_guidance"):
        guidance = Path(stack.expand(stack.cfg["framework_guidance"])).read_text()
        note = stack.cfg.get(
            "framework_guidance_note",
            "What follows is the framework's own short guide for agents, as it ships (`kumi docs short` prints it; `kumi docs` lists the topics and `kumi docs guide` prints the complete guide).",
        )
        agents += f"\n---\n\n{note}\n\n" + guidance
    (dest / "AGENTS.md").write_text(agents)


def apply_patch(tree, patch, why=None):
    r = subprocess.run(["git", "apply", "--whitespace=nowarn", str(Path(patch).resolve())], cwd=tree, capture_output=True, text=True, env={**os.environ, **GIT_ENV})
    if r.returncode != 0:
        raise Fail((why or f"{patch} does not apply") + f"\n{r.stderr}")


def host(cmd, cwd, log):
    with open(log, "ab") as f:
        f.write(f"$ {cmd}   (on the machine, with the network: downloads only)\n".encode())
    code, _ = procs.run(["sh", "-c", cmd], cwd=cwd, log=log, timeout=3600, nice=10)
    if code != 0:
        raise Fail(f"`{cmd}` failed in {cwd}:\n{procs.tail(log)}")


def base_image(stack, work, cpus=(), nice=0):
    """Build (once) and return the folder of the base image: <folder>/app is the built project."""
    key = digest_files(stack.inputs())
    image = work / "base" / f"{stack.app}-{stack.id}-{key}"
    if (image / "ok").is_file():
        return image
    say(f"  {stack.app}/{stack.id}: building the base image (once)")
    tmp = image.with_name(image.name + ".tmp")
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True)
    log = tmp / "build.log"
    kumi_override = os.environ.get("KUMI_BENCH_KUMI_BIN")
    for step in stack.cfg.get("prepare", []):
        if kumi_override and "kumi" in stack.cfg.get("tools", {}) and "cargo build" in step["cmd"]:
            continue
        host(stack.expand(step["cmd"]), stack.expand(step["cwd"]), log)
    app = tmp / "app"
    assemble(stack, app)
    # Downloads happen here, on the machine, before anything is built in the sandbox without a network.
    before = {p.name for p in app.iterdir()}
    for cmd in stack.cfg.get("fetch", []):
        host(cmd, app, log)
    for p in app.iterdir():
        if p.name not in before and p.name not in [k.split("/")[0] for k in stack.cfg.get("fetch_keeps", [])]:
            shutil.rmtree(p) if p.is_dir() else p.unlink()
    run = Runner(stack, app, tmp / "home", cpus, nice)
    for step in stack.cfg.get("generate", []):
        ok, _, _ = run.run(["sh", "-c", step["cmd"]], log)
        if not ok or not (app / step["makes"]).is_file():
            raise Fail(f"{stack.id}: `{step['cmd']}` did not make {step['makes']}:\n{procs.tail(log)}")
    times = {}
    for script in ("build.sh", "check.sh", "test.sh"):
        ok, seconds, _ = run.run([f"./{script}"], log, timeout=3600)
        if not ok:
            raise Fail(f"{stack.id}: ./{script} fails on the base image (see {log}):\n{procs.tail(log)}")
        times[script] = seconds
    shutil.rmtree(tmp / "home", ignore_errors=True)
    (tmp / "ok").write_text(json.dumps({"key": key, "seconds": times, "built": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}))
    shutil.rmtree(image, ignore_errors=True)
    tmp.rename(image)
    return image


def seed_sql(stack, work):
    """The rows every implementation of the app starts from, as one SQL file."""
    gen = stack.app_src / "gen_seed.py"
    out = work / "db" / f"{stack.app}-seed-{digest_files([('gen', gen)])}.sql"
    if not out.is_file():
        out.parent.mkdir(parents=True, exist_ok=True)
        with open(out.with_suffix(".tmp"), "wb") as f:
            subprocess.run([sys.executable, str(gen)], stdout=f, check=True)
        out.with_suffix(".tmp").rename(out)
    return out


def remove_db(db):
    for suffix in ("", "-wal", "-shm"):
        Path(str(db) + suffix).unlink(missing_ok=True)


def settle(db):
    """Fold the write-ahead log into the file, so the database is one file that can be copied."""
    con = sqlite3.connect(db)
    con.execute("PRAGMA journal_mode=WAL")
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    con.close()
    for suffix in ("-wal", "-shm"):
        Path(str(db) + suffix).unlink(missing_ok=True)


def make_database(stack, run, db_dir, log, work):
    """Create the app's database the way this stack's deployment does, and load the shared rows."""
    db_dir.mkdir(parents=True, exist_ok=True)
    db = db_dir / "app.db"
    remove_db(db)
    seed = seed_sql(stack, work)
    inside = f"{sandbox.DB_DIR}/app.db"
    if stack.cfg["database"] == "seed.sh":
        shutil.copy2(seed, db_dir / "seed.sql")
        ok, _, _ = run.run(["./seed.sh"], log, db_dir=db_dir, extra_env={"DB": inside, "SEED": f"{sandbox.DB_DIR}/seed.sql", "PORT": str(procs.PORTS.start)})
        (db_dir / "seed.sql").unlink(missing_ok=True)
        if not ok:
            raise Fail(f"{stack.id}: ./seed.sh failed:\n{procs.tail(log)}")
    else:
        ok, _, _ = run.run(["./migrate.sh"], log, db_dir=db_dir, extra_env={"DB": inside})
        if not ok or not db.is_file():
            raise Fail(f"{stack.id}: ./migrate.sh did not create the database:\n{procs.tail(log)}")
        con = sqlite3.connect(db)
        con.executescript(seed.read_text())
        con.close()
    con = sqlite3.connect(db)
    for table, want in stack.app_cfg["seed_rows"].items():
        have = con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
        if have != want:
            raise Fail(f"{stack.id}: the new database has {have} rows in {table}, expected {want}")
    con.close()
    settle(db)
    return db


def start_image(stack, task, work, cpus=(), nice=0):
    """Build (once) and return the start image of a task in a stack: <folder>/app, <folder>/app.db."""
    base = base_image(stack, work, cpus, nice)
    plant = task.start_patch(stack.id)
    key = digest_files([("base", base / "ok")] + task.start_inputs(stack.id))
    image = work / "start" / f"{task.id}-{stack.id}-{key}"
    if (image / "ok").is_file():
        return image
    say(f"  {task.id} on {stack.id}: preparing the starting state" + (" (with its planted change)" if plant else ""))
    tmp = image.with_name(image.name + ".tmp")
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True)
    log = tmp / "build.log"
    copy_tree(base / "app", tmp / "app")
    run = Runner(stack, tmp / "app", tmp / "home", cpus, nice)
    if plant:
        apply_patch(tmp / "app", plant, f"{task.id}: start/{stack.id}.patch does not apply to the base image")
        for script in ("build.sh", "check.sh", "test.sh"):
            ok, _, _ = run.run([f"./{script}"], log, timeout=3600)
            if not ok:
                raise Fail(f"{task.id} on {stack.id}: ./{script} fails on the starting state. A planted change must leave the project's own checks green:\n{procs.tail(log)}")
    db = make_database(stack, run, tmp / "db", log, work)
    task.seed(db)
    settle(db)
    db.rename(tmp / "app.db")
    shutil.rmtree(tmp / "db", ignore_errors=True)
    shutil.rmtree(tmp / "home", ignore_errors=True)
    if not plant:
        # The project is the base image's, unchanged: point at it instead of keeping a copy per task.
        shutil.rmtree(tmp / "app")
        (tmp / "app.from").write_text(str(base / "app"))
    (tmp / "ok").write_text(json.dumps({"key": key}))
    shutil.rmtree(image, ignore_errors=True)
    tmp.rename(image)
    return image


def image_app(image):
    """The project folder of a start image (its own when the task plants a change, else the base image's)."""
    own = Path(image) / "app"
    return own if own.is_dir() else Path((Path(image) / "app.from").read_text())


class Attempt:
    """One working copy: <dir>/app (the project), <dir>/home, <dir>/db, <dir>/meta.git, <dir>/logs."""

    def __init__(self, stack, image, folder, cpus=(), nice=0):
        self.stack, self.image, self.dir = stack, image, Path(folder)
        self.app, self.home, self.db_dir, self.logs = self.dir / "app", self.dir / "home", self.dir / "db", self.dir / "logs"
        self.meta = self.dir / "meta.git"
        self.cpus, self.nice = cpus, nice

    def create(self):
        shutil.rmtree(self.dir, ignore_errors=True)
        for d in (self.home, self.db_dir, self.logs):
            d.mkdir(parents=True)
        copy_tree(image_app(self.image), self.app)
        # The history the agent sees: one commit.
        git(["init", "-q", "-b", "main"], self.app)
        git(["add", "-A"], self.app)
        git(["commit", "-q", "-m", "Initial state"], self.app)
        # The harness's own record of the same tree, out of the agent's reach.
        git(["init", "-q", "--bare", "-b", "main", str(self.meta)], self.dir)
        git(["add", "-A"], self.dir, self.meta, self.app)
        git(["commit", "-q", "-m", "start"], self.dir, self.meta, self.app)
        return self

    def runner(self):
        return Runner(self.stack, self.app, self.home, self.cpus, self.nice)

    def fresh_home(self):
        shutil.rmtree(self.home, ignore_errors=True)
        self.home.mkdir(parents=True)

    def diff(self):
        """What changed since the start: {"files", "added", "removed", "patch"}. Build output is ignored (.gitignore)."""
        git(["add", "-A"], self.dir, self.meta, self.app, check=False)
        stat = git(["diff", "--cached", "--numstat", "HEAD"], self.dir, self.meta, self.app, check=False).stdout
        files = added = removed = 0
        for line in stat.splitlines():
            a, r, _name = line.split("\t", 2)
            files += 1
            added += int(a) if a.isdigit() else 0
            removed += int(r) if r.isdigit() else 0
        patch = git(["diff", "--cached", "--binary", "HEAD"], self.dir, self.meta, self.app, check=False).stdout
        return {"files": files, "added": added, "removed": removed, "patch": patch}

    def fresh_database(self):
        remove_db(self.db_dir / "app.db")
        shutil.copyfile(self.image / "app.db", self.db_dir / "app.db")
        return self.db_dir / "app.db"

    def remove(self, keep_logs_in=None):
        if keep_logs_in is not None and self.logs.is_dir():
            Path(keep_logs_in).parent.mkdir(parents=True, exist_ok=True)
            shutil.rmtree(keep_logs_in, ignore_errors=True)
            shutil.copytree(self.logs, keep_logs_in)
        shutil.rmtree(self.dir, ignore_errors=True)
