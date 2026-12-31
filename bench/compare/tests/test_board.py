"""The live board's part of the harness (apps/board/app.py) and its load client (apps/board/watch.rs)."""

import json
import shutil
import socket
import subprocess
import tempfile
import time
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

import fixture
import charts
import report

board = report.app_module("board")
MB = 1 << 20


def audience(n, all_ms, memory_mb, held=True, missed="", limited=False):
    """What app.py's watch_once records for one audience, with round numbers."""
    if not held:
        return {"watchers": n, "held": False, "why": f"{n // 2:,} of {n:,} push connections were open after 60 s (0 refused, 0 lost)", "other_cpu_cores": 0.1}
    spread = lambda v: {"median": v, "max": v * 1.5, "min": v * 0.8}
    return {
        "watchers": n,
        "held": True,
        "idle": {"seconds": 20.0, "server_cpu_cores": 0.02, "memory": {"processes": 1, "rss": memory_mb * MB, "pss": memory_mb * MB, "hwm": memory_mb * MB}, "bytes_per_watcher_second": 1.5},
        "fanout": {"changes": [], "complete": 30, "all_ms": spread(all_ms), "half_ms": spread(all_ms / 2), "answered_ms": spread(0.5), "bytes_per_update": 81.0, "reader_cpu": [0.9 if limited else 0.1] * 4, "error": None, "server_cpu_cores": 0.5},
        "missed": missed,
        "limited_by_client": limited,
        "other_cpu_cores": 0.1,
    }


def sustained(writes, p50, missed=""):
    return {
        "watchers": 1000, "writers": 8, "held": True, "writes": writes * 20, "seconds": 20, "writes_per_second": float(writes), "answer_ms": {"p50": 1.0, "p99": 9.0},
        "deliveries": writes * 190, "deliveries_if_none_were_merged": writes * 200, "delivery_ms": {"p50": p50, "p90": p50 * 2, "p99": p50 * 4, "max": p50 * 8},
        "bytes_received": writes * 20 * 800, "bytes_per_write": 800.0, "reader_cpu": [0.2] * 4, "writer_cpu": [0.1] * 8, "errors": [], "server_cpu_cores": 1.5, "seconds_to_catch_up": 0.3, "missed": missed, "limited_by_client": False, "other_cpu_cores": 0.1,
    }  # fmt: skip


def results():
    """A results file with the board app in it: Kumi slow to fan out, axum at the client's floor, Express limited by the client at 10,000, Rails not holding 10,000 and missing at 1,000."""
    doc = fixture.results()
    floor = {str(n): {"all_ms": {"median": ms, "max": ms * 1.2, "min": ms * 0.9}, "half_ms": {"median": ms / 2, "max": ms, "min": ms / 3}} for n, ms in ((100, 1.0), (1000, 8.0), (10000, 60.0))}
    watch = {
        "kumi": ({100: audience(100, 12.0, 9), 1000: audience(1000, 100.0, 10), 10000: audience(10000, 1000.0, 21)}, sustained(7000, 50.0)),
        "axum": ({100: audience(100, 1.2, 10), 1000: audience(1000, 9.0, 29), 10000: audience(10000, 70.0, 215)}, sustained(5000, 1.0)),
        "express": ({100: audience(100, 3.0, 80), 1000: audience(1000, 30.0, 95), 10000: audience(10000, 300.0, 240, limited=True)}, sustained(3000, 2.0)),
        "rails": ({100: audience(100, 600.0, 400), 1000: audience(1000, 700.0, 450, missed="3 watchers lack 3 last changes"), 10000: audience(10000, 0, 0, held=False)}, sustained(300, 600.0, missed="12 watchers lost their connection")),
    }
    impls = {}
    for key, (audiences, writes) in watch.items():
        impl = {k: v for k, v in fixture.implementation(key).items() if k not in ("load",)}
        impl["response_body_bytes"] = {"board_html": 8000, "board_json": 5111, "update": 64, "script": 900}
        impl["watch"] = {"client_floor": floor, "open_file_limit": 524288, "settings": {"changes": 30, "idle_seconds": 20, "writers": 8}, "default": {"audiences": {str(n): r for n, r in audiences.items()}, "sustained": writes}}
        impls[key] = impl
    impls["rails"]["watch"]["all cores"] = {"audiences": {"100": audience(100, 300.0, 900)}, "sustained": sustained(900, 500.0)}
    doc["apps"]["board"] = {"title": "Live board", "endpoints": [], "measured": doc["apps"]["invoices"]["measured"], "tools": {}, "implementations": impls}
    return report.normalize(doc)


class Report(unittest.TestCase):
    def setUp(self):
        self.rep = report.app_report(results(), "board")
        self.page = "\n".join(self.rep["lines"])
        self.metrics = {m["label"]: m for m in self.rep["metrics"]}

    def test_the_fan_out_table_has_every_audience_and_the_reference(self):
        self.assertIn("|  | Kumi | axum | Express (Node) | Rails | reference |", self.page)
        row = next(line for line in self.page.split("\n") if line.startswith("| 10,000 watchers, to all"))
        self.assertEqual([c.strip() for c in row.split("|")[1:-1]], ["10,000 watchers, to all", "1,000 ms (1,500 ms)", "**70.0 ms (105 ms) ⁽ᶠ⁾**", "300 ms (450 ms) ⁽ᶜ⁾", "not held", "60.0 ms (72.0 ms)"])

    def test_a_figure_that_is_the_clients_is_not_compared(self):
        m = self.metrics["time from a write to all of 10,000 watchers"]
        self.assertEqual(m["values"], {"kumi": 1000.0, "axum": 70.0, "express": None, "rails": None})
        self.assertIn("at the load client's floor", m["texts"]["axum"])
        self.assertTrue(m["headline"])

    def test_no_number_for_a_measure_in_which_something_was_missed(self):
        self.assertIsNone(self.metrics["time from a write to all of 1,000 watchers"]["values"]["rails"])
        self.assertIsNone(self.metrics["writes per second with 1,000 watchers attached"]["values"]["rails"])
        self.assertIn("- Rails, 1,000 watchers: no number, because something was missed: 3 watchers lack 3 last changes.", self.page)
        self.assertIn("- Rails, writes with watchers attached: no number, because something was missed: 12 watchers lost their connection.", self.page)

    def test_an_audience_that_is_not_held_is_said_with_the_reason(self):
        self.assertIn("- Rails, 10,000 watchers: not held. 5,000 of 10,000 push connections were open after 60 s (0 refused, 0 lost).", self.page)
        self.assertEqual(self.page.count("- Rails, 10,000 watchers: not held."), 1)

    def test_memory_per_watcher_is_the_largest_audience_held_less_the_smallest(self):
        m = self.metrics["memory per open page"]
        self.assertAlmostEqual(m["values"]["axum"], (215 - 10) * 1024 / 9900)
        self.assertAlmostEqual(m["values"]["rails"], (450 - 400) * 1024 / 900)  # 10,000 was not held: the largest held is 1,000

    def test_kumi_is_listed_behind_where_it_is(self):
        behind = " ".join(item["text"] for item in self.rep["verdicts"]["behind"])
        ahead = " ".join(item["text"] for item in self.rep["verdicts"]["ahead"])
        self.assertIn("time from a write to all of 10,000 watchers", behind)
        self.assertIn("memory with 10,000 pages open", ahead)
        self.assertIn("writes per second with 1,000 watchers attached", ahead)

    def test_idle_cpu_under_a_hundredth_of_a_core_is_not_ranked(self):
        doc = results()
        impls = doc["apps"]["board"]["implementations"]
        for key, cores in (("kumi", 0.007), ("axum", 0.0), ("express", 0.003), ("rails", 0.5)):
            impls[key]["watch"]["default"]["audiences"]["100"]["idle"]["server_cpu_cores"] = cores
            impls[key]["watch"]["default"]["audiences"]["10000" if key != "rails" else "100"]["idle"]["server_cpu_cores"] = cores
        m = {x["label"]: x for x in report.app_report(doc, "board")["metrics"]}["CPU with 10,000 pages open and nothing changing"]
        self.assertEqual((m["values"]["kumi"], m["values"]["axum"], m["values"]["express"]), (0.01, 0.01, 0.01))
        self.assertEqual(m["texts"]["kumi"], "0.007 cores")

    def test_the_sustained_table_says_how_long_updates_kept_arriving(self):
        row = next(line for line in self.page.split("\n") if line.startswith("| Updates still arriving after the last write, for"))
        self.assertEqual([c.strip() for c in row.split("|")[2:-1]], ["0.3 s", "0.3 s", "0.3 s", "missed"])

    def test_the_all_cores_start_has_tables_of_its_own_and_is_not_compared(self):
        self.assertIn("**All cores**", self.page)
        self.assertNotIn("(all cores)", " ".join(self.metrics))

    def test_the_charts_are_drawn_from_the_same_numbers(self):
        specs = self.rep["charts"]
        self.assertLessEqual({"fanout", "watch_memory", "sustained"}, set(specs))
        self.assertEqual([p["label"] for p in specs["fanout"]["panels"]], ["100 watchers", "1,000 watchers", "10,000 watchers"])
        for key in ("fanout", "watch_memory", "sustained"):
            self.assertIn(f"@@chart {key}@@", self.rep["lines"])
            for theme in report.THEMES:
                svg = charts.render(specs[key], theme)
                ET.fromstring(svg)
                self.assertEqual(svg, charts.render(report.app_report(results(), "board")["charts"][key], theme))
        last = {row["id"]: row for row in specs["fanout"]["panels"][-1]["rows"]}
        self.assertEqual((last["kumi"]["value"], last["kumi"]["low"], last["kumi"]["high"]), (1000.0, 800.0, 1500.0))
        self.assertIsNone(last["rails"]["value"])
        self.assertEqual(last["rails"]["text"], "not held")

    def test_an_app_without_watcher_measures_reports_none(self):
        doc = results()
        for impl in doc["apps"]["board"]["implementations"].values():
            del impl["watch"]
        self.assertNotIn("### A write to every watcher\n", report.app_report(doc, "board")["lines"])


class Harness(unittest.TestCase):
    def test_the_request_that_opens_an_event_stream(self):
        live = {"transport": "sse", "path": "/boards/{board}/events", "headers": {"Accept": "text/event-stream"}}
        request, frames = board.push_request(live, {"board": 7, "port": 18550})
        self.assertEqual(request, b"GET /boards/7/events HTTP/1.1\r\nHost: 127.0.0.1:18550\r\nAccept: text/event-stream\r\nx-kumi-actor: {actor}:user\r\n\r\n")
        self.assertEqual(frames, [])
        self.assertNotIn(b"x-kumi-actor", board.push_request(live, {"board": 7, "port": 18550}, signed_in=False)[0])

    def test_the_request_that_opens_a_websocket_and_what_is_sent_after_it(self):
        live = json.loads((fixture.COMPARE / "apps" / "board" / "rails" / "bench.json").read_text())["live"]
        request, frames = board.push_request(live, {"board": 3, "port": 18551, "stream": "IloyUT09Ig==--0f3b"})
        head = request.decode().split("\r\n")
        self.assertEqual(head[0], "GET /cable HTTP/1.1")
        for line in ("Origin: https://127.0.0.1:18551", "Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13", "x-kumi-actor: {actor}:user"):
            self.assertIn(line, head)
        self.assertEqual(json.loads(json.loads(frames[0])["identifier"]), {"channel": "Turbo::StreamsChannel", "signed_stream_name": "IloyUT09Ig==--0f3b"})

    def test_the_plan_names_every_group_of_watchers(self):
        text = board.plan_text(18550, "sse", "0a", [(1, 100, 1, True, b"GET /a", []), (2, 1, 0, False, b"GET /b", [b"hi"])], 4)
        self.assertEqual(text.splitlines(), ["port 18550", "transport sse", "scenario 0a", "threads 4", "rate 500", "tasks_per_board 60", "group 1 100 1 expect 474554202f61", "group 2 1 0 ignore 474554202f62 6869"])

    def test_the_figures_of_a_fan_out_measure(self):
        fan = {"changes": [{"sequence": n, "answered_ms": 0.5, "half_ms": h, "all_ms": a, "reached": 100, "bytes": 8100} for n, (h, a) in enumerate([(1.0, 2.0), (2.0, 4.0), (3.0, None)])], "reader_cpu": [0.1], "error": None}
        f = board.summarize_fanout(fan, 100)
        self.assertEqual((f["complete"], f["all_ms"], f["half_ms"]["median"], f["bytes_per_update"]), (2, {"median": 3.0, "max": 4.0, "min": 2.0}, 2.0, 81.0))

    def test_nothing_missed_is_said_in_words(self):
        quiet = {"watchers_behind": 0, "updates_missing": 0, "watchers_not_open": 0, "foreign_tokens": 0}
        self.assertEqual(board.nothing_missed(quiet, {"lost": 0}), "")
        self.assertEqual(board.nothing_missed({**quiet, "watchers_behind": 2, "updates_missing": 5}, {"lost": 0}), "2 watchers lack 5 last changes")
        self.assertEqual(board.nothing_missed({**quiet, "watchers_not_open": 1, "foreign_tokens": 4}, {"lost": 1}), "1 watchers lost their connection; 4 changes of another board arrived")

    def test_what_a_reader_sees_on_a_page(self):
        text = board.page_text("<style>.todo{}</style><h2>todo</h2><li>Fix &lt;b&gt; &amp; more</li><script>const todo = 'done';</script>")
        self.assertEqual(text.split(), ["todo", "Fix", "<b>", "&", "more"])

    def test_every_implementation_describes_its_push_connection(self):
        for cfg in sorted((fixture.COMPARE / "apps" / "board").glob("*/bench.json")):
            live = json.loads(cfg.read_text()).get("live")
            self.assertIsNotNone(live, cfg)
            self.assertIn(live["transport"], ("sse", "websocket"), cfg)
            self.assertTrue("{board}" in live["path"] or "extract" in live, cfg)
            board.push_request(live, {"board": 1, "port": 1, "stream": "x"})


@unittest.skipUnless(shutil.which("rustc"), "the load client is built with rustc")
class LoadClient(unittest.TestCase):
    """watch.rs against its own reference server: a few watchers on two boards, and what it reports."""

    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.tool = Path(cls.dir.name) / "board-watch"
        subprocess.run(["rustc", "--edition", "2024", "-C", "opt-level=1", "-o", str(cls.tool), str(fixture.COMPARE / "apps" / "board" / "watch.rs")], check=True, capture_output=True, cwd=fixture.COMPARE)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            cls.port = s.getsockname()[1]
        cls.server = subprocess.Popen([str(cls.tool), "serve", str(cls.port), "2"])
        for _ in range(200):
            with socket.socket() as s:
                if s.connect_ex(("127.0.0.1", cls.port)) == 0:
                    break
            time.sleep(0.02)

    @classmethod
    def tearDownClass(cls):
        cls.server.kill()
        cls.server.wait()
        cls.dir.cleanup()

    def client(self, groups, scenario="0c"):
        live = {"transport": "sse", "path": "/boards/{board}", "headers": {"Accept": "text/event-stream"}}
        plan = Path(self.dir.name) / f"{self.id()}.plan"
        plan.write_text(board.plan_text(self.port, "sse", scenario, [(b, n, actor, expect, *board.push_request(live, {"board": b, "port": self.port})) for b, n, actor, expect in groups], 2))
        p = subprocess.Popen([str(self.tool), "run", str(plan)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.addCleanup(lambda: (p.kill(), p.wait(), p.stdin.close(), p.stdout.close()))

        def ask(command):
            p.stdin.write(command.encode() + b"\n")
            p.stdin.flush()
            return json.loads(p.stdout.readline())

        return ask

    def test_every_watcher_of_a_board_gets_its_changes_and_no_other(self):
        ask = self.client([(1, 20, 1, True), (2, 5, 21, True)])
        self.assertEqual({k: v for k, v in ask("attach 10").items() if k != "seconds"}, {"watchers": 25, "open": 25, "refused": 0, "lost": 0})
        self.assertTrue(ask("probe 10")["ok"])
        fan = ask("fanout 1 3 10 10")
        self.assertEqual(fan["audience"], 20)
        self.assertIsNone(fan["error"])
        self.assertEqual([c["reached"] for c in fan["changes"]], [20, 20, 20])
        for change in fan["changes"]:
            self.assertGreater(change["all_ms"], 0)
            self.assertLessEqual(change["half_ms"], change["all_ms"])
            self.assertGreaterEqual(change["bytes"], 20 * len("data: tok-0c-00000001\n\n"))
        settled = ask("settle 0.2 5")
        self.assertEqual({k: settled[k] for k in ("watchers_behind", "updates_missing", "watchers_not_open", "foreign_tokens", "unknown_tokens", "tokens_of_another_scenario")}, dict.fromkeys(("watchers_behind", "updates_missing", "watchers_not_open", "foreign_tokens", "unknown_tokens", "tokens_of_another_scenario"), 0))
        state = ask("state")
        self.assertEqual([w["board"] for w in state["watchers"]], [1] * 20 + [2] * 5)
        self.assertEqual({tuple(w["sequences"]) for w in state["watchers"][:20]}, {(5,)})  # the probe was 1 and 2; the three changes 3, 4, 5: the newest of the task
        self.assertEqual({tuple(w["sequences"]) for w in state["watchers"][20:]}, {(2,)})

    def test_sustained_writes_are_counted_and_nothing_is_missed(self):
        ask = self.client([(b, 3, (b - 1) * 3 + 1, True) for b in range(1, 6)], scenario="0d")
        self.assertEqual(ask("attach 10")["open"], 15)
        self.assertTrue(ask("probe 10")["ok"])
        r = ask("sustain 2 0.2 0.5 0.2 5")
        self.assertEqual(r["errors"], [])
        self.assertGreater(r["writes"], 10)
        self.assertEqual(r["deliveries_if_none_were_merged"], r["writes"] * 3)
        self.assertEqual(r["deliveries"], r["writes"] * 3)  # the reference server sends every change by itself
        self.assertLessEqual(r["delivery_ms"]["p50"], r["delivery_ms"]["p99"])
        self.assertEqual((r["settled"]["watchers_behind"], r["settled"]["watchers_not_open"], r["settled"]["foreign_tokens"]), (0, 0, 0))
        self.assertEqual((len(r["reader_cpu"]), len(r["writer_cpu"])), (2, 2))

    def test_a_change_the_watchers_never_got_is_reported_as_missed(self):
        ask = self.client([(1, 4, 1, True)], scenario="0e")
        self.assertEqual(ask("attach 10")["open"], 4)
        self.assertTrue(ask("probe 10")["ok"])
        ask("register 900 1 7")  # a change that was announced and never made
        settled = ask("settle 0.2 2")
        self.assertEqual((settled["watchers_behind"], settled["updates_missing"]), (4, 4))


if __name__ == "__main__":
    unittest.main()
