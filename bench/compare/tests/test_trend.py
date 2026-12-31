"""The trend page: one line per framework and machine, never two machines on one line."""

import unittest

import fixture
import report


def docs(*made):
    return [report.normalize(d, f"{d['date']}.json") for d in made]


class Trend(unittest.TestCase):
    def test_the_headline_numbers_follow_the_runs_in_time_order(self):
        runs, lines = report.trend_points(docs(fixture.results("2026-02-01", faster=1.5, commit="b" * 40), fixture.results("2026-01-01")), "invoices")
        self.assertEqual([(r["date"], r["sub"]) for r in runs], [("2026-01-01", "aaaaaaa"), ("2026-02-01", "bbbbbbb")])
        ping = next(line for line in lines if "ping" in line["label"])
        self.assertEqual(ping["series"]["kumi"]["values"], [100000.0, 150000.0])
        self.assertEqual(ping["series"]["axum"]["values"], [200000.0, 200000.0])
        self.assertEqual(ping["series"]["kumi"]["texts"], ["100,000", "150,000"])
        labels = [line["label"] for line in lines]
        for expected in ("peak memory under load (all cores)", "start-up time", "size to deploy", "cold build", "edit to check", "edit to tested", "hand-written lines"):
            self.assertIn(expected, labels)
        self.assertEqual(sum(1 for label in labels if label.startswith("requests per second")), 5)

    def test_two_machines_are_refused_on_one_line(self):
        other = dict(fixture.MACHINE, cpu="Another CPU 5", threads=8)
        with self.assertRaises(report.Mixed):
            report.trend_points(docs(fixture.results("2026-01-01"), fixture.results("2026-02-01", machine=other)), "invoices")

    def test_the_same_machine_with_other_settings_is_refused_too(self):
        with self.assertRaises(report.Mixed):
            report.trend_points(docs(fixture.results("2026-01-01"), fixture.results("2026-02-01", server_cpus=(0, 1))), "invoices")

    def test_the_page_has_a_section_per_machine(self):
        other = dict(fixture.MACHINE, cpu="Another CPU 5", threads=8)
        files = report.trend_page(docs(fixture.results("2026-01-01"), fixture.results("2026-02-01", faster=1.5), fixture.results("2026-03-01", machine=other)))
        page = files["TREND.md"]
        self.assertEqual(page.count("\n## "), 2)
        self.assertLess(page.index("## Another CPU 5"), page.index("## Example CPU 9000"))  # the machine of the newest run first
        self.assertIn("One run so far on this machine", page)
        charts_ = [name for name in files if name.endswith(".svg")]
        self.assertTrue(charts_)
        self.assertTrue(all("example-9000-16t" in name for name in charts_))  # one run: no chart for the other machine
        self.assertIn("| Kumi | 100,000 | 150,000 | +50 % |", page)
        self.assertIn("| 2026-02-01 | `aaaaaaaaaaaa` | 0.0.1 | 0.8.9 | 5.3.0 | 8.1.4.1 |", page)

    def test_a_framework_that_joins_later_has_a_gap_not_a_zero(self):
        few = {k: v for k, v in fixture.STACKS.items() if k != "rails"}
        runs, lines = report.trend_points(docs(fixture.results("2026-01-01", stacks=few), fixture.results("2026-02-01")), "invoices")
        ping = next(line for line in lines if "ping" in line["label"])
        self.assertEqual(ping["series"]["rails"]["values"], [None, 12000.0])
        files = report.trend_page(docs(fixture.results("2026-01-01", stacks=few), fixture.results("2026-02-01")))
        self.assertIn("| Rails | – | 12,000 | – |", files["TREND.md"])

    def test_only_the_last_runs_are_shown(self):
        many = docs(*[fixture.results(f"2026-01-{day:02d}") for day in range(1, 16)])
        page = report.trend_page(many)["TREND.md"]
        self.assertIn(f"The last {report.TREND_RUNS} of 15 runs.", page)
        self.assertNotIn("2026-01-03.json", page)
        self.assertIn("2026-01-04.json", page)

    def test_change(self):
        self.assertEqual(report.change([100, None, 150]), "+50 %")
        self.assertEqual(report.change([100, 90]), "-10 %")
        self.assertEqual(report.change([100, 100.2]), "0 %")
        self.assertEqual(report.change([None, 100]), "")


if __name__ == "__main__":
    unittest.main()
