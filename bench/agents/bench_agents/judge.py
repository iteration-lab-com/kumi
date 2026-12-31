"""After the agent is gone: build the project, run its own checks, bring the database up to date,
start the app, run the task's hidden checks against it, stop it."""

import os
import socket
import time
import traceback

from . import procs, sandbox
from .checking import T

PING = b"GET %s HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n"


def port_free(port):
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) != 0


class Ports:
    def __init__(self, first=None):
        # Two harness processes on one machine (a --verify beside a run) start from different ports.
        self.next = first or procs.PORTS.start + os.getpid() % len(procs.PORTS)

    def take(self):
        for _ in procs.PORTS:
            port = self.next
            self.next = procs.PORTS.start + (self.next - procs.PORTS.start + 1) % len(procs.PORTS)
            if port_free(port):
                return port
        raise procs.Fail(f"no free port from {procs.PORTS.start} to {procs.PORTS.stop - 1}")


def answers(port, path):
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2) as s:
            s.sendall(PING % path.encode())
            data = b""
            while chunk := s.recv(4096):
                data += chunk
        return data.startswith(b"HTTP/1.1 200")
    except OSError:
        return False


def judge(attempt, task, ports, timeouts=None):
    """Returns the part of an attempt's record that says how the project stands."""
    limits = {"build": 1800, "check": 900, "test": 1800, "migrate": 600, "start": 90, **(timeouts or {})}
    stack, logs = attempt.stack, attempt.logs
    run = attempt.runner()
    attempt.fresh_home()  # whatever the agent left in its home directory plays no part
    out = {"build_ok": False, "own_check_ok": None, "own_tests_ok": None, "migrate_ok": None, "started": False, "checks": [], "seconds": {}}

    ok, out["seconds"]["build"], _ = run.run(["./build.sh"], logs / "build.log", timeout=limits["build"])
    out["build_ok"] = ok
    ok, out["seconds"]["check"], _ = run.run(["./check.sh"], logs / "check.log", timeout=limits["check"])
    out["own_check_ok"] = ok
    ok, out["seconds"]["test"], _ = run.run(["./test.sh"], logs / "test.log", timeout=limits["test"])
    out["own_tests_ok"] = ok
    out["own_green"] = bool(out["build_ok"] and out["own_check_ok"] and out["own_tests_ok"])

    if out["build_ok"]:
        db = attempt.fresh_database()
        inside = f"{sandbox.DB_DIR}/app.db"
        env = {"DB": inside}
        if (attempt.app / "migrate.sh").is_file():
            ok, out["seconds"]["migrate"], _ = run.run(["./migrate.sh"], logs / "migrate.log", timeout=limits["migrate"], db_dir=attempt.db_dir, extra_env=env)
            out["migrate_ok"] = ok
        if out["migrate_ok"] is not False:
            port = ports.take()
            t0 = time.monotonic()
            # A task about requests at the same moment is judged with the stack's all-cores start, where it
            # has one: a race between two processes is the same bug as one between two threads, and a
            # single Ruby or JavaScript process would hide it.
            script = "./run-all-cores.sh" if task.cfg.get("serve") == "all-cores" and (attempt.app / "run-all-cores.sh").is_file() else "./run.sh"
            out["served_with"] = script
            server = run.start([script], logs / "server.log", network="host", db_dir=attempt.db_dir, extra_env={**env, "PORT": str(port)})
            try:
                while not answers(port, stack.app_cfg["ping"]):
                    if server.poll() is not None or time.monotonic() - t0 > limits["start"]:
                        break
                    time.sleep(0.05)
                else:
                    out["started"] = True
                    out["seconds"]["start"] = round(time.monotonic() - t0, 2)
                if out["started"]:
                    t = T(port, db, server_alive=lambda: server.poll() is None)
                    try:
                        task.checks()(t)
                    except Exception as e:  # a bug in a check must not pass for a failed attempt silently
                        t.results.append({"name": "the checks ran to the end", "ok": False, "detail": f"{type(e).__name__}: {e}\n{traceback.format_exc()[-800:]}"})
                    out["checks"] = t.results
            finally:
                procs.stop(server)

    failed = [c["name"] for c in out["checks"] if not c["ok"]]
    out["checks_total"] = len(out["checks"])
    out["checks_failed"] = failed
    out["hidden_ok"] = bool(out["started"] and out["checks"] and not failed)
    if not out["started"]:
        out["checks_failed"] = ["the app builds and starts"]
    return out
