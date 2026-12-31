"""The support desk app (SPEC.md next to this file), as the harness needs to know it.

A multi-feature customer support product combining role-scoped auth, SSR HTML + JSON pages,
indexed prefix search, live SSE updates on ticket threads, and transactional replies with
atomic background notification jobs over one SQLite file.
"""

import html
import json
import socket
import sqlite3
import statistics
import time

ORDER = 6
TITLE = "Support desk"
SUMMARY = (
    "A multi-feature support desk over one SQLite file: role-scoped inbox and ticket pages "
    "(HTML + JSON), indexed prefix search, live SSE updates, and transactional replies that "
    "atomically queue background notification jobs."
)
MAIN_ENDPOINT = "ticket_html"
ENDPOINTS = [
    ("inbox_html", "1. `GET /tickets?status=open&limit=20`"),
    ("ticket_html", "2. `GET /tickets/:id`"),
    ("search_html", "3. `GET /search?q=prefix`"),
    ("add_reply", "4. `POST /tickets/:id/replies`"),
]
SEED_ROWS = {"users": 500, "tickets": 10000, "replies": 30000, "notifications": 0}
HEADLINE_CHARTS = ("requests", "edit")

HOW_TO_READ = [
    "**The app** is the one in [SPEC.md](../apps/desk/SPEC.md): a realistic multi-feature product combining role-scoped authentication (`customer` vs `agent`), server-rendered HTML + JSON endpoints, indexed prefix search, live SSE ticket streams, and transactional writes that queue background notification jobs — all over one SQLite file with 40,500 seeded rows.",
    "**Requests per second** measures four real product workflows: the agent inbox, the ticket thread page (with its replies), prefix search, and posting a reply (which inserts the reply, updates `tickets.reply_count` and `updated_ms`, queues a background notification job atomically, and pushes live SSE updates).",
    "**Notification jobs per second, end to end** measures the sustained rate from the first reply posted during `POST /tickets/:id/replies` until the background worker has processed and recorded every notification in `notifications`.",
]
CAVEATS = [
    "SQLite only. Write throughput on `POST /tickets/:id/replies` is bounded by SQLite's single writer.",
    "Authentication uses the trusted `x-kumi-actor` header so every framework runs the exact same role and ownership checks.",
]

DRAIN_LIMIT = 120


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def prefix_end(s):
    return s + "\uffff"


def read_only(db):
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=30)
    con.execute("PRAGMA busy_timeout=5000")
    return con


def expected_inbox(con, actor_id, role, status=None, limit=20):
    cols = ["id", "subject", "status", "reply_count", "updated_ms", "customer_name"]
    clauses = []
    params = []
    if role == "customer":
        clauses.append("tickets.customer_id = ?")
        params.append(actor_id)
    if status:
        clauses.append("tickets.status = ?")
        params.append(status)
    where = ("WHERE " + " AND ".join(clauses)) if clauses else ""
    params.append(limit)
    rows = con.execute(
        f"SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name "
        f"FROM tickets JOIN users ON users.id = tickets.customer_id {where} "
        f"ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?",
        params,
    ).fetchall()
    return {"tickets": [dict(zip(cols, r)) for r in rows]}


def expected_ticket(con, ticket_id):
    tcols = [
        "id", "customer_id", "subject", "body", "status", "reply_count",
        "created_ms", "updated_ms", "customer_name", "customer_email",
    ]
    row = con.execute(
        "SELECT tickets.id, tickets.customer_id, tickets.subject, tickets.body, tickets.status, "
        "tickets.reply_count, tickets.created_ms, tickets.updated_ms, users.name, users.email "
        "FROM tickets JOIN users ON users.id = tickets.customer_id WHERE tickets.id = ?",
        (ticket_id,),
    ).fetchone()
    rcols = ["id", "author_id", "author_name", "author_role", "body", "created_ms"]
    replies = con.execute(
        "SELECT replies.id, replies.author_id, users.name, users.role, replies.body, replies.created_ms "
        "FROM replies JOIN users ON users.id = replies.author_id WHERE replies.ticket_id = ? ORDER BY replies.id ASC",
        (ticket_id,),
    ).fetchall()
    return {"ticket": dict(zip(tcols, row)), "replies": [dict(zip(rcols, r)) for r in replies]}


def expected_search(con, q):
    cols = ["id", "subject", "status", "reply_count", "updated_ms", "customer_name"]
    lo = q.strip().lower()
    hi = prefix_end(lo)
    rows = con.execute(
        "SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name "
        "FROM tickets JOIN users ON users.id = tickets.customer_id "
        "WHERE tickets.subject_lower >= ? AND tickets.subject_lower < ? "
        "ORDER BY tickets.subject_lower ASC, tickets.id DESC LIMIT 20",
        (lo, hi),
    ).fetchall()
    return {"tickets": [dict(zip(cols, r)) for r in rows]}


def wait_for(seconds, fn):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.03)
    return fn()


def open_sse(port, path, headers):
    s = socket.create_connection(("127.0.0.1", port), timeout=3.0)
    hdr = "".join(f"{k}: {v}\r\n" for k, v in headers.items())
    req = f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n".encode()
    s.sendall(req)
    buf = b""
    end = time.monotonic() + 3.0
    while b"\r\n\r\n" not in buf and time.monotonic() < end:
        chunk = s.recv(4096)
        if not chunk:
            break
        buf += chunk
    head, rest = buf.split(b"\r\n\r\n", 1) if b"\r\n\r\n" in buf else (buf, b"")
    status_line = head.split(b"\r\n", 1)[0].decode("ascii", "replace")
    return s, status_line, head.decode("ascii", "replace"), rest


def read_sse_until(sock, initial, needle, timeout=3.0):
    buf = initial
    target = needle.encode()
    if target in buf:
        return True, buf
    sock.settimeout(0.2)
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            chunk = sock.recv(4096)
            if not chunk:
                break
            buf += chunk
            if target in buf:
                return True, buf
        except socket.timeout:
            continue
        except OSError:
            break
    return target in buf, buf


def verify(h, impl, work, ports):
    """Verify every endpoint, role rule, HTML escaping, live SSE push, and background notification."""
    db = h.fresh_db(impl, work)
    tricky = 'Billing <1> & "Co"'
    con = sqlite3.connect(db)
    con.execute("UPDATE tickets SET subject = ?, subject_lower = ? WHERE id = 1", (tricky, tricky.lower()))
    con.commit()
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")

    wrong = []
    sizes = {}
    cust1 = {"x-kumi-actor": "1:customer"}
    cust2 = {"x-kumi-actor": "2:customer"}
    agent1 = {"x-kumi-actor": "451:agent"}
    stranger = {"x-kumi-actor": "1:guest"}
    as_json = {"Accept": "application/json"}
    as_html = {"Accept": "text/html"}
    request = h.request

    def check(what, got, want):
        if got != want:
            wrong.append(f"{what}: got {str(got)[:300]!r}, expected {str(want)[:300]!r}")

    def error(what, method, path, headers, status, code=None, body=None, json_body=True):
        got_status, _, got = request(port, method, path, headers, body)
        check(f"{what}: status", got_status, status)
        if json_body and got_status == status:
            try:
                answer = json.loads(got)
            except ValueError:
                answer = None
            if not isinstance(answer, dict) or not isinstance(answer.get("error"), str):
                wrong.append(f"{what}: error body is not JSON with `error`: {got[:200]!r}")
            elif code:
                check(f"{what}: error code", answer["error"], code)

    port = ports.take()
    p, _ = h.start_server(impl, db, port, work)
    try:
        # 1. ping
        st, ct, body = request(port, "GET", "/ping", as_json)
        check("1 ping", (st, body), (200, b'{"ok":true}'))
        check("1 ping ctype", ct.split(";")[0], "application/json")

        # 2. inbox (JSON + HTML + roles + filters)
        st, ct, body = request(port, "GET", "/tickets?status=open&limit=20", {**agent1, **as_json})
        check("2 agent inbox JSON", (st, body), (200, compact(expected_inbox(con, 451, "agent", "open", 20))))
        st, ct, body = request(port, "GET", "/tickets?limit=10", {**cust1, **as_json})
        check("2 customer inbox JSON", (st, body), (200, compact(expected_inbox(con, 1, "customer", None, 10))))
        st, ct, body = request(port, "GET", "/tickets?status=open&limit=20", {**agent1, **as_html})
        check("2 agent inbox HTML status", st, 200)
        check("2 agent inbox HTML ctype", ct.split(";")[0], "text/html")
        sizes["inbox_html"] = len(body)
        error("2 signed out", "GET", "/tickets", as_json, 401, "unauthorized")
        error("2 unknown role", "GET", "/tickets", {**stranger, **as_json}, 403, "forbidden")
        error("2 bad status", "GET", "/tickets?status=weird", {**agent1, **as_json}, 422)
        error("2 bad limit 0", "GET", "/tickets?limit=0", {**agent1, **as_json}, 422)
        error("2 bad limit 101", "GET", "/tickets?limit=101", {**agent1, **as_json}, 422)

        # 3. ticket detail (JSON + HTML escaping + tenant isolation)
        st, ct, body = request(port, "GET", "/tickets/1", {**cust1, **as_json})
        check("3 ticket 1 JSON (owner)", (st, body), (200, compact(expected_ticket(con, 1))))
        st, ct, body = request(port, "GET", "/tickets/1", {**agent1, **as_json})
        check("3 ticket 1 JSON (agent)", (st, body), (200, compact(expected_ticket(con, 1))))
        st, ct, body = request(port, "GET", "/tickets/1", {**agent1, **as_html})
        page = body.decode("utf-8", "replace")
        check("3 ticket 1 HTML status", st, 200)
        check("3 ticket 1 HTML ctype", ct.split(";")[0], "text/html")
        if tricky in page or "<1>" in page:
            wrong.append("3 ticket 1 HTML: subject is not HTML-escaped")
        if tricky not in html.unescape(page):
            wrong.append("3 ticket 1 HTML: escaped subject not found")
        sizes["ticket_html"] = len(request(port, "GET", "/tickets/7", {**agent1, **as_html})[2])
        error("3 other customer ticket", "GET", "/tickets/1", {**cust2, **as_json}, 404, "not_found")
        error("3 missing ticket", "GET", "/tickets/999999", {**agent1, **as_json}, 404, "not_found")
        error("3 signed out", "GET", "/tickets/1", as_json, 401, "unauthorized")
        error("3 unknown role", "GET", "/tickets/1", {**stranger, **as_json}, 403, "forbidden")

        # 4. search (agent only)
        st, ct, body = request(port, "GET", "/search?q=billing", {**agent1, **as_json})
        check("4 search JSON", (st, body), (200, compact(expected_search(con, "billing"))))
        st, ct, body = request(port, "GET", "/search?q=billing", {**agent1, **as_html})
        check("4 search HTML status", st, 200)
        check("4 search HTML ctype", ct.split(";")[0], "text/html")
        sizes["search_html"] = len(body)
        error("4 search customer forbidden", "GET", "/search?q=billing", {**cust1, **as_json}, 403, "forbidden")
        error("4 search signed out", "GET", "/search?q=billing", as_json, 401, "unauthorized")
        error("4 search empty q", "GET", "/search?q=", {**agent1, **as_json}, 422)

        # 5. add reply + live SSE push + background notification
        sse_sock, sse_status, sse_head, sse_rest = open_sse(
            port, "/tickets/7", {**agent1, "Accept": "text/event-stream"}
        )
        try:
            check("5 SSE stream status", "200" in sse_status, True)
            check("5 SSE content-type", "text/event-stream" in sse_head.lower(), True)
            post_agent = {**agent1, "Content-Type": "application/json", **as_json}
            marker = "Live SSE verify marker 98765"
            st, ct, body = request(port, "POST", "/tickets/7/replies", post_agent, compact({"body": f"  {marker}  "}))
            check("5 agent reply status", st, 200)
            reply_resp = json.loads(body) if st == 200 else {}
            check("5 agent reply ticket id", reply_resp.get("id"), 7)
            check("5 agent reply count", reply_resp.get("reply_count"), 4)
            reply1_id = reply_resp.get("reply_id")
            sizes["add_reply"] = len(body)

            got_sse, sse_buf = read_sse_until(sse_sock, sse_rest, marker, timeout=3.0)
            if not got_sse:
                wrong.append(f"5 live SSE push did not deliver marker within 3 s (got {sse_buf[:300]!r})")
        finally:
            sse_sock.close()

        # Customer reply on own ticket (ticket 1 belongs to customer 1)
        post_cust1 = {**cust1, "Content-Type": "application/json", **as_json}
        st, _, body = request(port, "POST", "/tickets/1/replies", post_cust1, compact({"body": "Customer follow-up"}))
        check("5 customer own reply status", st, 200)
        reply2_id = json.loads(body).get("reply_id") if st == 200 else None

        # Error cases on reply
        error("5 other customer reply", "POST", "/tickets/1/replies", {**cust2, "Content-Type": "application/json", **as_json}, 404, "not_found", compact({"body": "nope"}))
        error("5 closed ticket reply", "POST", "/tickets/5/replies", post_agent, 409, "ticket_closed", compact({"body": "too late"}))
        error("5 empty reply body", "POST", "/tickets/7/replies", post_agent, 422, None, compact({"body": "   "}))
        error("5 signed out reply", "POST", "/tickets/7/replies", {"Content-Type": "application/json", **as_json}, 401, "unauthorized", compact({"body": "hi"}))
        error("5 unknown role reply", "POST", "/tickets/7/replies", {**stranger, "Content-Type": "application/json", **as_json}, 403, "forbidden", compact({"body": "hi"}))

        # Background notifications recorded for both replies
        ro = read_only(db)
        try:
            ok = wait_for(
                5.0,
                lambda: ro.execute("SELECT COUNT(*) FROM notifications").fetchone()[0] == 2,
            )
            if not ok:
                cnt = ro.execute("SELECT COUNT(*) FROM notifications").fetchone()[0]
                wrong.append(f"5 background notifications: expected 2 rows within 5 s, got {cnt}")
            else:
                if reply1_id:
                    row1 = ro.execute("SELECT ticket_id, recipient_email FROM notifications WHERE reply_id = ?", (reply1_id,)).fetchone()
                    check("5 notification 1 (agent -> customer)", row1, (7, "customer7@example.com"))
                if reply2_id:
                    row2 = ro.execute("SELECT ticket_id, recipient_email FROM notifications WHERE reply_id = ?", (reply2_id,)).fetchone()
                    check("5 notification 2 (customer -> support)", row2, (1, "support@example.com"))
            bad_inv = ro.execute(
                "SELECT COUNT(*) FROM tickets t WHERE t.reply_count != (SELECT COUNT(*) FROM replies r WHERE r.ticket_id = t.id)"
            ).fetchone()[0]
            check("5 reply_count invariant", bad_inv, 0)
        finally:
            ro.close()
    finally:
        con.close()
        h.stop(p)

    con = sqlite3.connect(db)
    check("journal mode", con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
    own = [name for (name,) in con.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'") if name not in SEED_ROWS]
    listed = impl.cfg.get("own_tables", []) + ["kumi_%"]
    stray = [name for name in own if not con.execute("SELECT " + " OR ".join("? LIKE ? ESCAPE '\\'" for _ in listed), [x for pat in listed for x in (name, pat)]).fetchone()[0]]
    if stray:
        wrong.append(f"undeclared tables: {', '.join(stray)}")
    con.close()
    if wrong:
        raise h.Fail(f"{impl.label} does not follow SPEC.md:\n  " + "\n  ".join(wrong))
    return sizes


def after_load(h, impl, endpoint, db, port, measured, warm, opts):
    """After `add_reply` load ends, wait until background notifications finish draining."""
    if endpoint != "add_reply":
        return None
    con = read_only(db)

    def counts():
        # A request in flight when wrk stopped can still commit. Read both
        # counts from one snapshot and refresh the target as the queue drains.
        return con.execute(
            "SELECT (SELECT COUNT(*) FROM replies WHERE id > ?), (SELECT COUNT(*) FROM notifications)",
            (SEED_ROWS["replies"],),
        ).fetchone()

    try:
        t0 = time.monotonic()
        target, done = counts()
        backlog = max(0, target - done)
        while done < target and time.monotonic() - t0 < DRAIN_LIMIT:
            time.sleep(0.05 if time.monotonic() - t0 < 5 else 0.5)
            target, done = counts()
        drain = time.monotonic() - t0
        first_ms = con.execute("SELECT MIN(created_ms) FROM replies WHERE id > ?", (SEED_ROWS["replies"],)).fetchone()[0]
        last_ms = con.execute("SELECT MAX(sent_ms) FROM notifications").fetchone()[0]
    finally:
        con.close()
    seconds = ((last_ms - first_ms) / 1000.0) if (first_ms and last_ms and last_ms > first_ms) else 0.0
    return {
        "notifications_done": done,
        "replies_added": target,
        "queued_when_wrk_stopped": backlog,
        "drain_seconds": round(drain, 2),
        "drained": done >= target,
        "seconds_first_reply_to_last_notified": round(seconds, 2),
        "notifications_per_second": round(done / seconds, 1) if seconds > 0 else None,
    }


def check_load(h, impl, endpoint, db, measured, warm, opts):
    """Verify reply_count invariant and notification completeness after `add_reply` load."""
    if endpoint != "add_reply":
        return
    con = sqlite3.connect(db)
    try:
        replies = con.execute("SELECT COUNT(*) FROM replies").fetchone()[0]
        added = replies - SEED_ROWS["replies"]
        answered = measured["requests"] + warm["requests"]
        if not answered <= added <= answered + 2 * opts.connections:
            raise h.Fail(f"{impl.label} {endpoint}: {added} replies stored for {answered} answered requests")
        bad = con.execute(
            "SELECT COUNT(*) FROM tickets t WHERE t.reply_count != (SELECT COUNT(*) FROM replies r WHERE r.ticket_id = t.id)"
        ).fetchone()[0]
        if bad:
            raise h.Fail(f"{impl.label} {endpoint}: {bad} tickets broke the reply_count invariant")
        notified = con.execute("SELECT COUNT(*) FROM notifications").fetchone()[0]
        if (measured.get("app") or {}).get("drained") and notified != added:
            raise h.Fail(f"{impl.label} {endpoint}: {notified} notifications written for {added} added replies")
    finally:
        con.close()


def report(app, ids, metric, chart):
    """Report end-to-end notification throughput from `add_reply` runs."""
    impls = app["implementations"]
    names = [impls[i]["name"] for i in ids]
    L = []
    table = lambda header, rows: "\n".join(
        ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)] + ["| " + " | ".join(r) + " |" for r in rows]
    )
    bold = lambda values, texts, higher: [
        f"**{t}**" if v is not None and len([x for x in values if x is not None]) > 1 and v == (max if higher else min)(x for x in values if x is not None) else t
        for v, t in zip(values, texts)
    ]
    runs = {}
    for i in ids:
        setups = impls[i].get("load") or {}
        setup = "all cores" if "all cores" in setups else "default"
        ep = (setups.get(setup) or {}).get("add_reply") or {}
        app_runs = [r["app"] for r in ep.get("runs", []) if r.get("app")]
        if app_runs:
            runs[i] = app_runs
    if len(runs) != len(ids):
        return L
    chart(
        "notifications",
        "Notification jobs per second, end to end",
        "Higher is better. Notifications recorded by the background worker per second, from the first reply posted under load until the last notification was written.",
        "jobs/s",
    )
    L.append("### Notification jobs per second\n")
    L.append("@@chart notifications@@")
    L.append(
        "During `POST /tickets/:id/replies`, each reply atomically queues a background notification job. "
        "After `wrk` stops, the harness waits until every notification has been written to `notifications`.\n"
    )
    med = lambda i, key: statistics.median(r[key] for r in runs[i] if r[key] is not None) if any(r[key] is not None for r in runs[i]) else None
    nps = [med(i, "notifications_per_second") if all(r["drained"] for r in runs[i]) else None for i in ids]
    each = [[r["notifications_per_second"] for r in runs[i] if r["notifications_per_second"] is not None] for i in ids]
    texts = [f"{v:,.0f}" if v is not None else f"not done after {DRAIN_LIMIT} s" for v in nps]
    metric(
        "notification jobs per second, end to end",
        nps,
        True,
        "notification jobs per second",
        texts,
        headline=True,
        unit="jobs/s",
        chart_key="notifications",
        low=[min(e) if v is not None and e else None for v, e in zip(nps, each)],
        high=[max(e) if v is not None and e else None for v, e in zip(nps, each)],
    )
    backlog = [med(i, "queued_when_wrk_stopped") for i in ids]
    drain = [med(i, "drain_seconds") for i in ids]
    L.append(
        table(
            [""] + names,
            [
                ["Notification jobs per second, end to end"] + bold(nps, texts, True),
                ["Notifications still queued when `wrk` stopped"] + [f"{v:,.0f}" for v in backlog],
                ["Seconds until notifications drained"] + [f"{v:.1f}" for v in drain],
            ],
        )
        + "\n"
    )
    return L
