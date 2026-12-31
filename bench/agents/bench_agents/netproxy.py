"""The only way out of an agent's sandbox: an allow-list proxy.

An agent runs in a network namespace of its own, with a loopback interface and nothing else. The
harness listens on a Unix socket that is mounted into the sandbox; inside, `relay.py` listens on
127.0.0.1 and passes every connection to that socket, and the agent's tool is given it as
HTTPS_PROXY. This side answers `CONNECT host:port` for the hosts the runner names (its model's API)
and refuses everything else, and counts both. So a tool can reach its model and nothing else, and
`localhost` inside the sandbox belongs to that one attempt.
"""

import os
import select
import socket
import threading

RELAY_PORT = 3128

# Runs inside the sandbox (python3, standard library): 127.0.0.1:PORT -> the Unix socket.
RELAY = r'''
import os, select, signal, socket, subprocess, sys, threading

sock_path, port = sys.argv[1], int(sys.argv[2])
cmd = sys.argv[4:]  # after "--"

def pump(a, b):
    try:
        while True:
            r, _, _ = select.select([a, b], [], [])
            for s in r:
                data = s.recv(65536)
                if not data:
                    return
                (b if s is a else a).sendall(data)
    except OSError:
        pass
    finally:
        a.close(); b.close()

def serve(listener):
    while True:
        c, _ = listener.accept()
        u = socket.socket(socket.AF_UNIX)
        try:
            u.connect(sock_path)
        except OSError:
            c.close(); continue
        threading.Thread(target=pump, args=(c, u), daemon=True).start()

listener = socket.socket()
listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
listener.bind(("127.0.0.1", port))
listener.listen(64)
threading.Thread(target=serve, args=(listener,), daemon=True).start()
child = subprocess.Popen(cmd)
for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
    signal.signal(s, lambda n, f: child.send_signal(n))
sys.exit(child.wait())
'''


def host_allowed(host, allow):
    host = host.lower().rstrip(".")
    return any(host == a or host.endswith("." + a) for a in allow)


class Proxy:
    """Listens on a Unix socket; answers CONNECT for allowed hosts only. One per attempt."""

    def __init__(self, sock_path, allow):
        self.path, self.allow = str(sock_path), [a.lower() for a in allow]
        self.allowed, self.denied = {}, {}
        self.lock = threading.Lock()
        if os.path.exists(self.path):
            os.unlink(self.path)
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(self.path)
        self.listener.listen(64)
        self.closed = False
        threading.Thread(target=self._serve, daemon=True).start()

    def _serve(self):
        while not self.closed:
            try:
                c, _ = self.listener.accept()
            except OSError:
                return
            threading.Thread(target=self._handle, args=(c,), daemon=True).start()

    def _count(self, table, target):
        with self.lock:
            table[target] = table.get(target, 0) + 1

    def _handle(self, c):
        up = None
        try:
            c.settimeout(30)
            head = b""
            while b"\r\n\r\n" not in head and len(head) < 65536:
                chunk = c.recv(4096)
                if not chunk:
                    return
                head += chunk
            line = head.split(b"\r\n", 1)[0].decode("latin-1")
            parts = line.split()
            if len(parts) < 2:
                return
            method, target = parts[0].upper(), parts[1]
            if method != "CONNECT":
                # A plain-HTTP request through the proxy: never needed to reach a model API.
                self._count(self.denied, target.split("/")[2] if "://" in target else target)
                c.sendall(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                return
            host, _, port = target.rpartition(":")
            if not host_allowed(host, self.allow) or port != "443":
                self._count(self.denied, target)
                c.sendall(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                return
            up = socket.create_connection((host, 443), timeout=30)
            self._count(self.allowed, target)
            c.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
            rest = head.split(b"\r\n\r\n", 1)[1]
            if rest:
                up.sendall(rest)
            c.settimeout(None)
            up.settimeout(None)
            while True:
                r, _, _ = select.select([c, up], [], [])
                for s in r:
                    data = s.recv(65536)
                    if not data:
                        return
                    (up if s is c else c).sendall(data)
        except OSError:
            pass
        finally:
            c.close()
            if up:
                up.close()

    def close(self):
        self.closed = True
        try:
            self.listener.close()
            os.unlink(self.path)
        except OSError:
            pass
        with self.lock:
            return {"allowed": dict(self.allowed), "denied": dict(self.denied)}
