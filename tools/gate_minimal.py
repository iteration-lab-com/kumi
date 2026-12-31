#!/usr/bin/env python3
"""The size part of tools/gate.sh: a release of a small app that uses none of the runtime's
optional parts (bench/compare/apps/invoices/kumi), its size, what it holds in memory before
its first request, and how long it takes to answer one, against `[minimal-binary]` in
tools/gate-budget.toml.

usage: gate_minimal.py <kumi binary> <log dir> <table file>

The size is exact, so it is held exactly, and a budget more than 5 % above it fails as well:
it would let the next addition through unseen. Memory and time are looked at, not measured:
the smallest of a few starts, with room to spare, because the machine may be doing other
work. They catch a table filled at start or a second thread pool, not a percent.
"""
import os, re, shutil, socket, subprocess, sys, tempfile, time

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from gate_timings import HERE, budgets

STARTS = 15


def answers(port):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2) as s:
            s.sendall(b"GET /ping HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            return s.recv(64).startswith(b"HTTP/1.1 200")
    except OSError:
        return False


def start(binary, work, log):
    """Start it on the database in `work`; seconds until it listens, and its memory by then."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("KUMI_")}
    env.update(KUMI_DEV="1", KUMI_ADDR="127.0.0.1:0", KUMI_DB=os.path.join(work, "run.db"))
    began = time.monotonic()
    server = subprocess.Popen([binary], env=env, stdout=subprocess.PIPE, stderr=log, text=True)
    try:
        said = server.stdout.readline()
        port = re.search(r"http://[\d.]+:(\d+)", said)
        if port is None:
            return None, None
        took = time.monotonic() - began
        memory = {}
        for line in open(f"/proc/{server.pid}/smaps_rollup"):
            found = re.match(r"(Pss|Anonymous):\s+(\d+) kB", line)
            if found:
                memory[found.group(1)] = int(found.group(2))
        return (took, memory) if answers(int(port.group(1))) else (None, None)
    finally:
        server.terminate()
        server.wait()


def main():
    kumi, logs, table = sys.argv[1:4]
    budget = budgets(os.path.join(HERE, "tools", "gate-budget.toml")).get("minimal-binary", {})
    rows, began = [], time.monotonic()

    def record(step, result, note):
        nonlocal began
        secs = f"{time.monotonic() - began:.0f}"
        began = time.monotonic()
        rows.append((step, result, secs, note))
        print("  %-40s %-8s %5s s  %s" % (step, result, secs, note), flush=True)

    def hold(step, name, value, unit, exact=False):
        most = budget.get(name)
        if most is None:
            return record(step, "FAILED", f"no `{name}` in [minimal-binary] of tools/gate-budget.toml (measured: {value} {unit})")
        if value > most:
            return record(step, "FAILED", f"{value:,} {unit}, over the {most:,.0f} allowed")
        if exact and value < most * 0.95:
            return record(step, "FAILED", f"{value:,} {unit}: tighten `{name}` ({most:,.0f}) to it")
        record(step, "ok", f"{value:,} {unit} (at most {most:,.0f})")

    log = open(os.path.join(logs, "minimal.log"), "w")
    work = tempfile.mkdtemp(prefix="kumi-gate-minimal-")
    try:
        app = os.path.join(work, "app")
        shutil.copytree(os.path.join(HERE, "bench", "compare", "apps", "invoices", "kumi"), app, ignore=shutil.ignore_patterns(".kumi"))
        if subprocess.run([kumi, "build", "--release", "--dir", app], stdout=log, stderr=log).returncode != 0:
            record("minimal-size", "FAILED", "it does not build: see target/gate/minimal.log")
        elif not (sys.platform == "linux" and os.uname().machine == "x86_64"):
            record("minimal-size", "skipped", "the budgets are for x86_64 Linux")
        else:
            release = os.path.join(app, ".kumi", "release")
            binary = next(os.path.join(release, f) for f in os.listdir(release) if os.access(os.path.join(release, f), os.X_OK))
            data = open(binary, "rb").read()
            hold("minimal-size", "invoices_by_mold" if b"\0mold " in data else "invoices_by_lld", len(data), "bytes", exact=True)
            # The first start creates the database, which is another thing to measure.
            start(binary, work, log)
            runs = [start(binary, work, log) for _ in range(STARTS)]
            if any(took is None for took, _ in runs):
                record("minimal-start", "FAILED", "it does not answer: see target/gate/minimal.log")
            else:
                hold("minimal-memory-own", "idle_own_kb", min(m["Anonymous"] for _, m in runs), "KB of its own before the first request")
                hold("minimal-memory-pss", "idle_pss_kb", min(m["Pss"] for _, m in runs), "KB PSS before the first request")
                hold("minimal-start", "start_ms", round(min(took for took, _ in runs) * 1000, 1), "ms to listening")
    finally:
        log.close()
        shutil.rmtree(work, ignore_errors=True)
    with open(table, "a") as f:
        for row in rows:
            f.write("\t".join(row) + "\n")
    sys.exit(any(result == "FAILED" for _, result, _, _ in rows))


if __name__ == "__main__":
    main()
