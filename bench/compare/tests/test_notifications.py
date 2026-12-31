"""Desk must count late commits and check the queue it says has drained."""

import sqlite3
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import fixture
import run


class Notifications(unittest.TestCase):
    def test_in_flight_reply_arriving_while_the_queue_drains(self):
        desk = run.App("desk").module
        with tempfile.TemporaryDirectory() as folder:
            db = Path(folder) / "desk.db"
            with sqlite3.connect(db) as con:
                con.executescript("""
                    CREATE TABLE replies (id INTEGER PRIMARY KEY, created_ms INTEGER);
                    CREATE TABLE notifications (sent_ms INTEGER);
                    INSERT INTO replies VALUES (30001, 1000);
                """)

                def finish_pending(_):
                    con.executescript("""
                        INSERT INTO replies VALUES (30002, 1100);
                        INSERT INTO notifications VALUES (1200), (1300);
                    """)

                with patch.object(desk.time, "sleep", side_effect=finish_pending):
                    stats = desk.after_load(run, None, "add_reply", db, None, {}, {}, None)
            con.close()
        self.assertEqual(stats["replies_added"], 2)
        self.assertEqual(stats["notifications_done"], 2)
        self.assertTrue(stats["drained"])

    def test_final_database_check_sees_the_drain_result(self):
        app = run.App("desk")
        impl = SimpleNamespace(app=app)
        opts = SimpleNamespace(warmup=1, duration=1)
        result = {"requests": 1, "errors": dict(status=0, connect=0, read=0, write=0), "bytes": 100}
        stats = {"drained": True}

        def check(h, impl, endpoint, db, measured, warm, opts):
            self.assertEqual(measured.get("app"), stats)
            raise run.Fail("checked the drain result")

        with (
            patch.object(run, "fresh_db"),
            patch.object(run, "start_server", return_value=(Mock(**{"poll.return_value": None}), 0)),
            patch.object(run, "stop"),
            patch.object(run, "MemorySampler"),
            patch.object(run, "tree_cpu", return_value=0),
            patch.object(run, "run_wrk", return_value=(result, "")),
            patch.object(app.module, "after_load", return_value=stats),
            patch.object(app.module, "check_load", side_effect=check),
            self.assertRaisesRegex(run.Fail, "checked the drain result"),
        ):
            run.measure_load_once(impl, "add_reply", None, Mock(), opts, {"add_reply": 1}, "run.sh")
