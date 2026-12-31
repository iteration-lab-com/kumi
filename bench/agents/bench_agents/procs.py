"""Processes, the machine's benchmark lock, and the share of the machine a run may use.

Every process the harness starts (agents included) leads its own session and runs in its own
PID namespace when it is sandboxed. It is stopped by PID with its whole session: on success,
on failure, on timeout, and when the harness itself is interrupted. Nothing is ever stopped by name.
"""

import atexit
import fcntl
import os
import shutil
import signal
import subprocess
import time

# One measuring run at a time on a machine. The comparison harness (bench/compare/run.py) takes the
# same lock; so does anything started as `flock /tmp/kumi-bench.lock <command>`.
LOCK = "/tmp/kumi-bench.lock"
PORTS = range(18700, 18750)

LIVE = {}  # pid -> Popen


class Fail(Exception):
    """Something the harness cannot go on from: a broken task, a starting state that does not build."""


def say(text=""):
    print(text, flush=True)


def _own_lock_fd():
    """The descriptor of the lock when this process was started under `flock /tmp/kumi-bench.lock ...`."""
    for fd in os.listdir("/proc/self/fd"):
        try:
            if os.readlink(f"/proc/self/fd/{fd}") == LOCK and int(fd) != getattr(take_machine_lock, "fd", None):
                return int(fd)
        except (OSError, ValueError):
            continue
    return None


def take_machine_lock():
    """Take the machine-wide benchmark lock and hold it until `release_machine_lock` or the end of
    the process. Returns the seconds waited. A process started under `flock` already holds it."""
    if getattr(take_machine_lock, "held", False):
        return 0.0
    if not hasattr(take_machine_lock, "fd"):
        inherited = _own_lock_fd()
        take_machine_lock.inherited = inherited is not None
        take_machine_lock.fd = inherited if inherited is not None else os.open(LOCK, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o666)
    t0 = time.monotonic()
    try:
        fcntl.flock(take_machine_lock.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        say(f"waiting for another benchmark to finish (it holds {LOCK})")
        fcntl.flock(take_machine_lock.fd, fcntl.LOCK_EX)
    take_machine_lock.held = True
    return time.monotonic() - t0


def release_machine_lock():
    """Let other benchmarks on the machine have their turn (between attempts). A lock that came
    with the process (`flock ... run.py`) is its starter's to give up, and is kept."""
    if getattr(take_machine_lock, "held", False) and not take_machine_lock.inherited:
        fcntl.flock(take_machine_lock.fd, fcntl.LOCK_UN)
        take_machine_lock.held = False


def load():
    """The machine's load averages (1, 5 and 15 minutes), for the record of an attempt."""
    try:
        return [round(x, 2) for x in os.getloadavg()]
    except OSError:
        return None


def choose_cpus(count):
    """`count` hardware threads as whole physical cores, or [] when pinning is off or impossible."""
    if count <= 0 or not shutil.which("taskset"):
        return []
    cores = {}
    for cpu in sorted(os.sched_getaffinity(0)):
        try:
            with open(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list") as f:
                siblings = f.readline().strip()
        except OSError:
            siblings = str(cpu)
        cores.setdefault(siblings, []).append(cpu)
    cpus = []
    # From the end of the machine: the comparison harness pins its servers from the start.
    for group in sorted(cores.values(), reverse=True):
        if len(cpus) >= count:
            break
        cpus += group
    return sorted(cpus)


def pinned(cmd, cpus):
    return ["taskset", "-c", ",".join(map(str, cpus))] + list(cmd) if cpus else list(cmd)


def spawn(cmd, cwd=None, env=None, stdout=None, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, nice=0):
    """Start a process as the leader of a new session. `stdout` is a path (appended to), a file or PIPE."""
    close = None
    if isinstance(stdout, (str, os.PathLike)):
        stdout = close = open(stdout, "ab")
    if nice:
        cmd = ["nice", "-n", str(nice)] + list(cmd)
    try:
        p = subprocess.Popen(cmd, cwd=cwd, env=env, stdin=stdin, stdout=stdout, stderr=stderr, start_new_session=True)
    finally:
        if close:
            close.close()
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


def stop(p, patience=5.0):
    """Stop a process we started and everything it started. By PID and session, never by name.

    A sandboxed process is the parent of its PID namespace's first process: when it is killed the
    kernel kills everything left in the namespace, also what moved to a session of its own.
    """
    if LIVE.pop(p.pid, None) is None:
        return
    for sig, wait in ((signal.SIGTERM, patience), (signal.SIGKILL, 5.0)):
        targets = session_pids(p.pid)
        if p.poll() is None and p.pid not in targets:
            targets.append(p.pid)
        for pid in targets:
            try:
                os.kill(pid, sig)
            except (ProcessLookupError, PermissionError):
                pass
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            if p.poll() is not None and not session_pids(p.pid):
                return
            time.sleep(0.02)
    say(f"warning: process tree {p.pid} did not stop")


def stop_all():
    for p in list(LIVE.values()):
        stop(p)


atexit.register(stop_all)


def on_signal(signum, _frame):
    raise SystemExit(f"stopped by signal {signum}")


def install_signal_handlers():
    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGHUP, on_signal)


def run(cmd, cwd=None, env=None, log=None, timeout=None, nice=0):
    """Run a command to its end in its own session. Returns (exit code or None on timeout, seconds)."""
    t0 = time.monotonic()
    p = spawn(cmd, cwd=cwd, env=env, stdout=log if log else subprocess.DEVNULL, nice=nice)
    try:
        code = p.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        code = None
    finally:
        stop(p)
    return code, time.monotonic() - t0


def tail(path, lines=25):
    try:
        with open(path, errors="replace") as f:
            return "".join(f.readlines()[-lines:])
    except OSError:
        return ""
