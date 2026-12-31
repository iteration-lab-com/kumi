#!/usr/bin/env python3
"""Load-test an Kumi server binary: throughput and latency with keep-alive, memory, idle
connections, live pages, slow clients, the connection limit and timeouts.

Needs Python 3 and `wrk` (Linux). Starts the server itself on a fresh, seeded database for
every scenario, stops it by process id, and writes one JSON file with everything it measured.

Two rules are built in, because a load test on a shared machine hurts everyone on it and is
itself spoiled by whatever else runs:

- One at a time. The whole run holds an exclusive lock on /tmp/kumi-bench.lock and waits
  for it if another benchmark has it. Run anything else that measures performance on the same
  machine under the same lock: `flock /tmp/kumi-bench.lock <command>`.
- A cap on what it takes. The server is pinned to --server-cpus logical CPUs and wrk to
  --wrk-cpus others (6 and 2 of 12 by default: two thirds of the machine, whole cores, never a
  core shared between the two). The 1,024-connection points and the idle-connection scenario
  are kept short.

usage:
  kumi build --release --dir examples/invoicing
  python3 bench/load/run.py --bin examples/invoicing/.kumi/release/invoicing --out /tmp/run.json
  python3 bench/load/run.py --app scale --bin <scale app>/.kumi/release/scale --out /tmp/scale.json
  python3 bench/load/report.py /tmp/before.json /tmp/after.json     # a side-by-side table

options:
  --app invoicing|scale   which app the binary is (default invoicing)
  --only a,b,c            scenarios: http, churn, idle, live, slow, limit, timeouts (default: all)
  --conns 1,64,256,1024   connection counts for the http scenario
  --endpoints a,b         only these endpoints of the http scenario (static, page_json, page_html, write)
  --limit N               the server's connection limit, for the limit scenario (default 2048)
  --seconds N             length of one wrk run (default 6); --repeat N runs per point (default 3)
  --port N                port to listen on (default 18540)
  --server-cpus N         logical CPUs the server may use (default: half the machine)
  --wrk-cpus N            logical CPUs wrk may use (default: a sixth of the machine, at least 1)
  --env K=V               extra environment for the server (repeatable)
  --db-dir PATH           where the database goes; /dev/shm takes the disk out of the measurement
"""
import argparse, fcntl, json, os, random, re, select, shutil, signal, socket, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
ACTOR = "1:user"
TICK = os.sysconf("SC_CLK_TCK")
PAGE = os.sysconf("SC_PAGE_SIZE")


# ---------------------------------------------------------------- the machine and the server

def cpu_total():
    """Jiffies the whole machine spent busy, and the number of CPUs."""
    with open("/proc/stat") as f:
        v = [int(x) for x in f.readline().split()[1:]]
    return sum(v) - v[3] - v[4]


def proc_cpu(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            p = f.read().rsplit(")", 1)[1].split()
        return int(p[11]), int(p[12])  # utime, stime
    except OSError:
        return 0, 0


def proc_mem(pid):
    """(resident MB, threads, open file descriptors)."""
    rss = thr = 0
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    rss = int(line.split()[1]) / 1024
                elif line.startswith("Threads:"):
                    thr = int(line.split()[1])
        fds = len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        return 0, 0, 0
    return round(rss, 1), thr, fds


def machine():
    model = "unknown"
    with open("/proc/cpuinfo") as f:
        for line in f:
            if line.startswith("model name"):
                model = line.split(":", 1)[1].strip()
                break
    with open("/proc/meminfo") as f:
        mem = int(f.readline().split()[1]) // (1024 * 1024)
    return {
        "cpu": model,
        "threads": os.cpu_count(),
        "memory_gb": mem,
        "kernel": os.uname().release,
        "wrk": subprocess.run(["wrk", "--version"], capture_output=True, text=True).stdout.split("\n")[0].strip(),
        "load_average": os.getloadavg(),
    }


def cpu_sets(server_n, wrk_n):
    """Pick CPUs for the server and for wrk: whole cores, both threads of a core on the same side."""
    cores = {}
    for cpu in sorted(os.sched_getaffinity(0)):
        try:
            with open(f"/sys/devices/system/cpu/cpu{cpu}/topology/core_id") as f:
                core = int(f.read())
        except OSError:
            core = cpu
        cores.setdefault(core, []).append(cpu)
    order = [cpu for core in sorted(cores) for cpu in cores[core]]
    server = order[:server_n]
    wrk = order[server_n : server_n + wrk_n] or order[-1:]
    return server, wrk


def pinned(cpus):
    return lambda: os.sched_setaffinity(0, cpus)


def take_lock():
    """One benchmark at a time on this machine. The lock is held until this process exits."""
    path = "/tmp/kumi-bench.lock"
    fd = os.open(path, os.O_CREAT | os.O_RDWR, 0o666)
    try:
        os.chmod(path, 0o666)
    except OSError:
        pass
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        print("waiting for another benchmark to finish (/tmp/kumi-bench.lock)", flush=True)
        fcntl.flock(fd, fcntl.LOCK_EX)
    return fd


class Sampler(threading.Thread):
    """Peak memory, threads and descriptors of the server while something runs."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid, self.stop, self.peak = pid, threading.Event(), (0, 0, 0)

    def run(self):
        while not self.stop.is_set():
            m = proc_mem(self.pid)
            self.peak = tuple(max(a, b) for a, b in zip(self.peak, m))
            self.stop.wait(0.05)

    def done(self):
        self.stop.set()
        self.join()
        return self.peak


def seed_invoicing(path, example_seed):
    """The example's seed plus 100 customers and 10,000 draft invoices of three lines for user 1."""
    rnd = random.Random(1)
    out = [open(example_seed).read()]
    out.append("INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES")
    out.append(",\n".join(f"({c}, 1, 'Customer {c}', 'billing{c}@example.com', 1790000000000)" for c in range(4, 104)) + ";")
    inv, lines = [], []
    for i in range(4, 10004):
        total = 0
        for k in range(3):
            q, p = rnd.randint(1, 9), rnd.randint(100, 20000)
            total += q * p
            lines.append(f"({i}, 'Item {k + 1} of invoice {i}', {q}, {p})")
        inv.append(f"({i}, 1, {rnd.randint(4, 103)}, 'draft', {total}, 1790000000000)")
    out.append("INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES\n" + ",\n".join(inv) + ";")
    out.append("INSERT INTO lines (invoice_id, description, quantity, unit_price) VALUES\n" + ",\n".join(lines) + ";")
    with open(path, "w") as f:
        f.write("\n".join(out))


SCALE_TABLES = ["invoices", "contracts", "customers", "products", "orders", "payments", "refunds", "subscriptions", "plans", "credits"]


def seed_scale(path):
    """2,000 rows per table for user 1, so writes spread out and no row's ledger grows long."""
    with open(path, "w") as f:
        for t in SCALE_TABLES:
            rows = ",".join(f"({i}, 1, 100, 'x')" for i in range(1, 2001))
            f.write(f"INSERT INTO {t} (id, owner_id, amount, note) VALUES {rows};\n")


class Server:
    def __init__(self, args, extra_env=None):
        self.args = args
        self.dir = tempfile.mkdtemp(prefix="kumi-load-", dir=args.db_dir)
        seed = os.path.join(self.dir, "seed.sql")
        if args.app == "invoicing":
            seed_invoicing(seed, args.example_seed)
        else:
            seed_scale(seed)
        env = dict(os.environ, KUMI_DEV="1", KUMI_ADDR=f"127.0.0.1:{args.port}", KUMI_DB=os.path.join(self.dir, "app.db"), KUMI_SEED=seed)
        # Every live page here is opened by one actor from one address.
        env["KUMI_MAX_LIVE_PER_CALLER"] = "off"
        for kv in args.env:
            k, v = kv.split("=", 1)
            env[k] = v
        env.update(extra_env or {})
        self.log = open(os.path.join(self.dir, "server.log"), "w+")
        self.proc = subprocess.Popen([args.bin], env=env, stdout=self.log, stderr=subprocess.STDOUT, preexec_fn=pinned(args.server_set))
        self.pid = self.proc.pid
        deadline = time.time() + 30
        while True:
            try:
                socket.create_connection(("127.0.0.1", args.port), timeout=0.2).close()
                break
            except OSError:
                if self.proc.poll() is not None or time.time() > deadline:
                    self.log.seek(0)
                    sys.exit(f"the server did not start: {self.log.read()}")
                time.sleep(0.02)
        time.sleep(0.3)

    def log_text(self):
        self.log.flush()
        self.log.seek(0)
        return self.log.read()

    def stop(self):
        self.proc.send_signal(signal.SIGTERM)
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.log.close()
        shutil.rmtree(self.dir, ignore_errors=True)


# ---------------------------------------------------------------- wrk

def endpoints(app):
    if app == "invoicing":
        return {
            "static": {"lua": "static"},
            "page_json": {"lua": "page", "env": {"ACCEPT": "application/json"}},
            "page_html": {"lua": "page", "env": {"ACCEPT": "text/html"}},
            "write": {"lua": "write"},
        }
    return {"not_found": {"lua": "static", "env": {"TARGET": "/nope"}}, "write": {"lua": "scale_write"}}


def wrk(args, conns, lua, env, seconds):
    threads = max(1, min(len(args.wrk_set), conns))
    cmd = ["wrk", "-t", str(threads), "-c", str(conns), "-d", f"{seconds}s", "--timeout", "10s", "-s", os.path.join(HERE, f"{lua}.lua"), f"http://127.0.0.1:{args.port}"]
    return subprocess.Popen(cmd, env=dict(os.environ, **env), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, preexec_fn=pinned(args.wrk_set))


def wrk_point(args, srv, conns, ep):
    """`repeat` runs after one warm-up; the reported run is the one with the median p99.
    Points with 1,000 connections or more are kept short: a 1 s warm-up and two 3 s runs."""
    env = dict(ep.get("env", {}), ACTOR=ACTOR)
    heavy = conns >= 1000
    seconds, repeat = (min(3, args.seconds), min(2, args.repeat)) if heavy else (args.seconds, args.repeat)
    wrk(args, conns, ep["lua"], env, 1 if heavy else 2).communicate()
    runs = []
    for _ in range(repeat):
        busy0, (u0, s0), t0 = cpu_total(), proc_cpu(srv.pid), time.time()
        sampler = Sampler(srv.pid)
        sampler.start()
        p = wrk(args, conns, ep["lua"], env, seconds)
        w0 = proc_cpu(p.pid)
        out = ""
        while p.poll() is None:
            w1 = proc_cpu(p.pid) if proc_cpu(p.pid) != (0, 0) else w0
            w0 = max(w0, w1)
            time.sleep(0.05)
        out = p.stdout.read()
        peak = sampler.done()
        busy1, (u1, s1), t1 = cpu_total(), proc_cpu(srv.pid), time.time()
        m = re.search(r"^RESULT (.*)$", out, re.M)
        if not m:
            sys.exit(f"wrk gave no result:\n{out}")
        r = json.loads(m.group(1))
        n = max(1, r["requests"])
        wall = t1 - t0
        r.update(
            rps=round(r["requests"] / (r["duration_us"] / 1e6)),
            server_cpu_us_per_req=round((u1 - u0 + s1 - s0) / TICK * 1e6 / n, 1),
            server_sys_share=round((s1 - s0) / max(1, u1 - u0 + s1 - s0), 2),
            server_cores=round((u1 - u0 + s1 - s0) / TICK / wall, 2),
            # CPUs busy with something other than the server and wrk while this ran.
            other_cores=round(max(0.0, (busy1 - busy0 - (u1 - u0 + s1 - s0) - sum(w0)) / TICK / wall), 2),
            peak_rss_mb=peak[0],
            peak_threads=peak[1],
            peak_fds=peak[2],
        )
        runs.append(r)
    runs.sort(key=lambda r: r["p99_us"])
    best = dict(runs[len(runs) // 2])
    best["rps_runs"] = sorted(r["rps"] for r in runs)
    best["p99_runs_us"] = [r["p99_us"] for r in runs]
    best["max_us"] = max(r["max_us"] for r in runs)
    for k in ("non_2xx", "err_connect", "err_read", "err_write", "err_timeout"):
        best[k] = sum(r[k] for r in runs)
    best["requests_all_runs"] = sum(r["requests"] for r in runs)
    best["seconds"], best["repeat"] = seconds, repeat
    return best


def scenario_http(args, out):
    res = {}
    for name, ep in endpoints(args.app).items():
        if args.endpoints and name not in args.endpoints.split(","):
            continue
        res[name] = {}
        srv = None
        for conns in args.conns:
            # Writes start every point on a fresh database, so no point inherits a bigger one.
            if srv is None or name == "write":
                if srv:
                    srv.stop()
                srv = Server(args)
                before = proc_mem(srv.pid)
            r = wrk_point(args, srv, conns, ep)
            r["before_rss_mb"], r["before_threads"] = before[0], before[1]
            time.sleep(2)
            r["after_rss_mb"], r["after_threads"], _ = proc_mem(srv.pid)
            res[name][str(conns)] = r
            print(
                f"  {name:10} c={conns:<5} {r['rps']:>7} req/s  p50 {r['p50_us'] / 1000:8.2f} ms  p99 {r['p99_us'] / 1000:8.2f} ms  max {r['max_us'] / 1000:8.1f} ms"
                f"  non-2xx {r['non_2xx']}  sockerr {r['err_connect'] + r['err_read'] + r['err_write'] + r['err_timeout']}"
                f"  cpu {r['server_cpu_us_per_req']} us/req  rss {r['before_rss_mb']}/{r['peak_rss_mb']}/{r['after_rss_mb']} MB  thr {r['peak_threads']}  other {r['other_cores']} cores",
                flush=True,
            )
        srv.stop()
    out["http"] = res


def scenario_churn(args, out):
    """A new connection for every request, as a proxy without upstream keep-alive makes them."""
    srv = Server(args)
    ep = {"lua": "static", "env": {"CLOSE": "1"}} if args.app == "invoicing" else {"lua": "static", "env": {"CLOSE": "1", "TARGET": "/nope"}}
    r = wrk_point(args, srv, 64, ep)
    print(f"  churn      c=64    {r['rps']:>7} req/s  p50 {r['p50_us'] / 1000:.2f} ms  p99 {r['p99_us'] / 1000:.2f} ms  max {r['max_us'] / 1000:.1f} ms  sockerr {r['err_connect'] + r['err_read'] + r['err_write'] + r['err_timeout']}", flush=True)
    srv.stop()
    out["churn"] = r


# ---------------------------------------------------------------- raw sockets

def req_bytes(method, path, headers=(), body=b""):
    # A loopback host name: the development header that signs these requests in needs one.
    h = f"{method} {path} HTTP/1.1\r\nhost: localhost\r\n"
    for k, v in headers:
        h += f"{k}: {v}\r\n"
    if body or method == "POST":
        h += f"content-length: {len(body)}\r\n"
    return h.encode() + b"\r\n" + body


def read_response(sock, timeout):
    """One response with a Content-Length. Returns (status, body) or (None, why)."""
    sock.settimeout(timeout)
    buf = b""
    try:
        while b"\r\n\r\n" not in buf:
            chunk = sock.recv(65536)
            if not chunk:
                return None, "closed" if not buf else "cut"
            buf += chunk
        head, rest = buf.split(b"\r\n\r\n", 1)
        m = re.search(rb"content-length: (\d+)", head, re.I)
        need = int(m.group(1)) if m else 0
        while len(rest) < need:
            chunk = sock.recv(65536)
            if not chunk:
                return None, "cut"
            rest += chunk
        return int(head.split(b" ", 2)[1]), rest
    except socket.timeout:
        return None, "timeout"
    except OSError:
        return None, "reset"


def one_request(port, method, path, headers=(), body=b"", timeout=3.0):
    """A request on its own connection. Returns (status or reason, seconds)."""
    t = time.time()
    try:
        s = socket.create_connection(("127.0.0.1", port), timeout=timeout)
    except OSError:
        return "connect", time.time() - t
    try:
        s.sendall(req_bytes(method, path, headers, body))
        status, why = read_response(s, timeout)
        return (status if status is not None else why), time.time() - t
    except OSError:
        return "reset", time.time() - t
    finally:
        s.close()


def probe(port, n=30, timeout=3.0):
    """Can a new client still get a page? n requests, each on a new connection."""
    path = "/static/app.css"
    got = [one_request(port, "GET", path, timeout=timeout) for _ in range(n)]
    ok = sorted(t for s, t in got if s in (200, 404))
    kinds = {}
    for s, _ in got:
        kinds[str(s)] = kinds.get(str(s), 0) + 1
    return {"served": len(ok), "of": n, "p50_ms": round(ok[len(ok) // 2] * 1000, 2) if ok else None, "max_ms": round(ok[-1] * 1000, 2) if ok else None, "answers": kinds}


def open_many(port, n, first_request):
    """Open n connections, send one request on each and read the answers. Returns (sockets, answers)."""
    socks, answers = [], {}
    for _ in range(n):
        try:
            s = socket.create_connection(("127.0.0.1", port), timeout=5)
            s.sendall(first_request)
            socks.append(s)
        except OSError:
            answers["connect"] = answers.get("connect", 0) + 1
    for s in socks:
        status, why = read_response(s, 5)
        k = str(status if status is not None else why)
        answers[k] = answers.get(k, 0) + 1
    return socks, answers


def still_open(socks):
    """How many sockets the server has not closed. Anything it sent meanwhile is read and dropped."""
    n = 0
    for s in socks:
        s.setblocking(False)
        try:
            while s.recv(65536) != b"":
                pass
        except BlockingIOError:
            n += 1
        except OSError:
            pass
    return n


def close_all(socks):
    for s in socks:
        try:
            s.close()
        except OSError:
            pass


def scenario_idle(args, out):
    """5,000 clients that each made one request and then sit on the open connection."""
    srv = Server(args)
    before = proc_mem(srv.pid)
    path = "/static/app.css" if args.app == "invoicing" else "/nope"
    socks, answers = open_many(args.port, args.idle, req_bytes("GET", path))
    time.sleep(1)
    held = still_open(socks)
    during = proc_mem(srv.pid)
    busy0, cpu0, t0 = cpu_total(), proc_cpu(srv.pid), time.time()
    p = probe(args.port)
    # What the idle connections cost while nothing happens.
    time.sleep(1)
    cpu1, t1 = proc_cpu(srv.pid), time.time()
    close_all(socks)
    time.sleep(2)
    after = proc_mem(srv.pid)
    r = {
        "clients": args.idle,
        "first_answers": answers,
        "still_open_after_1s": held,
        "new_client": p,
        "rss_mb": {"before": before[0], "during": during[0], "after": after[0]},
        "threads": {"before": before[1], "during": during[1], "after": after[1]},
        "fds_during": during[2],
        "server_cores_while_idle": round((sum(cpu1) - sum(cpu0)) / TICK / (t1 - t0), 3),
    }
    print(f"  idle       {json.dumps(r)}", flush=True)
    srv.stop()
    out["idle"] = r


def sse_open(port, path):
    s = socket.create_connection(("127.0.0.1", port), timeout=5)
    s.sendall(req_bytes("GET", path, [("accept", "text/event-stream"), ("x-kumi-actor", ACTOR)]))
    return s


def pct(values, q):
    if not values:
        return None
    v = sorted(values)
    return round(v[min(len(v) - 1, int(len(v) * q))] * 1000, 2)


def scenario_live(args, out):
    """1,000 open live pages (server-sent events) while writes happen."""
    if args.app != "invoicing":
        return
    n = args.live
    line = json.dumps({"description": "Load line", "quantity": 1, "unit_price": 100}).encode()
    post_headers = [("content-type", "application/json"), ("x-kumi-actor", ACTOR)]
    res = {}

    def run(kind, pages, writes, gap):
        srv = Server(args)
        before = proc_mem(srv.pid)
        socks = [sse_open(args.port, p) for p in pages]
        by_fd = {s.fileno(): i for i, s in enumerate(socks)}
        ep = select.epoll()
        for s in socks:
            s.setblocking(False)
            ep.register(s.fileno(), select.EPOLLIN)
        bufs = [b"" for _ in socks]
        events = [0] * len(socks)
        got_at = [0.0] * len(socks)

        def pump(until):
            while True:
                left = until - time.time()
                if left <= 0:
                    return
                for fd, _ in ep.poll(min(left, 0.05)):
                    i = by_fd[fd]
                    try:
                        data = socks[i].recv(1 << 16)
                    except OSError:
                        data = b""
                    if not data:
                        ep.unregister(fd)
                        continue
                    bufs[i] = (bufs[i] + data)[-64:]
                    c = data.count(b"event: html") + data.count(b"event: patch")
                    if c:
                        events[i] += c
                        got_at[i] = time.time()

        pump(time.time() + 1.0)  # response heads
        opened = proc_mem(srv.pid)
        write_ms, deliver, all_ms, missed = [], [], [], 0
        sampler = Sampler(srv.pid)
        sampler.start()
        cpu0, t0 = proc_cpu(srv.pid), time.time()
        rnd = random.Random(2)
        for _ in range(writes):
            target = rnd.randrange(len(pages)) if kind == "distinct" else 0
            watchers = [target] if kind == "distinct" else list(range(len(pages)))
            seen = [events[i] for i in watchers]
            t = time.time()
            status, took = one_request(args.port, "POST", pages[target] + "/lines", post_headers, line, timeout=10)
            write_ms.append(took)
            if status != 200:
                missed += 1
            deadline = t + 10
            while time.time() < deadline and any(events[i] == seen[k] for k, i in enumerate(watchers)):
                pump(min(deadline, time.time() + 0.005))
            late = [i for k, i in enumerate(watchers) if events[i] == seen[k]]
            missed += len(late)
            done = [got_at[i] - t for i in watchers if i not in late]
            deliver.extend(done)
            if done and not late:
                all_ms.append(max(done))
            pump(time.time() + gap)
        cpu1, t1 = proc_cpu(srv.pid), time.time()
        peak = sampler.done()
        # Half the clients go away. Their threads and subscriptions should follow.
        half = len(socks) // 2
        for s in socks[:half]:
            ep.unregister(s.fileno())
            s.close()
        gone = {}
        t = time.time()
        for at in (2, 10, 25, 45):
            pump(t + at)
            _, threads, fds = proc_mem(srv.pid)
            gone[f"{at}s"] = {"threads": threads, "fds": fds}
        # One more write to a page a remaining client watches still arrives.
        i = len(socks) - 1
        seen, t = events[i], time.time()
        one_request(args.port, "POST", pages[i] + "/lines", post_headers, line, timeout=10)
        while time.time() < t + 5 and events[i] == seen:
            pump(time.time() + 0.01)
        still = events[i] > seen
        close_all(socks[half:])
        time.sleep(3)
        after = proc_mem(srv.pid)
        r = {
            "clients": len(pages),
            "writes": writes,
            "write_ms": {"p50": pct(write_ms, 0.5), "p99": pct(write_ms, 0.99), "max": pct(write_ms, 1)},
            "delivery_ms": {"p50": pct(deliver, 0.5), "p99": pct(deliver, 0.99), "max": pct(deliver, 1)},
            "all_clients_updated_ms": {"p50": pct(all_ms, 0.5), "max": pct(all_ms, 1)},
            "missed": missed,
            "rss_mb": {"before": before[0], "open": opened[0], "peak": peak[0], "after": after[0]},
            "threads": {"before": before[1], "open": opened[1], "peak": peak[1], "after": after[1]},
            "fds_peak": peak[2],
            "fds_open": opened[2],
            "after_half_left": gone,
            "remaining_client_still_updated": still,
            "server_cores_during_writes": round((sum(cpu1) - sum(cpu0)) / TICK / (t1 - t0), 2),
        }
        print(f"  live/{kind:9} {json.dumps(r)}", flush=True)
        srv.stop()
        res[kind] = r

    run("distinct", [f"/invoices/{4 + i}" for i in range(n)], 200, 0.02)
    run("same", ["/invoices/4"] * n, 20, 0.25)
    out["live"] = res


def scenario_slow(args, out):
    """Clients that send their request head one byte at a time."""
    srv = Server(args)
    path = "/static/app.css" if args.app == "invoicing" else "/nope"
    # One client trickles a head that never ends, a byte every 0.25 s, for up to 60 s.
    s = socket.create_connection(("127.0.0.1", args.port))
    s.setblocking(False)
    head = b"GET " + path.encode() + b" HTTP/1.1\r\nhost: bench\r\n" + b"x-slow: 1\r\n" * 100
    t0, verdict, sent = time.time(), "still accepted after 60 s", 0
    for b in head:
        if time.time() - t0 > 60:
            break
        try:
            data = s.recv(4096)
            verdict = f"closed after {time.time() - t0:.1f} s" + (f" with {data.split(b' ')[1].decode()}" if data.startswith(b"HTTP/") else "")
            break
        except BlockingIOError:
            pass
        except OSError:
            verdict = f"reset after {time.time() - t0:.1f} s"
            break
        try:
            s.send(bytes([b]))
            sent += 1
        except OSError:
            verdict = f"reset after {time.time() - t0:.1f} s"
            break
        time.sleep(0.25)
    s.close()
    # 256 slow clients at once, each a byte per second; what do ordinary clients see meanwhile?
    slow = []
    for _ in range(256):
        c = socket.create_connection(("127.0.0.1", args.port))
        c.setblocking(False)
        slow.append(c)
    stop = threading.Event()

    def trickle():
        k = 0
        while not stop.is_set():
            for c in slow:
                try:
                    c.send(head[k % len(head) : k % len(head) + 1])
                except OSError:
                    pass
            k += 1
            stop.wait(1.0)

    th = threading.Thread(target=trickle, daemon=True)
    th.start()
    time.sleep(1)
    during = proc_mem(srv.pid)
    ep = {"lua": "static", "env": {} if args.app == "invoicing" else {"TARGET": "/nope"}}
    r = wrk_point(args, srv, 64, ep)
    stop.set()
    th.join()
    open_after = still_open(slow)
    close_all(slow)
    res = {
        "endless_head_a_byte_every_250ms": verdict,
        "bytes_sent": sent,
        "with_256_slow_clients": {k: r[k] for k in ("rps", "p50_us", "p99_us", "max_us", "non_2xx")},
        "slow_clients_still_open_at_end": open_after,
        "threads_with_slow_clients": during[1],
    }
    print(f"  slow       {json.dumps(res)}", flush=True)
    srv.stop()
    out["slow"] = res


def scenario_limit(args, out):
    """More connections than the server allows: what does the client over the limit see?"""
    srv = Server(args)
    path = "/static/app.css" if args.app == "invoicing" else "/nope"
    limit = args.limit
    # Connections that are busy: each has sent half a request, so none of them is idle.
    busy = []
    for _ in range(limit):
        try:
            c = socket.create_connection(("127.0.0.1", args.port), timeout=5)
            c.sendall(b"POST /x HTTP/1.1\r\nhost: bench\r\ncontent-length: 10\r\n\r\n12345")
            busy.append(c)
        except OSError:
            pass
    time.sleep(1)
    full = proc_mem(srv.pid)
    extra = {}
    t0 = time.time()
    for _ in range(200):
        status, _ = one_request(args.port, "GET", path, timeout=2.0)
        extra[str(status)] = extra.get(str(status), 0) + 1
    took = time.time() - t0
    close_all(busy)
    time.sleep(2)
    again = probe(args.port, 20)
    # The same, but the connections holding the limit are idle keep-alive ones.
    idle, _ = open_many(args.port, limit, req_bytes("GET", path))
    time.sleep(1)
    extra_idle = {}
    for _ in range(200):
        status, _ = one_request(args.port, "GET", path, timeout=2.0)
        extra_idle[str(status)] = extra_idle.get(str(status), 0) + 1
    close_all(idle)
    res = {
        "limit": limit,
        "threads_at_limit": full[1],
        "rss_mb_at_limit": full[0],
        "200_more_clients_while_all_are_busy": extra,
        "seconds_for_those_200": round(took, 2),
        "200_more_clients_while_all_are_idle": extra_idle,
        "after_the_crowd_left": again,
    }
    print(f"  limit      {json.dumps(res)}", flush=True)
    srv.stop()
    out["limit"] = res


def scenario_timeouts(args, out):
    """How long the server keeps a connection that does nothing, at each stage."""
    srv = Server(args)
    path = "/static/app.css" if args.app == "invoicing" else "/nope"

    def until_closed(first, cap=100):
        s = socket.create_connection(("127.0.0.1", args.port))
        t0 = time.time()
        if first:
            s.sendall(first)
        s.settimeout(cap)
        got = b""
        try:
            while True:
                data = s.recv(65536)
                if not data:
                    break
                got += data
        except socket.timeout:
            s.close()
            return f"still open after {cap} s"
        except OSError:
            pass
        took = time.time() - t0
        s.close()
        # A status the server sent on its own, not as the answer to a complete request.
        heads = re.findall(rb"HTTP/1.1 (\d+)", got)
        complete = first.endswith(b"\r\n\r\n")
        tail = f" with {heads[-1].decode()}" if len(heads) > (1 if complete else 0) else ""
        return f"closed after {took:.1f} s{tail}"

    jobs = {
        "connected_sent_nothing": b"",
        "half_a_request_head": b"GET " + path.encode() + b" HTTP/1.1\r\nhost: be",
        "half_a_body": b"POST /x HTTP/1.1\r\nhost: bench\r\ncontent-length: 10\r\n\r\n12345",
        "idle_after_a_request": req_bytes("GET", path),
    }
    res, threads = {}, []
    for k, first in jobs.items():
        t = threading.Thread(target=lambda k=k, first=first: res.__setitem__(k, until_closed(first)))
        t.start()
        threads.append(t)
    for t in threads:
        t.join()
    print(f"  timeouts   {json.dumps(res)}", flush=True)
    srv.stop()
    out["timeouts"] = res


SCENARIOS = {"http": scenario_http, "churn": scenario_churn, "idle": scenario_idle, "live": scenario_live, "slow": scenario_slow, "limit": scenario_limit, "timeouts": scenario_timeouts}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bin", required=True)
    ap.add_argument("--app", default="invoicing", choices=["invoicing", "scale"])
    ap.add_argument("--out", required=True)
    ap.add_argument("--only", default=",".join(SCENARIOS))
    ap.add_argument("--conns", default="1,64,256,1024")
    ap.add_argument("--seconds", type=int, default=6)
    ap.add_argument("--repeat", type=int, default=3)
    ap.add_argument("--port", type=int, default=18540)
    ap.add_argument("--idle", type=int, default=5000)
    ap.add_argument("--live", type=int, default=1000)
    ap.add_argument("--server-cpus", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    ap.add_argument("--wrk-cpus", type=int, default=max(1, (os.cpu_count() or 2) // 6))
    ap.add_argument("--env", action="append", default=[])
    ap.add_argument("--endpoints", default="", help="only these endpoints of the http scenario, e.g. write")
    ap.add_argument("--limit", type=int, default=2048, help="the server's connection limit (KUMI_MAX_CONNECTIONS)")
    ap.add_argument("--db-dir", default=None, help="where the database goes (default: the system temp folder). /dev/shm takes the disk out of the picture")
    ap.add_argument("--example-seed", default=os.path.join(HERE, "../../examples/invoicing/seed.sql"))
    args = ap.parse_args()
    args.bin = os.path.abspath(args.bin)
    args.conns = [int(c) for c in args.conns.split(",")]
    args.server_set, args.wrk_set = cpu_sets(args.server_cpus, args.wrk_cpus)
    lock = take_lock()
    out = {"app": args.app, "binary_bytes": os.path.getsize(args.bin), "started": time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime()), "machine": machine(), "seconds": args.seconds, "repeat": args.repeat, "server_env": args.env, "db_dir": args.db_dir or tempfile.gettempdir(), "server_cpus": args.server_set, "wrk_cpus": args.wrk_set}
    print(f"{args.app}: {out['machine']['cpu']}, {out['machine']['threads']} threads, load average {out['machine']['load_average'][0]:.1f}; server on CPUs {args.server_set}, wrk on CPUs {args.wrk_set}", flush=True)
    for name in args.only.split(","):
        SCENARIOS[name](args, out)
        with open(args.out, "w") as f:
            json.dump(out, f, indent=1)
    out["load_average_at_end"] = os.getloadavg()
    with open(args.out, "w") as f:
        json.dump(out, f, indent=1)
    os.close(lock)


if __name__ == "__main__":
    main()
