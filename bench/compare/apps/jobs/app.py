"""The jobs-and-mail app (SPEC.md next to this file), as the harness needs to know it.

run.py loads this file and calls `verify`, `after_load`, `check_load` and `measure` with itself
as `h`; report.py reads the constants and calls `report`. See ../../README.md, "Adding an app".

What is here beyond the invoice app's kind of check:

- the mail sink (sink.py), run as a process of its own for the whole run;
- a client that sends requests on a fixed timetable (`Timetable`), for the two latency measures
  and for the kill test;
- the kill test (`kill_round`, `count_kill`, `judge`): what was lost, what ran twice and what was
  left without its job, counted the same way for every implementation and held against what its
  bench.json says its job system promises;
- the schedule test (`measure_schedule`).
"""

import json
import os
import signal
import sqlite3
import statistics
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent

ORDER = 3
TITLE = "Jobs and mail"
SUMMARY = "Requests that queue background work: a sign-up that sends a welcome mail, a report computed by a job, a sweep on a schedule, each with the framework's mainstream job system on the app's own database."
# Loaded with wrk: how fast requests that queue a job are accepted (SPEC.md, "What the harness measures").
ENDPOINTS = [
    ("report", "2. `POST /accounts/:id/reports`"),
]
SEED_ROWS = {"accounts": 1000, "orders": 20000, "reports": 0, "sweeps": 0}
HEADLINE_CHARTS = ("jobs", "done")

HOW_TO_READ = [
    "**The app** is the one in [SPEC.md](../apps/jobs/SPEC.md): a sign-up that queues a welcome mail, a request that queues a report, and a sweep every 5 seconds. Each framework uses the job system its documentation or its community points to, with that system's defaults, and keeps the queue in the app's own SQLite file.",
    "**Requests per second** is how fast requests that store a row and queue a job are answered while the queue is being worked off. **Jobs per second** is how fast the reports of those same runs were finished, from the first one queued to the last one done.",
    "**Request to done** and **sign-up to mail** are measured at a fixed rate, sent on a timetable whether or not earlier requests were answered, and read from the server's own clock: when the row was queued, and when the job marked it done or the mail arrived at the harness's SMTP server. A job system that polls shows its polling interval here.",
    "**Killed in the middle**: the whole process tree gets `SIGKILL` while requests arrive and jobs run, and is started again a second later. Counted afterwards, for every implementation by the same rule: jobs of acknowledged requests that never ran (lost), jobs that ran twice, mails that arrived twice, and rows whose job never existed. A count that contradicts what the job system's documentation promises fails the run; a count it allows is shown as it is.",
]
CAVEATS = [
    "The report job is one small transaction and the mail goes to a server on the same machine that answers at once. Real jobs call other services and take seconds: then the job system's overhead does not matter and only its guarantees do.",
    "One machine and one SQLite file. A queue on its own database server, or workers on other machines, is a different setup with different numbers.",
    "A handful of kills is a small sample. Nothing lost in them does not prove that nothing can be lost: the table says what each documentation promises next to what was seen.",
    "Every job system runs with its defaults: the number of workers, the polling interval, and how long a dead worker's jobs wait before they are found. Each can be tuned, and the notes give the defaults next to the numbers they bound.",
]

SENDER = "welcome@example.com"
T0 = 1_790_000_000_000
CUTOFF = 1_787_408_000_000  # 30 days before T0: the sweep's cut-off
DELIVERIES = ("exactly once", "at least once", "at most once")
MISSED = ("once", "each", "none")
JSON_POST = {"Content-Type": "application/json", "Accept": "application/json"}
ACCEPT = {"Accept": "application/json"}


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def actor(account_id):
    return {"x-kumi-actor": f"{account_id}:user"}


def now_ms():
    return time.time_ns() // 1_000_000


def read_only(db):
    """A connection that cannot write: the harness only looks at a database a server has open."""
    return sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=10)


def percentile(sorted_values, p):
    """Nearest rank: the smallest value that at least p percent of the values do not exceed."""
    if not sorted_values:
        return None
    rank = max(1, -(-len(sorted_values) * p // 100))
    return sorted_values[int(rank) - 1]


def spread(values):
    values = sorted(values)
    return {"p50": percentile(values, 50), "p99": percentile(values, 99), "max": values[-1] if values else None}


# ---------------------------------------------------------------- the mail sink


class Mailbox:
    """The sink process and what it has received so far. One for the whole run of the harness."""

    def __init__(self):
        self.process = self.port = self.path = None
        self.offset = 0
        self.messages = []

    def ensure(self, h, work, ports):
        if self.process is not None and self.process.poll() is None:
            return
        self.port = self.port or ports.take()
        self.path = work / "jobs-sink.jsonl"
        self.path.write_text("")
        self.offset, self.messages = 0, []
        cmd = h.pinned([sys.executable, str(HERE / "sink.py"), str(self.port), str(self.path)], h.PIN["wrk"])
        self.process = h.spawn(cmd, HERE, dict(os.environ), work / "jobs-sink.log", fresh=True)
        deadline = time.monotonic() + 10
        while h.port_free(self.port):
            if self.process.poll() is not None or time.monotonic() > deadline:
                raise h.Fail(f"the mail sink did not start on port {self.port} (see {work / 'jobs-sink.log'})")
            time.sleep(0.02)

    def read(self):
        """Every message received so far, in the order of arrival."""
        if self.path is None:
            return self.messages
        with open(self.path, "rb") as f:
            f.seek(self.offset)
            data = f.read()
        end = data.rfind(b"\n") + 1  # a line still being written is read the next time
        for line in data[:end].splitlines():
            self.messages.append(json.loads(line))
        self.offset += end
        return self.messages

    def mark(self):
        return len(self.read())

    def since(self, mark):
        return self.read()[mark:]

    def cpu(self, h):
        return h.tree_cpu(self.process.pid) if self.process is not None else 0.0


BOX = Mailbox()


def server_env(h, impl, work):
    """Where every server of this app sends its mail. Before the sink exists (it is started by `verify`), a port nothing listens on."""
    return {"SMTP_HOST": "127.0.0.1", "SMTP_PORT": str(BOX.port or h.PORTS.stop - 1)}


def by_account(messages, emails):
    """Messages per account id. A message says whose it is by its X-Account header, and failing that by its recipient.

    `emails` is {account id: email}. Messages for nobody in it are returned under None.
    """
    ids = {email: account for account, email in emails.items()}
    out = {}
    for m in messages:
        account = int(m["x_account"]) if (m.get("x_account") or "").isdigit() and int(m["x_account"]) in emails else None
        if account is None:
            account = ids.get((m["rcpt_to"] or [""])[0].lower())
        out.setdefault(account, []).append(m)
    return out


def mail_problems(m, account, email, name, with_header):
    """What is wrong with one welcome mail, as a list of sentences; empty when it is exactly the SPEC's."""
    want = {
        "envelope sender": (m["mail_from"], SENDER),
        "envelope recipients": (m["rcpt_to"], [email]),
        "subject": (m["subject"], f"Welcome, {name}"),
        "text": (m["body"], f"Hello {name}, your account {account} is ready."),
    }
    if with_header:
        want["X-Account header"] = (m["x_account"], str(account))
    wrong = [f"{what} is {got!r}, expected {expected!r}" for what, (got, expected) in want.items() if got != expected]
    if SENDER not in (m["from"] or ""):
        wrong.append(f"From header is {m['from']!r}, expected {SENDER}")
    if email not in (m["to"] or ""):
        wrong.append(f"To header is {m['to']!r}, expected {email}")
    return wrong


# ---------------------------------------------------------------- what an implementation declares


def promises(h, impl):
    """bench.json's `promises`, checked for shape. See SPEC.md, "Rules for every implementation"."""
    p = impl.cfg.get("promises")
    wrong = []
    if not isinstance(p, dict):
        raise h.Fail(f"{impl.label}: bench.json has no `promises` (SPEC.md says what they are)")
    for job in ("report", "mail"):
        entry = p.get(job) or {}
        if entry.get("delivery") not in DELIVERIES:
            wrong.append(f"promises.{job}.delivery must be one of {', '.join(DELIVERIES)}")
        if not entry.get("source"):
            wrong.append(f"promises.{job}.source is missing: the sentence of the documentation, and where it is")
    if not isinstance((p.get("queueing") or {}).get("atomic"), bool) or not (p.get("queueing") or {}).get("source"):
        wrong.append("promises.queueing needs `atomic` (true or false) and `source`")
    if (p.get("schedule") or {}).get("missed") not in MISSED or not (p.get("schedule") or {}).get("source"):
        wrong.append(f"promises.schedule needs `missed` (one of {', '.join(MISSED)}) and `source`")
    if not isinstance(p.get("recovery_seconds"), (int, float)) or not 0 <= p["recovery_seconds"] <= 840:
        wrong.append("promises.recovery_seconds must be a number of seconds from 0 to 840")
    if wrong:
        raise h.Fail(f"{impl.label}: bench.json: " + "; ".join(wrong))
    return p


def has_header(impl):
    return "mail_header" not in impl.cfg.get("cannot", {})


# ---------------------------------------------------------------- verify


def wait_for(what, seconds, check, step=0.05):
    """Poll until check() gives something true; that value, or None after `seconds`."""
    deadline = time.monotonic() + seconds
    while True:
        got = check()
        if got or time.monotonic() > deadline:
            return got or None
        time.sleep(step)


def verify(h, impl, work, ports):
    """Check the running implementation against SPEC.md, byte for byte where the SPEC gives the bytes,
    and wait for one report, one welcome mail and one sweep to be done.

    Returns the size of a correct response body per loaded endpoint. Raises h.Fail with every difference found.
    """
    promises(h, impl)
    BOX.ensure(h, work, ports)
    mark = BOX.mark()
    db = h.fresh_db(impl, work)
    wrong = []
    request = h.request

    def check(what, got, want):
        if got != want:
            wrong.append(f"{what}: got {str(got)[:300]!r}, expected {str(want)[:300]!r}")

    def error(what, method, path, headers, status, code=None, body=None):
        got_status, ctype, got = request(port, method, path, headers, body)
        check(f"{what}: status", got_status, status)
        if got_status == status:
            try:
                answer = json.loads(got)
            except ValueError:
                answer = None
            if not isinstance(answer, dict) or not isinstance(answer.get("error"), str):
                wrong.append(f"{what}: the error body is not JSON with an `error` field: {got[:200]!r}")
            elif code:
                check(f"{what}: error code", answer["error"], code)

    port = ports.take()
    started_ms = now_ms()
    p, _ = h.start_server(impl, db, port, work)
    con = read_only(db)
    one = lambda sql, *args: con.execute(sql, args).fetchone()
    try:
        # 0. ping
        status, ctype, body = request(port, "GET", "/ping", ACCEPT)
        check("0 ping", (status, body), (200, b'{"ok":true}'))
        check("0 ping: content type", ctype.split(";")[0], "application/json")

        # 1. sign up
        before = now_ms()
        status, ctype, body = request(port, "POST", "/signups", JSON_POST, compact({"email": "  Vera.Verify@Example.COM ", "name": "  Vera Verify  "}))
        after = now_ms()
        check("1 sign up", (status, body), (200, b'{"id":1001}'))
        check("1 content type", ctype.split(";")[0], "application/json")
        row = one("SELECT email, name, created_ms, last_seen_ms, dormant FROM accounts WHERE id = 1001")
        if row is None:
            wrong.append("1 sign up: account 1001 is not in the database")
        else:
            check("1 the stored email and name are trimmed, the email in lower case", row[:2], ("vera.verify@example.com", "Vera Verify"))
            check("1 created_ms and last_seen_ms are the server's clock at the request", before <= row[2] <= after and row[3] == row[2], True)
            check("1 a new account is not dormant", row[4], 0)
        error("1 an email that is taken", "POST", "/signups", JSON_POST, 409, "taken", compact({"email": "VERA.verify@example.com  ", "name": "Another"}))
        good = {"email": "ok@example.com", "name": "Ok"}
        bad_bodies = {
            "a missing name": {"email": "ok@example.com"},
            "a missing email": {"name": "Ok"},
            "a blank name": {**good, "name": "   "},
            "a name of 101 characters": {**good, "name": "x" * 101},
            "a name that is a number": {**good, "name": 5},
            "an email without @": {**good, "email": "ok.example.com"},
            "an email with two @": {**good, "email": "ok@exam@ple.com"},
            "an email with nothing before the @": {**good, "email": "@example.com"},
            "an email with nothing after the @": {**good, "email": "  ok@  "},
            "an email of 201 characters": {**good, "email": "y" * 61 + "@" + "d" * 63 + "." + "d" * 63 + ".example.com"},
            "an email that is a number": {**good, "email": 7},
        }
        for what, bad in bad_bodies.items():
            error(f"1 {what}", "POST", "/signups", JSON_POST, 422, body=compact(bad))
        # 200 characters that every mail library here still takes: a local part of at most 64, labels of at most 62
        # (the address validator of PHP's Symfony Mailer counts the dot into every label after the first: 63 is one too many).
        edge = {"email": "y" * 62 + "@" + "d" * 62 + "." + "d" * 62 + ".example.com", "name": "n" * 100}
        check("1 the longest valid email and name", request(port, "POST", "/signups", JSON_POST, compact(edge))[:1], (200,))
        check("1 the shortest valid email", request(port, "POST", "/signups", JSON_POST, compact({"email": "a@b", "name": "A"}))[:1], (200,))
        check("1 accounts in the database after the rejected requests", one("SELECT COUNT(*) FROM accounts")[0], 1003)

        # 2. ask for a report
        before = now_ms()
        status, ctype, body = request(port, "POST", "/accounts/1/reports", {**JSON_POST, **actor(1)})
        after = now_ms()
        check("2 ask for a report", (status, body), (200, b'{"id":1}'))
        check("2 content type", ctype.split(";")[0], "application/json")
        sizes = {"report": len(body)}
        row = one("SELECT account_id, queued_ms FROM reports WHERE id = 1")
        check("2 the stored report: its account, and queued_ms from the server's clock", row is not None and row[0] == 1 and before <= row[1] <= after, True)
        error("2 another account's report", "POST", "/accounts/2/reports", {**JSON_POST, **actor(1)}, 404, "not_found")
        error("2 an account that does not exist", "POST", "/accounts/999999/reports", {**JSON_POST, **actor(999999)}, 404, "not_found")
        error("2 signed out", "POST", "/accounts/1/reports", JSON_POST, 401, "unauthorized")
        check("2 a report for the new account", request(port, "POST", "/accounts/1001/reports", {**JSON_POST, **actor(1001)})[::2], (200, b'{"id":2}'))
        check("2 reports in the database after the rejected requests", one("SELECT COUNT(*) FROM reports")[0], 2)

        # The two jobs: the report is done, the mail arrives and the account is marked.
        orders, total = sqlite3.connect(work / f"{impl.key}-template.db").execute("SELECT COUNT(*), SUM(amount) FROM orders WHERE account_id = 1").fetchone()
        done = wait_for("the reports are done", 30, lambda: one("SELECT COUNT(*) FROM reports WHERE status = 'done'")[0] == 2)
        if not done:
            wrong.append("the report jobs: reports 1 and 2 were not done within 30 s of being queued")
        else:
            row = one("SELECT status, orders, total, runs, done_ms >= queued_ms, done_ms <= ? FROM reports WHERE id = 1", now_ms())
            check("the report job: status, orders, total, runs, and done_ms from the server's clock", row, ("done", orders, total, 1, 1, 1))
            check("the report job for an account without orders", one("SELECT status, orders, total, runs FROM reports WHERE id = 2"), ("done", 0, 0, 1))

        # 3. the report
        status, ctype, body = request(port, "GET", "/reports/1", {**ACCEPT, **actor(1)})
        if done:
            check("3 a done report", (status, body), (200, compact({"id": 1, "status": "done", "orders": orders, "total": total})))
        check("3 content type", ctype.split(";")[0], "application/json")
        # A queued report can only be seen for sure if no job will ever finish it: the harness stores one itself.
        writer = sqlite3.connect(db, timeout=10)
        writer.execute("INSERT INTO reports (id, account_id, status, queued_ms, runs) VALUES (9001, 3, 'queued', ?, 0)", (now_ms(),))
        writer.commit()
        writer.close()
        check("3 a queued report", request(port, "GET", "/reports/9001", {**ACCEPT, **actor(3)})[::2], (200, b'{"id":9001,"status":"queued","orders":null,"total":null}'))
        error("3 another account's report", "GET", "/reports/1", {**ACCEPT, **actor(2)}, 404, "not_found")
        error("3 a report that does not exist", "GET", "/reports/999999", {**ACCEPT, **actor(1)}, 404, "not_found")
        error("3 signed out", "GET", "/reports/1", ACCEPT, 401, "unauthorized")

        # The welcome mails: one each for the three accounts, exactly as specified.
        people = {1001: ("vera.verify@example.com", "Vera Verify"), 1002: (edge["email"], edge["name"]), 1003: ("a@b", "A")}
        emails = {account: email for account, (email, _) in people.items()}
        arrived = wait_for("the mails arrive", 30, lambda: all(len(by_account(BOX.since(mark), emails).get(a, [])) >= 1 for a in people))
        mails = by_account(BOX.since(mark), emails)
        if not arrived:
            wrong.append(f"the welcome job: {sum(1 for a in people if not mails.get(a))} of 3 welcome mails did not arrive at the sink within 30 s")
        for account, (email, name) in people.items():
            got = mails.get(account, [])
            if len(got) > 1:
                wrong.append(f"the welcome job: {len(got)} mails for account {account}, expected one")
            for problem in mail_problems(got[0], account, email, name, has_header(impl)) if got else []:
                wrong.append(f"the welcome mail of account {account}: {problem}")
        if mails.get(None):
            wrong.append(f"the sink received {len(mails[None])} mails that belong to no account: {mails[None][0]['rcpt_to']}")
        if not wait_for("welcomed is set", 30, lambda: one("SELECT COUNT(*) FROM accounts WHERE id > 1000 AND welcomed = 1")[0] == 3):
            wrong.append("the welcome job: `welcomed` was not set for the three new accounts within 30 s")

        # The sweep: the first one marks the 100 accounts last seen before the cut-off.
        sweep = wait_for("the first sweep", 12, lambda: one("SELECT ran_ms, marked FROM sweeps ORDER BY id LIMIT 1"))
        if not sweep:
            wrong.append("the sweep: no row in `sweeps` within 12 s of the start")
        else:
            check("the sweep: accounts marked by the first run", sweep[1], 100)
            check("the sweep: ran_ms is the server's clock", started_ms <= sweep[0] <= now_ms(), True)
            check("the sweep: dormant accounts", one("SELECT COUNT(*), MIN(id), MAX(id) FROM accounts WHERE dormant = 1"), (100, 1, 100))
            check("the sweep: accounts last seen before the cut-off that are not dormant", one("SELECT COUNT(*) FROM accounts WHERE dormant = 0 AND last_seen_ms < ?", CUTOFF)[0], 0)
    finally:
        con.close()
        h.stop(p)
    con = sqlite3.connect(db)
    check("the journal mode", con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
    own = [name for (name,) in con.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'") if name not in SEED_ROWS]
    listed = impl.cfg.get("own_tables", []) + ["kumi_%"]
    stray = [name for name in own if not con.execute("SELECT " + " OR ".join("? LIKE ? ESCAPE '\\'" for _ in listed), [x for pattern in listed for x in (name, pattern)]).fetchone()[0]]
    if stray:
        wrong.append(f"tables that neither schema.sql nor `own_tables` in bench.json names: {', '.join(stray)}")
    con.close()
    if wrong:
        raise h.Fail(f"{impl.label} does not follow SPEC.md:\n  " + "\n  ".join(wrong))
    return sizes


# ---------------------------------------------------------------- after a wrk run: the queue is worked off

DRAIN_LIMIT = 600  # seconds the harness waits for a queue to empty


def after_load(h, impl, endpoint, db, port, measured, warm, opts):
    """Called while the server still runs, right after wrk stopped: wait for the queue to drain.

    Jobs per second, end to end, by the server's own clock: reports done, over the time from the
    first report queued (in the warm-up) to the last one done.
    """
    con = read_only(db)
    try:
        t0 = time.monotonic()
        backlog = con.execute("SELECT COUNT(*) FROM reports WHERE status != 'done'").fetchone()[0]
        left = backlog
        while left and time.monotonic() - t0 < DRAIN_LIMIT:
            time.sleep(0.05 if time.monotonic() - t0 < 5 else 0.5)
            left = con.execute("SELECT COUNT(*) FROM reports WHERE status != 'done'").fetchone()[0]
        drain = time.monotonic() - t0
        reports, first, last, twice = con.execute("SELECT COUNT(*), MIN(queued_ms), MAX(done_ms), COALESCE(SUM(runs > 1), 0) FROM reports WHERE status = 'done'").fetchone()
    finally:
        con.close()
    if twice:
        raise h.Fail(f"{impl.label} {endpoint}: {twice} reports ran more than once although nothing was stopped")
    seconds = (last - first) / 1000 if reports else 0
    return {
        "reports_done": reports,
        "queued_when_wrk_stopped": backlog,
        "drain_seconds": round(drain, 2),
        "drained": left == 0,
        "seconds_first_queued_to_last_done": round(seconds, 2),
        "jobs_per_second": round(reports / seconds, 1) if seconds > 0 else None,
    }


def check_load(h, impl, endpoint, db, measured, warm, opts):
    """After a load run: one report row per answered request."""
    con = sqlite3.connect(db)
    stored = con.execute("SELECT COUNT(*) FROM reports").fetchone()[0]
    con.close()
    answered = measured["requests"] + warm["requests"]
    # Requests in flight when wrk stops are stored without being counted: at most one per connection and run.
    if not answered <= stored <= answered + 2 * opts.connections:
        raise h.Fail(f"{impl.label} {endpoint}: {answered} requests were answered but {stored} reports are in the database")


# ---------------------------------------------------------------- requests on a fixed timetable


class Timetable:
    """Send request n at n / rate seconds after the start, whether or not earlier ones were answered.

    `requests` is a list of (method, path, headers, body). Up to `connections` requests are in flight
    at once, each connection kept open. `outcomes[n]` is None for a request that was never sent,
    otherwise {"late_ms": how long after its time it was sent, "status": the status or None, "body": bytes}.
    """

    def __init__(self, h, port, requests, rate, connections=64):
        self.h, self.port, self.requests, self.rate = h, port, requests, rate
        self.outcomes = [None] * len(requests)
        self.next = 0
        self.lock = threading.Lock()
        self.halt = threading.Event()
        self.threads = [threading.Thread(target=self.work, daemon=True) for _ in range(min(connections, len(requests)))]
        self.t0 = None

    def start(self):
        self.t0 = time.perf_counter() + 0.05
        for t in self.threads:
            t.start()
        return self

    def stop(self):
        """Send nothing more. Requests in flight end by themselves."""
        self.halt.set()

    def join(self):
        for t in self.threads:
            t.join()
        return self.outcomes

    def work(self):
        import http.client

        if self.h.PIN["wrk"]:
            os.sched_setaffinity(0, self.h.PIN["wrk"])  # this thread only: the client runs where wrk runs
        conn = None
        while not self.halt.is_set():
            with self.lock:
                n = self.next
                self.next += 1
            if n >= len(self.requests):
                break
            due = self.t0 + n / self.rate
            while (wait := due - time.perf_counter()) > 0:
                if self.halt.wait(min(wait, 0.05)):
                    return
            method, path, headers, body = self.requests[n]
            outcome = {"late_ms": round((time.perf_counter() - due) * 1000, 2), "status": None, "body": b""}
            self.outcomes[n] = outcome
            try:
                if conn is None:
                    conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
                conn.request(method, path, body=body, headers=headers)
                r = conn.getresponse()
                answer = r.read()
                outcome["body"], outcome["status"] = answer, r.status  # the status last: an answer counts only when all of it arrived
            except (OSError, http.client.HTTPException):
                if conn is not None:
                    conn.close()
                conn = None
        if conn is not None:
            conn.close()


def report_request(account):
    return ("POST", f"/accounts/{account}/reports", {**JSON_POST, **actor(account)}, None)


def signup_request(tag, n):
    return ("POST", "/signups", JSON_POST, compact({"email": f"{tag}{n}@example.com", "name": f"{tag.capitalize()} {n}"}))


def answered_id(outcome):
    """The id in a 2xx answer, or None for a request that was not acknowledged."""
    if outcome is None or outcome["status"] is None or not 200 <= outcome["status"] < 300:
        return None
    try:
        return int(json.loads(outcome["body"])["id"])
    except (ValueError, KeyError, TypeError):
        return None


class Observed:
    """CPU and memory around one measurement, in the shape `Calm.run` wants."""

    def __init__(self, h, p):
        self.h, self.p = h, p
        self.sampler = h.MemorySampler(p.pid)
        self.sampler.start()
        self.t0, self.all0, self.mine0 = time.perf_counter(), h.machine_cpu(), self.ours()

    def ours(self):
        return self.h.tree_cpu(self.p.pid) + time.process_time() + BOX.cpu(self.h)

    def finish(self):
        elapsed = time.perf_counter() - self.t0
        other = max(self.h.machine_cpu() - self.all0 - (self.ours() - self.mine0), 0) / elapsed
        return {"peak_memory": self.sampler.finish(), "other_cpu_cores": round(other, 2)}


KEPT_UP_MS = 10_000  # a job done later than this after it was queued counts as not keeping up
KEPT_UP_SHARE = 0.99
UNANSWERED_ALLOWED = 0.05  # the share of requests at a fixed rate that may go unanswered before the run is refused as broken
UNANSWERED_DRAIN = 60  # seconds the harness waits for the queue when some requests were never taken
SENT_LATE_MS = 1_000  # a request that waited longer than this for a free connection: the server did not take the rate


def all_cores(impl):
    """The start that uses every core the server is given: run-all-cores.sh where the implementation has one."""
    return "run-all-cores.sh" if (impl.dir / "run-all-cores.sh").exists() else "run.sh"


def measure_latency(h, impl, work, ports, kind, rate, seconds):
    """`kind` "report": request to report done. "mail": sign-up to mail delivered. At `rate` per second for `seconds`,
    with the server in its all-cores start, like the requests per second these are read next to."""
    db = h.fresh_db(impl, work)
    port = ports.take()
    mark = BOX.mark()
    count = rate * seconds
    requests = [report_request(n % 1000 + 1) if kind == "report" else signup_request("load", n) for n in range(count)]
    p, _ = h.start_server(impl, db, port, work, all_cores(impl))
    watch = Observed(h, p)
    con = read_only(db)
    try:
        table = Timetable(h, port, requests, rate).start()
        outcomes = table.join()
        ids = [answered_id(o) for o in outcomes]
        # A request that got no 2xx at the fixed rate is a third way of not keeping it (a server that refuses
        # or drops connections under the load): it is counted and said, and the run goes on. More than one
        # in twenty is taken for a broken implementation and stops the run.
        unanswered = ids.count(None)
        if unanswered > count * UNANSWERED_ALLOWED:
            bad = next(o for o, i in zip(outcomes, ids) if i is None)
            raise h.Fail(f"{impl.label}: at {rate} requests per second, {unanswered} of {count} requests were not answered with a 2xx (the first: {bad})")
        if p.poll() is not None:
            raise h.Fail(f"{impl.label}: the server died at {rate} requests per second")
        sent = time.monotonic()
        if kind == "report":
            left = lambda: con.execute("SELECT COUNT(*) FROM reports WHERE status != 'done'").fetchone()[0]
        else:
            emails = dict(con.execute("SELECT id, email FROM accounts WHERE id > 1000"))
            left = lambda: count - sum(1 for a in emails if by_account(BOX.since(mark), emails).get(a))
        waiting = left()
        while waiting and time.monotonic() - sent < (UNANSWERED_DRAIN if unanswered else DRAIN_LIMIT):
            time.sleep(0.1)
            waiting = left()
        if kind == "report":
            took = [done - queued for done, queued in con.execute("SELECT done_ms, queued_ms FROM reports WHERE status = 'done'")]
            twice = con.execute("SELECT COUNT(*) FROM reports WHERE runs > 1").fetchone()[0]
            if twice:
                raise h.Fail(f"{impl.label}: {twice} reports ran more than once although nothing was stopped")
        else:
            wait_for("welcomed is set", 30, lambda: con.execute("SELECT COUNT(*) FROM accounts WHERE id > 1000 AND welcomed = 0").fetchone()[0] == 0)
            accounts = {a: (email, name, created, welcomed) for a, email, name, created, welcomed in con.execute("SELECT id, email, name, created_ms, welcomed FROM accounts WHERE id > 1000")}
            mails = by_account(BOX.since(mark), emails)
            took, wrong = [], []
            for account, (email, name, created, welcomed) in accounts.items():
                got = mails.get(account, [])
                if len(got) != 1:
                    wrong.append(f"account {account} has {len(got)} mails")
                    continue
                took.append(got[0]["ms"] - created)
                wrong += [f"the mail of account {account}: {x}" for x in mail_problems(got[0], account, email, name, has_header(impl))]
                if not welcomed:
                    wrong.append(f"account {account} got its mail but `welcomed` is still 0")
            if not waiting and wrong:
                raise h.Fail(f"{impl.label}: after {count} sign-ups, {len(wrong)} things are not as SPEC.md says; the first: " + "; ".join(wrong[:3]))
    finally:
        seen = watch.finish()
        con.close()
        h.stop(p)
    in_time = sum(1 for t in took if t <= KEPT_UP_MS)
    latest = max(o["late_ms"] for o in outcomes)
    # Two ways not to keep the rate: the queue falls behind, or the server answers so slowly that all
    # connections are busy and requests go out late (the server's clock does not see that wait).
    behind = "unanswered" if unanswered else "queue" if waiting or in_time < KEPT_UP_SHARE * count else "requests" if latest > SENT_LATE_MS else None
    return {
        "rate": rate,
        "seconds": seconds,
        "script": all_cores(impl),
        "requests": count,
        "done": len(took),
        "kept_up": behind is None,
        "behind": behind,
        "done_within_10s": in_time,
        "unanswered": unanswered,
        "ms": spread(took),
        "latest_send_ms": latest,
        **seen,
    }


# ---------------------------------------------------------------- killed in the middle

KILL_RATE = 500  # requests per second: four reports, then one sign-up
KILL_SECONDS = 5
KILL_OFFSETS = (1.0, 1.5, 2.0, 2.5, 3.0)  # seconds into the round at which the process tree is killed
RESTART_AFTER = 1.0
SETTLE = 10  # seconds past `recovery_seconds` before the counts are taken at the earliest
LAST_CHANCE = 60  # seconds more for work that is still going on then


def kill_tree(h, p):
    """SIGKILL to every process of the server's session, until none is left."""
    deadline = time.monotonic() + 10
    while True:
        pids = h.session_pids(p.pid)
        for pid in pids:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        if p.poll() is not None and not pids:  # poll() also takes the dead leader out of the process table
            break
        if time.monotonic() > deadline:
            raise h.Fail(f"process tree {p.pid} survived SIGKILL")
        time.sleep(0.005)
    h.LIVE.pop(p.pid, None)


def count_kill(reports, accounts, mails, acked_reports, acked_accounts):
    """The kill test's table (SPEC.md, "Killed in the middle") from what is in the database and at the sink.

    reports: {id: (status, runs)}; accounts: {id: email} of the accounts signed up in the round;
    mails: {account id: number of messages}; acked_*: the ids the server answered with a 2xx.
    """
    return {
        "reports": {
            "acknowledged": len(acked_reports),
            "lost": sum(1 for r in acked_reports if reports.get(r, ("missing", 0))[0] != "done"),
            "twice": sum(1 for status, runs in reports.values() if runs > 1),
            "orphaned": sum(1 for r, (status, _) in reports.items() if r not in acked_reports and status != "done"),
        },
        "mails": {
            "acknowledged": len(acked_accounts),
            "lost": sum(1 for a in acked_accounts if not mails.get(a)),
            "twice": sum(1 for a in set(accounts) | set(acked_accounts) if mails.get(a, 0) > 1),
            "orphaned": sum(1 for a in accounts if a not in acked_accounts and not mails.get(a)),
        },
    }


def judge(promised, counts):
    """What in the counts contradicts the promises of bench.json: a list of sentences, empty when nothing does."""
    against = []
    for job, what in (("report", "reports"), ("mail", "mails")):
        delivery, seen = promised[job]["delivery"], counts[what]
        if seen["lost"] and delivery in ("exactly once", "at least once"):
            against.append(f"{seen['lost']} {what} of acknowledged requests were lost, but the promise is {delivery!r}")
        if seen["twice"] and delivery in ("exactly once", "at most once"):
            against.append(f"{seen['twice']} {what} were {'run' if job == 'report' else 'sent'} twice, but the promise is {delivery!r}")
        # A row without its job contradicts atomic queueing. Under "at most once" it does not show that:
        # a job that was running at the kill is lost by design, whether or not its request had been answered,
        # and from outside the two cannot be told apart.
        if seen["orphaned"] and promised["queueing"]["atomic"] and delivery != "at most once":
            against.append(f"{seen['orphaned']} rows of requests that were not acknowledged never got their {job}, but queueing is promised to be atomic")
    return against


def kill_round(h, impl, work, ports, offset, tag, promised):
    db = h.fresh_db(impl, work)
    mark = BOX.mark()
    requests = [signup_request(tag, n) if n % 5 == 4 else report_request(n % 1000 + 1) for n in range(KILL_RATE * KILL_SECONDS)]
    port = ports.take()
    p, _ = h.start_server(impl, db, port, work)
    table = None
    try:
        table = Timetable(h, port, requests, KILL_RATE).start()
        time.sleep(max(0.0, table.t0 + offset - time.perf_counter()))
        kill_tree(h, p)
        killed = time.monotonic()
        table.stop()
        outcomes = table.join()
    finally:
        if table is not None:
            table.stop()
        if p.pid in h.LIVE:
            h.stop(p)
    acked_reports = {i for n, o in enumerate(outcomes) if n % 5 != 4 and (i := answered_id(o)) is not None}
    acked_accounts = {i for n, o in enumerate(outcomes) if n % 5 == 4 and (i := answered_id(o)) is not None}
    time.sleep(max(0.0, RESTART_AFTER - (time.monotonic() - killed)))
    restart_ms = now_ms()
    p, start_seconds = h.start_server(impl, db, ports.take(), work)
    con = read_only(db)
    try:
        t0 = time.monotonic()
        earliest = promised["recovery_seconds"] + SETTLE
        while True:
            accounts = dict(con.execute("SELECT id, email FROM accounts WHERE id > 1000"))
            mails = {a: len(ms) for a, ms in by_account(BOX.since(mark), accounts).items()}
            open_reports = con.execute("SELECT COUNT(*) FROM reports WHERE status != 'done'").fetchone()[0]
            settled = open_reports == 0 and all(mails.get(a) for a in accounts)
            waited = time.monotonic() - t0
            if (waited >= earliest and settled) or waited >= earliest + LAST_CHANCE:
                break
            if p.poll() is not None:
                raise h.Fail(f"{impl.label}: the server died after it was started again on the database of a killed one")
            time.sleep(0.2)
        reports = {r: (status, runs) for r, status, runs in con.execute("SELECT id, status, runs FROM reports")}
        last_report = con.execute(f"SELECT MAX(done_ms) FROM reports WHERE id IN ({','.join(map(str, acked_reports)) or 'NULL'})").fetchone()[0]
        all_mails = by_account(BOX.since(mark), accounts)
        last_mail = max((m["ms"] for a in acked_accounts for m in all_mails.get(a, [])[:1]), default=None)
    finally:
        con.close()
        h.stop(p)
    counts = count_kill(reports, accounts, mails, acked_reports, acked_accounts)
    last = max([t for t in (last_report, last_mail) if t is not None], default=restart_ms)
    return {
        "killed_after_seconds": offset,
        "requests_sent": sum(1 for o in outcomes if o is not None),
        **counts,
        "strays": len(all_mails.get(None, [])),
        "restart_to_first_answer_ms": round(start_seconds * 1000),
        "restart_to_last_acknowledged_job_done_ms": max(0, last - restart_ms),
        "seconds_waited": round(waited, 1),
        "settled": settled,
        "against_the_promises": judge(promised, counts),
    }


def measure_kill(h, impl, work, ports, offsets, promised, calm):
    rounds = []
    for n, offset in enumerate(offsets):
        calm.wait()
        h.say(f"  {impl.id}: killed {offset} s into round {n + 1} of {len(offsets)}, then {promised['recovery_seconds'] + SETTLE} s or more for what it left behind")
        rounds.append(kill_round(h, impl, work, ports, offset, f"kill{n}x", promised))
        r = rounds[-1]
        h.say(f"    reports {r['reports']}  mails {r['mails']}  back after {r['restart_to_last_acknowledged_job_done_ms']} ms")
    total = {what: {k: sum(r[what][k] for r in rounds) for k in ("acknowledged", "lost", "twice", "orphaned")} for what in ("reports", "mails")}
    against = [f"round {n + 1}: {x}" for n, r in enumerate(rounds) for x in r["against_the_promises"]]
    out = {"rounds": rounds, "total": total, "recovery_ms": max(r["restart_to_last_acknowledged_job_done_ms"] for r in rounds), "against_the_promises": against}
    if against:
        raise h.Fail(f"{impl.label}: the kill test contradicts what bench.json says its job system promises:\n  " + "\n  ".join(against) + f"\n  counted: {json.dumps(total)}")
    return out


# ---------------------------------------------------------------- the schedule

PERIOD = 5.0
FIRST_LAUNCH_PHASE = 0.5  # the first start is this long after a 5 s mark of the clock ...
LAUNCH_PHASE = 3.0  # ... and the kill and the second start this long after one: a sweep that was due before the kill has run by then (the slowest poll here is 2 s)
DOWN = 10.0  # seconds the server is down: exactly two sweep times pass
AFTER_MS = 21_500  # sweeps are counted for this long after the second start: four are due in that time
DUE_AFTER = 4


def sleep_until_phase(phase):
    time.sleep((phase - time.time() % PERIOD) % PERIOD)


def made_up(sweeps_after_restart):
    """How many of the two missed sweep times were made up, from the number of sweeps in AFTER_MS after the restart.

    In 21.5 s that begin 3 s after a 5 s mark, exactly four sweeps are due, whether a scheduler counts
    from the clock (2, 7, 12 and 17 s in), from its new start (5, 10, 15 and 20 s after it, for a start-up
    of under 1.5 s), or goes on from its first start, which was 2.5 s earlier in the period (2.5, 7.5,
    12.5 and 17.5 s after its start-up time). A sweep that is late is still inside; none is early.
    Every sweep beyond four is a missed time made up; fewer than four (a slow start) counts as none.
    """
    return max(0, min(2, sweeps_after_restart - DUE_AFTER))


def measure_schedule(h, impl, work, ports, seconds):
    """Idle for `seconds`: every sweep there, none doubled. Then killed and started again 10 s later: what ran for the two missed times."""
    db = h.fresh_db(impl, work)
    sleep_until_phase(FIRST_LAUNCH_PHASE)
    p, _ = h.start_server(impl, db, ports.take(), work)
    up_ms = now_ms()
    try:
        time.sleep(seconds)
        con = read_only(db)
        sweeps = con.execute("SELECT ran_ms, marked FROM sweeps WHERE ran_ms <= ? ORDER BY id", (up_ms + seconds * 1000,)).fetchall()
        con.close()
        sleep_until_phase(LAUNCH_PHASE)
        kill_tree(h, p)
    finally:
        if p.pid in h.LIVE:
            h.stop(p)
    times = [t for t, _ in sweeps]
    expected = int(seconds // PERIOD)
    wrong = []
    if len(sweeps) not in (expected, expected + 1):
        wrong.append(f"{len(sweeps)} sweeps in {seconds} s, expected {expected} or {expected + 1}")
    if sweeps and (sweeps[0][1] != 100 or any(marked for _, marked in sweeps[1:])):
        wrong.append(f"the first sweep must mark 100 accounts and the others none, got {[m for _, m in sweeps]}")
    if wrong:
        raise h.Fail(f"{impl.label}: the schedule: " + "; ".join(wrong))
    gaps = [b - a for a, b in zip(times, times[1:])]
    time.sleep(DOWN - 0.01)
    launch_ms = now_ms()
    p, _ = h.start_server(impl, db, ports.take(), work)
    try:
        time.sleep(max(0.0, (launch_ms + AFTER_MS + 500 - now_ms()) / 1000))
        con = read_only(db)
        after = [t for (t,) in con.execute("SELECT ran_ms FROM sweeps WHERE ran_ms >= ? AND ran_ms < ? ORDER BY id", (launch_ms, launch_ms + AFTER_MS))]
        con.close()
    finally:
        h.stop(p)
    return {
        "seconds": seconds,
        "sweeps": len(sweeps),
        "first_sweep_after_start_ms": times[0] - up_ms if times else None,
        "largest_gap_ms": max(gaps) if gaps else None,
        "late_ms": max(gaps) - int(PERIOD * 1000) if gaps else None,
        "sweeps_after_restart": len(after),
        "sweeps_after_restart_ms": [t - launch_ms for t in after],
        "made_up": made_up(len(after)),
        "missed_times": 2,
    }


# ---------------------------------------------------------------- measure


def measure(h, app, impls, results, ctx):
    """The app's own measures (SPEC.md, "What the harness measures"), one implementation after the other."""
    work, ports, opts, calm = ctx["work"], ctx["ports"], ctx["opts"], ctx["calm"]
    quick = getattr(opts, "quick", False)
    seconds = 5 if quick else 20
    BOX.ensure(h, work, ports)
    for impl in impls:
        promised = promises(h, impl)
        out = {"promises": promised, "cannot": impl.cfg.get("cannot", {})}
        for kind, rate, key in (("report", 200, "request_to_done"), ("mail", 100, "signup_to_mail")):
            h.say(f"  {impl.id}: {rate} {'reports' if kind == 'report' else 'sign-ups'} per second for {seconds} s")
            out[key] = calm.run(f"{impl.label} {key}", lambda: measure_latency(h, impl, work, ports, kind, rate, seconds))
            r = out[key]
            h.say(f"    {'kept up' if r['kept_up'] else 'DID NOT KEEP UP (' + r['behind'] + ')'}: p50 {r['ms']['p50']} ms  p99 {r['ms']['p99']} ms  max {r['ms']['max']} ms  ({r['done']} of {r['requests']} done)")
        calm.wait()
        window = 22 if quick else 62
        h.say(f"  {impl.id}: the schedule, {window} s idle, then killed, started again after {DOWN:.0f} s and watched for {AFTER_MS / 1000:g} s")
        out["schedule"] = measure_schedule(h, impl, work, ports, window)
        h.say(f"    {out['schedule']['sweeps']} sweeps, the latest {out['schedule']['late_ms']} ms late; {out['schedule']['made_up']} of 2 missed times made up")
        out["kill"] = measure_kill(h, impl, work, ports, KILL_OFFSETS[:1] if quick else KILL_OFFSETS, promised, calm)
        results[impl.id]["jobs"] = out


# ---------------------------------------------------------------- the report

MB = 1024 * 1024


def report(app, ids, metric, chart):
    """Tables and charts for the measures above. See ../../README.md, "Adding an app"."""
    impls = app["implementations"]
    names = [impls[i]["name"] for i in ids]
    L = []
    table = lambda header, rows: "\n".join(["| " + " | ".join(header) + " |", "|" + "---|" * len(header)] + ["| " + " | ".join(r) + " |" for r in rows])
    bold = lambda values, texts, higher: [f"**{t}**" if v is not None and len([x for x in values if x is not None]) > 1 and v == (max if higher else min)(x for x in values if x is not None) else t for v, t in zip(values, texts)]

    # Jobs per second, from the wrk runs (after_load).
    def drains(i):
        load = impls[i].get("load") or {}
        setup = "all cores" if "all cores" in load else "default"
        runs = [r.get("app") for r in (load.get(setup, {}).get("report") or {}).get("runs", [])]
        return [r for r in runs if r], setup

    if all(drains(i)[0] for i in ids):
        chart("jobs", "Jobs per second, end to end", "Higher is better. The reports of the wrk runs: how many were done, over the time from the first one queued to the last one done, by the server's clock. Median of the runs, the thin line from the lowest to the highest.", "jobs/s")
        L.append("### Jobs per second\n")
        L.append("@@chart jobs@@")
        runs = {i: drains(i)[0] for i in ids}
        L.append(f"The same runs as the requests per second above (each framework on all the cores it was given): `wrk` queues reports as fast as the server answers, and the harness then waits until the last one is done (at most {DRAIN_LIMIT // 60} minutes). Median of {len(runs[ids[0]])} runs.\n")
        med = lambda i, key: statistics.median(r[key] for r in runs[i] if r[key] is not None) if any(r[key] is not None for r in runs[i]) else None
        jps = [med(i, "jobs_per_second") if all(r["drained"] for r in runs[i]) else None for i in ids]
        each = [[r["jobs_per_second"] for r in runs[i] if r["jobs_per_second"] is not None] for i in ids]
        texts = [f"{v:,.0f}" if v is not None else f"not done after {DRAIN_LIMIT // 60} min" for v in jps]
        metric("jobs per second, end to end", jps, True, "jobs per second", texts, headline=True, unit="jobs/s", chart_key="jobs", low=[min(e) if v is not None and e else None for v, e in zip(jps, each)], high=[max(e) if v is not None and e else None for v, e in zip(jps, each)])
        backlog = [med(i, "queued_when_wrk_stopped") for i in ids]
        drain = [med(i, "drain_seconds") for i in ids]
        L.append(
            table(
                [""] + names,
                [
                    ["Jobs per second, end to end"] + bold(jps, texts, True),
                    ["Reports still queued when `wrk` stopped"] + [f"{v:,.0f}" for v in backlog],
                    ["Seconds until the queue was empty"] + [f"{v:.1f}" for v in drain],
                ],
            )
            + "\n"
        )

    if not all("jobs" in impls[i] for i in ids):
        return L
    jobs = [impls[i]["jobs"] for i in ids]

    # Latency at a fixed rate.
    chart("done", "From the request to the job done, at a fixed rate", "Lower is better. Milliseconds by the server's clock, from the row being queued to the report marked done, and from the account being created to its mail arriving at the harness's SMTP server.", "ms")
    L.append("### From the request to the job done\n")
    L.append("@@chart done@@")
    first = jobs[0]["request_to_done"]
    L.append(
        f"Every framework on all the cores it is given, as in the all-cores table above. Requests on a fixed timetable, sent whether or not earlier ones were answered: {first['rate']} reports per second for {first['seconds']} s, then {jobs[0]['signup_to_mail']['rate']} sign-ups per second for {jobs[0]['signup_to_mail']['seconds']} s. "
        f"Per job, by the server's clock: p50 / p99 / highest, in milliseconds. \"Did not keep up\" stands for a run in which more than 1% of the jobs were not done within 10 s of being queued, in which the server answered so slowly that a request had to wait more than a second for one of the client's 64 connections, or in which a request got no 2xx answer at all (up to one in twenty; beyond that the run is refused).\n"
    )
    rows = []
    for key, label, short in (("request_to_done", "Request to report done", "request to report done"), ("signup_to_mail", "Sign-up to mail delivered", "sign-up to mail delivered")):
        r = [j[key] for j in jobs]
        kept = [x["kept_up"] for x in r]
        for q in ("p50", "p99"):
            values = [x["ms"][q] if ok else None for x, ok in zip(r, kept)]
            metric(f"{short}, {q}", values, False, "request to job done", [f"{v:,.0f} ms" if v is not None else "did not keep up" for v in values], headline=q == "p50", unit="ms", chart_key="done", panel=f"{label}, {q}")
        why = lambda x: f"{x['unanswered']:,} of {x['requests']:,} requests were not answered" if x.get("behind") == "unanswered" else f"requests waited up to {x['latest_send_ms'] / 1000:.1f} s for a free connection" if x.get("behind") == "requests" else f"{x['done_within_10s']:,} of {x['requests']:,} within 10 s"
        rows.append([label] + [f"{x['ms']['p50']:,.0f} / {x['ms']['p99']:,.0f} / {x['ms']['max']:,.0f}" if ok else f"did not keep up ({why(x)})" for x, ok in zip(r, kept)])
    L.append(table(["Milliseconds, p50 / p99 / highest"] + names, rows) + "\n")
    peaks = [max((j[key]["peak_memory"]["hwm"] if j[key]["peak_memory"]["processes"] == 1 else j[key]["peak_memory"]["rss"]) for key in ("request_to_done", "signup_to_mail")) / MB for j in jobs]
    metric("peak memory during the fixed-rate runs", peaks, False, "memory", [f"{v:.1f} MB" for v in peaks], unit="MB")
    L.append("Peak memory of the whole process tree during these two runs: " + ", ".join(f"{n} {v:.1f} MB" for n, v in zip(names, peaks)) + ".\n")

    # Killed in the middle.
    L.append("### Killed in the middle\n")
    rounds = len(jobs[0]["kill"]["rounds"])
    L.append(
        f"{rounds} round{'s' if rounds != 1 else ''}, each on a fresh database: {KILL_RATE} requests per second on a fixed timetable (four reports, then one sign-up), `SIGKILL` to the whole process tree "
        f"{', '.join(str(r['killed_after_seconds']) for r in jobs[0]['kill']['rounds'])} s in, a restart on the same database {RESTART_AFTER:.0f} s later. The counts are taken once the time each documentation gives for finding a dead worker's jobs has passed, plus {SETTLE} s, "
        "so that a job the killed process had taken has had its chance to run again, or to run a second time. A count in bold is one the job system's own promise allows; a count that contradicted a promise would have failed the run.\n"
    )
    seen = lambda j, what, k: j["kill"]["total"][what][k]
    cell = lambda j, what, k: f"**{seen(j, what, k)}**" if seen(j, what, k) else "0"
    rows = [
        ["Promised for the report job"] + [j["promises"]["report"]["delivery"] for j in jobs],
        ["Promised for the mail"] + [j["promises"]["mail"]["delivery"] for j in jobs],
        ["Queued in the request's transaction"] + ["yes" if j["promises"]["queueing"]["atomic"] else "no" for j in jobs],
        ["A dead worker's jobs are found after at most"] + [f"{j['promises']['recovery_seconds']:.0f} s" for j in jobs],
        ["Requests acknowledged before the kill"] + [f"{seen(j, 'reports', 'acknowledged') + seen(j, 'mails', 'acknowledged'):,}" for j in jobs],
        ["Reports lost (acknowledged, never done)"] + [cell(j, "reports", "lost") for j in jobs],
        ["Reports run twice"] + [cell(j, "reports", "twice") for j in jobs],
        ["Reports left without a job (not acknowledged, never done)"] + [cell(j, "reports", "orphaned") for j in jobs],
        ["Mails lost (acknowledged sign-up, no mail)"] + [cell(j, "mails", "lost") for j in jobs],
        ["Mails sent twice"] + [cell(j, "mails", "twice") for j in jobs],
        ["Accounts left without a mail (not acknowledged, none sent)"] + [cell(j, "mails", "orphaned") for j in jobs],
    ]
    recovery = [j["kill"]["recovery_ms"] / 1000 for j in jobs]
    chart("recovery", "Back after a kill", "Lower is better. Seconds from starting the server again until the last job of an acknowledged request was done: the longest of the rounds. A job that never ran again is not in this figure; the table counts those as lost.", "s")
    texts = [f"{v:.1f} s" for v in recovery]
    metric("restart until the last acknowledged job was done", recovery, False, "recovery after a kill", texts, headline=True, unit="s", chart_key="recovery")
    rows.append(["From the restart until the last acknowledged job was done (longest round)"] + bold(recovery, texts, False))
    L.append(table([""] + names, rows) + "\n")
    L.append("@@chart recovery@@")
    for i, j in zip(ids, jobs):
        p = j["promises"]
        L.append(f"- **{impls[i]['name']}**, in the words of its documentation. The report job: {p['report']['source']} The mail: {p['mail']['source']} Queueing: {p['queueing']['source']}")
    L.append("")

    # The schedule.
    L.append("### The schedule\n")
    s = [j["schedule"] for j in jobs]
    L.append(f"The server runs for {s[0]['seconds']} s without requests, with the sweep due every 5 s. Then it is killed and started again 10 s later, so that two sweep times pass while it is down. Counted are the sweeps in the {AFTER_MS / 1000:g} s after that start: {DUE_AFTER} are due in that time whatever the scheduler counts from, so every sweep beyond {DUE_AFTER} is a missed time made up.\n")
    late = [x["late_ms"] for x in s]
    metric("latest sweep", [max(v, 1) if v is not None else None for v in late], False, "schedule", [f"{v:,} ms" if v is not None else "–" for v in late], unit="ms", compared=False)
    words = {"once": "runs once", "each": "runs each", "none": "runs none"}
    rows = [
        [f"Sweeps in {s[0]['seconds']} s"] + [str(x["sweeps"]) for x in s],
        ["Largest gap between two sweeps, beyond 5 s"] + [f"{v:,} ms" if v is not None else "–" for v in late],
        [f"Sweeps in the {AFTER_MS / 1000:g} s after the restart ({DUE_AFTER} are due)"] + [str(x["sweeps_after_restart"]) for x in s],
        ["Missed times made up after the restart (of 2)"] + [str(x["made_up"]) for x in s],
        ["What the documentation says about missed times"] + [words[j["promises"]["schedule"]["missed"]] for j in jobs],
    ]
    L.append(table([""] + names, rows) + "\n")
    for i, j in zip(ids, jobs):
        L.append(f"- **{impls[i]['name']}**: {j['promises']['schedule']['source']}")
    L.append("")
    return L
