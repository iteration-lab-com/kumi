#!/usr/bin/env python3
"""For whoever writes a task: work in a copy of its starting state the way an agent would, see what
the hidden checks say, and keep the result as a reference solution or as a planted starting state.

    dev.py open  <task> <stack>            make (or reuse) a working copy; prints its folder
    dev.py base  <app> <stack>             the same from the base image, with no task: to write a plant
    dev.py sh    <task> <stack> -- <cmd>   run a command in the working copy's sandbox (no network)
    dev.py judge <task> <stack>            build, test, start, run the hidden checks; print each result
    dev.py save  <task> <stack>            write the diff to tasks/<task>/solutions/<stack>.patch
    dev.py plant <app> <stack> <task>      write that diff to tasks/<task>/start/<stack>.patch
    dev.py wrong <task> <stack>            write the diff to tasks/<task>/wrong/<stack>.patch (a trap sprung)
    dev.py drop  <task> <stack>            delete the working copy

Working copies live in <work>/dev (default ~/.cache/kumi-bench-agents/dev). Nothing here runs an
agent, so nothing here takes the machine's benchmark lock; it runs at low priority on two threads.
"""

import argparse
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from bench_agents import judge as judging  # noqa: E402
from bench_agents import paths, procs, tasks, workcopy  # noqa: E402

DEFAULT_WORK = Path.home() / ".cache" / "kumi-bench-agents"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("action", choices=["open", "base", "sh", "judge", "save", "plant", "wrong", "drop"])
    ap.add_argument("task")
    ap.add_argument("stack")
    ap.add_argument("command", nargs="*")
    ap.add_argument("--work", type=Path, default=DEFAULT_WORK)
    ap.add_argument("--cpus", type=int, default=2)
    ap.add_argument("--fresh", action="store_true", help="open: throw the working copy away and start again")
    opts = ap.parse_args()
    cpus = procs.choose_cpus(opts.cpus)
    folder = opts.work / "dev" / f"{opts.task}-{opts.stack}"

    if opts.action == "base":
        stack = workcopy.Stack(opts.task, opts.stack)
        image = workcopy.base_image(stack, opts.work, cpus, 19)
        attempt = workcopy.Attempt(stack, image, folder, cpus, 19)
        if opts.fresh or not attempt.app.is_dir():
            attempt.create()
        print(attempt.app)
        return

    stack_app = paths.apps()[0] if (folder / "meta.git").is_dir() and not (paths.TASKS / opts.task).is_dir() else None
    if stack_app:  # a copy made with `base`: only sh, plant and drop make sense
        task, stack, image = None, workcopy.Stack(opts.task, opts.stack), None
    else:
        task = tasks.Task(paths.TASKS / opts.task)
        stack = workcopy.Stack(task.app, opts.stack)
        image = workcopy.start_image(stack, task, opts.work, cpus, 19) if opts.action in ("open", "judge") else None
    attempt = workcopy.Attempt(stack, image, folder, cpus, 19)

    if opts.action == "open":
        if opts.fresh or not attempt.app.is_dir():
            attempt.create()
        print(attempt.app)
    elif opts.action == "sh":
        attempt.home.mkdir(parents=True, exist_ok=True)
        argv, env = attempt.runner().cmd(opts.command or ["sh"])
        sys.exit(subprocess.run(argv, env=env).returncode)
    elif opts.action == "judge":
        for log in attempt.logs.glob("*.log"):
            log.unlink()
        result = judging.judge(attempt, task, judging.Ports(procs.PORTS.start + 30))  # away from a run that may be going
        for c in result["checks"]:
            print(("  ok    " if c["ok"] else "  FAIL  ") + c["name"] + ("" if c["ok"] else f"\n          {c['detail']}"))
        d = attempt.diff()
        print(f"build {result['build_ok']}, own check {result['own_check_ok']}, own tests {result['own_tests_ok']}, migrate {result['migrate_ok']}, started {result['started']}")
        print(f"hidden checks: {result['checks_total'] - len(result['checks_failed'])} of {result['checks_total']} pass; {d['files']} files, +{d['added']} -{d['removed']}; seconds {result['seconds']}")
        print(f"logs: {attempt.logs}")
        sys.exit(0 if result["hidden_ok"] else 1)
    elif opts.action in ("save", "plant", "wrong"):
        patch = attempt.diff()["patch"]
        if not patch.strip():
            sys.exit("nothing changed in the working copy")
        out = paths.TASKS / (opts.task if task else opts.command[0]) / {"save": "solutions", "plant": "start", "wrong": "wrong"}[opts.action] / f"{opts.stack}.patch"
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(patch)
        print(out)
    elif opts.action == "drop":
        attempt.remove()


if __name__ == "__main__":
    try:
        main()
    except procs.Fail as e:
        sys.exit(f"error: {e}")
