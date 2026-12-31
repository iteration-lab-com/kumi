#!/usr/bin/env python3
"""Give the same tasks to coding agents on each stack, and measure whether the task was solved, how
long it took and what it cost.

    run.py --list                                   the tasks
    run.py --verify [--tasks ..] [--stacks ..]      prove the tasks: every hidden check fails on the starting
                                                    state and passes on the reference solution. No agent, no cost.
    run.py --models codex:gpt-6-luna --attempts 3 --budget 40
                                                    the matrix: every task x stack x model, three attempts each
    run.py --tasks create-invoice,payments --stacks kumi,hono --models claude:claude-haiku-5-5
    run.py --estimate --models ... --attempts 3     only say what the run would cost
    run.py --report [--out DIR]                     rewrite report.md and summary.json from attempts.jsonl
    run.py --together --tasks a,b,c --stacks kumi --models ...
                                                    the second mode: the tasks at the same moment, then merged
                                                    (--workers N: at most N agents at once)

A model is written runner:model-id, optionally @effort: claude:claude-sonnet-5-5, codex:gpt-6.2-sol@high.
Results are appended to <out>/attempts.jsonl as attempts finish; a finished attempt is never run again,
so a stopped run is continued by giving the same command. Python 3 standard library only.
"""

import argparse
import datetime
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from bench_agents import judge as judging  # noqa: E402
from bench_agents import limits, paths, prices, procs, report, runners, sandbox, tasks, together, workcopy  # noqa: E402
from bench_agents import rounds as check_rounds  # noqa: E402
from bench_agents.procs import Fail, say  # noqa: E402

DEFAULT_WORK = Path.home() / ".cache" / "kumi-bench-agents"


def machine():
    """The machine by its hardware, never by its name."""
    cpu = ""
    try:
        for line in open("/proc/cpuinfo"):
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
        memory = round(int(open("/proc/meminfo").readline().split()[1]) / 1024 / 1024)
    except OSError:
        memory = None
    return {"cpu": cpu, "threads": os.cpu_count(), "memory_gb": memory, "os": f"{platform.system()} {platform.release()}", "python": platform.python_version()}


def read_attempts(path):
    records = []
    if Path(path).is_file():
        for line in Path(path).read_text().splitlines():
            if line.strip():
                records.append(json.loads(line))
    return records


def attempt_key(task, stack, runner, n):
    return f"{task.id}|{stack}|{runner.id}|{n}"


def safe(name):
    return "".join(c if c.isalnum() or c in "-_." else "_" for c in name)


def cost_of(record):
    """(dollars or None, where the figure comes from). One way for every tool: the tokens the tool
    reported at the list prices of prices.json. What a tool says a run cost is kept beside it
    (`agent.cost_usd`), and is used only for a model that has no price in the table."""
    agent = record["agent"]
    computed = prices.cost_of_run(agent.get("model"), agent.get("tokens"), agent.get("tokens_by_model"))
    if computed is not None:
        return computed, "prices.json"
    if agent.get("cost_usd") is not None:
        return agent["cost_usd"], "tool"
    return None, "unknown"


def earlier_costs(out_root, model_id):
    """What attempts of this model cost in earlier runs kept next to this one."""
    costs = []
    for file in sorted(Path(out_root).glob("*/attempts.jsonl")):
        for r in read_attempts(file):
            if r.get("model") == model_id and r.get("cost_usd") is not None and not r.get("builtin"):
                costs.append(r["cost_usd"])
    return costs


def estimate(runner, count, out_root):
    """(dollars or None, how it was arrived at) for `count` attempts of one model."""
    if runner.builtin:
        return 0.0, "no agent"
    seen = earlier_costs(out_root, runner.id)
    if seen:
        each = statistics.mean(seen)
        return each * count, f"{count} x ${each:.3f}, the mean of {len(seen)} earlier attempts of this model"
    each = prices.prior(runner.model)
    if each is None:
        return None, "unknown: the model is not in prices.json and has not been run here"
    return each * count, f"{count} x ${each:.3f}, from prices.json and its typical attempt (no attempt of this model has been measured yet)"


def run_attempt(task, stack, runner, n, opts, out, ports, cpus):
    """One attempt, from a fresh working copy to its record."""
    key = attempt_key(task, stack.id, runner, n)
    folder = out / "attempts" / safe(key)
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    record = {
        "key": key, "task": task.id, "kind": task.kind, "difficulty": task.difficulty, "app": task.app, "stack": stack.id,
        "model": runner.id, "builtin": runner.builtin, "attempt": n, "started": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    }
    t0 = time.monotonic()
    record["load_before"] = procs.load()
    image = workcopy.start_image(stack, task, opts.work, cpus, opts.nice)
    attempt = workcopy.Attempt(stack, image, opts.work / "attempts" / f"{os.getpid()}-{safe(key)}", cpus, opts.nice).create()
    try:
        if runner.builtin:
            record["agent"] = {"runner": runner.name, "model": runner.model, "exit": "completed", "seconds": 0, **runner.apply(attempt, task)}
        else:
            limits = {"seconds": opts.timeout, "steps": opts.max_steps, "turns": opts.max_turns, "usd": opts.attempt_usd, "memory_mb": opts.memory_mb, "cpu_seconds": opts.cpu_seconds}
            record["agent"] = runners.run_agent(runner, attempt, runners.full_prompt(task.prompt), limits, folder / "transcript.jsonl")
            record["agent"].update(check_rounds.count(runner.name, folder / "transcript.jsonl"))
            record["agent"].update(check_rounds.docs(stack.tools(), runner.name, folder / "transcript.jsonl"))
        record["load_after_agent"] = procs.load()
        diff = attempt.diff()
        (folder / "changes.patch").write_text(diff.pop("patch"))
        record["diff"] = diff
        verdict = judging.judge(attempt, task, ports)
        record["judge"] = verdict
        record["solved"] = bool(verdict["hidden_ok"] and (diff["files"] > 0 or not task.needs_change))
        record["checks_passed"] = verdict["checks_total"] - len(verdict["checks_failed"]) if verdict["started"] else 0
        record["checks_total"] = verdict["checks_total"]
        record["own_green"] = verdict["own_green"]
        # The stack's own checks said yes and the hidden checks say no.
        record["false_green"] = bool(verdict["own_green"] and not record["solved"])
        record["cost_usd"], record["cost_source"] = (0.0, "no agent") if runner.builtin else cost_of(record)
        record["seconds"] = record["agent"].get("seconds", 0)
        record["harness_seconds"] = round(time.monotonic() - t0, 1)
        record["finished"] = True
    finally:
        attempt.remove(keep_logs_in=folder / "logs") if not opts.keep else say(f"    kept: {attempt.dir}")
    return record


def line_for(record):
    agent = record["agent"]
    mark = "solved" if record["solved"] else f"not solved ({record['checks_passed']}/{record['checks_total']} checks)"
    extra = []
    if agent.get("exit") != "completed":
        extra.append(f"agent: {agent.get('exit')}")
    if not record["own_green"]:
        extra.append("own checks red")
    if record["false_green"]:
        extra.append("false green")
    cost = "" if record["builtin"] else (f", ${record['cost_usd']:.3f}" if record["cost_usd"] is not None else ", cost unknown")
    return f"{mark}, {record['seconds']:.0f} s{cost}, +{record['diff']['added']} -{record['diff']['removed']}" + (" · " + ", ".join(extra) if extra else "")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tasks", default="", help="comma-separated task ids (default: all tasks in --suite)")
    ap.add_argument("--suite", choices=["v1", "v2", "v2-new"], default="v1", help="task suite when --tasks is omitted: v1 (original 15), v2 (all 30), v2-new (15 new v2 tasks)")
    ap.add_argument("--stacks", default="", help="comma-separated stacks (default: every stack of the app)")
    ap.add_argument("--apps", default="", help="comma-separated apps (default: all)")
    ap.add_argument("--models", default="", help="comma-separated runner:model-id[@effort]")
    ap.add_argument("--attempts", type=int, default=1, help="attempts per task, stack and model (default 1)")
    ap.add_argument("--budget", type=float, help="dollars: no attempt is started once this much has been spent in this results folder, or when what is left could not pay for one more")
    ap.add_argument("--attempt-usd", type=float, default=2.0, help="the most one attempt may cost (default 2.00). Passed to tools that can enforce it; counted for an attempt whose cost is unknown")
    ap.add_argument("--timeout", type=int, default=1800, help="seconds one agent may run (default 1800)")
    ap.add_argument("--max-steps", type=int, default=200, help="actions (commands, edits, tool calls) one agent may take, counted by the harness for every tool the same way (default 200)")
    ap.add_argument("--max-turns", type=int, default=250, help="the tool's own turn limit, for tools that have one (default 250)")
    ap.add_argument("--memory-mb", type=int, default=8192, help="memory one agent run may use, all its processes together (default 8192; 0: no limit). Needs systemd's user manager; otherwise each process's address space is limited")
    ap.add_argument("--cpu-seconds", type=int, default=3600, help="CPU time one agent run may use, all its processes together (default 3600; 0: no limit). Needs systemd's user manager")
    ap.add_argument("--order", choices=["cell", "model"], default="cell", help="cell: every model on a cell before the next cell (default). model: one model through the whole matrix before the next model")
    ap.add_argument("--limit-wait", type=int, default=300, help="seconds to wait before trying again when a provider says its usage or rate limit is reached (default 300). After three tries in a row the model goes to the end of the queue")
    ap.add_argument("--login", nargs="?", const="all", default="", metavar="RUNNERS", help="let a runner use its tool's stored login when no key is in the environment (copies that one file into the attempt's empty home). Alone: every runner; or the runners it is allowed for, comma-separated (--login codex)")
    ap.add_argument("--out", type=Path, help="results folder (default: results/<today>, or results/verify with --verify)")
    ap.add_argument("--work", type=Path, default=DEFAULT_WORK, help=f"where images and working copies are built, outside the repository (default {DEFAULT_WORK})")
    ap.add_argument("--cpus", type=int, help="hardware threads a run may use (default: a third of the machine's; 0: no pinning)")
    ap.add_argument("--no-lock", action="store_true", help="do not take the machine's benchmark lock (never for results that are published)")
    ap.add_argument("--keep", action="store_true", help="keep each attempt's working copy")
    ap.add_argument("--note", default="", help="a sentence for the top of the report")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--clean", action="store_true", help="delete every image and working copy in --work (they are rebuilt when needed)")
    ap.add_argument("--verify", action="store_true")
    ap.add_argument("--continue", dest="resume_verify", action="store_true", help="with --verify: keep what an interrupted --verify has already proven (default: prove everything again)")
    ap.add_argument("--estimate", action="store_true")
    ap.add_argument("--report", action="store_true")
    ap.add_argument("--beside", type=Path, action="append", help="with --report: an earlier results folder to show beside this one (kept in run.json, so later reports show it too). Give it once per earlier run")
    ap.add_argument("--count-rounds", action="store_true", help="count the check rounds of each attempt, and its calls of a framework's `docs` command, again from the transcripts in <out>/attempts and write them into attempts.jsonl (for runs made before they were counted, or after the way of counting changed)")
    ap.add_argument("--kumi-bin", default="", help="override path to the kumi binary (sets KUMI_BENCH_KUMI_BIN and skips cargo build in prepare)")
    ap.add_argument("--together", action="store_true", help="the second mode: all the given tasks at the same moment on one stack, then merged in the order given")
    ap.add_argument("--workers", type=int, metavar="N", help="with --together: how many agents run at the same moment (default: one per task, all at once)")
    ap.add_argument("--merge-queue", action="store_true", help="with --together: also merge the results a second time through a queue that undoes a merge after which the project's own check or tests fail")
    opts = ap.parse_args()
    if opts.kumi_bin:
        os.environ["KUMI_BENCH_KUMI_BIN"] = str(Path(opts.kumi_bin).resolve())
    load1 = procs.load()[0]
    if not opts.list and not opts.report and not opts.estimate and not opts.clean and load1 > (os.cpu_count() or 4) * 1.5:
        say(f"warning: host 1m load average is {load1:.1f} on {os.cpu_count()} threads; timings may be inflated")
    procs.install_signal_handlers()
    split = lambda s: [x for x in s.split(",") if x]  # noqa: E731
    apps = split(opts.apps)
    chosen = tasks.find(split(opts.tasks), apps, suite=opts.suite)

    if opts.clean:
        for sub in ("base", "start", "attempts", "db", "dev"):
            shutil.rmtree(opts.work / sub, ignore_errors=True)
        say(f"emptied {opts.work}")
        return
    if opts.list:
        for t in chosen:
            say(f"{t.id:24} {t.suite:4} {t.kind:14} {t.difficulty:7} {t.app:8} {'planted' if t.planted() else '':8} {t.title}")
        return

    results_root = paths.AGENTS / "results"
    out = opts.out or results_root / ("verify" if opts.verify else datetime.date.today().isoformat())
    if opts.count_rounds:
        records, added = read_attempts(out / "attempts.jsonl"), 0
        for r in records:
            if not r.get("builtin"):
                found = check_rounds.count(r["agent"].get("runner"), out / "attempts" / safe(r["key"]) / "transcript.jsonl")
                if found:
                    found.update(check_rounds.docs(workcopy.Stack(r["app"], r["stack"]).tools(), r["agent"].get("runner"), out / "attempts" / safe(r["key"]) / "transcript.jsonl"))
                r["agent"].update(found)
                added += bool(found)
        (out / "attempts.jsonl").write_text("".join(json.dumps(r) + "\n" for r in records))
        say(f"check rounds counted for {added} attempts of {len(records)} in {out}")
        return
    if opts.report:
        if opts.beside:
            info = json.loads((out / "run.json").read_text()) if (out / "run.json").is_file() else {}
            info["beside"] = [os.path.relpath(b.resolve(), out.resolve()) for b in opts.beside]
            (out / "run.json").write_text(json.dumps(info, indent=2) + "\n")
        report.write(out)
        say(f"wrote {out / 'report.md'} and {out / 'summary.json'}")
        return

    if opts.verify:
        opts.models, opts.attempts, opts.nice = "noop:none,reference:solution,wrong:solution", 1, 19
    else:
        opts.nice = 0
    if not opts.models:
        raise Fail("--models is required: runner:model-id, for example codex:gpt-6-luna or claude:claude-haiku-5-5")
    models = [runners.parse_model(m, opts.login == "all" or m.partition(":")[0] in split(opts.login)) for m in split(opts.models)]
    if not sandbox.available():
        raise Fail("bubblewrap (`bwrap`) is not installed: the benchmark does not run agents outside a sandbox")
    for runner in models:
        if not runner.builtin:
            runner.auth()  # fail now, not after the images are built

    # The matrix, attempt by attempt, so that a run that stops early has covered every cell equally.
    plan = []
    for n in range(1, opts.attempts + 1):
        if opts.order == "model":
            # One model through the whole matrix, then the next; second attempts only after all first ones.
            plan += [(task, stack_id, runner, n) for runner in models for task in chosen for stack_id in split(opts.stacks) or paths.stacks_of(task.app)]
        else:
            plan += [(task, stack_id, runner, n) for task in chosen for stack_id in split(opts.stacks) or paths.stacks_of(task.app) for runner in models]

    if opts.together:
        opts.machine = machine()
        together.run(chosen, split(opts.stacks), models, opts, out)
        return

    out.mkdir(parents=True, exist_ok=True)
    log = out / "attempts.jsonl"
    if opts.verify and not opts.resume_verify:
        # A proof is of the tasks as they are now: start again, but only for what was asked for.
        asked = {attempt_key(*p) for p in plan}
        kept = [r for r in read_attempts(log) if r["key"] not in asked]
        log.write_text("".join(json.dumps(r) + "\n" for r in kept))
    done = {r["key"]: r for r in read_attempts(log) if r.get("finished")}
    todo = [p for p in plan if attempt_key(p[0], p[1], p[2], p[3]) not in done]
    spent = sum(r.get("cost_usd") if r.get("cost_usd") is not None else opts.attempt_usd for r in done.values() if not r.get("builtin"))

    say(f"{len(plan)} attempts in the matrix, {len(plan) - len(todo)} already finished in {out}, {len(todo)} to run")
    total = 0.0
    for runner in models:
        count = sum(1 for p in todo if p[2] is runner)
        dollars, how = estimate(runner, count, results_root)
        total = None if dollars is None or total is None else total + dollars
        say(f"  {runner.id}: " + (f"about ${dollars:.2f} ({how})" if dollars is not None else how))
    if opts.budget is not None:
        say(f"  budget ${opts.budget:.2f}, spent so far in this folder ${spent:.2f}" + (f", estimate for the rest ${total:.2f}" if total is not None else ""))
    if opts.estimate:
        return
    if not todo:
        report.write(out)
        say(f"nothing to run; report: {out / 'report.md'}")
        return

    threads = os.cpu_count() or 1
    cpus = procs.choose_cpus(max(2, threads // 3) if opts.cpus is None else opts.cpus)
    run_info = {
        "started": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "machine": machine(), "cpus_used": len(cpus) or threads,
        "settings": {k: getattr(opts, k) for k in ("attempts", "budget", "attempt_usd", "timeout", "max_steps", "max_turns", "login", "memory_mb", "cpu_seconds", "order")},
        "quota": limits.how(),
        "plan": {"tasks": [t.id for t in chosen], "stacks": sorted({p[1] for p in plan}), "attempts": opts.attempts},
        "models": {r.id: {"runner": r.name, "version": r.version() if not r.builtin else ""} for r in models}, "note": opts.note,
        "prices_date": prices.table()["date"], "bwrap": subprocess.run(["bwrap", "--version"], capture_output=True, text=True).stdout.strip(),
    }
    # A results folder can be the work of several starts (a resume, a harness fix between models): keep them all.
    earlier = json.loads((out / "run.json").read_text()) if (out / "run.json").is_file() else {}
    run_info["starts"] = earlier.get("starts", []) + [{"started": run_info["started"], "load": procs.load(), "models": list(run_info["models"]), "to_run": len(todo)}]
    run_info["models"] = {**earlier.get("models", {}), **run_info["models"]}
    if earlier.get("beside"):
        run_info["beside"] = earlier["beside"]
    if earlier.get("plan"):  # a resume with fewer tasks or stacks does not shrink what the folder set out to hold
        run_info["plan"] = {"tasks": list(dict.fromkeys(earlier["plan"]["tasks"] + run_info["plan"]["tasks"])), "stacks": sorted(set(earlier["plan"]["stacks"]) | set(run_info["plan"]["stacks"])), "attempts": max(earlier["plan"].get("attempts", 1), opts.attempts)}
    (out / "run.json").write_text(json.dumps(run_info, indent=2) + "\n")

    ports = judging.Ports()
    stacks = {}
    worst = {}  # the most one attempt of a model has cost so far
    stopped = None
    queue = list(todo)
    tries = {}  # model -> tries in a row that met the provider's limit
    deferred = set()  # models that went to the end of the queue once already
    troubles = 0  # attempts in a row the harness itself could not make
    rounds = {}  # model -> long waits made when nothing but this model was left to run
    i = 0
    while queue:
        task, stack_id, runner, n = queue.pop(0)
        i += 1
        if (out / "stop").exists():
            # `touch <results folder>/stop`: finish the attempt that is running, start no other.
            (out / "stop").unlink()
            stopped = f"stopped before attempt {i} of {len(todo)}: a file named `stop` was put in {out}"
            break
        if opts.budget is not None and not runner.builtin:
            need = worst.get(runner.id) or prices.prior(runner.model) or opts.attempt_usd
            if spent >= opts.budget or opts.budget - spent < need:
                stopped = f"stopped before attempt {i} of {len(todo)}: ${spent:.2f} of the ${opts.budget:.2f} budget is spent and one more attempt of {runner.id} may cost ${need:.2f}"
                break
            opts.attempt_usd = min(opts.attempt_usd, opts.budget - spent)
        stack = stacks.setdefault((task.app, stack_id), workcopy.Stack(task.app, stack_id))
        say(f"[{i}/{len(todo)}] {task.id} · {stack_id} · {runner.id} · attempt {n}")
        # The machine's benchmark lock is taken for one attempt and given back after it, so that other
        # measurements on the machine get their turn between attempts of a long matrix.
        waited = 0.0
        if not opts.no_lock and not opts.verify:
            waited = procs.take_machine_lock()
            if waited > 1:
                say(f"    waited {waited:.0f} s for the machine's benchmark lock")
        try:
            record = run_attempt(task, stack, runner, n, opts, out, ports, cpus)
        except runners.Unavailable as e:
            say(f"    skipped: {e}")
            continue
        except Exception as e:  # noqa: BLE001
            # Something of the harness or the machine failed (a full disk, an image that does not build), not the
            # agent: nothing is counted and the other attempts go on. The same command makes this one again.
            if opts.verify:
                raise
            troubles += 1
            with open(out / "gaps.jsonl", "a") as f:
                f.write(json.dumps({"model": runner.id, "key": attempt_key(task, stack_id, runner, n), "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "kind": "harness",
                                    "message": f"{type(e).__name__}: {e}"[:300], "then": "went on with the next attempt"}) + "\n")
            say(f"    not counted: the harness could not make this attempt ({type(e).__name__}: {str(e)[:200]})")
            if troubles >= 5:
                stopped = "stopped: five attempts in a row could not be made by the harness (see gaps.jsonl)"
                break
            continue
        finally:
            procs.release_machine_lock()
        troubles = 0
        record["lock_wait_seconds"] = round(waited, 1)
        if record["agent"].get("exit") == "auth":
            # Not an attempt at the task: nothing is counted. The model's other attempts would end the same
            # way, so they are taken out of this run; the other models go on. The same command, given again
            # with working credentials, makes them.
            left = [q for q in queue if q[2] is not runner]
            gap = {"model": runner.id, "key": record["key"], "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "kind": "sign-in",
                   "message": record["agent"].get("final") or "the tool could not sign in", "then": f"left out the {len(queue) - len(left) + 1} attempts of this model that were still to run"}
            with open(out / "gaps.jsonl", "a") as f:
                f.write(json.dumps(gap) + "\n")
            say(f"    not counted: {runner.id} could not sign in ({gap['message']!s:.120}); {gap['then']}. Fix the credentials and give the same command again")
            queue = left
            continue
        tokens = record["agent"].get("tokens") or {}
        if record["agent"].get("exit") == "error" and not tokens.get("output") and not record["diff"]["files"] and not record["agent"].get("steps"):
            # The tool ended in an error before its model wrote a word (the provider did not answer, the
            # connection failed): the agent never met the task. Treated like a limit: a gap, and again.
            record["agent"]["exit"] = "limit"
            record["agent"]["limit"] = {"message": "no answer from the model: " + str(record["agent"].get("final") or "the tool ended in an error before any output")[:200]}
        if record["agent"].get("exit") == "limit":
            # The provider said "not now" (a subscription's usage limit, a rate limit, an overloaded service).
            # That is no attempt at the task and no failure of the stack: it is written down as a gap, and the
            # attempt is made again from the start, after a wait. Three in a row: the model goes to the end.
            tries[runner.id] = tries.get(runner.id, 0) + 1
            again = tries[runner.id] < 3
            others = [q for q in queue if q[2] is not runner]
            gap = {"model": runner.id, "key": record["key"], "at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "kind": "no answer" if str((record["agent"].get("limit") or {}).get("message", "")).startswith("no answer") else "limit", "try": tries[runner.id],
                   "seconds_lost": record["agent"].get("seconds"), "message": (record["agent"].get("limit") or {}).get("message") or record["agent"].get("final"),
                   "then": f"waited {opts.limit_wait} s and tried again" if again else ("moved the model to the end of the queue" if others else f"waited {3 * opts.limit_wait} s and tried again (nothing else is left to run)")}
            with open(out / "gaps.jsonl", "a") as f:
                f.write(json.dumps(gap) + "\n")
            say(f"    not counted: {runner.id} is at a limit of its provider ({gap['message']!s:.120}); {gap['then']}")
            i -= 1
            if again:
                queue.insert(0, (task, stack_id, runner, n))
                time.sleep(opts.limit_wait)
            elif others:
                tries[runner.id] = 0
                deferred.add(runner.id)
                queue = others + [(task, stack_id, runner, n)] + [q for q in queue if q[2] is runner]
            elif rounds.get(runner.id, 0) < 3:
                tries[runner.id] = 0
                rounds[runner.id] = rounds.get(runner.id, 0) + 1
                queue.insert(0, (task, stack_id, runner, n))
                time.sleep(3 * opts.limit_wait)
            else:
                # Nothing else to run, and this model has not answered through three long waits: its limit will not
                # lift soon (a weekly window). Leave the rest; the same command makes them when the limit has lifted.
                with open(out / "gaps.jsonl", "a") as f:
                    f.write(json.dumps({"model": runner.id, "key": record["key"], "at": gap["at"], "kind": "limit", "message": gap["message"], "then": f"left out the {len(queue) + 1} attempts of this model that were still to run"}) + "\n")
                say(f"    {runner.id} is still at its limit: its {len(queue) + 1} remaining attempts are left out. Give the same command again later")
                queue = []
            continue
        tries[runner.id] = 0
        rounds[runner.id] = 0
        with open(log, "a") as f:
            f.write(json.dumps(record) + "\n")
        if not runner.builtin:
            charged = record["cost_usd"] if record["cost_usd"] is not None else opts.attempt_usd
            spent += charged
            worst[runner.id] = max(worst.get(runner.id, 0), charged)
        say("    " + line_for(record))
        if not opts.verify:
            try:
                report.write(out)  # the folder always holds a report of what is finished, also when the run is stopped from outside
            except Exception as e:  # noqa: BLE001
                say(f"    (the report could not be rewritten: {type(e).__name__}: {e})")
    if stopped:
        say(stopped)
    report.write(out)
    say(f"report: {out / 'report.md'}")
    if opts.verify:
        sys.exit(report.verify_verdict(out, plan))


if __name__ == "__main__":
    try:
        main()
    except (Fail, runners.Unavailable) as e:
        sys.exit(f"error: {e}")
