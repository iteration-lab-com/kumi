"""The second mode: K tasks, K agents at the same moment in K working copies of the same starting
commit, then merged in a fixed order.

    run.py --together --tasks create-invoice,delete-line,copy-lines --stacks kumi,hono --models codex:gpt-6-luna

For each stack, model and attempt, one round:

1. Every task gets a working copy of the stack's base image: the same commit for all.
2. The K agents run at the same moment, each in its own sandbox (so each has its own localhost).
   The round's wall time is from the first start to the last finish.
3. Each agent's result is judged alone, against its own task's hidden checks.
4. The results are merged with `git merge` into a copy of the starting commit, in the order the
   tasks were given. A merge with conflicts is counted (with its files), undone, and left out.
5. The merged project is judged against every task's hidden checks.

Measured per round: conflicts, tasks solved alone, tasks whose checks pass on the merged project,
wall time, cost, the CPU time of all agents and the most memory they used at one moment. Per agent:
when it started and finished, when it took each step, its CPU time, its peak of memory, its cost.
Rounds are appended to <out>/together.jsonl and summarised in <out>/together.md.

`--workers N` runs at most N agents at the same moment (default: all of them). A round in which a
provider refused an agent (a usage limit, a failed sign-in) is no measurement: it goes to
<out>/gaps.jsonl, the run stops, and the same command makes the round again.

Only tasks that start from the base image can run together (a task with a planted starting state
starts from another commit). Tasks whose checks hold the rest of the app to its spec byte for byte
can fail on the merged project because another task changed an answer on purpose: tasks marked
"additive" in their task.json only add endpoints, and a set of those has no such collision.
"""

import collections
import copy
import datetime
import json
import os
import subprocess
import threading
import time
from pathlib import Path

from . import judge as judging
from . import limits as quota
from . import prices, procs, runners, workcopy
from . import rounds as check_rounds
from .procs import Fail, say


class ProviderGap(Exception):
    """A provider did not serve one of the agents: the round says nothing about the stack."""


class SwarmMeter(threading.Thread):
    """Adds up what all agents running at one moment use, from the control group of each (`limits.Meter`).

    CPU time counts every agent, finished ones too. Memory is the sum over the agents alive at that
    moment: `ram_mb` as the kernel charges it (file cache included, the measure of an agent's
    `peak_ram_mb`), `anon_mb` without the file cache (what cannot be given back)."""

    EVERY = 0.5

    def __init__(self, t0):
        super().__init__(daemon=True)
        self.t0, self.done, self.meters, self.samples = t0, threading.Event(), {}, []
        self.highest_fd = 0

    def run(self):
        while not self.done.wait(self.EVERY):
            self.look()

    def look(self):
        for pid in list(procs.LIVE):
            if pid not in self.meters or self.meters[pid].dir is None:
                self.meters[pid] = quota.Meter(pid)
        ram = anon = cpu = alive = 0
        for meter in list(self.meters.values()):
            if meter.dir is None:
                continue
            cpu += meter.cpu_seconds() or 0
            now = meter._number("memory.current")
            if now is not None:  # None: the agent has finished and its control group is gone
                alive += 1
                ram += now
                anon += (meter._number("memory.stat", "anon") or 0) + (meter._number("memory.stat", "shmem") or 0)
        # The proxies wait with select(), which cannot watch a descriptor above 1023.
        self.highest_fd = max([self.highest_fd] + [int(fd) for fd in os.listdir("/proc/self/fd")])
        self.samples.append({"at_s": round(time.monotonic() - self.t0, 1), "agents": alive, "ram_mb": round(ram / 1048576), "anon_mb": round(anon / 1048576), "cpu_seconds": round(cpu, 1)})

    def stop(self):
        self.done.set()
        self.join()

    def summary(self):
        if not any(s["agents"] for s in self.samples):
            return {"measured_by": quota.how(), "samples": []}
        cores = [(b["cpu_seconds"] - a["cpu_seconds"]) / (b["at_s"] - a["at_s"]) for a, b in zip(self.samples, self.samples[4:]) if b["at_s"] > a["at_s"]]
        return {
            "measured_by": quota.how(), "peak_ram_mb": max(s["ram_mb"] for s in self.samples), "peak_anon_mb": max(s["anon_mb"] for s in self.samples),
            "peak_cores": round(max(cores, default=0), 2), "most_agents_alive": max(s["agents"] for s in self.samples), "highest_fd": self.highest_fd,
            "samples": self.samples[::2],
        }


def checks_in(line):
    """(ids of check rounds this line of a transcript says began, ids of commands it says ended), for the
    tools that report both (Claude Code, Codex). A check round is what `rounds.CHECK` says it is."""
    began, ended = [], []
    try:
        e = json.loads(line)
    except ValueError:
        return began, ended
    if not isinstance(e, dict):
        return began, ended
    item = e.get("item")
    if isinstance(item, dict) and item.get("type") == "command_execution":
        if e.get("type") == "item.completed":
            ended.append(item.get("id"))
        elif check_rounds.CHECK.search(item.get("command") or ""):
            began.append(item.get("id"))
    content = (e.get("message") or {}).get("content") if isinstance(e.get("message"), dict) else None
    for block in content if isinstance(content, list) else []:
        if not isinstance(block, dict):
            continue
        if block.get("type") == "tool_use" and block.get("name") == "Bash" and check_rounds.CHECK.search((block.get("input") or {}).get("command") or ""):
            began.append(block.get("id"))
        elif block.get("type") == "tool_result":
            ended.append(block.get("tool_use_id"))
    return began, ended


def noting_steps(runner, t0, when):
    """The same runner, writing down when each action of its agent was reported, and when its last
    check round began and ended (absent for a tool that does not say)."""
    noted, open_checks = copy.copy(runner), {}

    def steps(line):
        now = round(time.monotonic() - t0, 1)
        n = runner.steps(line)
        when["step_offsets_s"].extend([now] * n)
        began, ended = checks_in(line)
        open_checks.update({i: now for i in began if i not in open_checks})
        for i in ended:
            if i in open_checks:
                when["last_check_started_s"], when["last_check_finished_s"] = open_checks.pop(i), now
        return n

    noted.steps = steps
    return noted


def cost_of(runner, agent):
    """As in the matrix: tokens at the list prices of prices.json; what the tool says only for a model without a price."""
    if runner.builtin:
        return 0.0
    computed = prices.cost_of_run(agent.get("model"), agent.get("tokens"), agent.get("tokens_by_model"))
    return agent.get("cost_usd") if computed is None else computed


def not_served(agent):
    """Did the provider, not the task, end this run? The same rule as in the matrix (run.py)."""
    if agent.get("exit") in ("limit", "auth"):
        return True
    return agent.get("exit") == "error" and not (agent.get("tokens") or {}).get("output") and not agent.get("steps")


def safe(name):
    return "".join(c if c.isalnum() or c in "-_." else "_" for c in name)


def commit_tree(meta, app, parent, message, index):
    """Record the state of a working copy as a commit in `meta` with the given parent. Returns its id."""
    env = {**os.environ, **workcopy.GIT_ENV, "GIT_INDEX_FILE": str(index)}
    base = ["git", f"--git-dir={meta}", f"--work-tree={app}"]
    subprocess.run(base + ["read-tree", parent], env=env, check=True, capture_output=True)
    subprocess.run(base + ["add", "-A"], env=env, check=True, capture_output=True)
    tree = subprocess.run(base + ["write-tree"], env=env, check=True, capture_output=True, text=True).stdout.strip()
    return subprocess.run(["git", f"--git-dir={meta}", "commit-tree", tree, "-p", parent, "-m", message], env=env, check=True, capture_output=True, text=True).stdout.strip()


def versions_of(stack):
    """What the framework's own command-line tools say their version is."""
    found = {}
    for name in stack.cfg.get("tools", {}):
        try:
            said = subprocess.run([str(stack.tools()[name]), "--version"], capture_output=True, text=True, timeout=20).stdout.split()
        except (OSError, subprocess.TimeoutExpired):
            continue
        found[name] = next((word for word in said if word[:1].isdigit()), "")
    return found


def id_of(stack_id, runner, n, tasks, workers):
    round_id = f"{stack_id}|{runner.id}|{n}|{'+'.join(t.id for t in tasks)}"
    return round_id if workers >= len(tasks) else f"{round_id}|workers={workers}"


def changed_files(patch):
    return sorted({line.split(" b/", 1)[1] for line in patch.splitlines() if line.startswith("diff --git a/") and " b/" in line})


def merge(tasks, attempts, target, start, index):
    """Merge the results into the project `target`, one after the other. Yields (task, files in conflict or
    None) after each; a merge with conflicts has been undone by then."""
    for task in tasks:
        commit = commit_tree(target.meta, attempts[task.id].app, start, f"{task.id}", index)
        r = workcopy.git(["merge", "--no-edit", "--no-ff", "-m", f"Merge {task.id}", commit], target.dir, target.meta, target.app, check=False)
        if r.returncode == 0:
            yield task, None
            continue
        files = workcopy.git(["diff", "--name-only", "--diff-filter=U"], target.dir, target.meta, target.app, check=False).stdout.split()
        workcopy.git(["merge", "--abort"], target.dir, target.meta, target.app, check=False)
        yield task, files


def merge_target(stack, image, folder, cpus, nice):
    """A copy of the starting commit to merge into, and that commit's id."""
    target = workcopy.Attempt(stack, image, folder, cpus, nice).create()
    start = workcopy.git(["rev-parse", "HEAD"], target.dir, target.meta, target.app).stdout.strip()
    (target.meta / "info").mkdir(exist_ok=True)
    with open(target.meta / "info" / "exclude", "a") as f:
        f.write("/CLAUDE.md\n")  # a runner's link to AGENTS.md is not part of anybody's change
    return target, start


def judge_merged(target, tasks, images, ports, stand):
    """The merged project against every task's checks: `stand` (a dictionary per task) gets the verdicts."""
    runs = True
    for task in tasks:
        target.image = images[task.id]
        for log in target.logs.glob("*.log"):
            log.unlink()
        verdict = judging.judge(target, task, ports)
        stand[task.id].update({"merged_solved": bool(verdict["hidden_ok"]), "merged_own_green": verdict["own_green"], "merged_checks_failed": verdict["checks_failed"]})
        runs = runs and verdict["build_ok"] and verdict["started"]
    return runs


def merge_queue(tasks, attempts, images, stack, work, opts, ports, cpus):
    """The same results through a merge queue: after a merge without conflicts the project's own check and
    tests have to pass, or the merge is undone too. So one bad merge costs one task, not all of them."""
    target, start = merge_target(stack, images[tasks[0].id], work / "queue", cpus, opts.nice)
    stand = {}
    for task, files in merge(tasks, attempts, target, start, work / "queue-index.tmp"):
        stand[task.id] = {"merge": "conflict" if files is not None else "clean", **({"conflict_files": files} if files else {})}
        if files is None:
            run, log = target.runner(), target.logs / "queue.log"
            log.unlink(missing_ok=True)
            red = next((script for script in ("./check.sh", "./test.sh") if not run.run([script], log, timeout=1800)[0]), None)
            if red:
                workcopy.git(["reset", "--hard", "-q", "HEAD^1"], target.dir, target.meta, target.app)
                stand[task.id].update({"merge": "refused", "refused_by": red, "refused_because": procs.tail(log, 30)[-1500:]})
    runs = judge_merged(target, tasks, images, ports, stand)
    return {
        "per_task": stand, "merged_builds": runs, "conflicts": sum(i["merge"] == "conflict" for i in stand.values()),
        "refused": sum(i["merge"] == "refused" for i in stand.values()), "merged_solved": sum(i["merged_solved"] for i in stand.values()),
    }


def one_round(tasks, stack, runner, n, opts, out, ports, cpus, workers):
    for task in tasks:
        if task.planted():
            raise Fail(f"{task.id} starts from a planted state, not from the base image: it cannot run together with other tasks")
    round_id = id_of(stack.id, runner, n, tasks, workers)
    # Twenty task names are longer than a file name may be.
    name = safe(round_id)
    folder = out / "together" / (name if len(name) <= 200 else f"{safe(f'{stack.id}|{runner.id}|{n}')}_{len(tasks)}_tasks_{workcopy.hashlib.sha256(round_id.encode()).hexdigest()[:8]}")
    folder.mkdir(parents=True, exist_ok=True)
    work = opts.work / "attempts" / f"{os.getpid()}-together"
    images = {t.id: workcopy.start_image(stack, t, opts.work, cpus, opts.nice) for t in tasks}
    attempts = {t.id: workcopy.Attempt(stack, images[t.id], work / safe(t.id), cpus, opts.nice).create() for t in tasks}
    record = {"round": round_id, "app": stack.app, "stack": stack.id, "model": runner.id, "builtin": runner.builtin, "attempt": n, "tasks": [t.id for t in tasks],
              "started": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "workers": workers, "cpus": len(cpus) or os.cpu_count(),
              "tool_version": runner.version(), "stack_tools": versions_of(stack), "machine": getattr(opts, "machine", None), "load_before": procs.load(), "per_task": {}}
    agents, times = {}, {t.id: {"step_offsets_s": []} for t in tasks}
    waiting = collections.deque(tasks)

    def work_on(task):
        attempt, when = attempts[task.id], times[task.id]
        when["started_offset_s"] = round(time.monotonic() - t0, 1)
        try:
            if runner.builtin:
                agents[task.id] = {"runner": runner.name, "exit": "completed", "seconds": 0, **runner.apply(attempt, task)}
            else:
                limits = {"seconds": opts.timeout, "steps": opts.max_steps, "turns": opts.max_turns, "usd": opts.attempt_usd, "memory_mb": opts.memory_mb, "cpu_seconds": opts.cpu_seconds}
                transcript = folder / f"{safe(task.id)}.transcript.jsonl"
                agents[task.id] = runners.run_agent(noting_steps(runner, t0, when), attempt, runners.full_prompt(task.prompt), limits, transcript)
                agents[task.id].update(check_rounds.count(runner.name, transcript))
        except Exception as e:  # one agent that cannot start must not take the others' results with it
            agents[task.id] = {"exit": "error", "seconds": 0, "note": f"{type(e).__name__}: {e}"}
        when["finished_offset_s"] = round(time.monotonic() - t0, 1)
        when["duration_s"] = round(when["finished_offset_s"] - when["started_offset_s"], 1)

    def worker():
        while True:
            try:
                task = waiting.popleft()
            except IndexError:
                return
            work_on(task)

    try:
        t0 = time.monotonic()
        meter = SwarmMeter(t0)
        meter.start()
        threads = [threading.Thread(target=worker) for _ in range(workers)]
        for th in threads:
            th.start()
        for th in threads:
            th.join()
        record["wall_seconds"] = round(time.monotonic() - t0, 1)
        meter.stop()
        record["swarm"] = meter.summary()
        record["load_after_agents"] = procs.load()
        if not runner.builtin:
            unserved = {t: a for t, a in agents.items() if not_served(a)}
            if unserved:
                raise ProviderGap("; ".join(f"{t}: {a.get('exit')} ({str((a.get('limit') or {}).get('message') or a.get('final') or a.get('note') or '')[:120]})" for t, a in unserved.items()))

        # Each result alone.
        for task in tasks:
            attempt = attempts[task.id]
            diff = attempt.diff()
            diff["names"] = changed_files(diff["patch"])
            (folder / f"{safe(task.id)}.patch").write_text(diff.pop("patch"))
            verdict = judging.judge(attempt, task, ports)
            agent = agents[task.id]
            used = agent.get("resources") or {}
            record["per_task"][task.id] = {
                **times[task.id], "steps": agent.get("steps", 0), "cpu_seconds": used.get("cpu_seconds"), "peak_ram_mb": used.get("memory_peak_mb"),
                "agent": agent, "diff": diff, "cost_usd": cost_of(runner, agent),
                "alone_solved": bool(verdict["hidden_ok"] and (diff["files"] > 0 or not task.needs_change)), "alone_own_green": verdict["own_green"],
                "alone_checks_failed": verdict["checks_failed"],
            }

        # Merge in the order given.
        merged, start = merge_target(stack, images[tasks[0].id], work / "merged", cpus, opts.nice)
        for place, (task, files) in enumerate(merge(tasks, attempts, merged, start, work / "index.tmp"), 1):
            info = record["per_task"][task.id]
            info.update({"merge_place": place, "merge": "clean" if files is None else "conflict"})
            if files is not None:
                info["conflict_files"] = files
        record["conflicts"] = sum(i["merge"] == "conflict" for i in record["per_task"].values())
        (folder / "merged.patch").write_text(workcopy.git(["diff", start, "HEAD"], merged.dir, merged.meta, merged.app, check=False).stdout)
        record["merged_builds"] = judge_merged(merged, tasks, images, ports, record["per_task"])
        if getattr(opts, "merge_queue", False):
            record["queue"] = merge_queue(tasks, attempts, images, stack, work, opts, ports, cpus)
        record["alone_solved"] = sum(i["alone_solved"] for i in record["per_task"].values())
        record["merged_solved"] = sum(i["merged_solved"] for i in record["per_task"].values())
        record["all_merged_solved"] = record["merged_solved"] == len(tasks)
        costs = [i["cost_usd"] for i in record["per_task"].values()]
        record["cost_usd"] = None if any(c is None for c in costs) else round(sum(costs), 6)
        cpu = [i["cpu_seconds"] for i in record["per_task"].values()]
        record["cpu_seconds"] = None if any(c is None for c in cpu) else round(sum(cpu), 1)
        record["finished"] = True
    finally:
        if not opts.keep:
            for attempt in list(attempts.values()):
                attempt.remove()
            workcopy.shutil.rmtree(work, ignore_errors=True)
    return record


def amount(value, unit):
    return "–" if value is None else f"{value:,.0f} {unit}"


def files_in_conflict(record):
    return collections.Counter(name for i in record.get("per_task", {}).values() for name in i.get("conflict_files", []))


def render(out):
    if not (out / "together.jsonl").is_file():
        return
    rounds = [json.loads(line) for line in (out / "together.jsonl").read_text().splitlines() if line.strip()]
    lines = ["# Several agents at the same moment", "",
             "Each round: K tasks, K agents started together in K copies of the same commit, results merged in the order given. **Alone**: tasks whose hidden checks pass on that agent's own result. **Merged**: tasks whose hidden checks pass on the merged project. A merge with conflicts is undone and left out.", "",
             "Wall time: from the first start to the last finish. Local CPU: the CPU time of all agents with everything they started, the agent tool itself included. Peak RAM: the most all agents held at one moment, without file cache.", "",
             "| Stack | Model | Tasks | Solved alone | Merge conflicts | Solved after merging | Wall time | Cost | At once | Local CPU | Peak RAM |", "|---|---|---|---|---|---|---|---|---|---|---|"]
    for r in rounds:
        if not r.get("finished"):
            continue
        cost = "–" if r["builtin"] else ("unknown" if r["cost_usd"] is None else f"${r['cost_usd']:.3f}")
        lines.append(f"| {r['stack']} | {r['model']} | {len(r['tasks'])} | {r['alone_solved']} | {r['conflicts']} | {r['merged_solved']} | {r['wall_seconds']:.0f} s | {cost} | {r.get('workers', len(r['tasks']))} | {amount(r.get('cpu_seconds'), 's')} | {amount((r.get('swarm') or {}).get('peak_anon_mb'), 'MB')} |")
    if any(r.get("queue") for r in rounds):
        lines += ["", "## Through a merge queue", "", "The same results merged again, in the same order, with one more rule: after a merge without conflicts the project's own `./check.sh` and `./test.sh` have to pass, or that merge is undone too.", "",
                  "| Stack | Model | Tasks | Merge conflicts | Refused by the project's own check or tests | Solved after merging |", "|---|---|---|---|---|---|"]
        lines += [f"| {r['stack']} | {r['model']} | {len(r['tasks'])} | {r['queue']['conflicts']} | {r['queue']['refused']} | {r['queue']['merged_solved']} |" for r in rounds if r.get("queue")]
    if any(files_in_conflict(r) for r in rounds):
        lines += ["", "## Files in conflict", "", "In how many of the merges that were left out each file was in conflict.", "", "| Stack | Model | File | Merges |", "|---|---|---|---|"]
        for r in rounds:
            lines += [f"| {r['stack']} | {r['model']} | {name} | {n} |" for name, n in files_in_conflict(r).most_common()]
    lines += ["", "## Per task", "", "| Stack | Model | Task | Alone | Merge | After merging |", "|---|---|---|---|---|---|"]
    for r in rounds:
        for task, i in r.get("per_task", {}).items():
            merge = i.get("merge", "") + (f" ({', '.join(i['conflict_files'])})" if i.get("conflict_files") else "")
            after = "solved" if i.get("merged_solved") else "not solved: " + "; ".join(i.get("merged_checks_failed", [])[:2])
            lines.append(f"| {r['stack']} | {r['model']} | {task} | {'solved' if i['alone_solved'] else 'not solved'} | {merge} | {after} |")
    (out / "together.md").write_text("\n".join(lines) + "\n")


def run(chosen, stacks, models, opts, out):
    apps = list(dict.fromkeys(t.app for t in chosen))
    if len(apps) > 1:  # tasks of several apps are several rounds: only one app's results can be merged
        for app in apps:
            if run([t for t in chosen if t.app == app], stacks, models, opts, out) is False:
                return False
        return None
    if len(chosen) < 2:
        raise Fail("--together needs at least two tasks of an app")
    from . import paths

    out.mkdir(parents=True, exist_ok=True)
    stacks = stacks or paths.stacks_of(chosen[0].app)
    not_additive = [t.id for t in chosen if not t.cfg.get("additive")]
    if not_additive:
        say(f"note: {', '.join(not_additive)} change answers of existing endpoints on purpose; other tasks' checks hold those endpoints to the spec, so expect them to fail on the merged project for that reason")
    log = out / "together.jsonl"
    earlier = [json.loads(line) for line in log.read_text().splitlines() if line.strip()] if log.is_file() else []
    done = {r["round"] for r in earlier}
    workers = len(chosen) if getattr(opts, "workers", None) is None else min(opts.workers, len(chosen))
    if workers < 1:
        raise Fail("--workers needs at least one")
    threads = os.cpu_count() or 1
    cpus = procs.choose_cpus(max(2, threads // 3) if opts.cpus is None else opts.cpus)
    ports = judging.Ports()
    quota.scopes_available()  # found out once, here: agents that start together must not each meet the question half answered
    # The budget is the results folder's, as in the matrix.
    spent = sum(r["cost_usd"] if r.get("cost_usd") is not None else opts.attempt_usd * len(r["tasks"]) for r in earlier if not r.get("builtin"))
    for n in range(1, opts.attempts + 1):
        for stack_id in stacks:
            stack = workcopy.Stack(chosen[0].app, stack_id)
            for runner in models:
                round_id = id_of(stack_id, runner, n, chosen, workers)
                if round_id in done:
                    continue
                if opts.budget is not None and not runner.builtin and opts.budget - spent < opts.attempt_usd * len(chosen):
                    say(f"stopped: ${spent:.2f} of the ${opts.budget:.2f} budget is spent and a round of {len(chosen)} agents may cost ${opts.attempt_usd * len(chosen):.2f}")
                    render(out)
                    return False
                say(f"{stack_id} · {runner.id} · round {n}: {len(chosen)} agents" + (" at once" if workers == len(chosen) else f", {workers} at once"))
                if not opts.no_lock and not runner.builtin:
                    procs.take_machine_lock()  # for one round: other measurements get their turn between rounds
                try:
                    record = one_round(chosen, stack, runner, n, opts, out, ports, cpus, workers)
                except ProviderGap as e:
                    with open(out / "gaps.jsonl", "a") as f:
                        f.write(json.dumps({"round": round_id, "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "message": str(e)[:1000]}) + "\n")
                    say(f"    not counted, and stopped: not every agent met its task ({e}). The same command makes this round again")
                    render(out)
                    return False
                finally:
                    procs.release_machine_lock()
                with open(log, "a") as f:
                    f.write(json.dumps(record) + "\n")
                spent += record["cost_usd"] if record["cost_usd"] is not None else opts.attempt_usd * len(chosen)
                say(f"    alone {record['alone_solved']}/{len(chosen)}, conflicts {record['conflicts']}, after merging {record['merged_solved']}/{len(chosen)}, {record['wall_seconds']:.0f} s")
    render(out)
    say(f"report: {out / 'together.md'}")
