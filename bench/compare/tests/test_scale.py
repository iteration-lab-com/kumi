"""The scale app: its generators, the edits the sweep makes, and its report with the two line charts. Nothing is measured."""

import filecmp
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

import fixture
import charts
import report

SCALE = fixture.COMPARE / "apps" / "scale"
STACKS = ["kumi", "axum", "express", "hono", "rails"]
NAMES = {"kumi": "Kumi", "axum": "axum", "express": "Express (Node)", "hono": "Hono (Bun)", "rails": "Rails"}
GENERATORS = STACKS + ["laravel", "laravel-rust", "nextjs"]  # every framework with a generator; the report fixtures below are written for the first five
app = report.app_module("scale")
scale_gen = sys.modules["scale_gen"]


def generator(stack):
    spec = importlib.util.spec_from_file_location(f"scale_gen_{stack}", SCALE / stack / "gen.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def generate(stack, out, *size):
    done = subprocess.run([sys.executable, str(SCALE / stack / "gen.py"), str(out), *map(str, size)], capture_output=True, text=True)
    if done.returncode != 0:
        raise AssertionError(f"{stack}/gen.py {size}: {done.stdout}{done.stderr}")


def files(folder):
    return sorted(str(p.relative_to(folder)) for p in Path(folder).rglob("*") if p.is_file())


def sweep(seconds_at, quick=False):
    """What measure() records for one implementation: seconds_at(size, measure) for every figure. `quick`: with a quick answer at every size."""
    timing = lambda s: {"seconds": s, "cpu_seconds": s, "other_cpu_cores": 0.1, "disturbed": False}
    sizes = {}
    for n in (20, 100, 300, 1000):
        of = lambda key: seconds_at(n, key)
        loop = lambda key: {"samples": [timing(of(key) * f) for f in (0.9, 1.0, 1.2)], "median_seconds": of(key)}
        sizes[str(n)] = {
            "endpoints": n,
            "domains": -(-n // 25),
            "code": {"application": 40 * n, "tests": 20 * n, "total": 60 * n, "files": 2 * n},
            "setup": timing(0.5),
            "cold_check": timing(of("cold_check")),
            "cold_test": timing(of("cold_test")),
            "unchanged": {"check": timing(of("check") / 2), "test": timing(of("test_all") / 2)},
            **{key: loop(key) for key, _, _ in app.EDIT_KINDS},
            "ten_edits": {**loop("everything"), "edits": 10, "domains": min(10, -(-n // 25))},
        }
        if quick:
            sizes[str(n)]["quick"] = fixture.quick(0.011 + n / 1e5, 0.085 + n / 1e4)
    return {"edits": 3, "sizes": sizes}


def results(quick=False):
    """A results file with the scale app in it: Kumi flat over the sizes, the others growing with the app.
    `quick`: Kumi's quick answer was measured too, as the sweep does where the generated app has a ./quick.sh."""
    doc = fixture.results()
    growth = {"kumi": 0.0, "axum": 0.02, "express": 0.004, "hono": 0.002, "rails": 0.05}
    base = {"kumi": 1.5, "axum": 3.0, "express": 0.4, "hono": 0.1, "rails": 2.0}
    weight = {"check": 0.5, "check_one": 0.3, "test_one": 1.0, "test_all": 2.0, "everything": 2.5, "cold_check": 5.0, "cold_test": 8.0}
    impls = {}
    for stack in STACKS:
        impls[stack] = {"name": NAMES[stack], "summary": f"{NAMES[stack]}, generated", "notes": {}, "verified": True}
        impls[stack]["scale"] = sweep(lambda n, key, s=stack: round(weight[key] * (base[s] + growth[s] * n * (0.1 if key.endswith("_one") else 1.0)), 3), quick and stack == "kumi")
    doc["apps"] = {"scale": {"title": "Scale", "endpoints": [], "measured": {s: {"name": NAMES[s], "version": "1.0"} for s in STACKS}, "tools": {}, "implementations": impls}}
    return report.normalize(doc, "2026-01-01-example.json")


class Generators(unittest.TestCase):
    def test_endpoints_have_the_names_tables_and_limits_of_the_spec(self):
        e = scale_gen.Endpoint(26, 25)
        self.assertEqual((e.name, e.domain, e.table, e.min, e.max, e.path), ("s026", "g01", "refunds", -1026, 100026, "/g01/s026"))
        eps = scale_gen.endpoints(1000)
        self.assertEqual((eps[-1].name, eps[-1].domain, len(scale_gen.by_domain(eps))), ("s999", "g39", 40))
        self.assertEqual([len(v) for v in scale_gen.by_domain(scale_gen.endpoints(60)).values()], [25, 25, 10])

    def test_every_framework_has_a_generator_with_its_parts(self):
        self.assertEqual(sorted(p.parent.name for p in SCALE.glob("*/gen.py")), sorted(GENERATORS))
        for stack in GENERATORS:
            folder = SCALE / stack
            for script in ("build.sh", "run.sh", "check.sh", "test.sh", "setup.sh", "check-one.sh", "test-one.sh"):
                self.assertTrue(os.access(folder / script, os.X_OK), f"{stack}/{script}")
            # A quick answer is only for a stack that has one that says of itself that it is not a verdict.
            self.assertEqual((folder / "quick.sh").exists(), stack == "kumi", f"{stack}/quick.sh")
            cfg = json.loads((folder / "bench.json").read_text())
            self.assertIn("loop_output", cfg, stack)
            self.assertTrue(set(cfg["loop_output"]) <= set(cfg["build_output"]) | {".cache/art", ".cache/pruned"}, stack)
            self.assertTrue((folder / "README.md").exists(), f"{stack}/README.md")

    def test_the_same_arguments_give_the_same_files(self):
        for stack in GENERATORS:
            with tempfile.TemporaryDirectory() as tmp:
                generate(stack, f"{tmp}/a", 30)
                generate(stack, f"{tmp}/b", 30)
                self.assertEqual(files(f"{tmp}/a"), files(f"{tmp}/b"), stack)
                _, different, errors = filecmp.cmpfiles(f"{tmp}/a", f"{tmp}/b", files(f"{tmp}/a"), shallow=False)
                self.assertEqual((different, errors), ([], []), stack)

    def test_the_checked_in_sample_is_what_the_generator_writes(self):
        for stack in GENERATORS:
            folder, module = SCALE / stack, generator(stack)
            with tempfile.TemporaryDirectory() as tmp:
                generate(stack, f"{tmp}/sample", *scale_gen.SAMPLE)
                written = files(f"{tmp}/sample")
                self.assertEqual(written, scale_gen.static_files(folder, module.BUILD_OUTPUT), f"{stack}: run `python3 {stack}/gen.py {stack} 6 3` in apps/scale")
                _, different, errors = filecmp.cmpfiles(f"{tmp}/sample", folder, written, shallow=False)
                self.assertEqual((different, errors), ([], []), f"{stack}: the sample is not what gen.py writes")

    def test_a_generator_refuses_a_folder_that_is_not_empty_and_another_size_for_its_sample(self):
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "x").write_text("")
            self.assertNotEqual(subprocess.run([sys.executable, str(SCALE / "hono" / "gen.py"), tmp, "20"], capture_output=True).returncode, 0)
        self.assertNotEqual(subprocess.run([sys.executable, str(SCALE / "hono" / "gen.py"), str(SCALE / "hono"), "20"], capture_output=True).returncode, 0)

    def test_every_endpoint_is_written_out_and_the_app_grows_with_it(self):
        """The code is per endpoint, not a loop at run time: each endpoint's limit and its three tests are in the files."""
        for stack in GENERATORS:
            with tempfile.TemporaryDirectory() as tmp:
                generate(stack, f"{tmp}/30", 30)
                generate(stack, f"{tmp}/60", 60)
                text = lambda folder: "".join(p.read_text() for p in Path(folder).rglob("*") if p.is_file() and p.suffix in (".rs", ".ts", ".js", ".rb", ".toml", ".php") and p.name != "Cargo.toml")
                small, large = text(f"{tmp}/30"), text(f"{tmp}/60")
                for e in scale_gen.endpoints(30):
                    self.assertEqual(small.count(str(e.max)), 1, f"{stack}: the limit of {e.name}")
                self.assertEqual(small.count("zero change") + small.count("zero_change"), 30, stack)
                self.assertGreater(len(large), 1.5 * len(small), stack)
                manifest = json.loads(Path(tmp, "60", "scale.json").read_text())
                self.assertEqual((manifest["endpoints"], manifest["domains"], len(manifest["edits"])), (60, ["g00", "g01", "g02"], 60))

    def test_the_marked_constant_is_one_line_of_the_first_endpoint(self):
        for stack in GENERATORS:
            edit = json.loads((SCALE / stack / "bench.json").read_text())["edit"]
            lines = [line for line in (SCALE / stack / edit["file"]).read_text().split("\n") if edit["marker"] in line]
            self.assertEqual(len(lines), 1, stack)
            self.assertIn("100000", lines[0], stack)


class Sweep(unittest.TestCase):
    def test_sizes(self):
        self.assertEqual(app.sizes_for(False), (20, 100, 300, 1000))
        self.assertEqual(app.sizes_for(True), (20, 100))
        os.environ["SCALE_SIZES"] = "20, 300"
        try:
            self.assertEqual(app.sizes_for(True), (20, 300))
        finally:
            del os.environ["SCALE_SIZES"]

    def test_ten_edits_are_ten_endpoints_in_ten_domains_where_the_app_has_them(self):
        for n, domains in ((20, 1), (100, 4), (300, 10), (1000, 10)):
            picked = [scale_gen.Endpoint(i, 25) for i in app.spread(n)]
            self.assertEqual(len({e.name for e in picked}), 10, n)
            self.assertEqual(len({e.domain for e in picked}), domains, n)

    def test_an_edit_changes_one_integer_of_one_line_to_a_value_never_used(self):
        for stack in GENERATORS:
            with tempfile.TemporaryDirectory() as tmp:
                generate(stack, f"{tmp}/app", 30)
                folder = Path(tmp, "app")
                manifest = json.loads((folder / "scale.json").read_text())
                editor = app.Editor(folder, manifest)
                for name in ("s000", "s015", "s029"):
                    path = folder / manifest["edits"][name]["file"]
                    before = path.read_text().split("\n")
                    editor.change(name)
                    once = path.read_text().split("\n")
                    editor.change(name)
                    twice = path.read_text().split("\n")
                    changed = [n for n, (a, b) in enumerate(zip(before, once)) if a != b]
                    self.assertEqual(len(changed), 1, f"{stack} {name}")
                    self.assertEqual(len(before), len(once))
                    line = changed[0]
                    limit = str(scale_gen.Endpoint(int(name[1:]), 25).max)
                    self.assertIn(limit, before[line], f"{stack} {name}: the edited line holds the endpoint's upper limit")
                    self.assertNotIn(limit, once[line])
                    self.assertNotEqual(once[line], twice[line])
                    self.assertEqual(before[line].replace(limit, "N"), once[line].replace(str(editor.next - 1), "N"))

    def test_the_edit_of_an_unknown_line_is_an_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "f").write_text("a = 1\na = 2\n")
            editor = app.Editor(Path(tmp), {"edits": {"s000": {"file": "f", "line": "a ="}, "s001": {"file": "f", "line": "b ="}}})
            for name in ("s000", "s001"):
                with self.assertRaises(ValueError):
                    editor.change(name)


class Report(unittest.TestCase):
    def setUp(self):
        self.doc = results()
        self.rep = report.app_report(self.doc, "scale")

    def test_tables_have_a_row_per_size_and_a_column_per_framework(self):
        page = "\n".join(self.rep["lines"])
        for title in ("then its tests pass", "then everything checked and tested", "then all tests pass", "check the whole project", "check only what it affects", "Ten edits", "Nothing changed", "Cold check", "Cold test", "Set-up after a checkout", "How this was measured"):
            self.assertIn(title, page)
        self.assertIn("|  | Kumi | axum | Express (Node) | Hono (Bun) | Rails |", page)
        self.assertEqual(page.count("| 1,000 endpoints |"), 12)
        self.assertIn("40,000 + 20,000 = 60,000 in 2,000 files", page)

    def test_both_directions_are_compared_at_every_size(self):
        v = self.rep["verdicts"]
        labels = lambda where: {item["label"] for item in v[where]}
        self.assertIn("edit, then its tests pass, 20 endpoints", labels("behind"))  # nothing to compile wins on the small app
        self.assertIn("edit, then everything checked and tested, 1,000 endpoints", labels("ahead"))
        self.assertEqual(v["groups"]["edit, then its tests pass"], 4)
        headlines = [m["label"] for m in self.rep["metrics"] if m["headline"]]
        self.assertEqual(headlines, ["edit, then its tests pass, 1,000 endpoints", "edit, then everything checked and tested, 1,000 endpoints"])

    def test_two_line_charts_with_a_point_per_size(self):
        self.assertEqual(sorted(k for k in self.rep["charts"] if k.startswith("scale-")), ["scale-everything", "scale-own"])
        self.assertEqual(tuple(app.HEADLINE_CHARTS), ("scale-own", "scale-everything"))
        for key in app.HEADLINE_CHARTS:
            spec = self.rep["charts"][key]
            self.assertEqual(spec["kind"], "lines")
            self.assertIn("log scale", spec["title"])
            self.assertEqual([p["label"] for p in spec["panels"]], ["20 endpoints", "100 endpoints", "300 endpoints", "1,000 endpoints"])
            for panel in spec["panels"]:
                self.assertEqual([r["id"] for r in panel["rows"]], STACKS)

    def test_the_line_chart_is_drawn_from_the_numbers(self):
        spec = self.rep["charts"]["scale-own"]
        for theme in report.THEMES:
            svg = charts.render(spec, theme)
            self.assertEqual(svg, charts.render(spec, theme))
            root = ET.fromstring(svg)
            lines = root.findall(f"{{http://www.w3.org/2000/svg}}polyline")
            self.assertEqual(len(lines), 5)
            self.assertEqual({line.get("stroke") for line in lines}, {charts.colour(charts.FIXED_SLOTS[s], theme) for s in STACKS})
            for line in lines:
                self.assertEqual(len(line.get("points").split()), 4)
            texts = [t.text for t in root.iter("{http://www.w3.org/2000/svg}text")]
            for stack in STACKS:
                last = next(r for r in spec["panels"][-1]["rows"] if r["id"] == stack)
                self.assertIn(f"{NAMES[stack]}  {last['text']}", texts)
            self.assertIn("1,000 endpoints", texts)
            self.assertTrue(any(t.endswith(" s") for t in texts), "the time axis ends with its unit")
            for t in root.iter("{http://www.w3.org/2000/svg}text"):
                self.assertIn(t.get("fill"), (charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]))
            self.assertIn("Kumi 1.5", root.find("{http://www.w3.org/2000/svg}desc").text)
        # Kumi's line is flat in the made-up numbers and Rails' rises: the first ends level with its start, the second above it.
        points = {line.get("stroke"): [tuple(map(float, p.split(","))) for p in line.get("points").split()] for line in ET.fromstring(charts.render(spec, "light")).findall("{http://www.w3.org/2000/svg}polyline")}
        kumi, rails = points[charts.colour(0, "light")], points[charts.colour(4, "light")]
        self.assertAlmostEqual(kumi[0][1], kumi[-1][1], places=2)
        self.assertLess(rails[-1][1], rails[0][1])
        self.assertLess(kumi[0][0], kumi[1][0])

    def test_a_missing_size_of_one_framework_leaves_a_gap_not_an_error(self):
        del self.doc["apps"]["scale"]["implementations"]["rails"]["scale"]["sizes"]["1000"]
        rep = report.app_report(self.doc, "scale")
        self.assertIn("| 1,000 endpoints |", "\n".join(rep["lines"]))
        svg = charts.render(rep["charts"]["scale-own"], "light")
        counts = sorted(len(line.get("points").split()) for line in ET.fromstring(svg).findall("{http://www.w3.org/2000/svg}polyline"))
        self.assertEqual(counts, [3, 4, 4, 4, 4])

    def test_the_pages_are_written_with_the_charts(self):
        files, block = report.build([self.doc])
        for key in app.HEADLINE_CHARTS:
            for theme in report.THEMES:
                self.assertIn(f"charts/scale-{key}-{theme}.svg", files)
            self.assertIn(f"charts/scale-{key}-light.svg", files["scale.md"])
            self.assertIn(f"charts/scale-{key}-light.svg", files["README.md"])
            self.assertIn(f"charts/scale-{key}-light.svg", block)
        self.assertIn("What this app measures", files["scale.md"])

    def test_no_report_without_the_sweep(self):
        doc = results()
        for impl in doc["apps"]["scale"]["implementations"].values():
            del impl["scale"]
        self.assertEqual([k for k in report.app_report(doc, "scale")["charts"] if k.startswith("scale-")], [])


class QuickLine(unittest.TestCase):
    """Kumi's quick answer over the sizes: a dashed line and a table of its own, never compared."""

    def setUp(self):
        self.plain = report.app_report(results(), "scale")
        self.rep = report.app_report(results(quick=True), "scale")
        self.page = "\n".join(self.rep["lines"])

    def test_a_table_of_its_own_that_names_what_it_is_and_what_the_verdict_is(self):
        self.assertIn("**Kumi only, quick (`./quick.sh`): interpreter + type check, not the verdict**", self.page)
        self.assertIn("|  | Edit, then the first answer | Edit, then quick and type check done | For comparison, its verdict: edit, then its tests pass |", self.page)
        self.assertIn("| 20 endpoints | 11.2 ms | 87.0 ms | 1.50 s |", self.page)
        self.assertIn("| 1,000 endpoints | 21.0 ms | 185 ms | 1.50 s |", self.page)
        self.assertIn("**The quick figures are not a verdict.**", self.page)
        self.assertIn("its interpreter (proves behaviour), then its compiler (proves validity)", self.page)

    def test_the_quick_figures_are_not_compared_and_are_listed_apart(self):
        v, before = self.rep["verdicts"], self.plain["verdicts"]
        for where in ("behind", "level", "ahead"):
            self.assertEqual(v[where], before[where])
        self.assertEqual(v["groups"], before["groups"])
        self.assertEqual([a["label"] for a in v["aside"]], ["Kumi, quick: edit, then the first answer, 1,000 endpoints", "Kumi, quick: edit, then quick and type check done, 1,000 endpoints"])
        self.assertEqual(before["aside"], [])
        for m in self.rep["metrics"]:
            self.assertFalse("quick" in m["label"] and (m["compared"] or m["headline"]), m["label"])
        self.assertIn("**Not counted: a quick answer is not a verdict**", self.page)
        self.assertIn("Not counted above, because a quick answer is not a verdict: Kumi, quick: edit, then the first answer, 1,000 endpoints 21.0 ms;", report.summary_table(v))
        self.assertNotIn("Not counted", report.summary_table(before))

    def test_the_line_is_dashed_in_kumis_colour_and_only_in_the_chart_of_its_tests(self):
        svg_ns = "{http://www.w3.org/2000/svg}"
        self.assertEqual(self.rep["charts"]["scale-everything"], {**self.plain["charts"]["scale-everything"]})
        spec = self.rep["charts"]["scale-own"]
        self.assertIn("The dashed line is Kumi's quick answer (interpreter + type check), which is not its verdict: the solid line is.", spec["subtitle"])
        self.assertNotIn("dashed", self.plain["charts"]["scale-own"]["subtitle"])
        for theme in report.THEMES:
            svg = charts.render(spec, theme)
            root = ET.fromstring(svg)
            lines = root.findall(f"{svg_ns}polyline")
            dashed = [line for line in lines if line.get("stroke-dasharray")]
            self.assertEqual((len(lines), len(dashed)), (6, 1))
            self.assertEqual(dashed[0].get("stroke"), charts.colour(charts.FIXED_SLOTS["kumi"], theme))
            self.assertEqual(len(dashed[0].get("points").split()), 4)
            # Every framework keeps its colour: the second line of Kumi takes no other framework's.
            self.assertEqual({line.get("stroke") for line in lines}, {charts.colour(charts.FIXED_SLOTS[s], theme) for s in STACKS})
            rings = [c for c in root.iter(f"{svg_ns}circle") if c.get("fill") == charts.THEMES[theme]["surface"]]
            self.assertEqual(len(rings), 4 + 1)  # a ring per size, and the one next to its label
            texts = [t.text for t in root.iter(f"{svg_ns}text")]
            self.assertIn("Kumi, quick (not the verdict)  185 ms", texts)
            # Its long label narrows the plot: the unit of the size axis then stands under the last number, and no two labels of that axis touch.
            axis = sorted((float(t.get("x")), t.text, t.get("text-anchor")) for t in root.iter(f"{svg_ns}text") if t.text in ("20", "100", "300", "1,000"))
            self.assertEqual([text for _, text, _ in axis], ["20", "100", "300", "1,000"])
            for (x0, a, _), (x1, b, _) in zip(axis, axis[1:]):
                self.assertGreater(x1 - x0, (charts.text_width(a, 11) + charts.text_width(b, 11)) / 2 + 4)
            self.assertIn("endpoints", texts)
            self.assertNotIn("1,000 endpoints", texts)
            self.assertIn("Kumi  1.50 s", texts)
            for t in root.iter(f"{svg_ns}text"):
                self.assertIn(t.get("fill"), (charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]))
            self.assertIn("Kumi, quick (not the verdict) 185 ms", root.find(f"{svg_ns}desc").text)
        strip = lambda svg: __import__("re").sub(r"#[0-9a-f]{6}", "#", svg)
        self.assertEqual(strip(charts.render(spec, "light")), strip(charts.render(spec, "dark")))
        # The quick line lies under the line of the verdict at every size.
        points = lambda line: [tuple(map(float, p.split(","))) for p in line.get("points").split()]
        root = ET.fromstring(charts.render(spec, "light"))
        mine = [line for line in root.findall(f"{svg_ns}polyline") if line.get("stroke") == charts.colour(0, "light")]
        solid, dash = [points(line) for line in sorted(mine, key=lambda line: bool(line.get("stroke-dasharray")))]
        for (_, y_solid), (_, y_dash) in zip(solid, dash):
            self.assertGreater(y_dash, y_solid)

    def test_results_without_it_render_as_before(self):
        page = "\n".join(self.plain["lines"])
        for word in ("quick", "dashed", "Not counted"):
            self.assertNotIn(word, page)
        for theme in report.THEMES:
            self.assertNotIn("stroke-dasharray", charts.render(self.plain["charts"]["scale-own"], theme))

    def test_a_size_without_the_quick_answer_leaves_a_gap(self):
        doc = results(quick=True)
        del doc["apps"]["scale"]["implementations"]["kumi"]["scale"]["sizes"]["20"]["quick"]
        rep = report.app_report(doc, "scale")
        self.assertIn("| 20 endpoints | – | – | 1.50 s |", "\n".join(rep["lines"]))
        dashed = [line for line in ET.fromstring(charts.render(rep["charts"]["scale-own"], "light")).findall("{http://www.w3.org/2000/svg}polyline") if line.get("stroke-dasharray")]
        self.assertEqual(len(dashed[0].get("points").split()), 3)


if __name__ == "__main__":
    unittest.main()
