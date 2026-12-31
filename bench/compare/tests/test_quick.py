"""The quick answer (./quick.sh): how it is timed, and that the report and the edit chart show it as what it is, never as a verdict."""

import json
import os
import re
import subprocess
import tempfile
import types
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

import fixture
import charts
import report
import run

SVG = "{http://www.w3.org/2000/svg}"
LABEL = "Kumi, quick: interpreter + type check, not the verdict"

INTERPRETER = {"event": "interpreter", "engine": "interpreter", "proves": "behaviour", "is_verdict": False, "ok": True, "scripts_run": 1, "scripts_remembered": 3, "ms": 3}
COMPILER = {"event": "compiler", "engine": "compiler", "proves": "validity", "is_verdict": False, "ok": True, "ms": 40}
SUMMARY = {"event": "summary", "command": "test --quick", "ok": True, "behaved": True, "valid": True, "is_verdict": False, "scripts_in_interpreter": 4, "scripts_in_compiled_tests": 0, "ms": 44}


class Measuring(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)

    def script(self, *steps, code=0):
        """A quick.sh that prints the given lines (a dict is printed as JSON, a number is a sleep in seconds) and exits with `code`."""
        lines = ["#!/bin/sh"]
        for step in steps:
            lines.append(f"sleep {step}" if isinstance(step, (int, float)) else "printf '%s\\n' '" + (json.dumps(step) if isinstance(step, dict) else step) + "'")
        (self.dir / "quick.sh").write_text("\n".join(lines + [f"exit {code}"]) + "\n")
        (self.dir / "quick.sh").chmod(0o755)
        # The first start of a new executable can take a few hundred milliseconds on some systems, which check it: not what is tested here.
        subprocess.run(["./quick.sh"], cwd=self.dir, capture_output=True)
        return lambda: run.quick_answer(["./quick.sh"], self.dir, dict(os.environ))

    def test_the_first_part_and_the_end_are_timed_from_the_start_of_the_command(self):
        got = self.script(INTERPRETER, 0.3, COMPILER, SUMMARY)()
        self.assertLess(got["first_answer_seconds"], 0.25)
        self.assertGreaterEqual(got["seconds"], got["first_answer_seconds"] + 0.25)
        self.assertGreaterEqual(got["seconds"], 0.3)
        self.assertEqual([(p["engine"], p["proves"], p["is_verdict"], p["ms"]) for p in got["parts"]], [("interpreter", "behaviour", False, 3), ("compiler", "validity", False, 40)])
        self.assertEqual((got["parts"][0]["scripts_run"], got["parts"][0]["scripts_remembered"]), (1, 3))  # how much of the app the answer ran again is kept with it
        self.assertEqual(got["first_answer_seconds"], got["parts"][0]["at_seconds"])
        self.assertGreaterEqual(got["parts"][1]["at_seconds"], 0.3)
        self.assertEqual(got["summary"], {k: v for k, v in SUMMARY.items() if k not in ("event", "command")})

    def test_a_slow_first_part_is_a_slow_first_answer(self):
        got = self.script(0.3, INTERPRETER, COMPILER, SUMMARY)()
        self.assertGreaterEqual(got["first_answer_seconds"], 0.3)

    def test_lines_that_are_not_parts_are_not_the_first_answer(self):
        got = self.script("warming up", {"code": "E001", "msg": "a diagnostic"}, 0.2, INTERPRETER, COMPILER, SUMMARY)()
        self.assertGreaterEqual(got["first_answer_seconds"], 0.2)
        self.assertEqual(len(got["parts"]), 2)

    def test_compiled_tests_inside_a_quick_answer_are_recorded_as_such(self):
        compiled = {"event": "compiled_tests", "engine": "compiled", "proves": "tests", "is_verdict": True, "ok": True, "ms": 600}
        got = self.script(INTERPRETER, COMPILER, compiled, {**SUMMARY, "scripts_in_compiled_tests": 1})()
        self.assertEqual([p["is_verdict"] for p in got["parts"]], [False, False, True])
        self.assertEqual(got["summary"]["scripts_in_compiled_tests"], 1)

    def test_an_answer_that_calls_itself_a_verdict_is_refused(self):
        for steps in (({**INTERPRETER, "is_verdict": True}, COMPILER, SUMMARY), (INTERPRETER, COMPILER, {**SUMMARY, "is_verdict": True}), (INTERPRETER, COMPILER), ({k: v for k, v in INTERPRETER.items() if k != "is_verdict"}, SUMMARY)):
            with self.assertRaises(run.Fail) as e:
                self.script(*steps)()
            self.assertIn('must say "is_verdict": false', str(e.exception))

    def test_a_failure_no_part_or_a_first_part_that_did_not_run_is_an_error(self):
        with self.assertRaises(run.Fail) as e:
            self.script(INTERPRETER, "error[E005] something", code=1)()
        self.assertIn("exited 1", str(e.exception))
        self.assertIn("error[E005] something", str(e.exception))
        with self.assertRaises(run.Fail) as e:
            self.script("all good")()
        self.assertIn("printed no part", str(e.exception))
        with self.assertRaises(run.Fail) as e:
            self.script({"event": "interpreter", "engine": "interpreter", "proves": "behaviour", "is_verdict": False, "ran": False, "reason": "another database"}, SUMMARY)()
        self.assertIn("did not run", str(e.exception))

    def test_medians_of_both_figures(self):
        samples = [{"seconds": s, "first_answer_seconds": f} for s, f in ((0.09, 0.012), (0.08, 0.010), (0.20, 0.011))]
        got = run.quick_medians(samples)
        self.assertEqual((got["median_seconds"], got["first_answer_median_seconds"], got["samples"]), (0.09, 0.011, samples))

    def test_the_edit_is_the_one_every_other_row_makes(self):
        source = self.dir / "spec.toml"
        source.write_text("a = 1\nmax = 10_000 # bench-edit\nb = 2\n")
        impl = types.SimpleNamespace(id="x", cfg={"edit": {"file": "spec.toml", "marker": "bench-edit"}}, inside=lambda rel: self.dir / rel)
        path, original, line, change = run.marked_edit(impl)
        self.assertEqual((path, original, line), (source, b"a = 1\nmax = 10_000 # bench-edit\nb = 2\n", "max = 10_000 # bench-edit"))
        seen = set()
        for _ in range(3):
            change()
            text = source.read_text()
            value = int(re.fullmatch(r"a = 1\nmax = (\d+) # bench-edit\nb = 2\n", text).group(1))
            self.assertGreater(value, 10_000)
            seen.add(value)
        self.assertEqual(len(seen), 3)

    def test_the_dry_run_makes_the_edits_times_the_script_and_puts_the_file_back(self):
        app = types.SimpleNamespace(id="invoices")
        source = self.dir / "spec.toml"
        source.write_text("max = 5 # bench-edit\n")
        self.script(INTERPRETER, COMPILER, SUMMARY)
        impl = types.SimpleNamespace(id="kumi", dir=self.dir, cfg={"edit": {"file": "spec.toml", "marker": "bench-edit"}}, inside=lambda rel: self.dir / rel, env=lambda extra=None: dict(os.environ))
        said = []
        keep = run.find_apps, run.find_impls, run.say
        run.find_apps, run.find_impls, run.say = (lambda names: [app]), (lambda a, names: [impl]), said.append
        try:
            run.try_quick(types.SimpleNamespace(app=[], implementations=[], edits=2))
        finally:
            run.find_apps, run.find_impls, run.say = keep
        self.assertEqual(source.read_text(), "max = 5 # bench-edit\n")
        text = "\n".join(said)
        self.assertIn("invoices/kumi: edit `max = 5 # bench-edit` in spec.toml, then ./quick.sh, 2 times (a dry run: no lock, no pinning, no quiet-moment rule)", text)
        self.assertIn("interpreter proves behaviour (is_verdict false, 1 scripts, 3 of them remembered)", text)
        recorded = json.loads(said[-1])["edit"]["quick"]
        self.assertEqual((len(recorded["samples"]), sorted(recorded)), (2, ["first_answer_median_seconds", "first_run", "median_seconds", "samples"]))

    def test_every_kumi_implementation_has_the_script_and_no_other_stack(self):
        for folder in sorted((fixture.COMPARE / "apps").glob("*/*/bench.json")):
            script = folder.parent / "quick.sh"
            self.assertEqual(script.exists(), folder.parent.name == "kumi", str(script))
            if script.exists():
                self.assertTrue(os.access(script, os.X_OK), str(script))
                self.assertIn('exec "$KUMI" test --quick --json', script.read_text())


class Report(unittest.TestCase):
    def setUp(self):
        self.plain = report.app_report(report.normalize(fixture.results()), "invoices")
        self.rep = report.app_report(report.normalize(fixture.with_quick(fixture.results())), "invoices")
        self.page = "\n".join(self.rep["lines"])

    def test_two_rows_named_so_that_they_cannot_be_read_as_the_verdict(self):
        self.assertIn("| Kumi only, quick: edit, then the first answer (interpreter + type check, not the verdict; median of 3) | 11.0 ms |  |  |  |", self.page)
        self.assertIn("| Kumi only, quick: edit, then quick and type check done (interpreter + type check, not the verdict; median of 3) | 85.0 ms |  |  |  |", self.page)
        # The verdict row stays where it was, with every framework's figure.
        self.assertIn("| Edit one constant, then all tests pass (median of 3) | 300 ms | 600 ms | 560 ms | 2.00 s |", self.page.replace("**", ""))

    def test_a_sentence_under_the_table_says_what_the_other_rows_are(self):
        sentence = next(line for line in self.rep["lines"] if line.startswith("**The quick rows are not a verdict.**"))
        for said in ('"Edit one constant, then all tests pass" is each framework\'s real tests, Kumi\'s too', "that row is Kumi's verdict and the one that is compared", "`kumi test --quick`", "No test is built", '`"is_verdict": false`', "its interpreter (proves behaviour), then its compiler (proves validity)"):
            self.assertIn(said, sentence)
        self.assertNotIn("compiled tests of their shards", sentence)
        self.assertGreater(self.rep["lines"].index(sentence), next(n for n, line in enumerate(self.rep["lines"]) if "Kumi only, quick" in line))

    def test_scripts_the_interpreter_does_not_run_are_said(self):
        rep = report.app_report(report.normalize(fixture.with_quick(fixture.results(), first=0.03, total=0.7, compiled=1)), "invoices")
        sentence = next(line for line in rep["lines"] if line.startswith("**The quick rows are not a verdict.**"))
        self.assertIn("1 of this app's scripts use something the interpreter does not run, so the command also built and ran the compiled tests of their shards: that is inside its total", sentence)
        self.assertIn("then its compiled (proves tests)", sentence)

    def test_the_verdict_row_is_the_one_compared_and_the_quick_rows_are_listed_apart(self):
        v, before = self.rep["verdicts"], self.plain["verdicts"]
        for where in ("behind", "level", "ahead"):
            self.assertEqual(v[where], before[where])
            self.assertFalse(any("quick" in item["label"] for item in v[where]))
        self.assertEqual(v["groups"], before["groups"])
        self.assertIn("edit to tested", {item["label"] for where in ("behind", "level", "ahead") for item in v[where]})
        self.assertEqual(v["aside"], [{"label": "Kumi, quick: edit, then the first answer", "text": "11.0 ms"}, {"label": "Kumi, quick: edit, then quick and type check done", "text": "85.0 ms"}])
        for m in self.rep["metrics"]:
            if "quick" in m["label"]:
                self.assertEqual((m["compared"], m["headline"], m["aside"]), (False, False, True))
        self.assertIn("**Not counted: a quick answer is not a verdict**\n\n- Kumi, quick: edit, then the first answer: 11.0 ms\n- Kumi, quick: edit, then quick and type check done: 85.0 ms", self.page)
        table = report.summary_table(v)
        self.assertEqual(table.split("\n\n")[0], report.summary_table(before))
        self.assertEqual(table.split("\n\n")[1], "Not counted above, because a quick answer is not a verdict: Kumi, quick: edit, then the first answer 11.0 ms; Kumi, quick: edit, then quick and type check done 85.0 ms.")

    def test_the_trend_does_not_follow_it(self):
        self.assertEqual([m["label"] for m in self.rep["metrics"] if m["headline"]], [m["label"] for m in self.plain["metrics"] if m["headline"]])

    def test_results_without_the_measure_render_as_before(self):
        page = "\n".join(self.plain["lines"])
        for word in ("quick", "Not counted", "lighter"):
            self.assertNotIn(word, page)
        self.assertEqual(self.plain["verdicts"]["aside"], [])
        self.assertNotIn("lighter", self.plain["charts"]["edit"]["subtitle"])
        self.assertFalse(any(row.get("above") for panel in self.plain["charts"]["edit"]["panels"] for row in panel["rows"]))

    def test_the_pages_and_the_readme_block_carry_the_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "2026-01-01-x.json").write_text(json.dumps(fixture.with_quick(fixture.results())))
            files, block = report.build(report.load_docs(Path(tmp)))
        line = "Not counted above, because a quick answer is not a verdict: Kumi, quick: edit, then the first answer 11.0 ms;"
        for text in (files["README.md"], files["invoices.md"], block):
            self.assertIn(line, text)
        self.assertIn("charts/invoices-edit-dark.svg", files)
        self.assertIn(LABEL, files["charts/invoices-edit-light.svg"])


class EditChart(unittest.TestCase):
    def setUp(self):
        self.plain = report.app_report(report.normalize(fixture.results()), "invoices")["charts"]["edit"]
        self.spec = report.app_report(report.normalize(fixture.with_quick(fixture.results())), "invoices")["charts"]["edit"]

    def test_one_more_row_after_kumis_tests_and_nowhere_else(self):
        check, test = self.spec["panels"]
        self.assertEqual([r["id"] for r in check["rows"]], ["kumi", "axum", "express", "rails"])
        self.assertEqual([r["id"] for r in test["rows"]], ["kumi", "kumi", "axum", "express", "rails"])
        extra = test["rows"][1]
        self.assertEqual((extra["name"], extra["value"], extra["text"], extra["above"], extra["light"]), (LABEL, 0.085, "85.0 ms (first answer 11.0 ms)", True, True))
        self.assertEqual((extra["low"], extra["high"]), (0.0765, 0.102))
        self.assertEqual([r for r in test["rows"] if not r.get("above")], self.plain["panels"][1]["rows"])
        self.assertIn("The lighter bar is Kumi's quick answer, which is not its verdict: the bar above it is.", self.spec["subtitle"])

    def test_the_bar_is_a_lighter_shade_of_kumis_colour_with_its_label_above(self):
        for theme in report.THEMES:
            svg = charts.render(self.spec, theme)
            root = ET.fromstring(svg)
            mine = charts.colour(charts.FIXED_SLOTS["kumi"], theme)
            lighter = [p for p in root.iter(f"{SVG}path") if p.get("fill-opacity")]
            # The panel of the tests is drawn twice (the small values again on a scale of their own): the lighter bar is in both.
            self.assertEqual({(p.get("fill"), p.get("fill-opacity")) for p in lighter}, {(mine, "0.55")})
            self.assertEqual(len(lighter), sum(1 for t in root.iter(f"{SVG}text") if t.text == LABEL))
            self.assertGreaterEqual(len(lighter), 1)
            label = next(t for t in root.iter(f"{SVG}text") if t.text == LABEL)
            self.assertEqual(label.get("fill"), charts.THEMES[theme]["muted"])
            self.assertIsNone(label.get("text-anchor"))  # in the plot, above its bar: not in the column of the frameworks' names
            bar_y = float(re.match(r"M[\d.]+,([\d.]+)", lighter[0].get("d")).group(1))
            self.assertLess(float(label.get("y")), bar_y)
            self.assertLess(bar_y - float(label.get("y")), charts.ABOVE)
            self.assertNotIn("stroke-dasharray", svg)
            for t in root.iter(f"{SVG}text"):
                self.assertIn(t.get("fill"), (charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]))
            texts = [t.text for t in root.iter(f"{SVG}text")]
            self.assertIn("85.0 ms (first answer 11.0 ms)", texts)
            self.assertIn(f"{LABEL} 85.0 ms (first answer 11.0 ms)", root.find(f"{SVG}desc").text)
        strip = lambda svg: re.sub(r"#[0-9a-f]{6}", "#", svg)
        self.assertEqual(strip(charts.render(self.spec, "light")), strip(charts.render(self.spec, "dark")))
        self.assertNotEqual(charts.render(self.spec, "light"), charts.render(self.spec, "dark"))

    def test_the_lighter_bar_is_to_the_scale_of_the_bar_above_it(self):
        rows = [{"id": "kumi", "name": "Kumi", "value": 400, "text": "400 ms"}, {"id": "kumi", "name": LABEL, "value": 100, "text": "100 ms (first answer 10 ms)", "above": True, "light": True}, {"id": "hono", "name": "Hono", "value": 200, "text": "200 ms"}]
        spec = {"title": "A title", "subtitle": "A subtitle.", "unit": "ms", "caption": "2026-01-01 · a machine", "panels": [{"label": "One panel", "rows": rows}]}
        svg = charts.render(spec, "light")
        left, _ = charts.columns(spec)
        self.assertLess(left, 120)  # the long label does not widen the column of names
        bars = [(float(re.match(r"M([\d.]+),", d).group(1)), float(re.search(r"H([\d.]+)A", d).group(1)) + float(re.search(r"A([\d.]+),", d).group(1)), float(re.match(r"M[\d.]+,([\d.]+)", d).group(1))) for d in re.findall(r'<path d="([^"]+)"', svg)]
        self.assertEqual(len(bars), 3)
        for (x0, x1, _), row in zip(bars, rows):
            self.assertAlmostEqual(x0, left, places=1)
            self.assertAlmostEqual((x1 - x0) / (bars[0][1] - bars[0][0]), row["value"] / 400, places=2)
        # The row with its label above is taller by exactly that label: the rows after it move down, none overlaps.
        self.assertAlmostEqual(bars[1][2] - bars[0][2], charts.ROW + charts.ABOVE, places=1)
        self.assertAlmostEqual(bars[2][2] - bars[1][2], charts.ROW, places=1)

    def test_results_without_the_measure_give_the_chart_they_gave(self):
        for theme in report.THEMES:
            svg = charts.render(self.plain, theme)
            self.assertNotIn("fill-opacity", svg)
            self.assertNotIn("quick", svg)
        heights = lambda spec: int(ET.fromstring(charts.render(spec, "light")).get("height"))
        self.assertGreater(heights(self.spec), heights(self.plain))


if __name__ == "__main__":
    unittest.main()
