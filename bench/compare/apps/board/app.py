"""The live board (SPEC.md next to this file), as the harness needs to know it.

run.py loads this file and calls `verify`, `check_load` and `measure` with itself as `h`, for its
helpers (h.request, h.start_server, h.Fail, ...). report.py reads the constants and calls `report`.
See ../../README.md, "Adding an app".

The watchers are held by `watch.rs` next to this file, a small tool the harness builds with rustc
(standard library only) and drives over a pipe: see SPEC.md, "The load client".
"""

import base64
import hashlib
import html
import json
import re
import resource
import select
import sqlite3
import statistics
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent

ORDER = 2
TITLE = "Live board"
SUMMARY = "A shared task board that many clients watch: a write must reach every open page, by whatever each framework's documentation recommends for server-pushed updates."
# Loaded with wrk and no watcher attached, as the baseline for the watcher measures (SPEC.md, "What the harness measures").
ENDPOINTS = [
    ("board_html", "1. `GET /boards/:id` as HTML"),
    ("board_json", "2. `GET /boards/:id` as JSON"),
    ("update", "3. `POST /boards/:id/tasks/:task_id`, nobody watching"),
]
SEED_ROWS = {"users": 10000, "boards": 100, "tasks": 6000}
HEADLINE_CHARTS = ("fanout", "watch_memory")

TASKS_PER_BOARD = 60
BOARDS = 100
AUDIENCES = (100, 1000, 10000)  # watchers of one board
ATTACH_SECONDS = 60  # all watchers must be open within this
PROBE_SECONDS = 10  # and the probe change must reach all of them within this
CHANGE_SECONDS = 10  # the longest a single change is waited for
GAP_MS, GAP_SPREAD_MS = 100, 1000  # the pause before the next change: 100 ms plus up to a second, so that the changes do not fall into step with a framework that polls
QUIET_SECONDS, SETTLE_SECONDS = 2, 30  # "nothing missed" is judged when no update arrived for 2 s, waiting 30 s at most
DRAIN_SECONDS = 120  # after the sustained writes a framework that queues its pushes gets this long to send them; how long it took is reported
CLIENT_LIMIT = 0.8  # a reader or writer thread of the load client busier than this: the figure is the client's
FLOOR = 1.5  # a time within this factor of the reference server's is marked: it is the client's and the kernel's as much as the framework's
SUSTAINED_WATCHERS_PER_BOARD = 10
WRITERS = 8

HOW_TO_READ = [
    "**The app** is the one in [SPEC.md](../apps/board/SPEC.md): a task board of 60 tasks that clients keep open. A change of a task is committed to SQLite and then pushed to every open page of that board, by server-sent events or a WebSocket, whichever the framework's documentation recommends.",
    "**A watcher** is one open push connection, held by the load client, each signed in as a different user. A watcher has an update when the 15 bytes of a token written into the task's title have arrived on its connection. It runs no browser: that the page applies what arrives is not measured.",
    "**Time to all watchers** is from just before a change is written to the server's socket until the last watcher has it; **to half** until half of them have. The changes are made one at a time, so this is fan-out with nothing else going on. Where a framework polls for what to push, the median is its usual wait and the highest its worst.",
    "**The load client has a floor of its own**: reading from ten thousand sockets takes time whatever sent the bytes. The row \"reference\" is a server with no framework, no database and no HTML, measured by the same client on the same cores. A framework's figure near that row is the client's and the kernel's, not the framework's.",
    "A measure fails, and has no number, when one watcher is left without the last change of a task of its board, receives a change of another board, or loses its connection.",
]
CAVEATS = [
    "Ten thousand connections over the loopback device of one machine say nothing about a real network: no TLS, no slow clients, no proxy that buffers.",
    "Every watcher is another user. A framework that renders per user does that work for every watcher; one that sends the same bytes to everyone does it once. Both are what the frameworks do.",
    "The updates differ in size by design: one framework sends the changed task as JSON, another its HTML, another what changed in the page it sent before (and the whole page as the first update on a connection, which is the probe change and not among the measured ones). The bytes per update are next to the times.",
    "SQLite only, one board with all the watchers in the fan-out measure, and no reads from the watchers while they watch.",
]


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def raise_open_files():
    """Every watcher is a descriptor here and one in the server: both get the hard limit (servers inherit it)."""
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if soft != hard:
        resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))
    return hard


# ---------------------------------------------------------------- the load client


def watch_tool(h, work):
    """Build watch.rs (once per change of the file) and return the binary."""
    source = HERE / "watch.rs"
    digest = hashlib.sha256(source.read_bytes()).hexdigest()[:16]
    binary = Path(work) / f"board-watch-{digest}"
    if not binary.exists():
        h.say("  building the load client (apps/board/watch.rs)")
        try:
            out = subprocess.run(["rustc", "--edition", "2024", "-C", "opt-level=3", "-C", "debuginfo=0", "-o", str(binary), str(source)], cwd=HERE, capture_output=True, text=True)
        except OSError as e:
            raise h.Fail(f"the load client of the board app is built with rustc, which did not start: {e}")
        if out.returncode != 0:
            raise h.Fail(f"the load client did not build:\n{out.stderr[-2000:]}")
    return binary


def fill(text, names):
    for name, value in names.items():
        text = text.replace("{" + name + "}", str(value))
    return text


def page_names(h, impl, port, board):
    """What `live.extract` takes from the page of a board (a signed stream name, say)."""
    live = impl.cfg["live"]
    names = {"board": board, "port": port}
    if live.get("extract"):
        status, _, body = h.request(port, "GET", f"/boards/{board}", {"Accept": "text/html", "x-kumi-actor": "1:user"})
        page = body.decode("utf-8", "replace")
        for name, pattern in live["extract"].items():
            found = re.search(pattern, page)
            if status != 200 or not found:
                raise h.Fail(f"{impl.id}: `live.extract.{name}` matches nothing on the page of board {board} (status {status})")
            names[name] = html.unescape(found.group(1))
    return names


def push_request(live, names, signed_in=True):
    """The bytes that open the push connection of a board, with `{actor}` where the user id goes, and the frames to send after a WebSocket handshake."""
    lines = [f"GET {fill(live['path'], names)} HTTP/1.1", f"Host: 127.0.0.1:{names['port']}"]
    lines += [f"{key}: {fill(value, names)}" for key, value in live.get("headers", {}).items()]
    if live["transport"] == "websocket":
        key = base64.b64encode(hashlib.sha256(str(names["board"]).encode()).digest()[:16]).decode()
        lines += ["Upgrade: websocket", "Connection: Upgrade", f"Sec-WebSocket-Key: {key}", "Sec-WebSocket-Version: 13"]
    elif live["transport"] != "sse":
        raise ValueError(f"live.transport must be sse or websocket, not {live['transport']!r}")
    if signed_in:
        lines.append("x-kumi-actor: {actor}:user")
    request = ("\r\n".join(lines) + "\r\n\r\n").encode()
    # `{actor}` must survive the filling of a frame: it is the load client that replaces it.
    frames = [fill(frame, names).encode() for frame in live.get("send", [])] if live["transport"] == "websocket" else []
    return request, frames


def plan_text(port, transport, scenario, groups, threads, rate=500):
    """The plan file of the load client. `groups`: (board, watchers, first user id or 0, must receive, request, frames)."""
    lines = [f"port {port}", f"transport {transport}", f"scenario {scenario}", f"threads {threads}", f"rate {rate}", f"tasks_per_board {TASKS_PER_BOARD}"]
    for board, count, actor, expect, request, frames in groups:
        lines.append(" ".join([f"group {board} {count} {actor}", "expect" if expect else "ignore", request.hex()] + [f.hex() for f in frames]))
    return "\n".join(lines) + "\n"


class Watch:
    """The load client, running: watchers as planned, commands in, one JSON object out per command."""

    def __init__(self, h, impl, port, work, scenario, audiences, signed_out=()):
        """`audiences`: (board, watchers, first user id). `signed_out`: boards that also get one watcher without a caller."""
        live = impl.cfg.get("live")
        if not live:
            raise h.Fail(f"{impl.id}: bench.json has no `live` (SPEC.md, \"4. The push connection\")")
        self.h, self.impl = h, impl
        groups = []
        for board, count, actor in audiences:
            groups.append((board, count, actor, True, *push_request(live, page_names(h, impl, port, board))))
        for board in signed_out:
            groups.append((board, 1, 0, False, *push_request(live, page_names(h, impl, port, board), signed_in=False)))
        self.threads = len(h.PIN["wrk"]) or 4
        plan = Path(work) / f"{impl.key}-watch.plan"
        plan.write_text(plan_text(port, live["transport"], scenario, groups, self.threads))
        self.p = subprocess.Popen(h.pinned([str(watch_tool(h, work)), "run", str(plan)], h.PIN["wrk"]), stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def ask(self, command, patience=120):
        self.p.stdin.write(command.encode() + b"\n")
        self.p.stdin.flush()
        ready, _, _ = select.select([self.p.stdout], [], [], patience)
        line = self.p.stdout.readline() if ready else b""
        if not line:
            raise self.h.Fail(f"{self.impl.id}: the load client did not answer `{command}` within {patience} s")
        return json.loads(line)

    def cpu_seconds(self):
        with open(f"/proc/{self.p.pid}/stat") as f:
            fields = f.read().rsplit(")", 1)[1].split()
        return (int(fields[11]) + int(fields[12])) / self.h.TICK

    def close(self):
        if self.p.poll() is None:
            try:
                self.p.stdin.write(b"quit\n")
                self.p.stdin.flush()
                self.p.wait(timeout=5)
            except (OSError, subprocess.TimeoutExpired):
                self.p.kill()
                self.p.wait()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


# ---------------------------------------------------------------- verify


def expected_board(con, board_id):
    board = con.execute("SELECT id, name, version FROM boards WHERE id = ?", (board_id,)).fetchone()
    tasks = con.execute(
        "SELECT tasks.id, tasks.status, tasks.title, users.name FROM tasks JOIN users ON users.id = tasks.assignee_id WHERE tasks.board_id = ? ORDER BY tasks.id",
        (board_id,),
    )
    return {"board": dict(zip(["id", "name", "version"], board)), "tasks": [dict(zip(["id", "status", "title", "assignee_name"], t)) for t in tasks]}


def page_text(page):
    """What a reader sees: the page without its scripts, styles and tags, entities resolved."""
    page = re.sub(r"(?is)<(script|style)\b.*?</\1>", " ", page)
    return html.unescape(re.sub(r"<[^>]+>", " ", page))


def script_bytes(h, impl, port, page):
    """Bytes of JavaScript the page loads for live updates, as `live.script_bytes` says where they are."""
    where = impl.cfg["live"].get("script_bytes", "inline")
    if where == "inline":
        return sum(len(body.encode()) for body in re.findall(r"(?is)<script\b[^>]*>(.*?)</script>", page) if body.strip())
    paths = where if isinstance(where, list) else sorted(set(re.findall(where["page"], page)))
    total = 0
    for path in paths:
        status, _, body = h.request(port, "GET", path, {"x-kumi-actor": "1:user"})
        if status != 200:
            raise h.Fail(f"{impl.id}: the page's script {path} answered {status}")
        total += len(body)
    if not paths:
        raise h.Fail(f"{impl.id}: `live.script_bytes` names no script of the page")
    return total


def verify(h, impl, work, ports):
    """Check the running implementation against SPEC.md: every endpoint, and what a watcher receives and does not.

    Returns the size of a typical response body per endpoint (and of the page's script). Raises h.Fail with every difference found.
    """
    raise_open_files()
    db = h.fresh_db(impl, work)
    tricky_title, tricky_name = 'Fix <b>bold</b> & "quotes"', "Ada <Admin>"
    con = sqlite3.connect(db)
    con.execute("UPDATE tasks SET title = ? WHERE id = 2", (tricky_title,))
    con.execute("UPDATE users SET name = ? WHERE id = 3", (tricky_name,))
    con.commit()
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    wrong, sizes = [], {}
    me = {"x-kumi-actor": "1:user"}
    as_json, as_html = {"Accept": "application/json"}, {"Accept": "text/html"}
    post = {**me, "Content-Type": "application/json", "Accept": "application/json"}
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
                wrong.append(f"{what}: the error body is not JSON with an `error` field: {got[:200]!r}")
            elif code:
                check(f"{what}: error code", answer["error"], code)

    port = ports.take()
    p, _ = h.start_server(impl, db, port, work)
    try:
        # 0. ping
        status, ctype, body = request(port, "GET", "/ping", as_json)
        check("0 ping", (status, body), (200, b'{"ok":true}'))
        check("0 ping: content type", ctype.split(";")[0], "application/json")

        # 2. the board as JSON
        for board in (1, 37, 100):
            status, ctype, body = request(port, "GET", f"/boards/{board}", {**me, **as_json})
            check(f"2 board {board} as JSON", (status, body), (200, compact(expected_board(con, board))))
            check("2 content type", ctype.split(";")[0], "application/json")
        sizes["board_json"] = len(compact(expected_board(con, 50)))
        error("2 a board that does not exist", "GET", "/boards/999", {**me, **as_json}, 404, "not_found")
        error("2 signed out", "GET", "/boards/1", as_json, 401)

        # 1. the page
        status, ctype, body = request(port, "GET", "/boards/1", {**me, **as_html})
        page = body.decode("utf-8", "replace")
        text = page_text(page)
        want = expected_board(con, 1)
        check("1 the page: status", status, 200)
        check("1 the page: content type", ctype.split(";")[0], "text/html")
        if tricky_title in page or tricky_name in page or "<b>bold" in page:
            wrong.append("1 the page: a title or a name is not HTML-escaped")
        for needle in [want["board"]["name"], "todo", "doing", "done"] + [t["title"] for t in want["tasks"]] + sorted({t["assignee_name"] for t in want["tasks"]}):
            if needle not in text:
                wrong.append(f"1 the page: {needle!r} is not on the page")
        if "of board 2" in text:
            wrong.append("1 the page: a task of another board is on the page")
        sizes["board_html"] = len(request(port, "GET", "/boards/50", {**me, **as_html})[2])
        sizes["script"] = script_bytes(h, impl, port, page)
        error("1 the page of a board that does not exist", "GET", "/boards/999", {**me, **as_html}, 404, json_body=False)
        error("1 the page, signed out", "GET", "/boards/1", as_html, 401, json_body=False)

        # 3. change a task
        def change(what, path, body, want_body):
            status, ctype, got = request(port, "POST", path, post, compact(body))
            check(f"3 {what}", (status, got), (200, compact(want_body)))
            check(f"3 {what}: content type", ctype.split(";")[0], "application/json")

        change("change the status", "/boards/1/tasks/7", {"status": "doing"}, {"id": 7, "status": "doing", "title": "Task 7 of board 1", "version": 1})
        change("change the title", "/boards/1/tasks/7", {"title": "  Verify <b> title  "}, {"id": 7, "status": "doing", "title": "Verify <b> title", "version": 2})
        change("change both", "/boards/1/tasks/8", {"status": "done", "title": "Both"}, {"id": 8, "status": "done", "title": "Both", "version": 3})
        change("the longest title", "/boards/1/tasks/9", {"title": "é" * 200}, {"id": 9, "status": "done", "title": "é" * 200, "version": 4})
        changes = 4
        sizes["update"] = len(compact({"id": 1, "status": "todo", "title": "Task 1 of board 1", "version": 1}))
        after = json.loads(request(port, "GET", "/boards/1", {**me, **as_json})[2])
        check("3 the board afterwards: version", after.get("board", {}).get("version"), 4)
        check("3 the board afterwards: task 7", (after.get("tasks") or [None] * 7)[6], {"id": 7, "status": "doing", "title": "Verify <b> title", "assignee_name": "User 7"})
        bad_bodies = {
            "an unknown status": {"status": "later"},
            "a blank title": {"title": "   "},
            "an empty title": {"title": ""},
            "a title of 201 characters": {"title": "x" * 201},
            "neither field": {},
            "a status that is a number": {"status": 2},
            "a title that is a number": {"title": 5},
            "a good status with a blank title": {"status": "done", "title": "  "},
            "a good title with an unknown status": {"status": "later", "title": "ok"},
        }
        for what, bad in bad_bodies.items():
            error(f"3 {what}", "POST", "/boards/1/tasks/10", post, 422, body=compact(bad))
        error("3 no body", "POST", "/boards/1/tasks/10", post, 422)
        error("3 a task of another board", "POST", "/boards/1/tasks/61", post, 404, "not_found", compact({"status": "done"}))
        error("3 a task that does not exist", "POST", "/boards/1/tasks/999999", post, 404, "not_found", compact({"status": "done"}))
        error("3 a board that does not exist", "POST", "/boards/999/tasks/1", post, 404, "not_found", compact({"status": "done"}))
        error("3 signed out", "POST", "/boards/1/tasks/10", {"Content-Type": "application/json", "Accept": "application/json"}, 401, body=compact({"status": "done"}))

        # 4. the push connection: user 2 watches board 1, user 3 watches board 2, and nobody (no header) tries board 1.
        with Watch(h, impl, port, work, "fe", [(1, 1, 2), (2, 1, 3)], signed_out=[1]) as watch:
            seq = iter(range(1, 1000))

            def write(board, slot, sequence, path=None, body=None, headers=post):
                watch.ask(f"register {sequence} {board} {slot}")
                title = f"Move tok-fe-{sequence:08}"
                return request(port, "POST", path or f"/boards/{board}/tasks/{(board - 1) * TASKS_PER_BOARD + 1 + slot}", headers, compact(body or {"title": title}))[0]

            def seen(index):
                return watch.ask("state")["watchers"][index]

            attached = watch.ask("attach 15")
            states = [w["state"] for w in watch.ask("state")["watchers"]]
            check("4 the push connections of two signed-in users open", states[:2], ["open", "open"])
            if states[:2] == ["open", "open"]:
                # A connection that is open may not be subscribed yet: change each board until its watcher has a change.
                for index, board in ((0, 1), (1, 2)):
                    deadline = time.monotonic() + PROBE_SECONDS
                    while not seen(index)["sequences"] and time.monotonic() < deadline:
                        if write(board, 3, next(seq)) == 200 and board == 1:  # slot 3: task 61 (slot 0 of board 2) must stay as seeded
                            changes += 1
                        time.sleep(0.25)
                    if not seen(index)["sequences"]:
                        wrong.append(f"4 a watcher of board {board} received no change within {PROBE_SECONDS} s of the board being changed")
                # The change that is judged: slot 1 of board 1.
                judged = next(seq)
                check("4 the judged change: status", write(1, 1, judged), 200)
                changes += 1
                deadline = time.monotonic() + PROBE_SECONDS
                while judged not in seen(0)["sequences"] and time.monotonic() < deadline:
                    time.sleep(0.05)
                check("4 a change of board 1 reaches the watcher of board 1", judged in seen(0)["sequences"], True)
                # Requests that fail push nothing: a rejected body, a task of another board, a signed-out caller.
                refused = next(seq)
                check("4 a rejected change: status", write(1, 2, refused, body={"status": "later", "title": f"Move tok-fe-{refused:08}"}), 422)
                check("4 a change of another board's task: status", write(1, 2, refused, path="/boards/1/tasks/61"), 404)
                check("4 a signed-out change: status", write(1, 2, refused, headers={"Content-Type": "application/json", "Accept": "application/json"}), 401)
                time.sleep(1.5)
                state = watch.ask("state")
                check("4 a failed request reaches no watcher", [refused in w["sequences"] for w in state["watchers"]], [False, False, False])
                check("4 changes of board 1 that reached the watcher of board 2", state["foreign_tokens"], 0)
                check("4 changes that reached the connection without a caller", state["watchers"][2]["sequences"], [])
                if state["watchers"][2]["state"] == "refused":
                    check("4 the status that refuses a push connection without a caller", state["watchers"][2]["status"], 401)
            else:
                wrong.append(f"4 attaching: {attached}, the answers were {[w['status'] for w in watch.ask('state')['watchers']]}")
    finally:
        h.stop(p)
    check("3 the version of board 1 after every change", con.execute("SELECT version FROM boards WHERE id = 1").fetchone()[0], changes)
    check("3 the stored title is trimmed", con.execute("SELECT title FROM tasks WHERE id = 7").fetchone(), ("Verify <b> title",))
    check("3 the task of the rejected changes is as seeded", con.execute("SELECT status, title FROM tasks WHERE id = 10").fetchone(), ("todo", "Task 10 of board 1"))
    check("3 the task of another board is as seeded", con.execute("SELECT status, title FROM tasks WHERE id = 61").fetchone(), ("todo", "Task 1 of board 2"))
    check("the journal mode", con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
    con.close()
    if wrong:
        raise h.Fail(f"{impl.id} does not follow SPEC.md:\n  " + "\n  ".join(wrong))
    return sizes


def check_load(h, impl, endpoint, db, measured, warm, opts):
    """After a load run on `endpoint`: is the database what the answered requests say it must be?"""
    if endpoint != "update":
        return
    con = sqlite3.connect(db)
    versions = con.execute("SELECT SUM(version) FROM boards").fetchone()[0]
    odd = con.execute("SELECT COUNT(*) FROM tasks WHERE status NOT IN ('todo', 'doing', 'done')").fetchone()[0]
    con.close()
    answered = measured["requests"] + warm["requests"]
    # Requests in flight when wrk stops are stored without being counted: at most one per connection and run.
    if not answered <= versions <= answered + 2 * opts.connections:
        raise h.Fail(f"{impl.id} update: {answered} requests were answered but the versions of the boards add up to {versions}")
    if odd:
        raise h.Fail(f"{impl.id} update: {odd} tasks have a status that does not exist")


# ---------------------------------------------------------------- the watcher measures


def spread(values):
    return {"median": round(statistics.median(values), 3), "max": round(max(values), 3), "min": round(min(values), 3)} if values else None


def nothing_missed(settled, state):
    """How many watchers were left behind, in words; empty when none was."""
    said = []
    if settled["watchers_behind"]:
        said.append(f"{settled['watchers_behind']} watchers lack {settled['updates_missing']} last changes")
    if settled["watchers_not_open"]:
        said.append(f"{settled['watchers_not_open']} watchers lost their connection")
    if settled["foreign_tokens"]:
        said.append(f"{settled['foreign_tokens']} changes of another board arrived")
    if state and state["lost"] and not settled["watchers_not_open"]:
        said.append(f"{state['lost']} connections were lost")
    return "; ".join(said)


def summarize_fanout(fan, watchers):
    """The figures of one fan-out measure from what the load client reported for every change."""
    changes = fan["changes"]
    whole = [c["all_ms"] for c in changes if c["all_ms"] is not None]
    half = [c["half_ms"] for c in changes if c["half_ms"] is not None]
    return {
        "changes": changes,
        "complete": len(whole),
        "all_ms": spread(whole),
        "half_ms": spread(half),
        "answered_ms": spread([c["answered_ms"] for c in changes]),
        "bytes_per_update": round(statistics.median(c["bytes"] for c in changes) / watchers, 1) if changes else None,
        "reader_cpu": fan["reader_cpu"],
        "error": fan["error"],
    }


def watch_once(h, impl, script, work, ports, watchers, changes, idle_seconds, scenario, start=None):
    """N watchers on board 1: attach, the probe, the idle cost, then the changes one at a time."""
    db = h.fresh_db(impl, work) if start is None else None
    port = ports.take()
    p = start(port) if start else h.start_server(impl, db, port, work, script)[0]
    out = {"watchers": watchers, "held": False}
    all0, t0 = h.machine_cpu(), time.perf_counter()
    server0 = h.tree_cpu(p.pid)
    watch = Watch(h, impl, port, work, scenario, [(1, watchers, 1)])
    try:
        attached = watch.ask(f"attach {ATTACH_SECONDS}", ATTACH_SECONDS + 30)
        out["attach"] = attached
        if attached["open"] < watchers:
            out["why"] = f"{attached['open']:,} of {watchers:,} push connections were open after {attached['seconds']:.0f} s ({attached['refused']:,} refused, {attached['lost']:,} lost)"
            return out
        probe = watch.ask(f"probe {PROBE_SECONDS}", PROBE_SECONDS + 30)
        out["probe"] = probe
        if not probe["ok"]:
            out["why"] = probe.get("error") or f"the probe change did not reach {probe['missing']:,} of {watchers:,} watchers within {PROBE_SECONDS} s"
            return out
        out["held"] = True
        # Idle: nothing changes. What the server spends is its own keep-alives and pings.
        time.sleep(1.0)  # the probe's last bytes are out
        cpu0, bytes0, i0 = h.tree_cpu(p.pid), watch.ask("state")["bytes"], time.perf_counter()
        time.sleep(idle_seconds)
        seconds = time.perf_counter() - i0
        out["idle"] = {"seconds": round(seconds, 2), "server_cpu_cores": round((h.tree_cpu(p.pid) - cpu0) / seconds, 4), "memory": h.tree_memory(p.pid), "bytes_per_watcher_second": round((watch.ask("state")["bytes"] - bytes0) / seconds / watchers, 2)}
        cpu0, f0 = h.tree_cpu(p.pid), time.perf_counter()
        fan = watch.ask(f"fanout 1 {changes} {GAP_MS} {CHANGE_SECONDS} {GAP_SPREAD_MS}", changes * (CHANGE_SECONDS + 2) + 30)
        out["fanout"] = {**summarize_fanout(fan, watchers), "server_cpu_cores": round((h.tree_cpu(p.pid) - cpu0) / (time.perf_counter() - f0), 3)}
        settled = watch.ask(f"settle {QUIET_SECONDS} {SETTLE_SECONDS}", SETTLE_SECONDS + 30)
        state = watch.ask("state")
        out["settled"] = settled
        out["missed"] = nothing_missed(settled, state) or (fan["error"] or "")
        out["limited_by_client"] = max(fan["reader_cpu"]) > CLIENT_LIMIT
        if p.poll() is not None:
            out["missed"] = "the server died"
    finally:
        client_cpu = watch.cpu_seconds() if watch.p.poll() is None else 0.0
        watch.close()
        elapsed = time.perf_counter() - t0
        out["other_cpu_cores"] = round(max(h.machine_cpu() - all0 - (h.tree_cpu(p.pid) - server0) - client_cpu, 0) / elapsed, 2)
        h.stop(p)
    return out


def sustained_once(h, impl, script, work, ports, warm, seconds, scenario):
    """1,000 watchers, 10 on each board; eight writers change titles as fast as they are answered."""
    db = h.fresh_db(impl, work)
    port = ports.take()
    p, _ = h.start_server(impl, db, port, work, script)
    per, watchers = SUSTAINED_WATCHERS_PER_BOARD, SUSTAINED_WATCHERS_PER_BOARD * BOARDS
    out = {"watchers": watchers, "writers": WRITERS, "held": False}
    all0, t0, server0 = h.machine_cpu(), time.perf_counter(), h.tree_cpu(p.pid)
    watch = Watch(h, impl, port, work, scenario, [(board, per, (board - 1) * per + 1) for board in range(1, BOARDS + 1)])
    try:
        attached = watch.ask(f"attach {ATTACH_SECONDS}", ATTACH_SECONDS + 30)
        if attached["open"] < watchers:
            out["why"] = f"{attached['open']:,} of {watchers:,} push connections were open after {attached['seconds']:.0f} s"
            return out
        probe = watch.ask(f"probe {PROBE_SECONDS * 3}", PROBE_SECONDS * 3 + 30)
        if not probe["ok"]:
            out["why"] = probe.get("error") or f"the probe changes did not reach {probe['missing']:,} of {watchers:,} watchers within {PROBE_SECONDS * 3} s"
            return out
        out["held"] = True
        cpu0, s0 = h.tree_cpu(p.pid), time.perf_counter()
        sampler = h.MemorySampler(p.pid)
        sampler.start()
        try:
            r = watch.ask(f"sustain {WRITERS} {warm} {seconds} {QUIET_SECONDS} {DRAIN_SECONDS}", warm + seconds + DRAIN_SECONDS + 60)
        finally:
            peak = sampler.finish()
        # The server's CPU over the writing, not over the wait for quiet afterwards.
        busy = warm + seconds
        out.update(r)
        out["server_cpu_cores"] = round((h.tree_cpu(p.pid) - cpu0) / max(time.perf_counter() - s0 - r["settled"]["seconds_waited"], busy), 2)
        out["peak_memory"] = peak
        out["missed"] = nothing_missed(r["settled"], watch.ask("state")) or "; ".join(r["errors"])
        out["limited_by_client"] = max(r["reader_cpu"] + r["writer_cpu"]) > CLIENT_LIMIT
        out["bytes_per_write"] = round(r["bytes_received"] / max(r["writes"] * (warm + seconds) / seconds, 1), 1)
        # How long updates kept arriving after the last write: the wait for quiet, less the quiet itself.
        out["seconds_to_catch_up"] = round(max(r["settled"]["seconds_waited"] - QUIET_SECONDS, 0), 1)
        if p.poll() is not None:
            out["missed"] = "the server died"
    finally:
        client_cpu = watch.cpu_seconds() if watch.p.poll() is None else 0.0
        watch.close()
        elapsed = time.perf_counter() - t0
        out["other_cpu_cores"] = round(max(h.machine_cpu() - all0 - (h.tree_cpu(p.pid) - server0) - client_cpu, 0) / elapsed, 2)
        h.stop(p)
    return out


def reference_floor(h, work, ports, audiences, changes):
    """What the load client reports against a server with nothing in it: its own floor, per audience."""
    tool = watch_tool(h, work)

    class Reference:  # enough of an implementation for Watch and for the messages
        id, key, cfg = "reference", "board-reference", {"live": {"transport": "sse", "path": "/boards/{board}", "headers": {"Accept": "text/event-stream"}}}

    def start(port):
        p = h.spawn(h.pinned([str(tool), "serve", str(port), str(len(h.PIN["server"]) or 4)], h.PIN["server"]), HERE, dict(__import__("os").environ), Path(work) / "board-reference.log", fresh=True)
        deadline = time.monotonic() + 10
        while not h.ping_once(port):
            if time.monotonic() > deadline:
                h.stop(p)
                raise h.Fail("the reference server of the load client did not start")
            time.sleep(0.01)
        return p

    floor = {}
    for n in audiences:
        r = watch_once(h, Reference, None, work, ports, n, changes, 0.2, "fd", start=start)
        if r.get("fanout") and not r.get("missed"):
            floor[str(n)] = {k: r["fanout"][k] for k in ("all_ms", "half_ms", "answered_ms", "reader_cpu", "bytes_per_update")}
    return floor


def measure(h, app, impls, results, ctx):
    """The watcher measures of SPEC.md, for every implementation and each of its starts."""
    raise_open_files()
    work, ports, opts, calm = ctx["work"], ctx["ports"], ctx["opts"], ctx["calm"]
    quick = getattr(opts, "quick", False)
    changes, idle = (8, 3) if quick else (30, 20)
    limit = resource.getrlimit(resource.RLIMIT_NOFILE)[0]
    audiences = [n for n in AUDIENCES if n + 200 < limit]
    h.say(f"{app.id}: the load client's own floor (a server with nothing in it)")
    calm.wait()
    floor = reference_floor(h, work, ports, audiences, changes)
    for n, f in floor.items():
        h.say(f"  reference {int(n):>6,} watchers: to all {f['all_ms']['median']:.2f} ms (max {f['all_ms']['max']:.2f}), to half {f['half_ms']['median']:.2f} ms")
    for impl in impls:
        setups = [("default", "run.sh")] + ([("all cores", "run-all-cores.sh")] if (impl.dir / "run-all-cores.sh").exists() else [])
        out = results[impl.id]["watch"] = {"client_floor": floor, "open_file_limit": limit, "settings": {"changes": changes, "idle_seconds": idle, "writers": WRITERS}}
        for setup, script in setups:
            by = out.setdefault(setup, {"audiences": {}})
            for n in audiences:
                r = calm.run(f"{impl.label} {n} watchers", lambda: watch_once(h, impl, script, work, ports, n, changes, idle, "0a"), retries=1)
                by["audiences"][str(n)] = r
                if not r["held"]:
                    h.say(f"  {impl.id:8} {setup:9} {n:>6,} watchers: not held: {r['why']}")
                    continue
                f = r["fanout"]
                h.say(
                    f"  {impl.id:8} {setup:9} {n:>6,} watchers: to all {f['all_ms']['median'] if f['all_ms'] else float('nan'):.2f} ms (max {f['all_ms']['max'] if f['all_ms'] else float('nan'):.2f}), "
                    f"idle {r['idle']['server_cpu_cores']:.3f} cores, {r['idle']['memory']['rss'] / 1048576:.0f} MB, {f['bytes_per_update']:.0f} bytes per update"
                    + (f"  MISSED: {r['missed']}" if r["missed"] else "")
                    + ("  (limited by the client)" if r["limited_by_client"] else "")
                )
            r = calm.run(f"{impl.label} sustained writes", lambda: sustained_once(h, impl, script, work, ports, opts.warmup, opts.duration, "0b"), retries=1)
            by["sustained"] = r
            if r["held"]:
                h.say(
                    f"  {impl.id:8} {setup:9} sustained: {r['writes_per_second']:,.0f} writes/s, delivery p50 {r['delivery_ms']['p50']:.2f} ms p99 {r['delivery_ms']['p99']:.2f} ms, "
                    f"{r['deliveries']:,} of {r['deliveries_if_none_were_merged']:,} deliveries, caught up after {r['seconds_to_catch_up']:.1f} s, server {r['server_cpu_cores']:.1f} cores"
                    + (f"  MISSED: {r['missed']}" if r["missed"] else "")
                    + ("  (limited by the client)" if r["limited_by_client"] else "")
                )
            else:
                h.say(f"  {impl.id:8} {setup:9} sustained: not held: {r['why']}")


# ---------------------------------------------------------------- the report

MB = 1024 * 1024


def fmt_ms(v):
    return f"{v:,.0f} ms" if v >= 100 else f"{v:.1f} ms" if v >= 10 else f"{v:.2f} ms"


def report(app, ids, metric, chart):
    """Tables, comparisons and charts of the watcher measures. See ../../README.md, "Adding an app"."""
    impls = app["implementations"]
    if not all("watch" in impls[i] for i in ids):
        return []
    names = [impls[i]["name"] for i in ids]
    L = []
    add = L.append
    first = impls[ids[0]]["watch"]
    floor, settings = first.get("client_floor", {}), first["settings"]
    setups = ["default"] + (["all cores"] if any("all cores" in impls[i]["watch"] for i in ids) else [])
    audiences = sorted({int(n) for i in ids for n in impls[i]["watch"]["default"]["audiences"]})

    def table(header, rows):
        return "\n".join(["| " + " | ".join(header) + " |", "|" + "---|" * len(header)] + ["| " + " | ".join(r) + " |" for r in rows])

    def bold_best(values, texts, higher=False):
        real = [v for v in values if v is not None]
        best = (max if higher else min)(real) if real else None
        return [f"**{t}**" if v is not None and v == best and len(real) > 1 else t for v, t in zip(values, texts)]

    def of(i, setup):
        w = impls[i]["watch"]
        return w.get(setup) or w["default"]

    def good(r):
        return bool(r) and r.get("held") and not r.get("missed") and r.get("fanout", {}).get("all_ms")

    notes = []

    def cell(i, setup, n, value, text):
        """One figure of one implementation at one audience: (value or None, text), with the reason when there is none."""
        r = of(i, setup)["audiences"].get(str(n))
        name = impls[i]["name"]
        if not r:
            return None, "–"
        if not r["held"]:
            notes.append(f"{name}, {n:,} watchers{'' if setup == 'default' else ' (' + setup + ')'}: not held. {r['why'][0].upper() + r['why'][1:]}.")
            return None, "not held"
        if r.get("missed"):
            notes.append(f"{name}, {n:,} watchers{'' if setup == 'default' else ' (' + setup + ')'}: no number, because something was missed: {r['missed']}.")
            return None, "missed"
        v = value(r)
        if v is None:
            return None, "–"
        mark = " ⁽ᶜ⁾" if r.get("limited_by_client") else ""
        return (None if mark else v), text(r) + mark

    add("### A write to every watcher\n")
    add(
        f"N watchers on one board, each a different user. {settings['changes']} changes of one task's title, one at a time, each sent 0.1 to 1.1 s after the previous one reached everyone (the same pauses in every run, uneven so that the changes do not fall into step with a framework that polls). "
        "Milliseconds from just before the change is written to the server's socket until the last watcher has it: the median of the changes, with the slowest in brackets. The best of each row is bold.\n"
    )
    for setup in setups:
        compared = setup == "default"
        if compared:
            chart("fanout", "From a write to every watcher", f"Lower is better. Median of {settings['changes']} changes, one at a time; the thin line runs from the fastest to the slowest change. Each audience has its own axis. Default start of each framework.", "ms")
        else:
            add("**All cores**: started with `run-all-cores.sh`, for the frameworks that document a way to reach watchers in every process. The others are shown with their default start.\n")
            add("@@chart fanout@@")
        rows = []
        for n in audiences:
            for key, label in (("all_ms", "to all"), ("half_ms", "to half")):
                ref = floor.get(str(n), {}).get(key)
                near = lambda r: " ⁽ᶠ⁾" if ref and r["fanout"][key]["median"] <= FLOOR * ref["median"] else ""
                cells = [cell(i, setup, n, lambda r: r["fanout"][key]["median"] if r["fanout"][key] else None, lambda r: f"{fmt_ms(r['fanout'][key]['median'])} ({fmt_ms(r['fanout'][key]['max'])}){near(r)}") for i in ids]
                values, texts = [c[0] for c in cells], [c[1] for c in cells]
                if compared and key == "all_ms":
                    runs = [of(i, setup)["audiences"].get(str(n)) for i in ids]
                    metric(
                        f"time from a write to all of {n:,} watchers", values, False, "time from a write to every watcher",
                        [fmt_ms(v) + (" (at the load client's floor)" if "⁽ᶠ⁾" in t else "") if v is not None else t for v, t in zip(values, texts)], headline=n == audiences[-1], unit="ms", chart_key="fanout", panel=f"{n:,} watchers",
                        chart_texts=[fmt_ms(v) if v is not None else t for v, t in zip(values, texts)],
                        low=[r["fanout"]["all_ms"]["min"] if v is not None and good(r) else None for r, v in zip(runs, values)],
                        high=[r["fanout"]["all_ms"]["max"] if v is not None and good(r) else None for r, v in zip(runs, values)],
                    )
                rows.append([f"{n:,} watchers, {label}"] + bold_best(values, texts) + ([f"{fmt_ms(ref['median'])} ({fmt_ms(ref['max'])})" if ref else "–"]))
        add(table([""] + names + ["reference"], rows) + "\n")
    add(
        "The reference column is the load client's own floor: a server with no framework, no database and no HTML, written against the socket interface, measured by the same client on the same cores. "
        f"⁽ᶠ⁾ marks a figure within {FLOOR:g} times the reference: it is the client's and the kernel's as much as the framework's, and a framework that is compared with it is at least that far behind. "
        "⁽ᶜ⁾ marks a measure in which a thread of the load client was busier than 80 % of a hardware thread: it is left out of the comparison.\n"
    )

    rows = []
    cells = [[cell(i, "default", n, lambda r: r["fanout"]["bytes_per_update"], lambda r: f"{r['fanout']['bytes_per_update']:,.0f}") for i in ids] for n in audiences[:1]]
    rows.append(["Bytes a watcher receives per change"] + [c[1] for c in cells[0]])
    rows.append(["Bytes a watcher receives per second while nothing changes"] + [cell(i, "default", audiences[0], lambda r: r["idle"]["bytes_per_watcher_second"], lambda r: f"{r['idle']['bytes_per_watcher_second']:.1f}")[1] for i in ids])
    sizes = [impls[i].get("response_body_bytes", {}) for i in ids]
    if all("script" in s for s in sizes):
        rows.append(["JavaScript the page loads for live updates, bytes"] + [f"{s['script']:,}" for s in sizes])
        rows.append(["The page of a board, bytes"] + [f"{s['board_html']:,}" for s in sizes])
    add("What travels. None of this is compared: a framework that sends the whole board, or ships a library that does more than live updates, is not ranked by it.\n")
    add(table([""] + names, rows) + "\n")

    add("### What N open pages cost while nothing changes\n")
    add(f"N watchers attached, no change for {settings['idle_seconds']} s. CPU is the server's whole process tree in cores, with whatever keep-alives it sends by default; memory is its resident set size at the end.\n")
    chart("watch_memory", "Memory of the server with N pages open", "Lower is better. Resident set size of the server's process tree with N watchers attached and nothing changing. Each audience has its own axis. Default start of each framework.", "MB")
    add("@@chart watch_memory@@")
    rows = []
    held = {}
    for n in audiences:
        cells = [cell(i, "default", n, lambda r: r["idle"]["memory"]["rss"] / MB, lambda r: f"{r['idle']['memory']['rss'] / MB:,.0f} MB") for i in ids]
        values = [c[0] if c[0] is not None else (of(i, "default")["audiences"][str(n)]["idle"]["memory"]["rss"] / MB if of(i, "default")["audiences"].get(str(n), {}).get("idle") else None) for c, i in zip(cells, ids)]
        for i, v in zip(ids, values):
            if v is not None:
                held.setdefault(i, {})[n] = v
        texts = [f"{v:,.0f} MB" if v is not None else c[1] for v, c in zip(values, cells)]
        metric(f"memory with {n:,} pages open", values, False, "memory with pages open", texts, headline=n == audiences[-1], unit="MB", chart_key="watch_memory", panel=f"{n:,} watchers")
        rows.append([f"Memory, {n:,} watchers"] + bold_best(values, texts))
    per = []
    for i in ids:
        ns = sorted(held.get(i, {}))
        per.append((held[i][ns[-1]] - held[i][ns[0]]) * 1024 / (ns[-1] - ns[0]) if len(ns) > 1 else None)
    texts = [f"{v:,.1f} KB" if v is not None else "–" for v in per]
    metric("memory per open page", per, False, "memory with pages open", texts, unit="KB")
    rows.append(["Memory per watcher (largest audience held less the smallest)"] + bold_best(per, texts))
    for n in audiences:
        cpus = [of(i, "default")["audiences"].get(str(n), {}).get("idle", {}).get("server_cpu_cores") for i in ids]
        texts = [f"{v:.3f} cores" if v is not None else "–" for v in cpus]
        if n == audiences[-1]:
            # Under a hundredth of a core the differences are the sampling of the kernel's CPU accounting:
            # anything below counts as a hundredth in the comparison, and the table keeps what was read.
            metric(f"CPU with {n:,} pages open and nothing changing", [max(v, 0.01) if v is not None else None for v in cpus], False, "CPU with pages open", texts, unit="cores")
        rows.append([f"CPU, {n:,} watchers"] + bold_best(cpus, texts))
    add(table([""] + names, rows) + "\n")

    add("### Writes with watchers attached\n")
    s0 = of(ids[0], "default").get("sustained", {})
    add(
        f"{s0.get('watchers', 1000):,} watchers, {SUSTAINED_WATCHERS_PER_BOARD} on each of the {BOARDS} boards. {s0.get('writers', WRITERS)} connections change titles as fast as they are answered, board after board. "
        "Delivery is the time from a write to each watcher that received it. A framework may merge changes that follow each other closely, and a change that is overtaken by a newer state of the same task before it is sent never arrives: "
        "the share that arrived says how many did, and every watcher must end with the last state of every task.\n"
    )
    for setup in setups:
        compared = setup == "default"
        if not compared:
            add("**All cores**\n")
        runs = [of(i, setup).get("sustained") for i in ids]

        def take(value, text):
            out = []
            for i, r in zip(ids, runs):
                if not r:
                    out.append((None, "–"))
                elif not r["held"]:
                    notes.append(f"{impls[i]['name']}, writes with watchers attached{'' if compared else ' (' + setup + ')'}: not held. {r['why'][0].upper() + r['why'][1:]}.")
                    out.append((None, "not held"))
                elif r.get("missed"):
                    notes.append(f"{impls[i]['name']}, writes with watchers attached{'' if compared else ' (' + setup + ')'}: no number, because something was missed: {r['missed']}.")
                    out.append((None, "missed"))
                else:
                    mark = " ⁽ᶜ⁾" if r.get("limited_by_client") else ""
                    out.append((None if mark else value(r), text(r) + mark))
            return [o[0] for o in out], [o[1] for o in out]

        if compared:
            chart("sustained", "Writes per second with 1,000 pages watching", "Higher is better. Eight connections writing as fast as they are answered, ten watchers on each of the hundred boards. Default start of each framework.", "writes/s")
            add("@@chart sustained@@")
        rows = []
        values, texts = take(lambda r: r["writes_per_second"], lambda r: f"{r['writes_per_second']:,.0f}")
        if compared:
            metric("writes per second with 1,000 watchers attached", values, True, "writes with watchers attached", texts, headline=True, unit="writes/s", chart_key="sustained")
        rows.append(["Writes per second"] + bold_best(values, texts, True))
        for key in ("p50", "p99"):
            values, texts = take(lambda r: r["delivery_ms"][key] if r["deliveries"] else None, lambda r: fmt_ms(r["delivery_ms"][key]) if r["deliveries"] else "–")
            if compared:
                metric(f"{key} time from a write to a watcher, under sustained writes", values, False, "writes with watchers attached", texts, unit="ms")
            rows.append([f"Write to watcher, {key}"] + bold_best(values, texts))
        rows.append(["Share of the changes that arrived at their watchers"] + take(lambda r: 0, lambda r: f"{100 * r['deliveries'] / max(r['deliveries_if_none_were_merged'], 1):.0f} %")[1])
        rows.append(["Updates still arriving after the last write, for"] + take(lambda r: 0, lambda r: f"{r['seconds_to_catch_up']:.1f} s" if "seconds_to_catch_up" in r else "–")[1])
        rows.append(["Bytes sent to watchers per write"] + take(lambda r: 0, lambda r: f"{r['bytes_per_write']:,.0f}")[1])
        rows.append(["CPU of the server, cores"] + take(lambda r: 0, lambda r: f"{r['server_cpu_cores']:.1f}")[1])
        rows.append(["Busiest thread of the load client"] + take(lambda r: 0, lambda r: f"{100 * max(r['reader_cpu'] + r['writer_cpu']):.0f} %")[1])
        add(table([""] + names, rows) + "\n")
    if notes:
        add("**Not held, or no number**\n")
        L.extend(f"- {n}" for n in dict.fromkeys(notes))
        add("")
    return L
