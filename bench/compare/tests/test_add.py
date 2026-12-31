"""`run.py --add-to`: which implementations it measures, when it refuses, and how what it measured goes into a
results file. Small made-up documents; nothing is measured here."""

import argparse
import contextlib
import copy
import json
import resource
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import fixture
import report
import run

THREE = {k: v for k, v in fixture.EIGHT.items() if k in ("kumi", "axum", "rails")}
SUITE = {"invoices": ["kumi", "axum", "hono", "laravel", "rails"], "board": ["kumi", "axum", "hono", "rails"]}


def two_apps():
    """A run of two apps, three frameworks each."""
    doc = fixture.results(stacks=THREE)
    doc["apps"]["board"] = {**copy.deepcopy(doc["apps"]["invoices"]), "title": "Live board"}
    return doc


def measured(*keys):
    """What `measure_app` returns for these implementations of one app."""
    full = fixture.results(stacks={k: fixture.EIGHT[k] for k in keys})["apps"]["invoices"]
    return {"title": full["title"], "endpoints": full["endpoints"], "measured": full["measured"], "tools": full["tools"], "implementations": full["implementations"]}


class Plan(unittest.TestCase):
    def test_the_named_implementations_in_every_app_that_has_them(self):
        plan, skipped = run.plan_addition(two_apps(), ["laravel", "hono"], SUITE)
        self.assertEqual(plan, {"invoices": ["laravel", "hono"], "board": ["hono"]})  # the board has no Laravel implementation
        self.assertEqual(skipped, [])
        plan, _ = run.plan_addition(two_apps(), ["hono"], SUITE, ["board"])
        self.assertEqual(plan, {"board": ["hono"]})

    def test_what_the_run_itself_measured_is_never_measured_again(self):
        with self.assertRaises(run.Fail) as refused:
            run.plan_addition(two_apps(), ["hono", "axum"], SUITE)
        self.assertIn("already measured by the run itself: invoices/axum, board/axum", str(refused.exception))

    def test_the_same_command_again_goes_on_where_it_stopped(self):
        doc = two_apps()
        entry = {"started_utc": "2026-01-02T09:00:00Z", "apps": {}}
        doc["extended"] = [entry]
        run.merge_added(doc, "invoices", measured("hono"), entry)
        # Interrupted after the first app: the second is all that is left, and the first is said to be there.
        plan, skipped = run.plan_addition(doc, ["hono"], SUITE)
        self.assertEqual((plan, skipped), ({"board": ["hono"]}, ["invoices/hono"]))
        run.merge_added(doc, "board", measured("hono"), entry)
        with self.assertRaises(run.Fail) as nothing:
            run.plan_addition(doc, ["hono"], SUITE)
        self.assertIn("nothing to add: invoices/hono, board/hono were added to this file before", str(nothing.exception))

    def test_what_cannot_be_added(self):
        for named, apps, said in (
            (["nosuch"], None, "no chosen app has an implementation named nosuch"),
            (["laravel"], ["board"], "no chosen app has an implementation named laravel"),
            (["hono"], ["content"], "the results file has no app content"),
        ):
            with self.assertRaises(run.Fail) as refused:
                run.plan_addition(two_apps(), named, SUITE, apps)
            self.assertIn(said, str(refused.exception))
        with self.assertRaises(run.Fail) as refused:
            run.plan_addition(fixture.first_format(fixture.results()), ["hono"], SUITE)
        self.assertIn("first format", str(refused.exception))

    def test_the_measures_are_those_of_the_files_run(self):
        doc = two_apps()
        self.assertEqual(run.measures_of(doc), run.MEASURES)
        # An app without wrk endpoints has no "load" key, and is still measured under "load": never read off the keys.
        for impl in doc["apps"]["board"]["implementations"].values():
            del impl["load"]
        self.assertIn("load", run.measures_of(doc))
        self.assertEqual(run.measures_of({**doc, "command": "python3 bench/compare/run.py --quick --app board"}), ["start", "load", "edit", "size", "code"])
        self.assertEqual(run.measures_of({**doc, "command": "python3 bench/compare/run.py --only load,edit --app scale"}), ["load", "edit"])
        self.assertEqual(run.measures_of({**doc, "command": "python3 bench/compare/run.py --only=size"}), ["size"])
        # A file that says it itself (every run from now on) is taken at its word.
        self.assertEqual(run.measures_of({**doc, "measures": ["code", "start"], "command": "python3 bench/compare/run.py --only load"}), ["start", "code"])
        self.assertFalse(run.was_quick(doc))
        self.assertTrue(run.was_quick({**doc, "command": "python3 bench/compare/run.py --quick"}))
        self.assertFalse(run.was_quick({**doc, "quick": False, "command": "python3 bench/compare/run.py --note not --quick at all"}))

    def test_an_apps_own_measures_must_be_the_files(self):
        module = lambda **names: argparse.Namespace(id="x", module=argparse.Namespace(**names))
        swept = {"implementations": {"kumi": {"scale": {"edits": 5, "sizes": {"20": {}, "100": {}, "300": {}, "1000": {}}}}}}
        sizes = lambda quick: (20, 100) if quick else (20, 100, 300, 1000)
        self.assertEqual(run.own_measure_differences(module(sizes_for=sizes), swept, False, 5), [])
        said = run.own_measure_differences(module(sizes_for=sizes), swept, True, 5)
        self.assertEqual(len(said), 1)
        self.assertIn("the file has the sizes 20, 100, 300, 1000, this run would sweep 20, 100", said[0])
        self.assertIn("edits per size", run.own_measure_differences(module(sizes_for=sizes), swept, False, 3)[0])
        hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
        hard = 10**9 if hard == resource.RLIM_INFINITY else hard
        watched = lambda limit: {"implementations": {"kumi": {"watch": {"open_file_limit": limit}}}}
        audiences = (100, hard + 1000)  # the second fits only a process that may open more files than this one
        self.assertEqual(run.own_measure_differences(module(AUDIENCES=audiences), watched(hard), False, 5), [])
        said = run.own_measure_differences(module(AUDIENCES=audiences), watched(hard + 5000), False, 5)
        self.assertIn("start it with the same limit", said[0])
        # An app without such measures, and a file from before they were kept: nothing to hold against it.
        self.assertEqual(run.own_measure_differences(module(), swept, False, 5), [])
        self.assertEqual(run.own_measure_differences(module(sizes_for=sizes, AUDIENCES=audiences), {"implementations": {"kumi": {}}}, False, 5), [])


class SameSetup(unittest.TestCase):
    def test_the_same_machine_and_settings_may_extend_a_file(self):
        doc = two_apps()
        self.assertEqual(run.setup_differences(doc, dict(doc["machine"]), dict(doc["settings"])), [])
        # A newer kernel is the same machine.
        self.assertEqual(run.setup_differences(doc, {**doc["machine"], "kernel": "6.1.0"}, dict(doc["settings"])), [])

    def test_another_machine_or_other_settings_may_not(self):
        doc = two_apps()
        other = run.setup_differences(doc, {**doc["machine"], "cpu": "Another CPU", "threads": 8}, dict(doc["settings"]))
        self.assertEqual(len(other), 2)
        self.assertIn("machine cpu: the file has 'Example CPU 9000 8-Core Processor', this machine 'Another CPU'", other)
        for key, value in (("duration", 3), ("connections", 128), ("server_cpus", [0, 1]), ("calm_cores", 0), ("runs", 1)):
            got = run.setup_differences(doc, dict(doc["machine"]), {**doc["settings"], key: value})
            self.assertEqual(len(got), 1, key)
            self.assertTrue(got[0].startswith(key.replace("_", " ") + ": the file has "), got[0])
        missing = dict(doc["settings"])
        del missing["wrk_cpus"]
        self.assertEqual(len(run.setup_differences(doc, dict(doc["machine"]), missing)), 1)


class Merge(unittest.TestCase):
    def test_the_added_implementations_join_the_app_and_nothing_else_changes(self):
        doc = two_apps()
        before = copy.deepcopy(doc)
        entry = {"started_utc": "2026-01-02T09:00:00Z", "apps": {}}
        doc["extended"] = [entry]
        run.merge_added(doc, "invoices", measured("laravel", "hono"), entry)
        app = doc["apps"]["invoices"]
        self.assertEqual(list(app["implementations"]), ["kumi", "axum", "hono", "laravel", "rails"])  # the order a run writes
        for key in ("kumi", "axum", "rails"):
            self.assertEqual(app["implementations"][key], before["apps"]["invoices"]["implementations"][key])
        self.assertEqual(app["measured"]["laravel"], {"name": "Laravel (PHP)", "version": "13.2.0"})
        self.assertEqual(app["measured"]["axum"], before["apps"]["invoices"]["measured"]["axum"])
        self.assertIn("hono: hono", app["tools"])
        self.assertIn("axum: crates", app["tools"])
        self.assertEqual(doc["apps"]["board"], before["apps"]["board"])
        self.assertEqual({k: doc[k] for k in ("date", "started_utc", "settings", "machine", "kumi", "complete")}, {k: before[k] for k in ("date", "started_utc", "settings", "machine", "kumi", "complete")})
        self.assertEqual(doc["extended"], [{"started_utc": "2026-01-02T09:00:00Z", "apps": {"invoices": ["laravel", "hono"]}}])

    def test_an_implementation_is_never_overwritten(self):
        doc = two_apps()
        with self.assertRaises(run.Fail):
            run.merge_added(doc, "invoices", measured("axum"), {"apps": {}})
        self.assertEqual(doc, two_apps())

    def test_the_extended_file_renders_with_the_new_columns_and_says_what_was_added(self):
        doc = two_apps()
        del doc["apps"]["board"]
        entry = {"started_utc": "2026-01-02T09:00:00Z", "command": "python3 bench/compare/run.py --add-to x.json hono laravel", "kumi": {}, "apps": {}}
        doc["extended"] = [entry]
        run.merge_added(doc, "invoices", measured("hono", "laravel"), entry)
        doc = json.loads(json.dumps(doc))  # as it is read back from the file
        files, block = report.build([report.normalize(doc, "2026-01-01-x.json")])
        self.assertIn("| Measure | Kumi | axum | Hono (Bun) | Laravel (PHP) | Rails | Kumi against the best other |", block)
        self.assertIn("| Invoices | 0.0.1 | 0.8.9 | 4.13.23 | 13.2.0 | 8.1.4.1 |", files["README.md"])
        self.assertIn("Measured later and added to this run, on the same machine with the same settings (2026-01-02; `run.py --add-to`): Hono (Bun), Laravel (PHP), in Invoices.", files["README.md"])
        self.assertIn("## 2026-01-01 ·", files["README.md"])  # still the run of its own day

    def test_what_the_addition_waited_and_repeated_is_added_to_the_runs_account(self):
        before = {"seconds_waited_for_quiet": 60, "measurements_repeated": {"invoices/axum ping": 1}, "seconds_waited_for_the_lock": 5}
        got = run.add_shared(before, 30.4, {"invoices/axum ping": 2, "invoices/hono list": 1}, 10)
        self.assertEqual(got, {"seconds_waited_for_quiet": 90, "measurements_repeated": {"invoices/axum ping": 3, "invoices/hono list": 1}, "seconds_waited_for_the_lock": 15})
        self.assertEqual(before["measurements_repeated"], {"invoices/axum ping": 1})
        self.assertEqual(run.add_shared({}, 0, {}, 0), {"seconds_waited_for_quiet": 0, "measurements_repeated": {}, "seconds_waited_for_the_lock": 0})


FIVE = {k: v for k, v in fixture.EIGHT.items() if k in ("kumi", "axum", "express", "hono", "rails")}
NEW = ["laravel", "laravel-rust", "nextjs"]


def five(*apps):
    """A run of five frameworks in the apps named, as a full run of the suite's own apps writes it."""
    doc = fixture.results(stacks=FIVE)
    invoices = doc["apps"].pop("invoices")
    for app in apps:
        doc["apps"][app] = {**copy.deepcopy(invoices), "title": app.capitalize()}
    return doc


class Command(unittest.TestCase):
    """`add_to` itself, from its options to the file it leaves, with the measuring replaced: the suite's own apps
    and implementations are read as they are, nothing is started and the machine's lock is not taken."""

    def options(self, path, **more):
        return argparse.Namespace(**{"add_to": path, "implementations": list(NEW), "app": [], "quick": False, "only": "", "resume": None, "out": None, "port": run.PORTS.start, "work": path.parent / "work", "calm_wait": 3600, **more})

    @contextlib.contextmanager
    def faked(self, doc, measure=None, lock=None):
        """The machine of the file, its pinning, a lock that is free, and `measure_app` answering with made-up figures."""
        calls = {"measured": [], "prepared": [], "locked": 0}

        def measure_app(app, impls, measures, work, ports, opts, calm):
            calls["measured"].append((app.id, [impl.id for impl in impls], list(measures), opts.runs, opts.duration, opts.quick))
            return measured(*[impl.id for impl in impls])

        def prepare_all(apps, chosen):
            calls["prepared"].append({app.id: [impl.id for impl in chosen[app.id]] for app in apps})

        def take_machine_lock():
            calls["locked"] += 1
            if lock:
                lock()
            return 7.0

        said = []
        with contextlib.ExitStack() as stack:
            for name, fake in (
                ("measure_app", measure or measure_app),
                ("prepare_all", prepare_all),
                ("take_machine_lock", take_machine_lock),
                ("machine", lambda work: dict(doc["machine"])),
                ("choose_cpus", lambda server, wrk: (list(doc["settings"]["server_cpus"])[:server], list(doc["settings"]["wrk_cpus"])[:wrk])),
                ("say", said.append),
            ):
                stack.enter_context(mock.patch.object(run, name, fake))
            stack.enter_context(mock.patch.object(run.shutil, "which", lambda name: f"/usr/bin/{name}"))
            stack.enter_context(mock.patch.object(run.signal, "signal", lambda *a: None))
            stack.enter_context(mock.patch.dict(run.PIN, {"server": [], "wrk": [], "all": []}, clear=True))
            calls["said"] = said
            yield calls

    def test_the_file_is_kept_whole(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            run.keep(path, {"a": 1})
            run.keep(path, {"a": 2})
            self.assertEqual(json.loads(path.read_text()), {"a": 2})
            self.assertEqual([p.name for p in Path(tmp).iterdir()], ["2026-01-01-x.json"])

    def test_it_refuses_before_it_measures_or_takes_the_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            doc = five("invoices", "board")
            path.write_text(json.dumps(doc))
            original = path.read_text()
            with self.faked(doc) as calls:
                for more, said in (
                    ({"quick": True}, "takes its settings and its measures from the results file"),
                    ({"only": "load"}, "takes its settings and its measures from the results file"),
                    ({"implementations": []}, "needs the implementations to add"),
                    ({"implementations": ["axum"]}, "already measured by the run itself"),
                    ({"implementations": ["nosuch"]}, "no chosen app has an implementation named nosuch"),
                    ({"app": ["content"]}, "the results file has no app content"),
                    ({"port": 80}, "--port must be from"),
                ):
                    with self.assertRaises(run.Fail) as refused:
                        run.add_to(self.options(path, **more))
                    self.assertIn(said, str(refused.exception))
                # Another machine, or settings this one cannot give: said before the lock is asked for.
                with mock.patch.object(run, "machine", lambda work: {**doc["machine"], "cpu": "Another CPU"}):
                    with self.assertRaises(run.Fail) as refused:
                        run.add_to(self.options(path))
                    self.assertIn("was measured on another machine or with other settings", str(refused.exception))
                with mock.patch.object(run, "choose_cpus", lambda server, wrk: ([], [])):
                    with self.assertRaises(run.Fail) as refused:
                        run.add_to(self.options(path))
                    self.assertIn("server cpus: the file has [0, 1, 2, 3], this run would have []", str(refused.exception))
                self.assertEqual((calls["locked"], calls["measured"], calls["prepared"]), (0, [], []))
            self.assertEqual(path.read_text(), original)

    def test_three_frameworks_join_a_run_of_five(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            doc = five("invoices", "board", "scale")
            path.write_text(json.dumps(doc))
            with self.faked(doc) as calls:
                run.add_to(self.options(path, app=["invoices"]))
                # One app, as it was asked for: the three new ones, prepared before anything is measured, with the file's settings and every measure.
                self.assertEqual(calls["prepared"], [{"invoices": NEW}])
                self.assertEqual(calls["measured"], [("invoices", NEW, run.MEASURES, 3, 20, False)])
                self.assertEqual(calls["locked"], 1)
                got = json.loads(path.read_text())
                self.assertEqual(list(got["apps"]["invoices"]["implementations"]), ["kumi", "axum", "express", "hono", "laravel", "laravel-rust", "nextjs", "rails"])
                self.assertEqual(got["apps"]["board"], doc["apps"]["board"])
                for key in FIVE:
                    self.assertEqual(got["apps"]["invoices"]["implementations"][key], doc["apps"]["invoices"]["implementations"][key])
                self.assertEqual(len(got["extended"]), 1)
                entry = got["extended"][0]
                self.assertEqual(entry["apps"], {"invoices": NEW})
                self.assertTrue(entry["started_utc"] <= entry["finished_utc"])
                self.assertEqual(got["shared_machine"]["seconds_waited_for_the_lock"], 7)
                self.assertEqual((got["date"], got["settings"], got["machine"]), (doc["date"], doc["settings"], doc["machine"]))
                # It rendered the folder of the file: eight columns of versions, and the page says what was added.
                page = (Path(tmp) / "README.md").read_text()
                self.assertIn("Laravel (PHP)", page)
                self.assertIn("Measured later and added to this run, on the same machine with the same settings", page)
                self.assertTrue((Path(tmp) / "invoices.md").exists())
                self.assertEqual([p.name for p in Path(tmp).glob("*.tmp")], [])
                # The next app, by the same command with another --app: the board has no wrk endpoints and is measured all the same.
                run.add_to(self.options(path, app=["board"]))
                self.assertEqual(calls["measured"][1], ("board", NEW, run.MEASURES, 3, 20, False))
                # Every app at once: the two that are done are skipped and said, the third is measured.
                run.add_to(self.options(path))
                self.assertEqual(calls["measured"][2][0], "scale")
                self.assertIn("added before, not measured again: invoices/laravel, invoices/laravel-rust, invoices/nextjs, board/laravel, board/laravel-rust, board/nextjs", calls["said"])
                got = json.loads(path.read_text())
                self.assertEqual([e["apps"] for e in got["extended"]], [{"invoices": NEW}, {"board": NEW}, {"scale": NEW}])
                with self.assertRaises(run.Fail) as nothing:
                    run.add_to(self.options(path))
                self.assertIn("nothing to add", str(nothing.exception))
                self.assertEqual(len(calls["measured"]), 3)

    def test_a_quick_file_is_extended_quickly_and_without_the_cold_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "last.json"
            doc = five("invoices")
            doc["command"] = "python3 bench/compare/run.py --quick --app invoices"
            doc["settings"].update(runs=1, duration=3, warmup=1)
            path.write_text(json.dumps(doc))
            with self.faked(doc) as calls:
                run.add_to(self.options(path, implementations=["nextjs"]))
            self.assertEqual(calls["measured"], [("invoices", ["nextjs"], ["start", "load", "edit", "size", "code"], 1, 3, True)])

    def test_what_another_addition_wrote_while_this_one_waited_for_the_lock_is_kept(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            doc = five("invoices")
            path.write_text(json.dumps(doc))

            def another_finishes():
                other = json.loads(path.read_text())
                entry = {"started_utc": "2026-01-02T09:00:00Z", "apps": {}}
                other["extended"] = [entry]
                run.merge_added(other, "invoices", measured("nextjs"), entry)
                other["apps"]["invoices"]["implementations"]["nextjs"]["summary"] = "written by the other one"
                run.keep(path, other)

            with self.faked(doc, lock=another_finishes) as calls:
                run.add_to(self.options(path))
            self.assertEqual(calls["measured"], [("invoices", ["laravel", "laravel-rust"], run.MEASURES, 3, 20, False)])
            got = json.loads(path.read_text())
            self.assertEqual(got["apps"]["invoices"]["implementations"]["nextjs"]["summary"], "written by the other one")
            self.assertEqual([e["apps"] for e in got["extended"]], [{"invoices": ["nextjs"]}, {"invoices": ["laravel", "laravel-rust"]}])

    def test_an_app_that_fails_leaves_the_others_added_and_is_measured_by_the_same_command_again(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            doc = five("invoices", "board")
            path.write_text(json.dumps(doc))
            broken = {"invoices"}

            def measure(app, impls, measures, work, ports, opts, calm):
                if app.id in broken:
                    raise run.Fail("laravel list: the server died during list")
                return measured(*[impl.id for impl in impls])

            with self.faked(doc, measure=measure):
                with self.assertRaises(run.Fail) as failed:
                    run.add_to(self.options(path))
                self.assertIn("not added: invoices: laravel list: the server died during list. What was added is in", str(failed.exception))
                got = json.loads(path.read_text())
                self.assertEqual(got["apps"]["invoices"], doc["apps"]["invoices"])
                self.assertEqual(got["extended"][0]["apps"], {"board": NEW})
                broken.clear()
                run.add_to(self.options(path))
                got = json.loads(path.read_text())
                self.assertEqual([e["apps"] for e in got["extended"]], [{"board": NEW}, {"invoices": NEW}])
                # Nothing at all added: the file is as it was, with no record of an addition.
                fresh = Path(tmp) / "fresh" / "2026-01-01-y.json"
                fresh.parent.mkdir()
                fresh.write_text(json.dumps(doc))
                broken.update({"invoices", "board"})
                with self.assertRaises(run.Fail) as failed:
                    run.add_to(self.options(fresh))
                self.assertIn("Nothing was added", str(failed.exception))
                self.assertEqual(json.loads(fresh.read_text()), doc)

    def test_a_page_that_cannot_be_rendered_does_not_lose_what_was_measured(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            doc = five("invoices")
            path.write_text(json.dumps(doc))
            (Path(tmp) / "partial.json").write_text("{ not a results file")  # as a work folder may hold
            with self.faked(doc) as calls:
                run.add_to(self.options(path))
            self.assertEqual(list(json.loads(path.read_text())["extended"][0]["apps"]), ["invoices"])
            self.assertTrue(any("MEASURED AND WRITTEN" in line and "--render --results" in line for line in calls["said"]))

    def test_the_real_call_path_up_to_the_lock_for_every_app_of_the_suite(self):
        """Every app the suite has with the three implementations, as the command is about to be given: everything
        `add_to` does before it asks for the lock, with nothing replaced but the machine's description and its pinning."""
        apps = [a for a in report.app_ids() if all((report.APPS / a / i / "bench.json").exists() for i in list(FIVE) + NEW)]
        if not apps:
            self.skipTest("the suite has no app with these eight implementations")
        doc = five(*apps)
        hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
        for app in apps:  # what a full run keeps of the apps' own measures, as this process would measure them
            module = report.app_module(app)
            for impl in doc["apps"][app]["implementations"].values():
                if hasattr(module, "sizes_for"):
                    impl["scale"] = {"edits": doc["settings"]["edits"], "sizes": {str(n): {} for n in module.sizes_for(False)}}
                if hasattr(module, "AUDIENCES"):
                    impl["watch"] = {"open_file_limit": hard}

        class AtTheLock(Exception):
            pass

        def lock():
            raise AtTheLock()

        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "2026-01-01-x.json"
            path.write_text(json.dumps(doc))
            for app in apps:
                with self.faked(doc, lock=lock) as calls, mock.patch.dict(run.os.environ, {}, clear=False):
                    for name in ("SCALE_SIZES", "SCALE_EDITS"):
                        run.os.environ.pop(name, None)
                    with self.assertRaises(AtTheLock):
                        run.add_to(self.options(path, app=[app]))
                    self.assertEqual((calls["locked"], calls["measured"], calls["prepared"]), (1, [], []), app)
            self.assertEqual(json.loads(path.read_text()), doc)


if __name__ == "__main__":
    unittest.main()
