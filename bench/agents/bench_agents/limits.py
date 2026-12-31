"""A quota of memory and CPU time for one agent run, the same for every stack.

Where the machine has a user service manager with the cgroup controllers delegated (systemd,
cgroup v2), the agent's whole process tree runs in a scope of its own:

    memory     MemoryMax, no swap: the kernel stops the process that asks for more, and only that one
    CPU time   the scope's cpu.stat is read while the agent runs, and the run is stopped when the
               sum over all its processes passes the limit

and the record of the attempt says what was used (`agent.resources`): CPU seconds, the peak of
memory, processes stopped for memory. CPU seconds do not depend on what else the machine is doing
the way wall time does. Without systemd, the address space of every process is limited instead
(`prlimit`), nothing is measured, and the record says so.
"""

import os
import shutil
import subprocess
import threading
from pathlib import Path

CGROUP = Path("/sys/fs/cgroup")
_scopes = None
_scopes_lock = threading.Lock()


def runtime_dir():
    return os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"


def scopes_available():
    """Can this user start a scope with a memory limit and read its CPU time?"""
    global _scopes
    if _scopes is not None:
        return _scopes
    with _scopes_lock:
        if _scopes is None:
            ok = False
            if shutil.which("systemd-run") and Path(runtime_dir(), "bus").exists():
                try:
                    r = subprocess.run(
                        ["systemd-run", "--user", "--scope", "--quiet", "--collect", "-p", "MemoryMax=64M", "--", "sh", "-c", 'p=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup); test -r $p/cpu.stat && test -r $p/memory.peak'],
                        env={**os.environ, "XDG_RUNTIME_DIR": runtime_dir()}, capture_output=True, timeout=20,
                    )
                    ok = r.returncode == 0
                except (OSError, subprocess.TimeoutExpired):
                    ok = False
            _scopes = ok
    return _scopes


def how():
    return "cgroup" if scopes_available() else ("prlimit" if shutil.which("prlimit") else "none")


def wrap(argv, env, memory_mb):
    """(argv, env) of the command inside its quota."""
    if not memory_mb:
        return list(argv), env
    if scopes_available():
        # OOMPolicy=continue: the kernel stops the one process that asked for too much (a compiler, a test run),
        # and the agent sees a failed command, as it would on a machine of that size. The default would stop everything.
        cmd = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "-p", f"MemoryMax={int(memory_mb)}M", "-p", "MemorySwapMax=0", "-p", "OOMPolicy=continue", "--"]
        return cmd + list(argv), {**env, "XDG_RUNTIME_DIR": runtime_dir()}
    if shutil.which("prlimit"):
        return ["prlimit", f"--as={int(memory_mb) * 1024 * 1024}", "--"] + list(argv), env
    return list(argv), env


class Meter:
    """Reads what a process's scope has used. `pid` is the process `wrap` started."""

    def __init__(self, pid):
        self.dir = None
        self.last = {}
        if not scopes_available():
            return
        try:
            own = open("/proc/self/cgroup").read()
            for line in open(f"/proc/{pid}/cgroup"):
                path = line.strip().split(":", 2)[2]
                # Its own scope, not one the harness itself was started in.
                if path.endswith(".scope") and line not in own.splitlines(keepends=True):
                    self.dir = CGROUP / path.lstrip("/")
        except (OSError, IndexError):
            pass

    def _number(self, file, key=None):
        try:
            text = (self.dir / file).read_text()
        except OSError:
            return None
        if key is None:
            return int(text.strip()) if text.strip().isdigit() else None
        for line in text.splitlines():
            name, _, value = line.partition(" ")
            if name == key:
                return int(value)
        return None

    def cpu_seconds(self):
        if self.dir is None:
            return None
        usec = self._number("cpu.stat", "usage_usec")
        if usec is not None:
            self.last["cpu_seconds"] = round(usec / 1e6, 1)
        return self.last.get("cpu_seconds")

    def read(self):
        """What has been used so far (the scope disappears with its last process: read before stopping it)."""
        if self.dir is None:
            return dict(self.last)
        self.cpu_seconds()
        peak = self._number("memory.peak")
        if peak is not None:
            self.last["memory_peak_mb"] = round(peak / 1024 / 1024)
        kills = self._number("memory.events", "oom_kill")
        if kills is not None:
            self.last["stopped_for_memory"] = kills
        return dict(self.last)
