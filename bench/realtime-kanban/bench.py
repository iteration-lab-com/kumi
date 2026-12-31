#!/usr/bin/env python3
"""End-to-end functional + performance benchmark for Kumi Real-Time Kanban ERP."""

import argparse
import http.client
import json
import os
import queue
import re
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def rss_mb(pid: int) -> float:
    try:
        with open(f"/proc/{pid}/status", "r") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    kb = int(line.split()[1])
                    return kb / 1024.0
    except Exception:
        pass
    return 0.0


def pct(vals: list[float], p: float) -> float:
    s = sorted(vals)
    idx = min(len(s) - 1, max(0, int(len(s) * p + 0.999999) - 1))
    return s[idx]


class KeepAliveClient:
    """Persistent HTTP/1.1 keep-alive client (matching fetch() / ConvexHttpClient)."""

    def __init__(self, port: int) -> None:
        self.port = port
        self.conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)

    def req(
        self,
        method: str,
        path: str,
        body: dict | None = None,
        cookie: str | None = None,
        accept: str = "application/json",
    ) -> tuple[int, dict[str, str], bytes]:
        headers = {
            "Accept": accept,
            "Origin": f"http://127.0.0.1:{self.port}",
            "Connection": "keep-alive",
        }
        if cookie:
            headers["Cookie"] = cookie
        payload = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            payload = json.dumps(body).encode()
        for attempt in range(2):
            try:
                self.conn.request(method, path, body=payload, headers=headers)
                resp = self.conn.getresponse()
                data = resp.read()
                hdrs = {k.lower(): v for k, v in resp.getheaders()}
                cookies = resp.headers.get_all("Set-Cookie") or []
                if cookies:
                    hdrs["set-cookie"] = "; ".join(c.split(";", 1)[0] for c in cookies)
                return resp.status, hdrs, data
            except (http.client.HTTPException, OSError):
                self.conn.close()
                self.conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
                if attempt == 1:
                    raise
        raise RuntimeError("unreachable")

    def close(self) -> None:
        self.conn.close()


def wait_health(port: int, proc: subprocess.Popen, timeout: float = 10.0) -> float:
    t0 = time.monotonic()
    while time.monotonic() - t0 < timeout:
        if proc.poll() is not None:
            raise RuntimeError(f"server exited early ({proc.returncode})")
        try:
            c = KeepAliveClient(port)
            st, _, _ = c.req("GET", "/_kumi/health")
            c.close()
            if st == 200:
                return (time.monotonic() - t0) * 1000.0
        except Exception:
            time.sleep(0.005)
    raise RuntimeError("server did not become healthy in time")


def start_server(bin_path: str, db_path: str, schema_path: str, port: int) -> tuple[subprocess.Popen, float]:
    env = os.environ.copy()
    env.update(
        {
            "KUMI_ADDR": f"127.0.0.1:{port}",
            "KUMI_DB": db_path,
            "KUMI_BASELINE": schema_path,
            "KUMI_SECRET": "bench-secret-realtime-kanban-0123456789abcdef",
            "KUMI_LOG": "error",
        }
    )
    t0 = time.monotonic()
    proc = subprocess.Popen(
        [bin_path],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    wait_health(port, proc)
    return proc, (time.monotonic() - t0) * 1000.0


def sign_in(client: KeepAliveClient, email: str) -> str:
    st, hdrs, body = client.req("POST", "/auth/switch", body={"email": email})
    assert st == 200, f"sign_in {email} failed: {st} {body!r}"
    cookie = hdrs.get("set-cookie", "")
    assert cookie, f"no session cookie returned for {email}"
    return cookie


def move_latency_ms(
    events: queue.Queue[tuple[float, str, str]], sent: float, card: int, column: int, version: int
) -> float:
    """Match the moved card in a full page or a replacement tag in a patch."""
    deadline = sent + 5.0
    expected = (f'data-card-id="{card}"', f'data-column-id="{column}"', f'data-version="{version}"')
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            received, kind, payload = events.get(timeout=remaining)
        except queue.Empty:
            break
        if not sent <= received <= deadline or kind not in ("html", "patch"):
            continue
        for match in re.finditer(r"<article\b[^>]*>", payload):
            tag = match.group()
            if all(attr in tag for attr in expected):
                return (received - sent) * 1000.0
    raise AssertionError(f"Window B missed SSE for card {card} in column {column} at v{version}")


def main() -> None:
    ap = argparse.ArgumentParser(description="Kumi Real-Time Kanban + Mini-ERP benchmark")
    ap.add_argument("--kumi", default=os.environ.get("KUMI_BIN", "kumi"), help="path to kumi binary")
    ap.add_argument("--rebuild", action="store_true", help="force rebuild of the release binary")
    ap.add_argument("--small-moves", type=int, default=100, help="move samples on 16-card board (default 100)")
    ap.add_argument("--full-moves", type=int, default=50, help="move samples on 10k full-reindex board (default 50)")
    ap.add_argument("--frac-moves", type=int, default=100, help="move samples on 10k fractional board (default 100)")
    args = ap.parse_args()

    app_dir = os.path.dirname(os.path.abspath(__file__))
    bin_path = os.path.join(app_dir, ".kumi", "release", "realtime_kanban")
    schema_path = os.path.join(app_dir, "schema.sql")

    if args.rebuild or not os.path.exists(bin_path):
        print(f"Building release binary with {args.kumi}...", file=sys.stderr)
        cmd = [args.kumi, "build", "--release"]
        if args.rebuild:
            cmd.append("--fresh")
        subprocess.run(cmd, cwd=app_dir, check=True)

    bin_mb = os.path.getsize(bin_path) / (1024 * 1024)

    # Measure cold start (median of 5)
    cold_starts: list[float] = []
    with tempfile.TemporaryDirectory() as tmp:
        for i in range(5):
            p = free_port()
            db = os.path.join(tmp, f"cold-{i}.db")
            proc, ms = start_server(bin_path, db, schema_path, p)
            cold_starts.append(ms)
            proc.terminate()
            proc.wait(timeout=5)
    cold_median = statistics.median(cold_starts)

    # Main benchmark server
    with tempfile.TemporaryDirectory() as tmp:
        port = free_port()
        db = os.path.join(tmp, "bench.db")
        proc, _ = start_server(bin_path, db, schema_path, port)
        client = KeepAliveClient(port)
        try:
            time.sleep(0.1)
            idle_rss = rss_mb(proc.pid)

            # 1. Auth & RBAC + Multi-tenant + 409 Conflict checks
            ada = sign_in(client, "ada@acme.test")
            bo = sign_in(client, "bo@acme.test")
            clara = sign_in(client, "clara@acme.test")
            devon = sign_in(client, "devon@globex.test")

            st, _, _ = client.req("POST", "/api/cards", body={"board_id": 1, "column_id": 1, "title": "Denied"}, cookie=clara)
            assert st == 403, f"expected 403 for viewer create, got {st}"
            st, _, _ = client.req("GET", "/api/boards/1/search?q=VAT", cookie=devon)
            assert st == 404, f"expected 404 for cross-tenant search, got {st}"
            st, _, _ = client.req("DELETE", "/api/cards/16", cookie=bo)
            assert st == 403, f"expected 403 for member delete, got {st}"
            st, _, data = client.req(
                "POST",
                "/api/cards/1/update",
                body={"title": "Stale v99", "priority": "high", "expected_version": 99},
                cookie=ada,
            )
            assert st == 409, f"expected 409 conflict, got {st}"
            assert json.loads(data)["current"]["version"] == 1

            # 1b. Open Window B SSE stream
            sse_events: queue.Queue[tuple[float, str, str]] = queue.Queue()
            sse_ready = threading.Event()
            sse_stop = threading.Event()

            def sse_reader() -> None:
                s = socket.create_connection(("127.0.0.1", port), timeout=10.0)
                req_bytes = (
                    f"GET /boards/1 HTTP/1.1\r\n"
                    f"Host: 127.0.0.1:{port}\r\n"
                    f"Accept: text/event-stream\r\n"
                    f"Cookie: {bo}\r\n"
                    f"Connection: keep-alive\r\n\r\n"
                ).encode()
                s.sendall(req_bytes)
                f = s.makefile("rb")
                status_line = f.readline().decode("utf-8", "replace")
                assert "200" in status_line, f"SSE connect failed: {status_line}"
                while True:
                    line = f.readline()
                    if not line or line in (b"\r\n", b"\n"):
                        break
                sse_ready.set()
                ev_type = ""
                ev_data: list[str] = []
                while not sse_stop.is_set():
                    try:
                        line = f.readline()
                    except socket.timeout:
                        continue
                    if not line:
                        break
                    text = line.decode("utf-8", "replace").rstrip("\r\n")
                    if text.startswith("event:"):
                        ev_type = text[6:].strip()
                    elif text.startswith("data:"):
                        ev_data.append(text[5:].lstrip(" "))
                    elif text == "":
                        if ev_type or ev_data:
                            sse_events.put((time.monotonic(), ev_type, "\n".join(ev_data)))
                            ev_type = ""
                            ev_data = []
                s.close()

            t_sse = threading.Thread(target=sse_reader, daemon=True)
            t_sse.start()
            assert sse_ready.wait(timeout=5.0), "SSE stream did not open"
            time.sleep(0.15)
            while not sse_events.empty():
                sse_events.get_nowait()

            # 2. Baseline 16-card board: atomic moves + 2-window SSE sync (verified payload)
            col_ids = [1, 2, 3, 4]
            st, _, card_data = client.req("GET", "/api/cards/1", cookie=ada)
            ver = json.loads(card_data)["version"]
            small_write_ms: list[float] = []
            small_sse_ms: list[float] = []
            for i in range(args.small_moves):
                target_col = col_ids[(i + 1) % 4]
                t_send = time.monotonic()
                st, _, body = client.req(
                    "POST",
                    "/api/cards/1/move",
                    body={
                        "target_column_id": target_col,
                        "target_position": 0,
                        "expected_version": ver,
                        "client_sent_at": int(time.time() * 1000),
                        "reindex_mode": "full",
                    },
                    cookie=ada,
                )
                small_write_ms.append((time.monotonic() - t_send) * 1000.0)
                assert st == 200, f"small move failed: {st} {body!r}"
                ver = json.loads(body)["version"]
                small_sse_ms.append(move_latency_ms(sse_events, t_send, 1, target_col, ver))
                time.sleep(0.02)
                while not sse_events.empty():
                    sse_events.get_nowait()

            # 3. Seed 10,000 ERP cards + FTS5 index
            t0 = time.monotonic()
            st, _, seed_body = client.req(
                "POST",
                "/api/boards/1/seed",
                body={"mode": "seed", "count": 10000, "client_sent_at": int(time.time() * 1000)},
                cookie=ada,
            )
            seed_ms = (time.monotonic() - t0) * 1000.0
            assert st == 200, f"seed failed: {st} {seed_body!r}"
            total_cards = json.loads(seed_body)["total_cards"]
            assert total_cards >= 10016, f"expected >= 10016 cards, got {total_cards}"
            time.sleep(0.2)
            while not sse_events.empty():
                sse_events.get_nowait()

            # 4. Read benchmarks over 10,016 cards (both cached repeat AND uncached unique/fresh)
            # 4a. Uncached board read (40 distinct pages so every request misses the response cache)
            board_uncached_ms: list[float] = []
            for i in range(40):
                p_num = i + 2
                t0 = time.monotonic()
                st, _, _ = client.req("GET", f"/boards/1?page={p_num}&sort=position", cookie=ada, accept="text/html")
                board_uncached_ms.append((time.monotonic() - t0) * 1000.0)
                assert st == 200

            # 4b. Cached repeat board read (`GET /boards/1`, strictly table-gen invalidated)
            # Warm 1 request, then measure 100 repeats
            st, _, _ = client.req("GET", "/boards/1", cookie=ada, accept="text/html")
            assert st == 200
            board_read_ms: list[float] = []
            for _ in range(100):
                t0 = time.monotonic()
                st, _, _ = client.req("GET", "/boards/1", cookie=ada, accept="text/html")
                board_read_ms.append((time.monotonic() - t0) * 1000.0)
                assert st == 200

            # 4c. Cached repeat FTS5 search (`q=Nordic+VAT&priority=urgent`, strictly table-gen invalidated)
            st, _, _ = client.req("GET", "/api/boards/1/search?q=Nordic+VAT&priority=urgent&page=1&limit=25", cookie=ada)
            assert st == 200
            fts_read_ms: list[float] = []
            for _ in range(200):
                t0 = time.monotonic()
                st, _, body = client.req("GET", "/api/boards/1/search?q=Nordic+VAT&priority=urgent&page=1&limit=25", cookie=ada)
                fts_read_ms.append((time.monotonic() - t0) * 1000.0)
                assert st == 200
                res = json.loads(body)
                assert res["total"] > 100

            # 4d. Uncached unique FTS5 searches (distinct invoice IDs every call — apples-to-apples vs Convex ftsUncached)
            fts_uncached_ms: list[float] = []
            for i in range(100):
                q = urllib.parse.quote_plus(f"INV-{10006 + i * 6} Nordic")
                t0 = time.monotonic()
                st, _, body = client.req("GET", f"/api/boards/1/search?q={q}&page=1&limit=25", cookie=ada)
                fts_uncached_ms.append((time.monotonic() - t0) * 1000.0)
                assert st == 200
                res = json.loads(body)
                assert res["total"] >= 1, f"expected >= 1 match for {q}, got {res}"

            # 4e. Zero-staleness cache invalidation proof: mutate card 1 and read BOTH cached endpoints immediately!
            marker = f"INV-4821 StrictCacheProof-{int(time.time() * 1000)}"
            st, _, upd = client.req(
                "POST",
                "/api/cards/1/update",
                body={"title": marker, "description": "Zero stale reads", "priority": "urgent", "expected_version": ver},
                cookie=ada,
            )
            assert st == 200, f"cache proof update failed: {st} {upd!r}"
            ver = json.loads(upd)["version"]
            st, _, html_after = client.req("GET", "/boards/1", cookie=ada, accept="text/html")
            assert st == 200 and marker.encode() in html_after, "board response cache served stale HTML after write!"
            st, _, fts_after = client.req("GET", "/api/boards/1/search?q=Nordic+VAT&priority=urgent&page=1&limit=25", cookie=ada)
            assert st == 200
            st, _, fts_marker = client.req("GET", f"/api/boards/1/search?q={urllib.parse.quote_plus(marker)}&page=1&limit=25", cookie=ada)
            assert st == 200 and json.loads(fts_marker)["total"] == 1, "FTS search cache served stale result after write!"
            time.sleep(0.15)
            while not sse_events.empty():
                sse_events.get_nowait()

            # 5a. Exact SPEC.md 10k move (~5,000-row sibling re-index + audit + job) + 2-window SSE
            full_write_ms: list[float] = []
            full_sse_ms: list[float] = []
            for i in range(args.full_moves):
                target_col = col_ids[(i + 2) % 4]
                t_send = time.monotonic()
                st, _, body = client.req(
                    "POST",
                    "/api/cards/1/move",
                    body={
                        "target_column_id": target_col,
                        "target_position": 0,
                        "expected_version": ver,
                        "client_sent_at": int(time.time() * 1000),
                        "reindex_mode": "full",
                    },
                    cookie=ada,
                )
                full_write_ms.append((time.monotonic() - t_send) * 1000.0)
                assert st == 200, f"full 10k move failed: {st} {body!r}"
                ver = json.loads(body)["version"]
                full_sse_ms.append(move_latency_ms(sse_events, t_send, 1, target_col, ver))
                time.sleep(0.04)
                while not sse_events.empty():
                    sse_events.get_nowait()

            # 5b. O(1) fractional 10k move (direct apples-to-apples vs Convex fractional mode) + 2-window SSE
            frac_write_ms: list[float] = []
            frac_sse_ms: list[float] = []
            for i in range(args.frac_moves):
                target_col = col_ids[(i + 3) % 4]
                t_send = time.monotonic()
                st, _, body = client.req(
                    "POST",
                    "/api/cards/1/move",
                    body={
                        "target_column_id": target_col,
                        "target_position": 0,
                        "expected_version": ver,
                        "client_sent_at": int(time.time() * 1000),
                        "reindex_mode": "fractional",
                    },
                    cookie=ada,
                )
                frac_write_ms.append((time.monotonic() - t_send) * 1000.0)
                assert st == 200, f"fractional 10k move failed: {st} {body!r}"
                ver = json.loads(body)["version"]
                frac_sse_ms.append(move_latency_ms(sse_events, t_send, 1, target_col, ver))
                time.sleep(0.02)
                while not sse_events.empty():
                    sse_events.get_nowait()

            sse_stop.set()
            loaded_rss = rss_mb(proc.pid)

            job_deadline = time.monotonic() + 5.0
            delivered = False
            while time.monotonic() < job_deadline:
                st, _, html_body = client.req("GET", "/boards/1", cookie=ada, accept="text/html")
                assert st == 200
                if b"delivered" in html_body:
                    delivered = True
                    break
                time.sleep(0.05)
            assert delivered, "expected background job dispatches to be delivered within 5 s"

            print("\n=== Kumi Real-Time Kanban + Mini-ERP Benchmark Scorecard ===")
            print("| Metric | Measured (Kumi SQLite WAL + FTS5 + SSE) |")
            print("|---|---:|")
            print(f"| Release binary size | {bin_mb:.2f} MB |")
            print(f"| Cold start to 200 health (median of 5) | {cold_median:.1f} ms |")
            print(f"| Idle RSS / Loaded RSS ({total_cards:,} cards + FTS5) | {idle_rss:.1f} MB / {loaded_rss:.1f} MB |")
            print(f"| Atomic card move (16-card board: reindex + audit + job) | p50 {pct(small_write_ms, 0.5):.2f} ms · p95 {pct(small_write_ms, 0.95):.2f} ms · p99 {pct(small_write_ms, 0.99):.2f} ms |")
            print(f"| 2-window SSE sync (16-card board: Win A move → Win B frame) | p50 {pct(small_sse_ms, 0.5):.2f} ms · p95 {pct(small_sse_ms, 0.95):.2f} ms · p99 {pct(small_sse_ms, 0.99):.2f} ms |")
            print(f"| Bulk seed 10,000 ERP cards + FTS5 index (1 tx) | {seed_ms:.1f} ms |")
            print(f"| Live board SSR read (10k rows, cached repeat) | p50 {pct(board_read_ms, 0.5):.2f} ms · p95 {pct(board_read_ms, 0.95):.2f} ms · p99 {pct(board_read_ms, 0.99):.2f} ms |")
            print(f"| Live board SSR read (10k rows, uncached pages) | p50 {pct(board_uncached_ms, 0.5):.2f} ms · p95 {pct(board_uncached_ms, 0.95):.2f} ms |")
            print(f"| FTS5 filtered+sorted search (10k rows, cached repeat) | p50 {pct(fts_read_ms, 0.5):.2f} ms · p95 {pct(fts_read_ms, 0.95):.2f} ms · p99 {pct(fts_read_ms, 0.99):.2f} ms |")
            print(f"| FTS5 filtered+sorted search (10k rows, uncached unique) | p50 {pct(fts_uncached_ms, 0.5):.2f} ms · p95 {pct(fts_uncached_ms, 0.95):.2f} ms |")
            print(f"| Atomic card move (10k-card board: ~5,000-row full reindex + audit + job) | p50 {pct(full_write_ms, 0.5):.2f} ms · p95 {pct(full_write_ms, 0.95):.2f} ms · p99 {pct(full_write_ms, 0.99):.2f} ms |")
            print(f"| 2-window SSE sync (10k-card board: full 5k reindex → Win B frame) | p50 {pct(full_sse_ms, 0.5):.2f} ms · p95 {pct(full_sse_ms, 0.95):.2f} ms · p99 {pct(full_sse_ms, 0.99):.2f} ms |")
            print(f"| Atomic card move (10k-card board: O(1) fractional + audit + job) | p50 {pct(frac_write_ms, 0.5):.2f} ms · p95 {pct(frac_write_ms, 0.95):.2f} ms · p99 {pct(frac_write_ms, 0.99):.2f} ms |")
            print(f"| 2-window SSE sync (10k-card board: O(1) fractional → Win B frame) | p50 {pct(frac_sse_ms, 0.5):.2f} ms · p95 {pct(frac_sse_ms, 0.95):.2f} ms · p99 {pct(frac_sse_ms, 0.99):.2f} ms |")
            print("| Zero-staleness cache invalidation (write → immediate read) | PASS |")
            print("| RBAC (viewer 403, member delete 403, cross-tenant 404) | PASS |")
            print("| Optimistic concurrency (stale version 409 Conflict) | PASS |")
            print("| Durable background jobs (`jobs/dispatch_event`) | PASS |")
        finally:
            client.close()
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


if __name__ == "__main__":
    main()
