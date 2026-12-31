#!/usr/bin/env python3
"""The timing part of tools/gate.sh: the 300-script app through check, test, build and the
edit loop, each step against its budget for one machine class.

usage: gate_timings.py <machine class> <kumi binary> <log dir> <table file>

Each step is run three times and its fastest run counts: the fastest is the one least
disturbed by whatever else the machine was doing. A step fails when that time is more than
the class's `factor` times its budget. The lines are appended to the gate's table.
"""
import os, shutil, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUNS = 3


def budgets(path):
    """The budget file: `[class]` sections of `name = number` lines. No TOML library needed."""
    out, section = {}, None
    for raw in open(path):
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            section = out.setdefault(line[1:-1].strip(), {})
        elif "=" in line and section is not None:
            key, value = (part.strip() for part in line.split("=", 1))
            try:
                section[key] = float(value)
            except ValueError:
                section[key] = value.strip('"')
    return out


def main():
    cls, kumi, logs, table = sys.argv[1:5]
    classes = budgets(os.path.join(HERE, "tools", "gate-budget.toml"))
    rows, failed = [], False

    def record(step, result, secs, note):
        nonlocal failed
        failed = failed or result == "FAILED"
        rows.append((step, result, secs, note))
        print("  %-40s %-8s %5s s  %s" % (step, result, secs, note), flush=True)

    budget = classes.get(cls)
    if budget is None or "factor" not in budget:
        known = ", ".join(sorted(c for c in classes if "factor" in classes[c])) or "none"
        record("timings", "FAILED", "0", f"no machine class `{cls}` in tools/gate-budget.toml (it has: {known})")
    else:
        work = tempfile.mkdtemp(prefix="kumi-gate-")
        app = os.path.join(work, "scale")
        log = open(os.path.join(logs, "timings.log"), "w")
        try:
            subprocess.run([sys.executable, os.path.join(HERE, "bench", "gen_scale.py"), app], check=True, stdout=log, stderr=log)
            body = os.path.join(app, "scripts", "g00", "s000", "body.rs")
            original = open(body).read()
            edits = 0

            def edit():
                # A change the compiler has to look at, and one no run before this one made:
                # the same edit a second time would be answered from the machine's cache.
                nonlocal edits
                edits += 1
                open(body, "w").write(original + f"// edit {edits} of run {os.getpid()} at {time.time_ns()}\n")

            def timed(args, before=None):
                best = None
                for _ in range(RUNS):
                    if before:
                        before()
                    started = time.monotonic()
                    done = subprocess.run([kumi, *args, "--dir", app], stdout=log, stderr=log)
                    took = time.monotonic() - started
                    if done.returncode != 0:
                        return None
                    best = took if best is None else min(best, took)
                return best

            # One untimed run first: it builds what a machine builds once (SQLite, the runtime).
            warm = subprocess.run([kumi, "test", "--dir", app], stdout=log, stderr=log)
            steps = [
                ("check_fresh", "check everything, nothing cached", ["check", "--fresh"], None),
                ("test_fresh", "all 1,200 tests, nothing cached", ["test", "--fresh"], None),
                ("build_fresh", "build the server, nothing cached", ["build", "--fresh"], None),
                ("nothing_changed", "nothing changed: test", ["test"], None),
                ("edit_check", "edit one script, check", ["check"], edit),
                ("edit_test", "edit one script, test its shard", ["test", "g00"], edit),
                ("edit_build", "edit one script, build", ["build"], edit),
            ]
            factor = budget["factor"]
            for key, what, args, before in steps:
                step = f"time-{key}"
                if warm.returncode != 0:
                    record(step, "FAILED", "0", "the 300-script app does not pass its tests: see target/gate/timings.log")
                    continue
                if key not in budget:
                    record(step, "FAILED", "0", f"[{cls}] in tools/gate-budget.toml has no `{key}`")
                    continue
                took = timed(args, before)
                if took is None:
                    record(step, "FAILED", "0", f"kumi {' '.join(args)} failed: see target/gate/timings.log")
                    continue
                limit = budget[key] * factor
                result = "ok" if took <= limit else "FAILED"
                record(step, result, "%.2f" % took, f"{what}: budget {budget[key]:.2f} s x {factor:g} = {limit:.2f} s")
        finally:
            log.close()
            shutil.rmtree(work, ignore_errors=True)
    with open(table, "a") as t:
        for row in rows:
            t.write("\t".join(row) + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
