"""The pages: both results formats are read, the comparison follows one rule, and nothing depends on the day it is rendered."""

import json
import re
import tempfile
import unittest
from pathlib import Path

import fixture
import report


class Formats(unittest.TestCase):
    def test_the_first_format_reads_like_the_current_one(self):
        new = report.normalize(fixture.results())
        old = report.normalize(fixture.first_format(fixture.results()))
        self.assertEqual(list(old["apps"]), ["invoices"])
        self.assertEqual(old["apps"]["invoices"]["title"], "Invoices")
        self.assertEqual(old["kumi"], {})
        self.assertEqual(old["tools"], {"wrk": "wrk 4.1.0", "python": "3.12.0"})
        a, b = report.app_report(new, "invoices"), report.app_report(old, "invoices")
        self.assertEqual([(m["label"].split(", ")[0], m["values"]) for m in a["metrics"]], [(m["label"].split(", ")[0], m["values"]) for m in b["metrics"]])
        self.assertEqual({v["version"] for v in old["apps"]["invoices"]["measured"].values()}, {"0.0.1", "0.8.9", "5.3.0", "8.1.4.1"})

    def test_frameworks_are_ordered_with_the_one_under_test_first_then_by_name(self):
        self.assertEqual(report.impl_order(["rails", "nextjs", "laravel", "hono", "kumi", "axum", "express"]), ["kumi", "axum", "express", "hono", "laravel", "nextjs", "rails"])

    def test_framework_version(self):
        tools = {
            "kumi: kumi": 'version = "0.0.1"',
            "axum: rustc": "rustc 1.98.1 (48a229cea 2026-09-01)",
            "axum: crates": ["compare-axum v0.1.0 (bench/compare/axum)", "askama v0.16.1", "axum v0.8.9"],
            "express: node": "v26.13.1",
            "express: express": '"version": "5.3.0",',
            "hono: bun": "1.4.4",
            "hono: hono": '"hono@4.13.23"',
            "rails: ruby": "ruby 3.3.8 (2025-04-09 revision b200bad6cd) [x86_64-linux-gnu]",
            "rails: rails": "rails (8.1.4.1)",
            "laravel: php": "PHP 8.6.0 (cli) (built: Dec  4 2026 01:11:00) (ZTS gcc 16.2.0)",
            "laravel: laravel": "Laravel Framework 13.45.0",
        }
        got = {i: report.framework_version(i, tools) for i in ("kumi", "axum", "express", "hono", "laravel", "rails", "other")}
        self.assertEqual(got, {"kumi": "0.0.1", "axum": "0.8.9", "express": "5.3.0", "hono": "4.13.23", "laravel": "13.45.0", "rails": "8.1.4.1", "other": None})

    def test_machine_names(self):
        doc = fixture.results()
        self.assertEqual(report.machine_slug(doc["machine"]), "example-9000-16t")
        self.assertEqual(report.machine_slug({"cpu": "AMD Ryzen 5 3600 6-Core Processor", "threads": 12}), "ryzen-5-3600-12t")
        self.assertIn("servers pinned to 4 hardware threads", report.setup_title(doc))


class Comparison(unittest.TestCase):
    def verdict(self, mine, other, higher):
        impls = {"kumi": {"name": "Kumi"}, "axum": {"name": "axum"}, "rails": {"name": "Rails"}}
        metric = {"label": "a measure", "group": "g", "higher": higher, "compared": True, "values": {"kumi": mine, "axum": other, "rails": other * (0.5 if higher else 2)}}
        v = report.verdicts([metric], impls)
        return next(k for k in ("behind", "level", "ahead") if v[k]), v

    def test_one_rule_for_ahead_and_behind(self):
        self.assertEqual(self.verdict(111, 100, True)[0], "ahead")
        self.assertEqual(self.verdict(100, 111, True)[0], "behind")
        self.assertEqual(self.verdict(109, 100, True)[0], "level")
        self.assertEqual(self.verdict(100, 109, True)[0], "level")
        # Lower is better: the same thresholds, mirrored.
        self.assertEqual(self.verdict(100, 111, False)[0], "ahead")
        self.assertEqual(self.verdict(111, 100, False)[0], "behind")
        self.assertEqual(self.verdict(100, 109, False)[0], "level")

    def test_against_the_best_other_and_the_words_follow_the_verdict(self):
        where, v = self.verdict(100, 300, True)
        self.assertEqual(v["behind"][0]["text"], "a measure: 3.0× worse than axum")
        where, v = self.verdict(100, 110.5, True)  # 9.5 % behind: behind by the rule, and said so
        self.assertEqual((where, v["behind"][0]["text"]), ("behind", "a measure: 1.1× worse than axum"))
        where, v = self.verdict(100, 104, True)
        self.assertEqual(v["level"][0]["text"], "a measure (best other: axum)")

    def test_no_comparison_without_kumi(self):
        self.assertIsNone(report.verdicts([], {"axum": {"name": "axum"}, "rails": {"name": "Rails"}}))

    def test_summary_table_lists_losses_first(self):
        rep = report.app_report(report.normalize(fixture.results()), "invoices")
        lines = report.summary_table(rep["verdicts"]).split("\n")
        self.assertEqual([line.split("|")[1].strip() for line in lines[2:]], ["**Behind**", "**Level**", "**Ahead**"])
        counted = sum(int(line.split("|")[2]) for line in lines[2:])
        self.assertEqual(counted, sum(1 for m in rep["metrics"] if m["compared"]))
        self.assertIn("requests per second, 5 of 5", lines[2])

    def test_only_the_all_cores_runs_are_compared(self):
        rep = report.app_report(report.normalize(fixture.results()), "invoices")
        labels = [m["label"] for m in rep["metrics"] if m["group"] == "requests per second"]
        self.assertEqual(len(labels), 5)
        self.assertTrue(all(label.endswith("(all cores)") for label in labels))
        # Rails has a start of its own for all cores: its figure there is the one that is compared and charted.
        ping = next(m for m in rep["metrics"] if m["label"].startswith("requests per second") and "ping" in m["label"])
        self.assertEqual(ping["values"]["rails"], 12000.0)
        self.assertEqual(ping["values"]["kumi"], 100000.0)  # no such start: its default runs stand in
        row = rep["charts"]["requests"]["panels"][0]["rows"][0]
        self.assertEqual((row["low"], row["value"], row["high"]), (95000.0, 100000.0, 110000.0))


class Pages(unittest.TestCase):
    def build(self, *docs):
        return report.build(sorted((report.normalize(d, f"{d['date']}.json") for d in docs), key=lambda d: d["date"], reverse=True))

    def test_rendering_twice_gives_the_same_files(self):
        self.assertEqual(self.build(fixture.results()), self.build(fixture.results()))

    def test_every_chart_that_is_embedded_exists_in_both_themes(self):
        files, block = self.build(fixture.results(note="Provisional. Because."))
        for name, text in list(files.items()) + [("the README block", block.replace("bench/compare/results/", ""))]:
            if name.endswith(".svg"):
                continue
            for src in re.findall(r'(?:src|srcset)="([^"]+)"', text):
                self.assertIn(src, files, f"{name} embeds {src}")
            self.assertEqual(text.count("<picture>"), text.count('media="(prefers-color-scheme: dark)"'), name)
        svgs = [name for name in files if name.endswith(".svg")]
        self.assertEqual(len(svgs), 30)  # nine charts, the overview, the chart against each framework and four small ones for the README, each twice
        self.assertEqual({name.rsplit("-", 1)[1] for name in svgs}, {"light.svg", "dark.svg"})
        embedded = set(re.findall(r'src="charts/([^"]+)-light.svg"', files["invoices.md"]))
        self.assertEqual(embedded, {"invoices-" + k for k in ("overview", "each", "requests", "latency", "cpu", "memory", "startup", "size", "build", "edit", "code")})

    def test_pages(self):
        files, block = self.build(fixture.results(note="Provisional. Because."))
        self.assertEqual(sorted(n for n in files if n.endswith(".md")), ["README.md", "TREND.md", "invoices.md"])
        for name in ("README.md", "TREND.md", "invoices.md"):
            self.assertTrue(files[name].startswith(report.GENERATED), name)
        self.assertIn("Kumi commit: `aaaaaaaaaaaa`.", files["README.md"])
        self.assertIn("| Invoices | 0.0.1 | 0.8.9 | 5.3.0 | 8.1.4.1 |", files["README.md"])
        self.assertIn("> **Note.** Provisional. Because.", files["README.md"])
        self.assertIn("> **Note.** Provisional. Because.", files["invoices.md"])
        self.assertIn("### Where Kumi is ahead and where it is behind", files["invoices.md"])
        self.assertIn("> **These numbers are provisional.** Because.", block)
        self.assertTrue(block.startswith(report.BEGIN) and block.endswith(report.END))
        self.assertIn('src="bench/compare/results/charts/invoices-overview-light.svg" width="540"', block)
        self.assertIn('src="bench/compare/results/charts/invoices-requests-small-light.svg" width="404"', block)

    def test_memory_after_one_request_to_each_endpoint_is_a_row_of_its_own(self):
        row = "| Memory after one request to each endpoint |"
        # Results from before it was measured: the row is left out, the first one stays.
        files, _ = self.build(fixture.results())
        self.assertIn("| Memory 2 s after start |", files["invoices.md"])
        self.assertNotIn(row, files["invoices.md"])
        # Measured for every implementation: both rows, the new one right under the first.
        doc = fixture.results()
        for impl in doc["apps"]["invoices"]["implementations"].values():
            idle = impl["start"]["idle_memory"]
            impl["start"]["memory_after_requests"] = {**idle, "rss": idle["rss"] + (2 << 20), "hwm": idle["hwm"] + (2 << 20)}
        page = self.build(doc)[0]["invoices.md"]
        lines = page.splitlines()
        first = next(i for i, l in enumerate(lines) if l.startswith("| Memory 2 s after start |"))
        self.assertTrue(lines[first + 1].startswith(row), lines[first + 1])
        # Missing for one implementation (its server did not answer): no row, never a partial one.
        del doc["apps"]["invoices"]["implementations"]["axum"]["start"]["memory_after_requests"]
        self.assertNotIn(row, self.build(doc)[0]["invoices.md"])

    def test_the_latest_run_is_reported_and_earlier_ones_are_listed(self):
        files, _ = self.build(fixture.results("2026-01-01"), fixture.results("2026-02-01", faster=2.0))
        self.assertIn("## 2026-02-01 ·", files["README.md"])
        self.assertIn("- [`2026-01-01.json`](2026-01-01.json)", files["README.md"])
        self.assertIn("200,000", files["invoices.md"])

    def test_suite_aggregate_charts_appear_when_multiple_apps_are_measured(self):
        doc = fixture.results()
        second = json.loads(json.dumps(doc["apps"]["invoices"]))
        second["title"] = "Second app"
        doc["apps"]["second"] = second
        files, block = self.build(doc)
        for key in ("suite-hero", "suite-by-category", "suite-by-framework", "suite-scorecard"):
            for theme in report.THEMES:
                self.assertIn(f"charts/{key}-{theme}.svg", files)
        self.assertIn("## At a glance across all apps", files["README.md"])
        self.assertIn("#### 1. Runtime performance, efficiency & dev loop", block)
        self.assertIn("**All apps combined**", block)
        self.assertIn("charts/suite-hero-light.svg", block)
        self.assertIn("charts/suite-by-category-light.svg", files["README.md"])
        self.assertIn("charts/suite-by-framework-light.svg", files["README.md"])
        self.assertIn("charts/suite-scorecard-light.svg", files["README.md"])
        if "charts/agents-hero-light.svg" in files:
            self.assertIn("charts/agents-hero-dark.svg", files)
            self.assertIn("#### 2. AI agent coding benchmark", block)
            self.assertIn("charts/agents-hero-light.svg", block)

    def test_replace_block(self):
        text = f"before\n{report.BEGIN} old -->\nold\n{report.END}\nafter\n"
        self.assertEqual(report.replace_block(text, "NEW"), "before\nNEW\nafter\n")
        self.assertIsNone(report.replace_block("no markers here", "NEW"))

    def test_write_all_writes_and_cleans_up(self):
        with tempfile.TemporaryDirectory() as tmp:
            results, readme = Path(tmp) / "results", Path(tmp) / "README.md"
            (results / "charts").mkdir(parents=True)
            (results / "2026-01-01-x.json").write_text(json.dumps(fixture.results()))
            (results / "charts" / "stale-light.svg").write_text("<svg/>")
            (results / "gone.md").write_text(report.GENERATED + "\nan app that is no longer measured\n")
            (results / "NOTES.md").write_text("written by hand\n")
            readme.write_text(f"# Project\n\n{report.BEGIN} -->\n{report.END}\n\ntail\n")
            said = []
            report.write_all(results, readme, said.append)
            first = {p.relative_to(results).as_posix(): p.read_text() for p in results.rglob("*") if p.is_file()}
            self.assertNotIn("charts/stale-light.svg", first)
            self.assertNotIn("gone.md", first)
            self.assertEqual(first["NOTES.md"], "written by hand\n")
            self.assertIn("charts/invoices-requests-dark.svg", first)
            self.assertIn("### Against other frameworks", readme.read_text())
            self.assertTrue(readme.read_text().endswith("\n\ntail\n"))
            report.write_all(results, readme, said.append)
            second = {p.relative_to(results).as_posix(): p.read_text() for p in results.rglob("*") if p.is_file()}
            self.assertEqual(first, second)

    def test_committed_results_are_what_the_generator_writes(self):
        """results/ in the repository: every page and chart there is exactly what --render makes from its JSON files."""
        results = fixture.COMPARE / "results"
        docs = report.load_docs(results) if results.exists() else []
        if not docs:
            self.skipTest("no results file in results/")
        files, block = report.build(docs)
        for name, text in files.items():
            self.assertTrue((results / name).exists(), f"results/{name} is missing: run python3 bench/compare/run.py --render")
            self.assertEqual((results / name).read_text(), text, f"results/{name} is not what the generator writes: run python3 bench/compare/run.py --render")
        on_disk = {p.relative_to(results).as_posix() for p in results.glob("charts/*.svg")}
        self.assertEqual(on_disk, {n for n in files if n.endswith(".svg")})
        readme = fixture.COMPARE.parents[1] / "README.md"
        if readme.exists() and report.BEGIN in readme.read_text():
            self.assertIn(block, readme.read_text(), "the block in the project README is not what the generator writes")


if __name__ == "__main__":
    unittest.main()
