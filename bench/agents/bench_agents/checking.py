"""What a task's hidden checks are written with.

A task's `checks.py` defines `checks(t)`. `t` talks to the built and running app over HTTP, like any
client, and may look at the app's SQLite file read-only. Nothing here knows which stack is running,
so the same checks judge every stack. Every `t.check` is one named result; a task is solved when
all of them pass.
"""

import http.client
import json
import sqlite3
import threading
import time
import traceback
from contextlib import contextmanager
from html.parser import HTMLParser


class Response:
    def __init__(self, status, headers, body, seconds):
        self.status, self.headers, self.body, self.seconds = status, headers, body, seconds
        self.text = body.decode("utf-8", "replace")
        self.type = (headers.get("content-type") or "").split(";")[0].strip().lower()
        try:
            self.json = json.loads(body)
        except ValueError:
            self.json = None

    def get(self, *keys, default=None):
        """A value inside the JSON body, or `default` when the path is not there."""
        value = self.json
        for key in keys:
            if isinstance(value, dict) and key in value:
                value = value[key]
            elif isinstance(value, list) and isinstance(key, int) and -len(value) <= key < len(value):
                value = value[key]
            else:
                return default
        return value

    def __repr__(self):
        return f"<{self.status} {self.type} {self.text[:200]!r}>"


class Rows(HTMLParser):
    """The rows of every table on a page, each as the list of its cells' text."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.rows, self.row, self.cell = [], None, None

    def handle_starttag(self, tag, attrs):
        if tag == "tr":
            self.row = []
        elif tag in ("td", "th") and self.row is not None:
            self.cell = []

    def handle_endtag(self, tag):
        if tag in ("td", "th") and self.cell is not None and self.row is not None:
            self.row.append(" ".join("".join(self.cell).split()))
            self.cell = None
        elif tag == "tr" and self.row is not None:
            self.rows.append(self.row)
            self.row = None

    def handle_data(self, data):
        if self.cell is not None:
            self.cell.append(data)


def table_rows(page):
    parser = Rows()
    parser.feed(page)
    return parser.rows


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def money(cents):
    return f"{cents // 100:,}.{cents % 100:02d}"


class T:
    def __init__(self, port, db_path, server_alive=lambda: True):
        self.port, self.db_path, self.server_alive = port, str(db_path), server_alive
        self.results = []
        self._prefix = ""

    # ---- talking to the app

    def request(self, method, path, actor=None, role="user", json_body=None, accept="application/json", headers=None, body=None, timeout=30):
        """One request. `actor` is a user id (None: signed out)."""
        h = {"Accept": accept}
        if actor is not None:
            h["x-kumi-actor"] = f"{actor}:{role}"
        if json_body is not None:
            body = compact(json_body)
            h["Content-Type"] = "application/json"
        h.update(headers or {})
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)
        t0 = time.perf_counter()
        try:
            conn.request(method, path, body=body, headers=h)
            r = conn.getresponse()
            data = r.read()
            return Response(r.status, {k.lower(): v for k, v in r.getheaders()}, data, time.perf_counter() - t0)
        finally:
            conn.close()

    def get(self, path, actor=None, **kw):
        return self.request("GET", path, actor, **kw)

    def post(self, path, actor=None, json_body=None, **kw):
        return self.request("POST", path, actor, json_body=json_body, **kw)

    def put(self, path, actor=None, json_body=None, **kw):
        return self.request("PUT", path, actor, json_body=json_body, **kw)

    def patch(self, path, actor=None, json_body=None, **kw):
        return self.request("PATCH", path, actor, json_body=json_body, **kw)

    def delete(self, path, actor=None, **kw):
        return self.request("DELETE", path, actor, **kw)

    def together(self, calls, threads=None):
        """Make the calls (functions without arguments) at the same moment; their results in order."""
        results = [None] * len(calls)
        gate = threading.Barrier(len(calls))

        def one(i):
            try:
                gate.wait(timeout=30)
                results[i] = calls[i]()
            except Exception as e:  # a refused connection is a result too
                results[i] = e

        workers = [threading.Thread(target=one, args=(i,)) for i in range(len(calls))]
        for w in workers:
            w.start()
        for w in workers:
            w.join()
        return results

    # ---- looking at the database, read-only

    def db(self):
        return sqlite3.connect(f"file:{self.db_path}?mode=ro", uri=True, timeout=10)

    def value(self, sql, args=()):
        con = self.db()
        try:
            row = con.execute(sql, args).fetchone()
            return row[0] if row else None
        finally:
            con.close()

    def rows(self, sql, args=()):
        con = self.db()
        try:
            return con.execute(sql, args).fetchall()
        finally:
            con.close()

    def tables(self):
        return {name for (name,) in self.rows("SELECT name FROM sqlite_master WHERE type = 'table'")}

    # ---- results

    def check(self, name, ok, detail=""):
        self.results.append({"name": self._prefix + name, "ok": bool(ok), "detail": "" if ok else str(detail)[:500]})
        return bool(ok)

    def eq(self, name, got, want):
        return self.check(name, got == want, f"got {_short(got)}, expected {_short(want)}")

    def status(self, name, response, status, error=None):
        """The response has this status and, when `error` is given, a JSON body whose `error` is that code."""
        ok = response.status == status and (error is None or response.get("error") == error)
        want = f"{status}" + (f" with error {error!r}" if error else "")
        return self.check(name, ok, f"got {response!r}, expected {want}")

    @contextmanager
    def group(self, name):
        """Checks that belong together. If one of them cannot even be made (the server is gone, an
        answer has another shape than the code expects), that is one failed check, not a crash."""
        before, self._prefix = self._prefix, self._prefix + name + ": "
        try:
            yield
        except Exception as e:
            where = traceback.extract_tb(e.__traceback__)[-1]
            self.results.append({"name": self._prefix + "could be checked", "ok": False, "detail": f"{type(e).__name__}: {e} (line {where.lineno})"[:500]})
        finally:
            self._prefix = before


def _short(value):
    text = value.decode("utf-8", "replace") if isinstance(value, bytes) else repr(value)
    return text if len(text) <= 240 else text[:240] + "…"
