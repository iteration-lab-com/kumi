#!/usr/bin/env python3
"""Measure the comparison apps (apps/<app>/SPEC.md) on this machine: every implementation of every app.

    python3 run.py                    every app, every implementation, every measure: results/<date>-<machine>.json
    python3 run.py --app invoices     only this app (repeat --app for several)
    python3 run.py kumi axum        only these implementations (of the apps chosen)
    python3 run.py --only load,edit   only these measures (build, start, load, edit, size, code)
    python3 run.py --quick            short durations and one run each, to try a change
    python3 run.py --add-to results/<file>.json laravel nextjs
                                      measure only these implementations, with that file's settings, and put them into it
    python3 run.py --list             the apps and their implementations, and what is missing; measures nothing
    python3 run.py --render           rewrite the reports, the charts and the trend from the results files; measures nothing
    python3 run.py --try-quick --app invoices   only time ./quick.sh after an edit and print what a run would record; runs anywhere

A run that is not complete (--quick, --only, or a subset of the apps or implementations) is written to
.work/last.json instead of results/, unless --out names a file.

Python 3 standard library only. Needs `wrk` on the path and a Linux /proc.
"""

import argparse
import atexit
import datetime
import fcntl
import glob
import hashlib
import http.client
import json
import os
import platform
import re
import resource
import shutil
import signal
import socket
import sqlite3
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import report  # noqa: E402  (the pages, charts and trend written from results files)

APPS = HERE / "apps"
PORTS = range(18550, 18600)
MEASURES = ["build", "start", "load", "edit", "size", "code"]
SCRIPTS = ["build.sh", "run.sh", "test.sh", "check.sh"]
TICK = os.sysconf("SC_CLK_TCK")
# One benchmark at a time on a machine: two at once spoil each other's numbers. Anything else that
# measures on this machine takes the same lock (`flock /tmp/kumi-bench.lock <command>`).
LOCK = "/tmp/kumi-bench.lock"
# The hardware threads this run may use: "server" for the servers under test, "wrk" for the load
# generator, "all" (both) for builds, checks and tests. Empty: not pinned. Set in main().
PIN = {"server": [], "wrk": [], "all": []}
# Compilers must do the work themselves: no cache shared between projects.
NO_COMPILER_CACHE = {"RUSTC_WRAPPER": "", "CARGO_BUILD_RUSTC_WRAPPER": "", "CCACHE_DISABLE": "1", "SCCACHE_RECACHE": ""}


class Fail(Exception):
    """A measurement that must not be reported: a wrong answer, a failed command, a dead server."""


def say(text):
    print(text, flush=True)


# ---------------------------------------------------------------- the machine's lock and its cores


def take_machine_lock():
    """Hold the machine-wide benchmark lock until this process ends. Returns the seconds waited."""
    held = None
    for fd in os.listdir("/proc/self/fd"):
        try:
            if os.readlink(f"/proc/self/fd/{fd}") == LOCK:
                held = int(fd)  # started as `flock /tmp/kumi-bench.lock python3 run.py`: the lock is already ours
        except (OSError, ValueError):
            continue
    f = os.fdopen(held, "a", closefd=False) if held is not None else open(os.open(LOCK, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o666), "a")
    t0 = time.monotonic()
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        say(f"waiting for another benchmark to finish (it holds {LOCK})")
        fcntl.flock(f, fcntl.LOCK_EX)
    take_machine_lock.file = f  # kept open, and so locked, for the life of the process
    return time.monotonic() - t0


def choose_cpus(server, wrk):
    """Whole physical cores for the servers, then others for wrk, so that the two never share a core.

    Returns (server cpus, wrk cpus) as lists of hardware-thread numbers, or two empty lists when
    pinning is off (server == 0) or the machine has too few threads for both.
    """
    if server <= 0:
        return [], []
    cores = {}
    for cpu in sorted(os.sched_getaffinity(0)):
        siblings = first_line(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list", str(cpu))
        cores.setdefault(siblings, []).append(cpu)
    groups = sorted(cores.values())
    chosen = []
    for want in (server, wrk):
        cpus = []
        while groups and len(cpus) < want:
            cpus += groups.pop(0)
        chosen.append(cpus)
    if len(chosen[0]) < server or len(chosen[1]) < wrk or not shutil.which("taskset"):
        return [], []
    return chosen[0], chosen[1]


def pinned(cmd, cpus):
    return ["taskset", "-c", ",".join(map(str, cpus))] + cmd if cpus else cmd


# ---------------------------------------------------------------- processes

LIVE = {}  # pid -> Popen. Every process we start leads its own session, so its whole tree can be stopped.


def spawn(cmd, cwd, env, log, fresh=False):
    out = open(log, "wb" if fresh else "ab")
    p = subprocess.Popen(cmd, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT, start_new_session=True)
    out.close()
    LIVE[p.pid] = p
    return p


def session_pids(sid):
    pids = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat") as f:
                fields = f.read().rsplit(")", 1)[1].split()
        except (OSError, IndexError):
            continue
        if int(fields[3]) == sid:  # state, ppid, pgrp, session
            pids.append(int(entry))
    return pids


def stop(p):
    """Stop a process we started and everything it started. By PID and session, never by name."""
    if LIVE.pop(p.pid, None) is None:
        return
    for sig, patience in ((signal.SIGTERM, 5.0), (signal.SIGKILL, 5.0)):
        targets = session_pids(p.pid)
        if p.poll() is None and p.pid not in targets:
            targets.append(p.pid)
        for pid in targets:
            try:
                os.kill(pid, sig)
            except ProcessLookupError:
                pass
        deadline = time.monotonic() + patience
        while time.monotonic() < deadline:
            if p.poll() is not None and not session_pids(p.pid):
                return
            time.sleep(0.02)
    raise Fail(f"process tree {p.pid} did not stop")


def stop_all():
    for p in list(LIVE.values()):
        try:
            stop(p)
        except Fail as e:
            say(f"warning: {e}")


atexit.register(stop_all)


def on_signal(signum, _frame):
    raise SystemExit(f"stopped by signal {signum}")


def tree_memory(sid):
    """Memory of every process in the session, in bytes."""
    rss = pss = hwm = count = 0
    for pid in session_pids(sid):
        try:
            with open(f"/proc/{pid}/status") as f:
                status = f.read()
            with open(f"/proc/{pid}/smaps_rollup") as f:
                rollup = f.read()
        except OSError:
            continue
        r = re.search(r"VmRSS:\s+(\d+) kB", status)
        if not r:
            continue
        count += 1
        rss += int(r.group(1)) * 1024
        hwm += int(re.search(r"VmHWM:\s+(\d+) kB", status).group(1)) * 1024
        pss += int(re.search(r"Pss:\s+(\d+) kB", rollup).group(1)) * 1024
    return {"processes": count, "rss": rss, "pss": pss, "hwm": hwm}


def tree_cpu(sid):
    """CPU seconds used so far by every process in the session."""
    ticks = 0
    for pid in session_pids(sid):
        try:
            with open(f"/proc/{pid}/stat") as f:
                fields = f.read().rsplit(")", 1)[1].split()
        except (OSError, IndexError):
            continue
        ticks += int(fields[11]) + int(fields[12])
    return ticks / TICK


def machine_cpu():
    """CPU seconds the machine has spent busy since boot: on the hardware threads the measurements are
    pinned to when there is pinning (what other work does on threads no measurement runs on does not take
    time from one), on all of them otherwise."""
    busy = lambda fields: (int(fields[0]) + int(fields[1]) + int(fields[2]) + int(fields[7])) / TICK  # user, nice, system, steal
    with open("/proc/stat") as f:
        lines = f.read().splitlines()
    if not PIN["all"]:
        return busy(lines[0].split()[1:9])
    own = {f"cpu{n}" for n in PIN["all"]}
    return sum(busy(line.split()[1:9]) for line in lines[1:] if line.split(None, 1)[0] in own)


class MemorySampler(threading.Thread):
    def __init__(self, sid):
        super().__init__(daemon=True)
        self.sid, self.peak, self.done = sid, {"processes": 0, "rss": 0, "pss": 0, "hwm": 0}, threading.Event()

    def run(self):
        while not self.done.is_set():
            m = tree_memory(self.sid)
            self.peak = {k: max(self.peak[k], m[k]) for k in m}
            self.done.wait(0.1)

    def finish(self):
        self.done.set()
        self.join()
        return self.peak


class Calm:
    """A shared machine: wait for a quiet moment before a measurement, and repeat one that was disturbed.

    "Disturbed" is judged only by how much CPU processes outside the measurement used while it ran,
    never by the result. `limit` is in cores; 0 switches all of this off.
    """

    def __init__(self, limit, patience, retries):
        self.limit, self.patience, self.retries = limit, patience, retries
        self.waited = 0.0
        self.discarded = {}

    def wait(self):
        if self.limit <= 0:
            return
        t0 = time.monotonic()
        told = False
        while True:
            c0, w0 = machine_cpu(), time.perf_counter()
            time.sleep(2.0)
            busy = (machine_cpu() - c0) / (time.perf_counter() - w0)
            if busy <= self.limit:
                break
            if time.monotonic() - t0 > self.patience:
                say(f"    still busy after {self.patience:.0f} s ({busy:.1f} cores in use by others): measuring anyway")
                break
            if not told:
                say(f"    waiting for a quiet moment ({busy:.1f} cores in use by others, limit {self.limit:.1f})")
                told = True
        self.waited += time.monotonic() - t0

    def run(self, what, measure, retries=None):
        """Call measure() until a run is not disturbed, at most `retries` extra times. The last one counts either way."""
        retries = self.retries if retries is None else min(retries, self.retries)
        for attempt in range(retries + 1):
            self.wait()
            result = measure()
            result["disturbed"] = self.limit > 0 and result["other_cpu_cores"] > self.limit
            if not result["disturbed"]:
                break
            if attempt < retries:
                self.discarded[what] = self.discarded.get(what, 0) + 1
                say(f"    {what}: others used {result['other_cpu_cores']:.1f} cores during the run, repeating it")
        return result


# ---------------------------------------------------------------- implementations


class App:
    """One app of the suite: apps/<id>/ with its SPEC.md, schema.sql, gen_seed.py, load script and app.py."""

    def __init__(self, app_id):
        self.id, self.dir = app_id, APPS / app_id
        if not (self.dir / "SPEC.md").exists():
            raise Fail(f"no app {app_id!r}: apps/{app_id}/SPEC.md does not exist (python3 run.py --list shows the apps)")
        self.module = report.app_module(app_id)
        self.title = getattr(self.module, "TITLE", app_id.capitalize())

    def impl_ids(self):
        return report.impl_order(p.parent.name for p in self.dir.glob("*/bench.json"))

    def missing(self):
        """Why this app cannot be measured yet, in words; empty when it can."""
        gaps = []
        if self.module is None:
            gaps.append(f"no apps/{self.id}/app.py")
        elif not hasattr(self.module, "verify"):
            gaps.append(f"apps/{self.id}/app.py has no verify() yet: the harness cannot check or measure this app")
        for name in ("schema.sql", "gen_seed.py"):
            if not (self.dir / name).exists():
                gaps.append(f"no {name}")
        if not self.impl_ids():
            gaps.append("no implementation")
        return gaps


class Impl:
    def __init__(self, app, folder):
        self.app = app
        self.dir = folder
        self.id = folder.name
        self.key = f"{app.id}-{self.id}"  # for file names in the work folder
        self.label = f"{app.id}/{self.id}"  # for messages, and for what the results say was repeated
        try:
            self.cfg = json.loads((folder / "bench.json").read_text())
        except (OSError, ValueError) as e:
            raise Fail(f"{app.id}/{folder.name}/bench.json: {e}")
        for script in SCRIPTS:
            if not os.access(folder / script, os.X_OK):
                raise Fail(f"{app.id}/{self.id}: {script} is missing or not executable")
        self.name = self.cfg.get("name", self.id)

    def env(self, extra=None):
        env = dict(os.environ)
        env.update(NO_COMPILER_CACHE)
        env.update(extra or {})
        return env

    def inside(self, rel):
        path = (self.dir / rel).resolve()
        if self.dir.resolve() not in path.parents:
            raise Fail(f"{self.id}: {rel} is outside the implementation's folder")
        return path


def find_apps(names):
    """The apps to measure: the ones named, or every app that can be measured."""
    if names:
        apps = [App(n) for n in dict.fromkeys(names)]
        for app in apps:
            if app.missing():
                raise Fail(f"app {app.id} cannot be measured yet: " + "; ".join(app.missing()))
        return apps
    apps = [app for app in map(App, report.app_ids()) if not app.missing()]
    if not apps:
        raise Fail("no app can be measured (python3 run.py --list shows what is missing)")
    return apps


def find_impls(app, names):
    """The implementations of an app: the ones named that it has, or all. The framework under test first, the rest by name."""
    ids = [i for i in app.impl_ids() if not names or i in names]
    return [Impl(app, app.dir / i) for i in ids]


def listing():
    """The suite as text: every app, every stack, and which implementation is missing where."""
    apps = [App(a) for a in report.app_ids()]
    stacks = report.impl_order({i for app in apps for i in app.impl_ids()})
    width = max([len(a.id) for a in apps] + [3]) + 2
    lines = ["app".ljust(width) + "measurable  " + "  ".join(s.ljust(max(len(s), 3)) for s in stacks)]
    for app in apps:
        have = app.impl_ids()
        lines.append(app.id.ljust(width) + ("yes" if not app.missing() else "no").ljust(12) + "  ".join(("yes" if s in have else "-").ljust(max(len(s), 3)) for s in stacks))
    gaps = []
    for app in apps:
        absent = [s for s in stacks if s not in app.impl_ids()]
        problems = app.missing() + ([f"not implemented in: {', '.join(absent)}"] if absent and app.impl_ids() else [])
        if problems:
            gaps.append(f"  {app.id}: " + "; ".join(problems))
    lines += ["", "Missing:"] + (gaps or ["  nothing"])
    lines += ["", "Each app is specified in apps/<app>/SPEC.md."]
    return "\n".join(lines)


def timed(impl, script, work, extra_env=None):
    """Run one of the implementation's scripts to the end. Wall seconds and CPU seconds of its whole tree."""
    log = work / f"{impl.key}-{script}.log"
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    all0, t0 = machine_cpu(), time.perf_counter()
    p = spawn(pinned([f"./{script}"], PIN["all"]), impl.dir, impl.env(extra_env), log)
    code = p.wait()
    seconds = time.perf_counter() - t0
    all_cpu = machine_cpu() - all0
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    stop(p)
    if code != 0:
        tail = "".join(open(log, errors="replace").readlines()[-25:])
        raise Fail(f"{impl.id}: ./{script} exited {code}\n{tail}")
    cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return {"seconds": round(seconds, 3), "cpu_seconds": round(cpu, 2), "other_cpu_cores": round(max(all_cpu - cpu, 0) / seconds, 2)}


QUICK_SCRIPT = "quick.sh"  # optional: a faster answer than the tests that is not the verdict (README.md, "Adding an implementation")


def quick_answer(argv, cwd, env, log=None, started=None):
    """Run a quick answer to its end and time, from the start of the command, when its first part was
    printed and when the command ended. Plain subprocess timing: no pinning, no /proc.

    The command prints one JSON object per line on stdout. A part has "engine", "proves" and
    "is_verdict" (and its own "ms"); the first part printed is "the first answer". A quick answer
    that calls itself a verdict, or whose first part did not run, is refused: it would be read as
    the tests' result. `started(p)` is called with the process as soon as it runs.
    """
    errors = open(log, "ab") if log else None  # without a log, what the command says on stderr is shown as it is
    try:
        t0 = time.perf_counter()
        p = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors, start_new_session=True)
        if started:
            started(p)
        arrived = []
        with p.stdout:
            for raw in iter(p.stdout.readline, b""):
                arrived.append((time.perf_counter() - t0, raw))
        code = p.wait()
        seconds = time.perf_counter() - t0
    finally:
        if log:
            errors.close()
    what = " ".join(map(str, argv))
    parts, summary = [], None
    for at, raw in arrived:
        try:
            line = json.loads(raw)
        except ValueError:
            continue
        if not isinstance(line, dict):
            continue
        if "engine" in line:
            parts.append({"engine": line["engine"], "proves": line.get("proves"), "is_verdict": line.get("is_verdict"), "ms": line.get("ms"), "at_seconds": round(at, 4), **({"ran": False} if line.get("ran") is False else {}), **{k: line[k] for k in ("scripts_run", "scripts_remembered", "behaved", "shards", "passed") if isinstance(line.get(k), int)}})
        elif line.get("event") == "summary":
            summary = {k: v for k, v in line.items() if k not in ("event", "command")}
    if code != 0:
        tail = b"".join(raw for _, raw in arrived[-25:]).decode(errors="replace")
        raise Fail(f"{what} exited {code}\n{tail}")
    if not parts:
        raise Fail(f"{what} printed no part: a quick answer prints one JSON object per line, each part with \"engine\", \"proves\" and \"is_verdict\"")
    if parts[0].get("ran") is False:
        raise Fail(f"{what}: its first part did not run, so there is no quick answer to time")
    if parts[0]["is_verdict"] is not False or (summary or {}).get("is_verdict") is not False:
        raise Fail(f"{what}: a quick answer must say \"is_verdict\": false for its first part and in its summary line; what is a verdict is measured by ./test.sh")
    return {"seconds": round(seconds, 4), "first_answer_seconds": parts[0]["at_seconds"], "parts": parts, "summary": summary}


def timed_quick(folder, env, log):
    """quick_answer as the harness runs every check and test: pinned, with the CPU of its tree and of the others, and stopped by session."""
    mine = []

    def started(p):
        LIVE[p.pid] = p
        mine.append(p)

    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    all0, t0 = machine_cpu(), time.perf_counter()
    try:
        got = quick_answer(pinned([f"./{QUICK_SCRIPT}"], PIN["all"]), folder, env, log, started)
    finally:
        took = time.perf_counter() - t0
        all_cpu = machine_cpu() - all0
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        for p in mine:
            stop(p)
    cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return {**got, "cpu_seconds": round(cpu, 2), "other_cpu_cores": round(max(all_cpu - cpu, 0) / took, 2)}


def quick_medians(samples):
    """The two figures of the quick answer over the edits: until its first part, and until its end."""
    return {"samples": samples, "median_seconds": statistics.median(x["seconds"] for x in samples), "first_answer_median_seconds": statistics.median(x["first_answer_seconds"] for x in samples)}


def ensure_built(impl, work):
    if all((impl.dir / d).exists() for d in impl.cfg["deploy"] if isinstance(d, str)):
        return
    say(f"  {impl.id}: no build found, running ./build.sh (not timed)")
    timed(impl, "build.sh", work)


# ---------------------------------------------------------------- the server


def port_free(port):
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) != 0


class Ports:
    def __init__(self, first):
        self.next = first

    def take(self):
        for _ in PORTS:
            port = self.next
            self.next = PORTS.start + (self.next - PORTS.start + 1) % len(PORTS)
            if port_free(port):
                return port
        raise Fail(f"no free port from {PORTS.start} to {PORTS.stop - 1}")


def request(port, method, path, headers=None, body=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        conn.request(method, path, body=body, headers=headers or {})
        r = conn.getresponse()
        return r.status, (r.getheader("content-type") or ""), r.read()
    finally:
        conn.close()


PING = b"GET /ping HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n"


def ping_once(port):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2) as s:
            s.sendall(PING)
            data = b""
            while chunk := s.recv(4096):
                data += chunk
        return ping_answered(data)
    except OSError:
        return False


def ping_answered(data):
    """Is this whole response a 200 with the body {"ok":true}? A server may send the body with its length
    or, as HTTP/1.1 allows for any response, in chunks (Next.js does)."""
    if not data.startswith(b"HTTP/1.1 200"):
        return False
    head = data.partition(b"\r\n\r\n")[0].lower()
    if b"\r\ntransfer-encoding: chunked" in head:
        return data.endswith(b'\r\n\r\nb\r\n{"ok":true}\r\n0\r\n\r\n')
    return data.endswith(b'{"ok":true}')


def start_server(impl, db, port, work, script="run.sh"):
    """Start the server and wait for its first good answer. Returns (process, seconds until that answer)."""
    more = getattr(impl.app.module, "server_env", lambda *a: {})(sys.modules[__name__], impl, work)  # an app's own settings, such as the address of a mail sink
    env = impl.env({"PORT": str(port), "DB": str(db), **more})
    t0 = time.perf_counter()
    # A new log for every start: a server that logs each request would otherwise fill the disk over a full run.
    p = spawn(pinned([f"./{script}"], PIN["server"]), impl.dir, env, work / f"{impl.key}-server.log", fresh=True)
    while not ping_once(port):
        if p.poll() is not None or time.perf_counter() - t0 > 60:
            tail = "".join(open(work / f"{impl.key}-server.log", errors="replace").readlines()[-15:])
            stop(p)
            raise Fail(f"{impl.id}: ./{script} did not answer GET /ping on port {port}\n{tail}")
        time.sleep(0.0005)
    return p, time.perf_counter() - t0


# ---------------------------------------------------------------- the database


def remove_db(db):
    for suffix in ("", "-wal", "-shm"):
        Path(str(db) + suffix).unlink(missing_ok=True)


def user_schema(db, own_tables=()):
    """The app's tables and indexes. Left out: SQLite's own, Kumi's, and the tables an implementation's
    bench.json names under "own_tables" (SQL LIKE patterns, for a job queue's tables, say) with their indexes."""
    con = sqlite3.connect(db)
    skip = "".join(" AND tbl_name NOT LIKE ? ESCAPE '\\'" for _ in own_tables)
    rows = con.execute(f"SELECT name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name NOT LIKE 'kumi_%'{skip} ORDER BY name", list(own_tables)).fetchall()
    con.close()
    return [(name, " ".join((sql or "").split())) for name, sql in rows]


def make_seed(app, work):
    seed = work / f"{app.id}-seed.sql"
    with open(seed, "wb") as f:
        subprocess.run([sys.executable, str(app.dir / "gen_seed.py")], stdout=f, check=True)
    reference = work / f"{app.id}-reference.db"
    remove_db(reference)
    con = sqlite3.connect(reference)
    con.executescript((app.dir / "schema.sql").read_text())
    con.close()
    return seed


def make_template(impl, work, seed, ports):
    """The seeded database every run of this implementation starts from, as one file."""
    app = impl.app
    db = work / f"{impl.key}-template.db"
    remove_db(db)
    if (impl.dir / "seed.sh").exists():
        timed(impl, "seed.sh", work, {"DB": str(db), "SEED": str(seed), "PORT": str(ports.take())})
    else:
        con = sqlite3.connect(db)
        con.executescript((app.dir / "schema.sql").read_text())
        con.executescript(seed.read_text())
        con.close()
    if user_schema(db, impl.cfg.get("own_tables", [])) != user_schema(work / f"{app.id}-reference.db"):
        raise Fail(f"{impl.id}: the database does not have the tables and indexes of apps/{app.id}/schema.sql")
    con = sqlite3.connect(db)
    for table, want in app.module.SEED_ROWS.items():
        have = con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
        if have != want:
            raise Fail(f"{impl.id}: seeded database has {have} rows in {table}, expected {want}")
    con.execute("PRAGMA journal_mode=WAL")
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    con.close()
    for suffix in ("-wal", "-shm"):
        Path(str(db) + suffix).unlink(missing_ok=True)
    return db


def fresh_db(impl, work):
    db = work / f"{impl.key}-run.db"
    remove_db(db)
    shutil.copyfile(work / f"{impl.key}-template.db", db)
    return db


# ---------------------------------------------------------------- measures


def run_wrk(app, port, endpoint, seconds, opts):
    cmd = pinned(["wrk", f"-t{opts.threads}", f"-c{opts.connections}", f"-d{seconds}s", "--latency", "-s", "load.lua", f"http://127.0.0.1:{port}", "--", endpoint], PIN["wrk"])
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    out = subprocess.run(cmd, cwd=app.dir, capture_output=True, text=True)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    found = re.search(r"^RESULT (\{.*\})$", out.stdout, re.M)
    if out.returncode != 0 or not found:
        raise Fail(f"wrk failed: {' '.join(cmd)}\n{out.stdout[-500:]}{out.stderr[-500:]}")
    result = json.loads(found.group(1))
    result["wrk_cpu_seconds"] = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return result, " ".join(cmd)


def measure_load_once(impl, endpoint, work, ports, opts, sizes, script):
    db = fresh_db(impl, work)
    port = ports.take()
    p, _ = start_server(impl, db, port, work, script)
    sampler = MemorySampler(p.pid)
    try:
        sampler.start()
        warm, _ = run_wrk(impl.app, port, endpoint, opts.warmup, opts)
        load_before = os.getloadavg()[0]
        cpu0, all0, t0 = tree_cpu(p.pid), machine_cpu(), time.perf_counter()
        r, command = run_wrk(impl.app, port, endpoint, opts.duration, opts)
        elapsed = time.perf_counter() - t0
        server_cpu, all_cpu = tree_cpu(p.pid) - cpu0, machine_cpu() - all0
        if p.poll() is not None:
            raise Fail(f"{impl.id}: the server died during {endpoint}")
        # An app may look at the server once more before it is stopped (a queue that is still being worked off, say).
        after = getattr(impl.app.module, "after_load", None)
        own = after(sys.modules[__name__], impl, endpoint, db, port, r, warm, opts) if after else None
    finally:
        peak = sampler.finish()
        stop(p)
    errors = r["errors"]
    failed = errors["status"] + errors["connect"] + errors["read"] + errors["write"]
    # A framework may not be fast by answering wrongly, so a run with more than one failed response in a
    # thousand is refused. Below that the failures are kept as a figure of the run: a server that gives up on
    # a few requests under contention has done that, and it is said, not hidden and not a reason to stop.
    if failed > max(r["requests"], 1) * FAILED_RESPONSES_ALLOWED:
        raise Fail(f"{impl.id} {endpoint}: {errors['status']} responses were not 2xx; socket errors {errors}")
    answered = max(r["requests"] - failed, 1)  # the few failed responses allowed above are short, and not what is checked here
    if r["bytes"] / answered < sizes[endpoint]:
        raise Fail(f"{impl.id} {endpoint}: responses are smaller than a correct body ({r['bytes'] / answered:.0f} < {sizes[endpoint]} bytes)")
    check = getattr(impl.app.module, "check_load", None)
    if check:  # the app's own check of the database after the run: none can be fast by being wrong
        if own is not None:
            r["app"] = own
        check(sys.modules[__name__], impl, endpoint, db, r, warm, opts)
    seconds = r["duration_us"] / 1e6
    return {
        "requests_per_second": round(r["requests"] / seconds, 1),
        "latency_ms": {k: round(v / 1000, 3) for k, v in r["latency_us"].items()},
        "requests": r["requests"],
        "seconds": round(seconds, 2),
        "bytes_per_response": round(r["bytes"] / r["requests"], 1),
        "timeouts": errors["timeout"],
        "failed_responses": failed,  # not 2xx, or a socket error; at most FAILED_RESPONSES_ALLOWED of the requests
        "peak_memory": peak,
        "server_cpu_cores": round(server_cpu / elapsed, 2),
        "server_cpu_seconds": round(server_cpu, 3),  # of the server's process tree over the measured run: what CPU per request is computed from
        "wrk_cpu_cores": round(r["wrk_cpu_seconds"] / elapsed, 2),
        "other_cpu_cores": round(max(all_cpu - server_cpu - r["wrk_cpu_seconds"], 0) / elapsed, 2),
        "load_average_before": round(load_before, 2),
        "command": command,
        **({"app": own} if own is not None else {}),
    }


def one_request_each(app, port):
    """One request to every endpoint of the app: the first one its load.lua would send. True when all were answered."""
    for key, _ in getattr(app.module, "ENDPOINTS", []):
        cmd = pinned(["wrk", "-t1", "-c1", "-d3s", "--timeout", "3s", "-s", str(HERE / "one.lua"), f"http://127.0.0.1:{port}", "--", key], PIN["wrk"])
        out = subprocess.run(cmd, cwd=app.dir, capture_output=True, text=True)
        answered = re.search(r"^\s*(\d+) requests in", out.stdout, re.M)
        if out.returncode != 0 or not answered or int(answered.group(1)) < 1:
            return False
    return True


def measure_start(impl, work, ports, opts, calm):
    samples, idle, used = [], None, None
    calm.wait()
    for i in range(opts.starts):
        db = fresh_db(impl, work)
        port = ports.take()
        p, seconds = start_server(impl, db, port, work)
        try:
            samples.append(round(seconds * 1000, 2))
            if i == 0:
                time.sleep(max(0.0, 2.0 - seconds))
                idle = tree_memory(p.pid)
                # A second look after every endpoint has been asked once. Some servers open
                # their database, load their templates or compile their routes at the first
                # request that needs them, others before they answer anything: the first
                # figure alone compares a server that has done that work with one that has not.
                if getattr(impl.app.module, "ENDPOINTS", []) and one_request_each(impl.app, port):
                    time.sleep(1.0)
                    used = tree_memory(p.pid)
        finally:
            stop(p)
    out = {"milliseconds": samples, "median_ms": statistics.median(samples), "min_ms": min(samples), "idle_memory": idle, "load_average_before": round(os.getloadavg()[0], 2)}
    if used is not None:
        out["memory_after_requests"] = used
    return out


def delete_outputs(impl, key):
    for rel in impl.cfg.get(key, []):
        path = impl.inside(rel)
        if path.is_dir():
            shutil.rmtree(path)
        else:
            path.unlink(missing_ok=True)


def measure_build(impl, work, calm):
    out = {"cold": [], "load_average_before": round(os.getloadavg()[0], 2)}

    def cold(env=None):
        def once():
            delete_outputs(impl, "build_output")
            return timed(impl, "build.sh", work, env)

        return calm.run(f"{impl.label} cold build", once, retries=1)  # a cold build is long: one repeat at most

    say(f"  {impl.id}: cold build")
    out["cold"].append(cold())
    if "checkout_output" in impl.cfg:
        say(f"  {impl.id}: build in a fresh checkout")
        checkout_env = impl.cfg.get("checkout_env")
        if checkout_env:
            say(f"  {impl.id}: priming machine cache for fresh-checkout build")
            delete_outputs(impl, "checkout_output")
            timed(impl, "build.sh", work, checkout_env)

        def checkout():
            delete_outputs(impl, "checkout_output")
            return timed(impl, "build.sh", work, checkout_env)

        fresh = calm.run(f"{impl.label} build in a fresh checkout", checkout, retries=1)
        if checkout_env:
            fresh = {**fresh, **checkout_env}
        out["fresh_checkout"] = fresh
    elif impl.cfg.get("fresh_checkout_note"):
        out["fresh_checkout_note"] = impl.cfg["fresh_checkout_note"]  # why that row has no figure, instead of "same as cold"
    variants = impl.cfg.get("build_variants", [])
    for variant in variants:
        say(f"  {impl.id}: cold build, {variant['label']}")
        out.setdefault("variants", []).append({"label": variant["label"], "env": variant["env"], **cold(variant["env"])})
    if variants:
        say(f"  {impl.id}: cold build again (the build that is measured from here on)")
        out["cold"].append(cold())
    out["cold_seconds"] = statistics.median(c["seconds"] for c in out["cold"])
    return out


def marked_edit(impl):
    """The edit of the edit loop: (path, its original bytes, the marked line, change()). change() sets the
    marked integer to a value no earlier call or run has used."""
    edit = impl.cfg["edit"]
    path = impl.inside(edit["file"])
    original = path.read_bytes()
    lines = original.decode().split("\n")
    marked = [i for i, line in enumerate(lines) if edit["marker"] in line]
    if len(marked) != 1:
        raise Fail(f"{impl.id}: {edit['file']} must have exactly one line with {edit['marker']!r}, found {len(marked)}")
    before, marker, rest = lines[marked[0]].partition(edit["marker"])
    numbers = list(re.finditer(r"\d[\d_]*", before))
    if not numbers:
        raise Fail(f"{impl.id}: the {edit['marker']} line has no integer to change")
    span = numbers[-1].span()
    # A value no earlier run used, so that nothing keyed on file contents can already know the answer.
    base = int(numbers[-1].group().replace("_", "")) + 1 + (time.time_ns() // 1_000_000) % 1_000_000_000
    state = {"n": 0}

    def change():
        state["n"] += 1
        changed = list(lines)
        changed[marked[0]] = before[: span[0]] + str(base + state["n"]) + before[span[1] :] + marker + rest
        path.write_bytes("\n".join(changed).encode())

    return path, original, lines[marked[0]].strip(), change


def measure_edit(impl, work, opts, calm, after_cold_build):
    path, original, line, change = marked_edit(impl)
    out = {"file": impl.cfg["edit"]["file"], "line": line, "load_average_before": round(os.getloadavg()[0], 2)}
    try:
        say(f"  {impl.id}: first check and first test run")
        calm.wait()
        out["first_check"] = {**timed(impl, "check.sh", work), "after_cold_build": after_cold_build}
        calm.wait()
        out["first_test"] = {**timed(impl, "test.sh", work), "after_cold_build": after_cold_build}
        for script, key in (("check.sh", "check"), ("test.sh", "test")):
            say(f"  {impl.id}: edit, then ./{script}, {opts.edits} times")
            samples = []

            def once():
                change()
                return timed(impl, script, work)

            for _ in range(opts.edits):
                samples.append(calm.run(f"{impl.label} edit, then ./{script}", once))
            out[key] = {"samples": samples, "median_seconds": statistics.median(s["seconds"] for s in samples)}
            path.write_bytes(original)
            # Back on the original file: bring the build state back too, outside the measurement.
            timed(impl, script, work)
        if (impl.dir / QUICK_SCRIPT).exists():
            # A quick answer that is not the verdict: the same edit, the same number of edits, the same quiet-moment
            # rule. Timed twice per run: until its first part is printed, and until the command ends.
            say(f"  {impl.id}: edit, then ./{QUICK_SCRIPT} (not the verdict), {opts.edits} times")
            log = work / f"{impl.key}-{QUICK_SCRIPT}.log"
            first = timed_quick(impl.dir, impl.env(), log)  # outside the samples: none of them is the command's first run

            def quick_once():
                change()
                return timed_quick(impl.dir, impl.env(), log)

            samples = [calm.run(f"{impl.label} edit, then ./{QUICK_SCRIPT}", quick_once) for _ in range(opts.edits)]
            out["quick"] = {**quick_medians(samples), "first_run": first}
            path.write_bytes(original)
            timed_quick(impl.dir, impl.env(), log)
    finally:
        path.write_bytes(original)
    return out


def try_quick(opts):
    """--try-quick: the quick answer's measurement alone, as plain subprocess timing. No lock, no pinning, no
    quiet-moment rule, and nothing is written: it prints what a run would record, to try the measure on a
    machine the harness itself does not run on."""
    edits = opts.edits or 3
    found = 0
    for app in find_apps(opts.app):
        for impl in find_impls(app, opts.implementations):
            if not (impl.dir / QUICK_SCRIPT).exists():
                continue
            found += 1
            path, original, line, change = marked_edit(impl)
            run = lambda: quick_answer([f"./{QUICK_SCRIPT}"], impl.dir, impl.env())
            try:
                first = run()
                samples = []
                for _ in range(edits):
                    change()
                    samples.append(run())
            finally:
                path.write_bytes(original)
            run()  # back on the original file
            got = {**quick_medians(samples), "first_run": first}
            say(f"{app.id}/{impl.id}: edit `{line}` in {impl.cfg['edit']['file']}, then ./{QUICK_SCRIPT}, {edits} times (a dry run: no lock, no pinning, no quiet-moment rule)")
            say(f"  first run, not a sample: first answer {first['first_answer_seconds'] * 1000:.0f} ms, done {first['seconds'] * 1000:.0f} ms")
            for n, x in enumerate(samples, 1):
                ran = lambda part: f", {part['scripts_run']} scripts, {part.get('scripts_remembered', 0)} of them remembered" if "scripts_run" in part else ""
                parts = ", ".join(f"{part['engine']} proves {part['proves']} (is_verdict {str(part['is_verdict']).lower()}{ran(part)}) at {part['at_seconds'] * 1000:.0f} ms" for part in x["parts"])
                say(f"  edit {n}: first answer {x['first_answer_seconds'] * 1000:.0f} ms, done {x['seconds'] * 1000:.0f} ms: {parts}")
            say(f"  would record: edit, then the first answer {got['first_answer_median_seconds'] * 1000:.0f} ms; edit, then quick and type check done {got['median_seconds'] * 1000:.0f} ms (medians of {edits})")
            say("  " + json.dumps({"edit": {"quick": got}}))
    if not found:
        raise Fail(f"no chosen implementation has a ./{QUICK_SCRIPT}")


def measure_size(impl):
    files = {}
    for entry in impl.cfg["deploy"]:
        if isinstance(entry, str):
            roots = [impl.dir / entry]
        elif "which" in entry:
            found = shutil.which(entry["which"])
            if not found:
                raise Fail(f"{impl.id}: {entry['which']} is not on the path")
            roots = [Path(found).resolve()]
        else:
            listed = subprocess.run(entry["command"], shell=True, cwd=impl.dir, capture_output=True, text=True, check=True).stdout
            roots = [Path(line) for line in listed.splitlines() if line.strip()]
        for root in roots:
            if not root.exists():
                raise Fail(f"{impl.id}: {root} is declared as part of the deployment but does not exist")
            for f in [root] if root.is_file() else (p for p in root.rglob("*") if p.is_file() and not p.is_symlink()):
                files[str(f.resolve())] = f.stat().st_size
    return {"bytes": sum(files.values()), "files": len(files), "what": [e if isinstance(e, str) else e.get("which") or e.get("command") for e in impl.cfg["deploy"]]}


def measure_code(impl):
    code = impl.cfg["code"]

    def matches(patterns):
        return {p for pattern in patterns for p in glob.glob(str(impl.dir / pattern), recursive=True) if os.path.isfile(p)}

    test_files = matches(code.get("test_files", []))
    app = tests = 0
    listed = []
    digest = hashlib.sha256()
    for name in sorted(matches(code["files"]) | test_files):
        rel = os.path.relpath(name, impl.dir)
        raw = Path(name).read_bytes()
        digest.update(rel.encode() + b"\0" + raw + b"\0")
        text = raw.decode().split("\n")
        split = len(text) if name not in test_files else 0
        for pattern, start in code.get("tests_from", {}).items():
            if name in matches([pattern]):
                split = next((i for i, line in enumerate(text) if re.search(start, line)), len(text))
        a = sum(1 for line in text[:split] if line.strip())
        t = sum(1 for line in text[split:] if line.strip())
        app, tests = app + a, tests + t
        listed.append({"file": rel, "application": a, "tests": t})
    return {"application": app, "tests": tests, "total": app + tests, "files": listed, "sha256": digest.hexdigest()[:16]}


# ---------------------------------------------------------------- the machine


def first_line(path, default=""):
    try:
        with open(path) as f:
            return f.readline().strip()
    except OSError:
        return default


def machine(work):
    cpuinfo = open("/proc/cpuinfo").read()
    model = re.search(r"model name\s*:\s*(.+)", cpuinfo)
    per_socket = re.search(r"cpu cores\s*:\s*(\d+)", cpuinfo)
    cores = int(per_socket.group(1)) * max(len(set(re.findall(r"physical id\s*:\s*(\d+)", cpuinfo))), 1) if per_socket else os.cpu_count()
    mem_kb = int(re.search(r"MemTotal:\s+(\d+)", open("/proc/meminfo").read()).group(1))
    os_name = re.search(r'PRETTY_NAME="(.+)"', open("/etc/os-release").read()) if os.path.exists("/etc/os-release") else None
    mounts = sorted(((m.split()[1], m.split()[2]) for m in open("/proc/mounts")), key=lambda m: -len(m[0]))
    fs = next((kind for mount, kind in mounts if str(work.resolve()).startswith(mount)), "unknown")
    return {
        "cpu": model.group(1).strip() if model else platform.processor(),
        "cores": cores,
        "threads": os.cpu_count(),
        "memory_gb": round(mem_kb / 1024 / 1024),
        "kernel": platform.release(),
        "os": os_name.group(1) if os_name else platform.system(),
        "architecture": platform.machine(),
        "cpu_governor": first_line("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "unknown"),
        "database_filesystem": fs,
    }


def harness_tools():
    wrk = subprocess.run(["wrk", "-v"], capture_output=True, text=True).stdout.splitlines()
    return {"wrk": wrk[0].strip() if wrk else "unknown", "python": platform.python_version(), "sqlite used by the harness": sqlite3.sqlite_version}


def tool_versions(impls):
    """What each implementation's version commands print, under "<implementation>: <name>"."""
    tools = {}
    for impl in impls:
        for name, command in impl.cfg.get("versions", {}).items():
            out = subprocess.run(command, shell=True, cwd=impl.dir, env=impl.env(), capture_output=True, text=True)
            lines = [line.strip() for line in out.stdout.splitlines() if line.strip()]
            tools[f"{impl.id}: {name}"] = lines[0] if len(lines) == 1 else lines
    return tools


def kumi_source(repo=None):
    """Which Kumi was measured: the commit of this checkout, whether the framework's sources differ from it,
    and the tree of crates/ (the same in any repository that holds the same framework sources)."""
    repo = repo or HERE.parents[1]

    def git(*args):
        try:
            out = subprocess.run(["git", *args], cwd=repo, capture_output=True, text=True)
        except OSError:
            return ""
        return out.stdout.strip() if out.returncode == 0 else ""

    commit = git("rev-parse", "HEAD")
    if not commit:
        return {}
    return {"commit": commit, "dirty": bool(git("status", "--porcelain", "--", "crates", "Cargo.toml", "Cargo.lock")), "source_tree": git("rev-parse", "HEAD:./crates")}


def results_path(results, date, machine):
    """results/<date>-<machine>.json, or with -2, -3 ... when the day already has a run: one file per full run, none overwritten."""
    base = f"{date}-{report.machine_slug(machine)}"
    path, n = results / f"{base}.json", 1
    while path.exists():
        n += 1
        path = results / f"{base}-{n}.json"
    return path


def scrub(value, work):
    """No path of this machine in the results: they are published."""
    if isinstance(value, dict):
        return {k: scrub(v, work) for k, v in value.items()}
    if isinstance(value, list):
        return [scrub(v, work) for v in value]
    if isinstance(value, str):
        for path, name in ((str(work.resolve()), "$WORK"), (str(HERE), "bench/compare"), (str(HERE.parents[1]), "<repo>"), (str(Path.home()), "~")):
            value = value.replace(path, name)
    return value


# ---------------------------------------------------------------- main


FAILED_RESPONSES_ALLOWED = 0.001  # the share of a load run's responses that may fail before the run is refused
LOAD_ATTEMPTS = 3  # how often a load run that was refused (too many failed responses, a server that died) is tried


def load_run(impl, endpoint, measure):
    """One load measurement, tried again when it is refused: on a shared machine a refusal can be the moment's."""
    for attempt in range(1, LOAD_ATTEMPTS + 1):
        try:
            return measure()
        except Fail as e:
            if attempt == LOAD_ATTEMPTS:
                raise
            say(f"    {impl.label} {endpoint}: {e}; trying it again ({attempt + 1} of {LOAD_ATTEMPTS})")


def summarize_load(runs):
    """The median run of each figure, with every run kept."""
    med = lambda f: statistics.median(f(r) for r in runs)
    return {
        "requests_per_second": med(lambda r: r["requests_per_second"]),
        "latency_ms": {k: med(lambda r: r["latency_ms"][k]) for k in ("p50", "p90", "p99", "p999", "mean", "max")},
        "runs": runs,
    }


def prepare_all(apps, chosen):
    """Every implementation's prepare steps (downloads, mostly), for every app, before the first measurement:
    a step that fails then fails in the first minute and not after hours of measuring."""
    for app in apps:
        for impl in chosen[app.id]:
            for command in impl.cfg.get("prepare", []):
                say(f"{app.id}/{impl.id}: prepare: {command}")
                subprocess.run(pinned(["sh", "-c", command], PIN["all"]), cwd=impl.dir, env=impl.env(), check=True)


# ---------------------------------------------------------------- adding implementations to a run

ADD_SETTINGS = ("runs", "duration", "warmup", "connections", "threads", "starts", "edits")
SAME_MACHINE = ("cpu", "cores", "threads", "memory_gb", "architecture")


def was_quick(doc):
    """Whether a results file is of a --quick run: the apps' own measures take their durations and sizes from that."""
    return bool(doc["quick"]) if "quick" in doc else "--quick" in doc.get("command", "").split()


def measures_of(doc):
    """The measures a results file was measured for: what it says, else what its command says.

    Never read off the keys of its implementations: an app without `wrk` endpoints (the live board, the scale app)
    is measured by its own `measure` under "load" and has no "load" key, and would be added with nothing measured.
    """
    if doc.get("measures"):
        return [m for m in MEASURES if m in doc["measures"]]
    words = doc.get("command", "").split()
    only = next((w.split("=", 1)[1] if "=" in w else (words[n + 1] if n + 1 < len(words) else "") for n, w in enumerate(words) if w == "--only" or w.startswith("--only=")), "")
    chosen = [m for m in only.split(",") if m in MEASURES]
    return [m for m in MEASURES if m in chosen] if chosen else [m for m in MEASURES if not (was_quick(doc) and m == "build")]


def own_measure_differences(app, app_result, quick, edits):
    """Why an app's own measures, taken here and now, would not be the ones its implementations in the file have.
    Empty when they would be. What decides them lies outside the settings of a run: an environment variable for
    the scale app's sweep, the limit on open files for the live board's audiences."""
    out = []
    have = list(app_result["implementations"].values())
    sizes_for = getattr(app.module, "sizes_for", None)
    swept = [impl["scale"] for impl in have if isinstance(impl.get("scale"), dict) and "sizes" in impl["scale"]]
    if sizes_for and swept:
        now = [str(n) for n in sizes_for(quick)]
        filed = sorted(swept[0]["sizes"], key=int)
        if sorted(now, key=int) != filed:
            out.append(f"{app.id}: the file has the sizes {', '.join(filed)}, this run would sweep {', '.join(now)} (SCALE_SIZES={','.join(filed)} gives the file's)")
        now_edits = int(os.environ.get("SCALE_EDITS") or edits)
        if swept[0].get("edits") not in (None, now_edits):
            out.append(f"{app.id}: the file has {swept[0]['edits']} edits per size, this run would make {now_edits} (SCALE_EDITS)")
    audiences = getattr(app.module, "AUDIENCES", None)
    limits = sorted({impl["watch"]["open_file_limit"] for impl in have if isinstance(impl.get("watch"), dict) and "open_file_limit" in impl["watch"]})
    if audiences and limits:
        hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
        hard = float("inf") if hard == resource.RLIM_INFINITY else hard
        fit = lambda limit: [n for n in audiences if n + 200 < limit]
        if any(fit(limit) != fit(hard) for limit in limits):
            out.append(f"{app.id}: the file was measured with at most {limits[0]:,} open files ({len(fit(limits[0]))} of the audiences), this process may have {hard:,.0f} ({len(fit(hard))} of them): start it with the same limit (ulimit -n, or LimitNOFILE of a service)")
    return out


def plan_addition(doc, named, available, apps=None):
    """What `--add-to` measures: {app id: [implementation ids]}, and what an interrupted `--add-to` already added.

    `named`: the implementations asked for. `available`: {app id: the implementations the suite has for it}.
    `apps`: the apps asked for; default every app of the file. An implementation the run itself measured is
    refused: its figures are the run's, and measuring it again would mix two runs in one column. One that an
    earlier `--add-to` put there is skipped, so that the same command can be given again after a failure.
    """
    if doc.get("format") != 2 or "apps" not in doc:
        raise Fail("this results file is in the first format (one app, no settings per run to check against): implementations can only be added to a file of the current format")
    wanted = list(apps or doc["apps"])
    absent = [a for a in wanted if a not in doc["apps"]]
    if absent:
        raise Fail(f"the results file has no app {', '.join(absent)}: --add-to adds implementations to the apps of a run, not apps")
    nowhere = [i for i in named if not any(i in available.get(a, []) for a in wanted)]
    if nowhere:
        raise Fail(f"no chosen app has an implementation named {', '.join(sorted(nowhere))} (python3 run.py --list)")
    added_before = {(a, i) for entry in doc.get("extended", []) for a, ids in entry.get("apps", {}).items() for i in ids}
    plan, skipped, refused = {}, [], []
    for app_id in wanted:
        have = doc["apps"][app_id]["implementations"]
        for i in named:
            if i not in available.get(app_id, []):
                continue
            if i not in have:
                plan.setdefault(app_id, []).append(i)
            elif (app_id, i) in added_before:
                skipped.append(f"{app_id}/{i}")
            else:
                refused.append(f"{app_id}/{i}")
    if refused:
        raise Fail(f"already measured by the run itself: {', '.join(refused)}. --add-to never measures an implementation again; a new run does")
    if not plan:
        raise Fail(f"nothing to add: {', '.join(skipped)} were added to this file before")
    return plan, skipped


def setup_differences(doc, machine_now, settings_now):
    """Why this machine or these settings may not extend a results file, in words. Empty when they may."""
    out = []
    for key in SAME_MACHINE:
        if doc["machine"].get(key) != machine_now.get(key):
            out.append(f"machine {key.replace('_', ' ')}: the file has {doc['machine'].get(key)!r}, this machine {machine_now.get(key)!r}")
    for key in sorted(set(doc["settings"]) | set(settings_now)):
        if doc["settings"].get(key) != settings_now.get(key):
            out.append(f"{key.replace('_', ' ')}: the file has {doc['settings'].get(key)!r}, this run would have {settings_now.get(key)!r}")
    return out


def merge_added(doc, app_id, part, entry):
    """Put what `measure_app` returned for the added implementations into that app of the results file, and
    note them in `entry`, the file's record of this `--add-to`. Nothing that was there is changed."""
    app = doc["apps"][app_id]
    twice = sorted(set(part["implementations"]) & set(app["implementations"]))
    if twice:
        raise Fail(f"{app_id}: {', '.join(twice)} is already in the results file")
    both = {**app["implementations"], **part["implementations"]}
    app["implementations"] = {i: both[i] for i in report.impl_order(both)}  # the order a run writes: Kumi first, the rest by name
    app["measured"] = {**app.get("measured", {}), **part["measured"]}
    app["tools"] = {**app.get("tools", {}), **part["tools"]}
    entry.setdefault("apps", {})[app_id] = list(part["implementations"])
    return doc


def add_shared(before, waited, repeated, lock):
    """The run's account of the shared machine with what an `--add-to` waited and repeated added to it."""
    counts = dict(before.get("measurements_repeated", {}))
    for what, n in repeated.items():
        counts[what] = counts.get(what, 0) + n
    return {"seconds_waited_for_quiet": before.get("seconds_waited_for_quiet", 0) + round(waited), "measurements_repeated": counts, "seconds_waited_for_the_lock": before.get("seconds_waited_for_the_lock", 0) + round(lock)}


def keep(path, doc):
    """Write a results file so that a failure in the middle leaves the old one whole."""
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(doc, indent=1) + "\n")
    os.replace(tmp, path)


def addition(doc, opts):
    """Everything about an `--add-to` that can be decided without measuring: (apps, plan, skipped, implementations
    per app, measures). Raises Fail for whatever would make the measuring wrong or impossible, so that it is said
    in the first second and not after an hour. Sets the run's options from the file."""
    apps = [App(a) for a in (opts.app or doc.get("apps", {}))]
    plan, skipped = plan_addition(doc, opts.implementations, {app.id: app.impl_ids() for app in apps}, [app.id for app in apps])
    settings = doc["settings"]
    for key in ADD_SETTINGS:
        setattr(opts, key, settings[key])
    opts.quick = was_quick(doc)  # after the refusal of --quick on the command line: the file decides, and the apps' own measures ask
    measures = measures_of(doc)
    wrong = []
    for app in apps:
        if app.id not in plan:
            continue
        if app.missing():
            raise Fail(f"app {app.id} cannot be measured: " + "; ".join(app.missing()))
        if "load" in measures:
            wrong += own_measure_differences(app, doc["apps"][app.id], opts.quick, opts.edits)
    if wrong:
        raise Fail("the file's own measures of an app cannot be repeated as this process is started:\n  " + "\n  ".join(wrong))
    chosen = {app.id: [Impl(app, app.dir / i) for i in plan[app.id]] for app in apps if app.id in plan}  # reads every bench.json and checks every script now
    return apps, plan, skipped, chosen, measures


def add_to(opts):
    """--add-to: measure only the named implementations, with the settings of a results file, and put them into it."""
    path = opts.add_to.resolve()
    if opts.quick or opts.only or opts.resume or opts.out:
        raise Fail("--add-to takes its settings and its measures from the results file: it goes with --app, --work, --port and --calm-wait only")
    if not opts.implementations:
        raise Fail("--add-to needs the implementations to add: python3 run.py --add-to <results file> <implementation> ...")
    if opts.port not in PORTS:
        raise Fail(f"--port must be from {PORTS.start} to {PORTS.stop - 1}")
    doc = json.loads(path.read_text())
    apps, plan, skipped, chosen, measures = addition(doc, opts)
    if not shutil.which("wrk"):
        raise Fail("wrk is not installed")
    settings = doc["settings"]
    calm = Calm(settings.get("calm_cores", 0), opts.calm_wait, settings.get("calm_retries", 0))
    PIN["server"], PIN["wrk"] = choose_cpus(len(settings.get("server_cpus") or []), settings["threads"])
    PIN["all"] = sorted(PIN["server"] + PIN["wrk"])
    work = opts.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    now = {**{k: getattr(opts, k) for k in ADD_SETTINGS}, "calm_cores": calm.limit, "calm_scope": "pinned threads" if PIN["all"] else "machine", "calm_retries": calm.retries, "server_cpus": PIN["server"], "wrk_cpus": PIN["wrk"]}
    differs = setup_differences(doc, machine(work), now)
    if differs:
        raise Fail(f"{path.name} was measured on another machine or with other settings, so nothing measured here belongs in it:\n  " + "\n  ".join(differs))
    source = kumi_source()
    if any("kumi" in ids for ids in plan.values()) and (source.get("commit"), source.get("dirty")) != (doc.get("kumi", {}).get("commit"), doc.get("kumi", {}).get("dirty")):
        raise Fail("Kumi itself can only be added from the commit the file was measured at: its figures in every app of a file are of one Kumi")
    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    waited_for_lock = take_machine_lock()
    # Read again now that the lock is ours: another --add-to may have written the file while this one waited, and
    # what it added must neither be measured again nor be lost under an older copy of the file.
    doc = json.loads(path.read_text())
    apps, plan, skipped, chosen, measures = addition(doc, opts)
    if skipped:
        say(f"added before, not measured again: {', '.join(skipped)}")
    say(f"adding to {path.name}: " + "; ".join(f"{a}: {', '.join(ids)}" for a, ids in plan.items()) + f" ({', '.join(measures)})")
    ports = Ports(opts.port)
    stamp = lambda: datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    entry = {"started_utc": stamp(), "command": "python3 bench/compare/run.py " + " ".join(sys.argv[1:]), "kumi": source, "apps": {}}
    shared = doc.get("shared_machine", {})
    prepare_all([app for app in apps if app.id in plan], chosen)
    failed_apps = {}
    for app in apps:
        if app.id not in plan:
            continue
        say(f"== {app.title} (apps/{app.id}): {', '.join(plan[app.id])}")
        try:
            part = measure_app(app, chosen[app.id], measures, work, ports, opts, calm)
        except (Fail, subprocess.CalledProcessError) as e:
            # As in a run: the other apps are still measured, and the same command again measures this one.
            say(f"\nFAILED in {app.id}: {e}\n")
            failed_apps[app.id] = str(e)
            continue
        if entry not in doc.setdefault("extended", []):
            doc["extended"].append(entry)
        merge_added(doc, app.id, scrub(part, work), entry)
        entry["finished_utc"] = stamp()
        doc["shared_machine"] = add_shared(shared, calm.waited, calm.discarded, waited_for_lock)
        # Kept after every app, in the file itself: the same command given again goes on with the apps that are left.
        keep(path, scrub(doc, work))
        say(f"wrote {path}")
    if entry["apps"]:
        try:
            report.write_all(path.parent, HERE.parents[1] / "README.md" if path.parent == HERE / "results" else None, say)
        except Exception as e:  # what was measured is in the file: a page that cannot be written must not look like a lost measurement
            say(f"\nMEASURED AND WRITTEN to {path}, but the pages could not be rendered ({type(e).__name__}: {e}): python3 bench/compare/run.py --render --results {path.parent}\n")
    if failed_apps:
        raise Fail("not added: " + "; ".join(f"{k}: {v}" for k, v in failed_apps.items()) + (f". What was added is in {path}; " if entry["apps"] else ". Nothing was added; ") + "the same command again measures what is left")


def measure_app(app, impls, measures, work, ports, opts, calm):
    """Every chosen measure of every implementation of one app. Returns the app's part of the results file."""
    me = sys.modules[__name__]
    module = app.module
    endpoints = list(getattr(module, "ENDPOINTS", []))
    results = {}
    for impl in impls:
        results[impl.id] = {"name": impl.name, "summary": impl.cfg.get("summary", ""), "notes": impl.cfg.get("notes", {})}
        results[impl.id]["prepare"] = impl.cfg.get("prepare", [])  # run by prepare_all, before anything is measured
        results[impl.id]["scripts"] = {s: (impl.dir / s).read_text() for s in SCRIPTS + ["run-all-cores.sh", "seed.sh", QUICK_SCRIPT] if (impl.dir / s).exists()}

    for impl in impls:
        say(f"{app.id}/{impl.id}: build")
        if "build" in measures:
            results[impl.id]["build"] = measure_build(impl, work, calm)
        else:
            ensure_built(impl, work)
    # After the builds: a version command may ask the installed packages (which SQLite a driver brings, say).
    tools = tool_versions(impls)
    if "edit" in measures:
        for impl in impls:
            say(f"{app.id}/{impl.id}: edit loop")
            results[impl.id]["edit"] = measure_edit(impl, work, opts, calm, "build" in measures)
    if "size" in measures:
        for impl in impls:
            results[impl.id]["size"] = measure_size(impl)
    if "code" in measures:
        for impl in impls:
            results[impl.id]["code"] = measure_code(impl)

    own = getattr(module, "measure", None)  # the app's own measures, beyond what wrk can load (see README.md, "Adding an app")
    if "start" in measures or "load" in measures:
        seed = make_seed(app, work)
        sizes = {}
        for impl in impls:
            say(f"{app.id}/{impl.id}: seeding and checking the responses against SPEC.md")
            make_template(impl, work, seed, ports)
            sizes[impl.id] = module.verify(me, impl, work, ports)
            results[impl.id]["verified"] = True
            results[impl.id]["response_body_bytes"] = sizes[impl.id]
        if "start" in measures:
            for impl in impls:
                say(f"{app.id}/{impl.id}: start-up")
                results[impl.id]["start"] = measure_start(impl, work, ports, opts, calm)
        if "load" in measures and endpoints:
            runs = {impl.id: {} for impl in impls}
            for n in range(opts.runs):
                # Alternate the order, so that drift in what else the machine is doing does not favour one side.
                for impl in impls if n % 2 == 0 else reversed(impls):
                    setups = [("default", "run.sh")] + ([("all cores", "run-all-cores.sh")] if (impl.dir / "run-all-cores.sh").exists() else [])
                    for setup, script in setups:
                        for endpoint, _ in endpoints:
                            r = calm.run(f"{impl.label} {endpoint}", lambda: load_run(impl, endpoint, lambda: measure_load_once(impl, endpoint, work, ports, opts, sizes[impl.id], script)))
                            runs[impl.id].setdefault(setup, {}).setdefault(endpoint, []).append(r)
                            say(f"  run {n + 1}/{opts.runs} {impl.id:8} {setup:9} {endpoint:13} {r['requests_per_second']:>10,.0f} req/s  p50 {r['latency_ms']['p50']:.2f} ms  p99 {r['latency_ms']['p99']:.2f} ms  others {r['other_cpu_cores']:.1f} cores")
            for impl in impls:
                results[impl.id]["load"] = {setup: {e: summarize_load(rs) for e, rs in by.items()} for setup, by in runs[impl.id].items()}
        if "load" in measures and own:
            own(me, app, impls, results, {"work": work, "ports": ports, "opts": opts, "calm": calm, "seed": seed})
        for impl in impls:
            for name in (f"{impl.key}-template.db", f"{impl.key}-run.db"):
                remove_db(work / name)
        remove_db(work / f"{app.id}-reference.db")
        seed.unlink(missing_ok=True)
    return {
        "title": app.title,
        "endpoints": [list(e) for e in endpoints],
        "measured": {impl.id: {"name": impl.name, "version": report.framework_version(impl.id, tools)} for impl in impls},
        "tools": tools,
        "implementations": results,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("implementations", nargs="*", help="implementation folders to measure, in every chosen app (default: all)")
    ap.add_argument("--app", action="append", default=[], help="an app to measure, a folder under apps/ (repeat for several; default: every app that can be measured)")
    ap.add_argument("--list", action="store_true", help="print the apps, their implementations and what is missing, and stop")
    ap.add_argument("--only", default="", help="comma-separated measures: " + ", ".join(MEASURES))
    ap.add_argument("--quick", action="store_true", help="short durations, one run: for trying things, not for publishing")
    ap.add_argument("--runs", type=int, help="how many times each endpoint is loaded (default 3; the median is reported)")
    ap.add_argument("--duration", type=int, help="seconds of load that are measured (default 20)")
    ap.add_argument("--warmup", type=int, help="seconds of load before that (default 5)")
    ap.add_argument("--connections", type=int, default=64)
    ap.add_argument("--threads", type=int, default=4, help="wrk threads")
    ap.add_argument("--starts", type=int, help="how many start-ups are timed (default 10)")
    ap.add_argument("--edits", type=int, help="how many edits are timed for check and for test (default 5)")
    ap.add_argument("--calm", type=float, help="cores other processes may use, on the hardware threads the measurements are pinned to, during a measurement before it is repeated (default: a quarter of the machine's threads; 0: never wait or repeat)")
    ap.add_argument("--calm-wait", type=float, default=600, help="longest wait in seconds for a quiet moment before one measurement (default 600)")
    ap.add_argument("--calm-retries", type=int, default=4, help="how often a disturbed measurement is repeated (default 4)")
    ap.add_argument("--server-cpus", type=int, help="hardware threads the servers under test are pinned to (default: a third of the machine's; 0: pin nothing). wrk is pinned to as many others as it has threads, and builds, checks and tests to both sets")
    ap.add_argument("--port", type=int, default=PORTS.start, help=f"first port to use, {PORTS.start} to {PORTS.stop - 1}")
    ap.add_argument("--work", type=Path, default=HERE / ".work", help="folder for databases and logs (default: .work here)")
    ap.add_argument("--out", type=Path, help="write the results to this file")
    ap.add_argument("--resume", type=Path, help="a file an interrupted run of the same command left ($WORK/partial.json): the apps it holds are taken from it and not measured again")
    ap.add_argument("--add-to", type=Path, help="a results file of an earlier run on this machine: measure only the implementations named, with that file's settings, write them into its apps and render (refused if the machine or the settings differ, or if the run itself measured one of them)")
    ap.add_argument("--note", default="", help="a sentence shown at the top of these results (for example: what is provisional about them)")
    ap.add_argument("--try-quick", action="store_true", help=f"only time ./{QUICK_SCRIPT} of the chosen implementations after an edit, without lock, pinning or the quiet-moment rule, and print what a run would record (runs anywhere; --edits, default 3)")
    ap.add_argument("--render", action="store_true", help="only rewrite the reports, the charts, the trend and the block in the project README")
    ap.add_argument("--results", type=Path, default=HERE / "results", help="with --render: the folder of results files to render, in place (default: results here; another folder leaves the project README alone)")
    opts = ap.parse_args()
    results_dir = opts.results.resolve()
    project_readme = HERE.parents[1] / "README.md" if results_dir == HERE / "results" else None
    if opts.list:
        return say(listing())
    if opts.render:
        return report.write_all(results_dir, project_readme, say)
    if opts.try_quick:
        return try_quick(opts)
    if opts.add_to:
        return add_to(opts)
    quick = opts.quick
    opts.runs = opts.runs or (1 if quick else 3)
    opts.duration = opts.duration or (3 if quick else 20)
    opts.warmup = opts.warmup or (1 if quick else 5)
    opts.starts = opts.starts or (3 if quick else 10)
    opts.edits = opts.edits or (2 if quick else 5)
    calm = Calm(os.cpu_count() / 4 if opts.calm is None else opts.calm, opts.calm_wait, opts.calm_retries)
    measures = [x for x in opts.only.split(",") if x] or [x for x in MEASURES if not (quick and x == "build")]
    if set(measures) - set(MEASURES):
        raise Fail(f"unknown measure in --only: {sorted(set(measures) - set(MEASURES))}")
    if opts.port not in PORTS:
        raise Fail(f"--port must be from {PORTS.start} to {PORTS.stop - 1}")
    if not shutil.which("wrk"):
        raise Fail("wrk is not installed")
    apps = find_apps(opts.app)
    chosen = {app.id: find_impls(app, opts.implementations) for app in apps}
    unknown = set(opts.implementations) - {impl.id for impls in chosen.values() for impl in impls}
    if unknown:
        raise Fail(f"no chosen app has an implementation named {', '.join(sorted(unknown))} (python3 run.py --list)")
    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    # The lock, the pinning and the quiet-moment rule are taken once and hold for every app of the run.
    waited_for_lock = take_machine_lock()
    PIN["server"], PIN["wrk"] = choose_cpus(os.cpu_count() // 3 if opts.server_cpus is None else opts.server_cpus, opts.threads)
    PIN["all"] = sorted(PIN["server"] + PIN["wrk"])

    complete = not quick and not opts.only and not opts.implementations and not opts.app
    work = opts.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    ports = Ports(opts.port)
    started = datetime.datetime.now(datetime.timezone.utc)
    doc = {
        "format": 2,
        "date": started.strftime("%Y-%m-%d"),
        "started_utc": started.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "command": "python3 bench/compare/run.py " + " ".join(sys.argv[1:]),
        "complete": complete,
        "quick": quick,
        "measures": measures,  # with "quick": what --add-to must measure for an implementation that joins this run later
        "note": opts.note,
        "machine": machine(work),
        "settings": {**{k: getattr(opts, k) for k in ("runs", "duration", "warmup", "connections", "threads", "starts", "edits")}, "calm_cores": calm.limit, "calm_scope": "pinned threads" if PIN["all"] else "machine", "calm_retries": calm.retries, "server_cpus": PIN["server"], "wrk_cpus": PIN["wrk"]},
        "environment": {"compiler caches": "off: " + " ".join(f"{k}={v}" for k, v in NO_COMPILER_CACHE.items())},
        "load_average_at_start": [round(x, 2) for x in os.getloadavg()],
        "kumi": kumi_source(),
        "tools": harness_tools(),
        "apps": {},
    }
    if opts.resume:
        earlier = json.loads(opts.resume.read_text())
        same = lambda d: (d["settings"], d["kumi"], d["machine"].get("cpu"))
        if same(earlier) != same(scrub(doc, work)):
            raise Fail(f"{opts.resume} is of another run: its settings, its kumi or its machine differ from this one's")
        doc["apps"] = {k: v for k, v in earlier["apps"].items() if k in chosen}
        doc["date"], doc["started_utc"] = earlier["date"], earlier["started_utc"]
        doc["resumed_utc"] = earlier.get("resumed_utc", []) + [started.strftime("%Y-%m-%dT%H:%M:%SZ")]
        say(f"resuming: {', '.join(doc['apps']) or 'no app'} taken from {opts.resume}")
    prepare_all([a for a in apps if a.id not in doc["apps"]], chosen)
    failed_apps = {}
    for app in apps:
        if not chosen[app.id]:
            continue  # none of the implementations named exists for this app
        if app.id in doc["apps"]:
            continue  # measured before the run was interrupted
        say(f"== {app.title} (apps/{app.id})")
        try:
            doc["apps"][app.id] = measure_app(app, chosen[app.id], measures, work, ports, opts, calm)
        except (Fail, subprocess.CalledProcessError) as e:
            # The other apps are still measured; this one is measured again by --resume.
            say(f"\nFAILED in {app.id}: {e}\n")
            failed_apps[app.id] = str(e)
            continue
        # Kept after every app: a run takes hours, and what is measured must outlive a failure in a later app.
        (work / "partial.json").write_text(json.dumps(scrub(doc, work), indent=1) + "\n")

    if failed_apps:
        raise Fail("not measured: " + "; ".join(f"{k}: {v}" for k, v in failed_apps.items()) + f". The other apps are in {work / 'partial.json'}: run again with --resume {work / 'partial.json'}")
    doc["finished_utc"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    doc["shared_machine"] = {"seconds_waited_for_quiet": round(calm.waited), "measurements_repeated": calm.discarded, "seconds_waited_for_the_lock": round(waited_for_lock)}
    doc = scrub(doc, work)
    out = opts.out or (results_path(HERE / "results", doc["date"], doc["machine"]) if complete else work / "last.json")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(doc, indent=1) + "\n")
    say(f"wrote {out}")
    shown = report.normalize(doc, out.name)
    for app_id in shown["apps"]:
        lines = [line for line in report.app_report(shown, app_id)["lines"] if not line.startswith("@@")]
        say(f"\n## {shown['apps'][app_id]['title']}\n\n" + "\n".join(lines))
    if out.parent.resolve() == HERE / "results":
        report.write_all(HERE / "results", HERE.parents[1] / "README.md", say)


if __name__ == "__main__":
    try:
        main()
    except Fail as e:
        say(f"\nFAILED: {e}")
        sys.exit(1)
    except subprocess.CalledProcessError as e:
        say(f"\nFAILED: {e}")
        sys.exit(1)
