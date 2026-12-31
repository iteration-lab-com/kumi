"""The suite's layout: apps, their data, and the parts of the harness that can be tested without measuring anything."""

import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import fixture
import report
import run


class Suite(unittest.TestCase):
    def test_apps_are_found_with_the_invoice_app_first(self):
        apps = report.app_ids()
        self.assertEqual(apps[0], "invoices")
        self.assertEqual(run.App("invoices").missing(), [])
        self.assertEqual([i.id for i in run.find_impls(run.App("invoices"), [])][0], "kumi")
        with self.assertRaises(run.Fail):
            run.App("no-such-app")

    def test_a_ping_is_read_with_a_length_or_in_chunks(self):
        head = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n"
        self.assertTrue(run.ping_answered(head + b'Content-Length: 11\r\n\r\n{"ok":true}'))
        self.assertTrue(run.ping_answered(head + b'Transfer-Encoding: chunked\r\n\r\nb\r\n{"ok":true}\r\n0\r\n\r\n'))
        self.assertFalse(run.ping_answered(head + b'Transfer-Encoding: chunked\r\n\r\nb\r\n{"ok":true}\r\n'))  # not finished
        self.assertFalse(run.ping_answered(head + b'Content-Length: 12\r\n\r\n{"ok":false}'))
        self.assertFalse(run.ping_answered(b'HTTP/1.1 404 Not Found\r\n\r\n{"ok":true}'))

    def test_every_app_has_its_parts(self):
        for app_id in report.app_ids():
            folder = fixture.COMPARE / "apps" / app_id
            for part in ("SPEC.md", "schema.sql", "gen_seed.py", "app.py"):
                self.assertTrue((folder / part).exists(), f"apps/{app_id}/{part}")
            module = report.app_module(app_id)
            for name in ("TITLE", "SUMMARY", "ORDER", "SEED_ROWS", "ENDPOINTS"):
                self.assertTrue(hasattr(module, name), f"apps/{app_id}/app.py: {name}")

    def test_every_seed_is_deterministic_and_fits_its_schema(self):
        for app_id in report.app_ids():
            folder = fixture.COMPARE / "apps" / app_id
            make = lambda: subprocess.run([sys.executable, str(folder / "gen_seed.py")], capture_output=True, check=True).stdout
            seed = make()
            self.assertEqual(seed, make(), f"{app_id}: gen_seed.py printed two different seeds")
            con = sqlite3.connect(":memory:")
            con.execute("PRAGMA foreign_keys=ON")
            con.executescript((folder / "schema.sql").read_text())
            con.executescript(seed.decode())
            self.assertEqual(con.execute("PRAGMA foreign_key_check").fetchall(), [], app_id)
            for table, rows in report.app_module(app_id).SEED_ROWS.items():
                self.assertEqual(con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0], rows, f"{app_id}: rows in {table}")
            tables = {r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")}
            self.assertEqual(tables, set(report.app_module(app_id).SEED_ROWS), f"{app_id}: SEED_ROWS names every table")
            con.close()

    def test_the_harness_seeds_a_database_for_an_implementation(self):
        """The paths of an app after the move: its seed, its schema, and the check of both. No server is started."""
        app = run.App("invoices")
        impl = next(i for i in run.find_impls(app, []) if not (i.dir / "seed.sh").exists())
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            seed = run.make_seed(app, work)
            template = run.make_template(impl, work, seed, run.Ports(run.PORTS.start))
            self.assertEqual(template.name, f"invoices-{impl.id}-template.db")
            db = run.fresh_db(impl, work)
            con = sqlite3.connect(db)
            self.assertEqual(con.execute("SELECT COUNT(*) FROM lines").fetchone()[0], 30000)
            self.assertEqual(con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
            con.close()
            self.assertEqual((impl.key, impl.label), (f"invoices-{impl.id}", f"invoices/{impl.id}"))

    def test_listing_shows_what_is_missing(self):
        text = run.listing()
        header = text.split("\n")[0].split()
        self.assertEqual(header[:3], ["app", "measurable", "kumi"])
        self.assertIn("invoices", text)
        for app_id in report.app_ids():
            app = run.App(app_id)
            if app.missing():
                self.assertIn(f"  {app_id}: ", text)
                self.assertIn(app.missing()[0], text)

    def test_an_app_that_cannot_be_measured_is_refused_by_name(self):
        unfinished = [a for a in report.app_ids() if run.App(a).missing()]
        for app_id in unfinished:
            with self.assertRaises(run.Fail):
                run.find_apps([app_id])
        self.assertEqual([a.id for a in run.find_apps([])], [a for a in report.app_ids() if a not in unfinished])

    def test_a_second_run_on_a_day_does_not_overwrite_the_first(self):
        with tempfile.TemporaryDirectory() as tmp:
            results = Path(tmp)
            first = run.results_path(results, "2026-01-01", fixture.MACHINE)
            self.assertEqual(first.name, "2026-01-01-example-9000-16t.json")
            first.write_text("{}")
            second = run.results_path(results, "2026-01-01", fixture.MACHINE)
            self.assertEqual(second.name, "2026-01-01-example-9000-16t-2.json")
            second.write_text("{}")
            self.assertEqual(run.results_path(results, "2026-01-01", fixture.MACHINE).name, "2026-01-01-example-9000-16t-3.json")

    def test_the_kumi_commit_is_recorded(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(run.kumi_source(Path(tmp)), {})  # not a checkout: nothing is claimed
            git = lambda *args: subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=tmp, capture_output=True, check=True)
            git("init", "-q")
            (Path(tmp) / "crates").mkdir()
            (Path(tmp) / "crates" / "lib.rs").write_text("// one\n")
            git("add", ".")
            git("commit", "-q", "-m", "one")
            source = run.kumi_source(Path(tmp))
            self.assertRegex(source["commit"], r"^[0-9a-f]{40}$")
            self.assertRegex(source["source_tree"], r"^[0-9a-f]{40}$")
            self.assertFalse(source["dirty"])
            (Path(tmp) / "crates" / "lib.rs").write_text("// two\n")
            self.assertTrue(run.kumi_source(Path(tmp))["dirty"])

    def test_no_path_of_this_machine_in_the_results(self):
        work = fixture.COMPARE / ".work"
        scrubbed = run.scrub({"a": [f"{work.resolve()}/x.db", f"{fixture.COMPARE}/apps/invoices/axum", f"{Path.home()}/.cache"]}, work)
        self.assertEqual(scrubbed, {"a": ["$WORK/x.db", "bench/compare/apps/invoices/axum", "~/.cache"]})

    def test_measure_build_primes_and_stamps_checkout_env(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            app_dir, work = root / "app", root / "work"
            impl_dir = app_dir / "fake"
            impl_dir.mkdir(parents=True)
            work.mkdir()
            calls = root / "calls.log"
            (impl_dir / "bench.json").write_text(
                '{"name":"Fake","build_output":[".out"],"checkout_output":[".out"],"checkout_env":{"BLOOD_OBJ_CACHE":"1"},"deploy":[".out/bin"]}'
            )
            build_sh = impl_dir / "build.sh"
            build_sh.write_text(f'#!/bin/sh\nset -eu\nmkdir -p .out\necho "${{BLOOD_OBJ_CACHE:-0}}" >> "{calls}"\n')
            build_sh.chmod(0o755)
            for name in ("run.sh", "test.sh", "check.sh"):
                s = impl_dir / name
                s.write_text("#!/bin/sh\nexit 0\n")
                s.chmod(0o755)

            class FakeApp:
                id = "fakeapp"

            impl = run.Impl(FakeApp(), impl_dir)
            out = run.measure_build(impl, work, run.Calm(0, 1, 0))
            self.assertEqual(calls.read_text().splitlines(), ["0", "1", "1"])
            self.assertEqual(out["fresh_checkout"]["BLOOD_OBJ_CACHE"], "1")
            self.assertIn("seconds", out["fresh_checkout"])


if __name__ == "__main__":
    unittest.main()
