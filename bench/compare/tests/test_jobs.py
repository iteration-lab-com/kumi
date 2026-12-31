"""The jobs app's part of the harness: what can be tested without starting an implementation.

The mail sink over a real socket, the counting and judging of the kill test, the promises an
implementation declares, the client that sends on a fixed timetable, and the app's section of the report.
"""

import http.server
import json
import smtplib
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from email.message import EmailMessage
from pathlib import Path

import fixture
import charts
import report
import run

jobs = report.app_module("jobs")
sys.path.insert(0, str(fixture.COMPARE / "apps" / "jobs"))
import sink  # noqa: E402


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Sink(unittest.TestCase):
    def test_a_message_is_recorded_as_a_reader_would_see_it(self):
        raw = (
            b"From: welcome@example.com\r\nTo: ada@example.com\r\nSubject: =?UTF-8?B?V2VsY29tZSwgQWTDqQ==?=\r\nX-Account: 1001\r\n"
            b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nSGVsbG8gQWTDqSwgeW91ciBhY2NvdW50IDEwMDEgaXMgcmVhZHku\r\n"
        )
        m = sink.parse(raw, "welcome@example.com", ["ada@example.com"], 5)
        self.assertEqual((m["subject"], m["x_account"], m["body"], m["ms"]), ("Welcome, Adé", "1001", "Hello Adé, your account 1001 is ready.", 5))
        self.assertEqual((m["mail_from"], m["rcpt_to"]), ("welcome@example.com", ["ada@example.com"]))
        plain = sink.parse(b"Subject: Hi\r\n\r\nOne line.\r\n", "a@b", ["c@d"], 1)
        self.assertEqual((plain["subject"], plain["x_account"], plain["body"]), ("Hi", None, "One line."))
        self.assertEqual(sink.angle(" <a@b.c> SIZE=10"), "a@b.c")

    def test_the_sink_takes_mail_over_smtp_and_records_each_message_once(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, port = Path(tmp) / "mail.jsonl", free_port()
            p = subprocess.Popen([sys.executable, str(fixture.COMPARE / "apps" / "jobs" / "sink.py"), str(port), str(out)])
            try:
                deadline = time.monotonic() + 10
                while run.port_free(port):
                    self.assertLess(time.monotonic(), deadline, "the sink did not start")
                    time.sleep(0.02)
                before = time.time_ns() // 1_000_000
                for n in (1, 2):
                    message = EmailMessage()
                    message["From"], message["To"], message["Subject"], message["X-Account"] = "welcome@example.com", f"n{n}@example.com", f"Welcome, N{n}", str(n)
                    message.set_content(f"Hello N{n}, your account {n} is ready.\n.A line that starts with a dot.")
                    with smtplib.SMTP("127.0.0.1", port) as smtp:
                        smtp.send_message(message)
                box = jobs.Mailbox()
                box.path = out
                got = box.read()
                self.assertEqual([(m["rcpt_to"], m["subject"], m["x_account"]) for m in got], [(["n1@example.com"], "Welcome, N1", "1"), (["n2@example.com"], "Welcome, N2", "2")])
                self.assertEqual(got[0]["body"], "Hello N1, your account 1 is ready.\n.A line that starts with a dot.")
                self.assertTrue(all(before <= m["ms"] <= time.time_ns() // 1_000_000 for m in got))
                self.assertEqual(len(box.read()), 2, "reading again adds nothing")
                self.assertEqual((box.mark(), box.since(1)), (2, got[1:]))
            finally:
                p.kill()
                p.wait()


def mail(to, account=None, subject="Welcome, Ada", body="Hello Ada, your account 7 is ready."):
    return {"ms": 1, "mail_from": "welcome@example.com", "rcpt_to": [to], "from": "welcome@example.com", "to": to, "subject": subject, "x_account": account, "body": body}


class Mails(unittest.TestCase):
    def test_a_message_belongs_to_the_account_in_its_header_or_else_to_its_recipient(self):
        emails = {7: "ada@example.com", 8: "grace@example.com"}
        got = jobs.by_account([mail("ada@example.com", "7"), mail("GRACE@example.com"), mail("ada@example.com", "999"), mail("nobody@example.com")], emails)
        self.assertEqual({k: len(v) for k, v in got.items()}, {7: 2, 8: 1, None: 1})

    def test_only_the_specified_mail_passes(self):
        good = mail("ada@example.com", "7")
        self.assertEqual(jobs.mail_problems(good, 7, "ada@example.com", "Ada", True), [])
        self.assertEqual(jobs.mail_problems({**good, "x_account": None}, 7, "ada@example.com", "Ada", False), [])
        self.assertEqual(len(jobs.mail_problems({**good, "x_account": None}, 7, "ada@example.com", "Ada", True)), 1)
        for wrong in ({"subject": "Welcome Ada"}, {"body": "Hello Ada, your account 7 is ready"}, {"mail_from": "other@example.com"}, {"rcpt_to": ["ada@example.com", "x@example.com"]}, {"from": "Someone <x@y.z>"}, {"to": "x@y.z"}):
            self.assertEqual(len(jobs.mail_problems({**good, **wrong}, 7, "ada@example.com", "Ada", True)), 1, wrong)


PROMISES = {
    "report": {"delivery": "exactly once", "source": "docs"},
    "mail": {"delivery": "at least once", "source": "docs"},
    "queueing": {"atomic": True, "source": "docs"},
    "schedule": {"missed": "once", "source": "docs"},
    "recovery_seconds": 60,
}


class KillTest(unittest.TestCase):
    def count(self):
        reports = {1: ("done", 1), 2: ("queued", 0), 3: ("done", 2), 4: ("queued", 0), 5: ("done", 1)}
        accounts = {1001: "a@example.com", 1002: "b@example.com", 1003: "c@example.com", 1004: "d@example.com"}
        mails = {1001: 1, 1002: 2, 1004: 0}
        return jobs.count_kill(reports, accounts, mails, acked_reports={1, 2, 3, 9}, acked_accounts={1001, 1002, 1003})

    def test_lost_twice_and_orphaned_are_counted_from_the_database_and_the_sink(self):
        c = self.count()
        # Reports: 2 was acknowledged and is still queued, 9 was acknowledged and is not there at all; 3 ran twice;
        # 4 was not acknowledged and never ran (5 was not acknowledged either, and is done: nothing wrong with it).
        self.assertEqual(c["reports"], {"acknowledged": 4, "lost": 2, "twice": 1, "orphaned": 1})
        # Mails: 1003 was acknowledged and has none; 1002 has two; 1004 was not acknowledged and has none.
        self.assertEqual(c["mails"], {"acknowledged": 3, "lost": 1, "twice": 1, "orphaned": 1})

    def test_a_count_is_held_against_what_was_promised_and_only_that(self):
        c = self.count()
        against = jobs.judge(PROMISES, c)
        self.assertEqual(len(against), 5, against)  # lost and doubled reports, lost mails, and an orphan of each kind
        self.assertFalse(any("mails were sent twice" in x for x in against), "at least once allows a second mail")
        loose = {**PROMISES, "report": {"delivery": "at most once", "source": "docs"}, "queueing": {"atomic": False, "source": "docs"}}
        self.assertEqual([x.split(",")[0] for x in jobs.judge(loose, c)], ["1 reports were run twice", "1 mails of acknowledged requests were lost"])
        # Under "at most once" an unfinished row of an unanswered request may be a job lost in flight: not held against atomic queueing.
        self.assertEqual([x.split(",")[0] for x in jobs.judge({**PROMISES, "report": {"delivery": "at most once", "source": "docs"}}, c)], ["1 reports were run twice", "1 mails of acknowledged requests were lost", "1 rows of requests that were not acknowledged never got their mail"])
        clean = jobs.count_kill({1: ("done", 1)}, {1001: "a@example.com"}, {1001: 1}, {1}, {1001})
        self.assertEqual(jobs.judge(PROMISES, clean), [])
        for delivery in jobs.DELIVERIES:
            doubled = {"reports": {"acknowledged": 1, "lost": 0, "twice": 1, "orphaned": 0}, "mails": {"acknowledged": 0, "lost": 0, "twice": 0, "orphaned": 0}}
            self.assertEqual(bool(jobs.judge({**PROMISES, "report": {"delivery": delivery, "source": "docs"}}, doubled)), delivery != "at least once")

    def test_sweeps_beyond_the_four_that_are_due_are_missed_times_made_up(self):
        self.assertEqual([jobs.made_up(n) for n in (0, 3, 4, 5, 6, 9)], [0, 0, 0, 1, 2, 2])
        # Four are due in the window for every kind of scheduler, with room for a late sweep and none for an early one.
        window, launch = jobs.AFTER_MS / 1000, jobs.LAUNCH_PHASE
        by_the_clock = [t for t in (k * jobs.PERIOD - launch for k in range(1, 9)) if 0 <= t < window]
        self.assertEqual(len(by_the_clock), jobs.DUE_AFTER)
        self.assertGreaterEqual(window - by_the_clock[-1], 2.5)
        for startup in (0.0, 0.2, 1.4):  # from its new start, and going on from its first start
            self.assertEqual(len([k for k in range(1, 9) if startup + k * jobs.PERIOD < window]), jobs.DUE_AFTER)
            carried = [t for t in ((jobs.FIRST_LAUNCH_PHASE + startup - launch) % jobs.PERIOD + k * jobs.PERIOD for k in range(0, 9)) if t < window]
            self.assertEqual(len(carried), jobs.DUE_AFTER, startup)
            self.assertGreater(carried[0], 2.4, "its first sweep time is not at the moment of the start")

    def test_percentiles_are_by_nearest_rank(self):
        self.assertEqual(jobs.spread([5, 1, 3, 2, 4]), {"p50": 3, "p99": 5, "max": 5})
        self.assertEqual(jobs.spread(list(range(1, 201))), {"p50": 100, "p99": 198, "max": 200})
        self.assertEqual(jobs.spread([]), {"p50": None, "p99": None, "max": None})


class Declared(unittest.TestCase):
    def test_every_implementation_declares_promises_the_harness_can_judge(self):
        impls = run.find_impls(run.App("jobs"), [])
        self.assertEqual([i.id for i in impls], ["kumi", "axum", "express", "hono", "laravel", "laravel-rust", "nextjs", "rails"])
        for impl in impls:
            p = jobs.promises(run, impl)
            self.assertIn(p["report"]["delivery"], jobs.DELIVERIES)
            self.assertIn(p["schedule"]["missed"], jobs.MISSED)
            self.assertTrue((impl.dir / "README.md").exists(), impl.label)
            self.assertIsInstance(impl.cfg.get("own_tables"), list, impl.label)
            if not jobs.has_header(impl):
                self.assertIn("mail_header", impl.cfg["cannot"])
        self.assertEqual(run.App("jobs").missing(), [])

    def test_promises_that_are_missing_or_misspelt_are_refused(self):
        class Impl:
            label = "jobs/x"

            def __init__(self, cfg):
                self.cfg = cfg

        jobs.promises(run, Impl({"promises": PROMISES}))
        for broken in ({}, {"promises": {**PROMISES, "report": {"delivery": "once", "source": "docs"}}}, {"promises": {**PROMISES, "mail": {"delivery": "at least once"}}}, {"promises": {**PROMISES, "recovery_seconds": 3600}}, {"promises": {k: v for k, v in PROMISES.items() if k != "schedule"}}):
            with self.assertRaises(run.Fail):
                jobs.promises(run, Impl(broken))

    def test_an_implementations_own_tables_are_left_out_of_the_schema_comparison(self):
        with tempfile.TemporaryDirectory() as tmp:
            reference, db = Path(tmp) / "reference.db", Path(tmp) / "app.db"
            schema = (fixture.COMPARE / "apps" / "jobs" / "schema.sql").read_text()
            for path, more in ((reference, ""), (db, "CREATE TABLE solid_queue_jobs (id INTEGER PRIMARY KEY, queue TEXT); CREATE INDEX sq ON solid_queue_jobs (queue); CREATE TABLE solidXqueue (id INTEGER);")):
                con = sqlite3.connect(path)
                con.executescript(schema + more)
                con.close()
            self.assertNotEqual(run.user_schema(db), run.user_schema(reference))
            self.assertNotEqual(run.user_schema(db, ["solid\\_queue\\_%"]), run.user_schema(reference), "the underscore of a pattern is a literal one")
            self.assertEqual(run.user_schema(db, ["solid\\_queue\\_%", "solidXqueue"]), run.user_schema(reference))


class Answering(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        body = json.dumps({"id": int(self.path.rsplit("/", 1)[1])}).encode() if self.path.startswith("/ok/") else b'{"error":"invalid"}'
        self.send_response(200 if self.path.startswith("/ok/") else 422)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class Timetable(unittest.TestCase):
    def test_requests_go_out_on_their_time_and_only_whole_2xx_answers_count(self):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Answering)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            requests = [("POST", f"/ok/{n}" if n % 4 else f"/no/{n}", {}, None) for n in range(40)]
            t0 = time.perf_counter()
            outcomes = jobs.Timetable(run, server.server_address[1], requests, rate=200, connections=8).start().join()
            took = time.perf_counter() - t0
            self.assertEqual([jobs.answered_id(o) for o in outcomes], [n if n % 4 else None for n in range(40)])
            self.assertGreater(took, 39 / 200, "request 39 is not sent before its time")
            self.assertLess(took, 2.0)
            # Stopped early: what was not sent has no outcome, and is not acknowledged.
            table = jobs.Timetable(run, server.server_address[1], [("POST", f"/ok/{n}", {}, None) for n in range(400)], rate=100, connections=4).start()
            time.sleep(0.3)
            table.stop()
            outcomes = table.join()
            sent = [o for o in outcomes if o is not None]
            self.assertTrue(10 <= len(sent) <= 60, len(sent))
            self.assertEqual(jobs.answered_id(None), None)
            self.assertEqual(jobs.answered_id({"status": 200, "body": b"not json"}), None)
            self.assertEqual(jobs.answered_id({"status": None, "body": b'{"id":1}'}), None)
        finally:
            server.shutdown()
            server.server_close()


def measured(key, jobs_per_second, p50, lost=0, kept_up=True, made_up=0, delivery="at least once"):
    """What `measure` and the wrk runs leave for one implementation, in small round numbers."""
    name = fixture.STACKS[key][0]
    load = fixture.load(1000.0)["default"]["ping"]
    for r in load["runs"]:
        r["app"] = {"reports_done": 4000, "queued_when_wrk_stopped": 100, "drain_seconds": 0.5, "drained": True, "seconds_first_queued_to_last_done": 20.0, "jobs_per_second": jobs_per_second}
    peak = {"processes": 1, "rss": 30 << 20, "pss": 30 << 20, "hwm": 40 << 20}
    rate = lambda p: {"rate": 200, "seconds": 20, "requests": 4000, "done": 4000, "kept_up": kept_up, "behind": None if kept_up else "queue", "done_within_10s": 4000 if kept_up else 100, "ms": {"p50": p, "p99": p * 3, "max": p * 4}, "latest_send_ms": 1.0, "peak_memory": peak, "other_cpu_cores": 0.1, "disturbed": False}
    counts = lambda lost: {"acknowledged": 400, "lost": lost, "twice": 0, "orphaned": 0}
    promises = {**PROMISES, "report": {"delivery": delivery, "source": f"{name}'s documentation says so."}, "schedule": {"missed": "once" if made_up else "none", "source": "Its documentation."}}
    return {
        "name": name,
        "summary": f"{name}, as its documentation says",
        "notes": {},
        "load": {"default": {"report": load}},
        "jobs": {
            "promises": promises,
            "cannot": {},
            "request_to_done": rate(p50),
            "signup_to_mail": rate(p50 * 2),
            "schedule": {"seconds": 62, "sweeps": 12, "first_sweep_after_start_ms": 4500, "largest_gap_ms": 5004, "late_ms": 4, "sweeps_after_restart": 4 + made_up, "sweeps_after_restart_ms": [], "made_up": made_up, "missed_times": 2},
            "kill": {"rounds": [{"killed_after_seconds": 1.0, "reports": counts(lost), "mails": counts(0), "restart_to_last_acknowledged_job_done_ms": 1500}], "total": {"reports": counts(lost), "mails": counts(0)}, "recovery_ms": 1500 if key != "kumi" else 20, "against_the_promises": []},
        },
    }


def results():
    doc = fixture.results(stacks=["kumi", "axum", "rails"])
    doc["apps"] = {
        "jobs": {
            "title": "Jobs and mail",
            "endpoints": [["report", "2. `POST /accounts/:id/reports`"]],
            "measured": {k: {"name": fixture.STACKS[k][0], "version": "1.0"} for k in ("kumi", "axum", "rails")},
            "tools": {},
            "implementations": {"kumi": measured("kumi", 2000.0, 2, made_up=1, delivery="exactly once"), "axum": measured("axum", 900.0, 40), "rails": measured("rails", 80.0, 900, lost=3, kept_up=False, delivery="at most once")},
        }
    }
    return report.normalize(doc)


class Report(unittest.TestCase):
    def test_the_apps_measures_are_tables_metrics_and_charts(self):
        rep = report.app_report(results(), "jobs")
        text = "\n".join(rep["lines"])
        for heading in ("### Jobs per second", "### From the request to the job done", "### Killed in the middle", "### The schedule"):
            self.assertIn(heading, text)
        by_label = {m["label"]: m for m in rep["metrics"]}
        self.assertEqual(by_label["jobs per second, end to end"]["values"], {"kumi": 2000.0, "axum": 900.0, "rails": 80.0})
        self.assertTrue(by_label["jobs per second, end to end"]["headline"])
        # A framework that did not keep the rate has no latency: it is not compared on it, and the table says so.
        self.assertEqual(by_label["request to report done, p50"]["values"], {"kumi": 2, "axum": 40, "rails": None})
        self.assertIn("did not keep up (100 of 4,000 within 10 s)", text)
        doc = results()
        doc["apps"]["jobs"]["implementations"]["axum"]["jobs"]["request_to_done"].update(kept_up=False, behind="requests", latest_send_ms=5900.0)
        self.assertIn("did not keep up (requests waited up to 5.9 s for a free connection)", "\n".join(report.app_report(doc, "jobs")["lines"]))
        # What was lost is in the table next to the promise that allows it, in bold.
        self.assertIn("| Promised for the report job | exactly once | at least once | at most once |", text)
        self.assertIn("| Reports lost (acknowledged, never done) | 0 | 0 | **3** |", text)
        self.assertIn("| Missed times made up after the restart (of 2) | 1 | 0 | 0 |", text)
        self.assertIn("| Sweeps in the 21.5 s after the restart (4 are due) | 5 | 4 | 4 |", text)
        self.assertIn("Rails's documentation says so.", text)
        self.assertEqual(by_label["restart until the last acknowledged job was done"]["values"], {"kumi": 0.02, "axum": 1.5, "rails": 1.5})
        self.assertEqual(set(jobs.HEADLINE_CHARTS) - set(rep["charts"]), set())
        for key in ("jobs", "done", "recovery"):
            self.assertIn(f"@@chart {key}@@", rep["lines"])
            for theme in report.THEMES:
                svg = charts.render(rep["charts"][key], theme)
                self.assertTrue(svg.startswith("<svg") and "Kumi" in svg, key)
        behind = [x["label"] for x in rep["verdicts"]["behind"]]
        ahead = [x["label"] for x in rep["verdicts"]["ahead"]]
        self.assertIn("jobs per second, end to end", ahead)
        self.assertNotIn("latest sweep", ahead + behind)

    def test_the_section_is_left_out_where_nothing_was_measured(self):
        doc = results()
        for impl in doc["apps"]["jobs"]["implementations"].values():
            del impl["jobs"]
        text = "\n".join(report.app_report(doc, "jobs")["lines"])
        self.assertIn("### Jobs per second", text)
        self.assertNotIn("### Killed in the middle", text)


if __name__ == "__main__":
    unittest.main()
