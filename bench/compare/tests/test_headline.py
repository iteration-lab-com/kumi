"""What the comparison says beyond requests per second: the CPU a request costs, the memory of a server of several
processes, the headline table with Kumi against the best other in words, the overview chart and the small charts
of the project README. And that a results file from before any of it still renders."""

import copy
import math
import re
import unittest
import xml.etree.ElementTree as ET

import fixture
import charts
import report

SVG = "{http://www.w3.org/2000/svg}"
MB = 1 << 20


def rep_of(doc, app="invoices"):
    return report.app_report(report.normalize(doc), app)


def build(doc):
    return report.build([report.normalize(doc, f"{doc['date']}.json")])


def table_lines(text):
    return [line for line in text.splitlines() if line.startswith("| ")]


def without_cpu(doc):
    """The results as a harness wrote them before it recorded the server's CPU."""
    for impl in doc["apps"]["invoices"]["implementations"].values():
        for by in impl["load"].values():
            for endpoint in by.values():
                for run in endpoint["runs"]:
                    run.pop("server_cpu_cores", None)
                    run.pop("server_cpu_seconds", None)
    return doc


class Cpu(unittest.TestCase):
    def test_cpu_per_request_is_cpu_seconds_over_requests(self):
        # 2 cores for 10 s is 20 s of CPU; over a million requests that is 20 microseconds each.
        self.assertAlmostEqual(report.cpu_per_request({"server_cpu_cores": 2.0, "seconds": 10.0, "requests": 1_000_000}), 20.0)
        # The CPU seconds themselves, where a run kept them, are taken before the rounded cores.
        self.assertAlmostEqual(report.cpu_per_request({"server_cpu_cores": 2.0, "server_cpu_seconds": 15.0, "seconds": 10.0, "requests": 1_000_000}), 15.0)
        self.assertIsNone(report.cpu_per_request({"seconds": 10.0, "requests": 1_000_000}))
        self.assertIsNone(report.cpu_per_request({"server_cpu_cores": 2.0, "seconds": 10.0, "requests": 0}))
        self.assertEqual((report.fmt_us(19.24), report.fmt_us(948.2), report.fmt_us(3540.9)), ("19.2 µs", "948 µs", "3,541 µs"))

    def test_the_page_has_it_per_endpoint_and_setup_and_the_verdicts_have_it(self):
        rep = rep_of(fixture.eight())
        page = "\n".join(rep["lines"])
        self.assertIn("### CPU per request\n", page)
        self.assertIn("### CPU per request (all cores)\n", page)
        compared = [m for m in rep["metrics"] if m["group"] == "CPU per request"]
        self.assertEqual(len(compared), 5)  # one per endpoint, in the setup that is compared
        self.assertTrue(all(m["label"].endswith("(all cores)") and m["compared"] and not m["higher"] for m in compared))
        ping = compared[0]
        # Kumi: 100,000 requests per second at 15 microseconds each is 1.5 cores, as the fixture says.
        self.assertAlmostEqual(ping["values"]["kumi"], 15.0, places=1)
        self.assertEqual(ping["texts"]["kumi"], "15.0 µs")
        self.assertIn("(66,667 per core)", page)
        listed = [item["label"] for where in ("behind", "level", "ahead") for item in rep["verdicts"][where]]
        self.assertEqual(sum(1 for label in listed if label.startswith("CPU per request")), 5)
        self.assertEqual(rep["verdicts"]["groups"]["CPU per request"], 5)
        self.assertEqual([p["label"] for p in rep["charts"]["cpu"]["panels"]], ["GET /ping", "GET /invoice_json", "GET /invoice_html", "GET /list", "GET /add_line"])
        self.assertEqual(rep["charts"]["cpu"]["unit"], "µs")

    def test_the_main_endpoint_is_the_row_of_the_headline_table_and_of_the_trend(self):
        rep = rep_of(fixture.eight())
        rows = [m for m in rep["metrics"] if m["group"] == "CPU per request" and m.get("row") is not None]
        self.assertEqual([m["label"] for m in rows], ["CPU per request, 2. GET /invoice_json (all cores)"])  # the first endpoint that is not the ping
        self.assertTrue(rows[0]["headline"])
        app = {"endpoints": [["ping", "x"], ["list", "y"], ["article", "z"]]}
        self.assertEqual(report.main_endpoint(None, app), "list")
        named = type("Module", (), {"MAIN_ENDPOINT": "article"})
        self.assertEqual(report.main_endpoint(named, app), "article")
        self.assertEqual(report.main_endpoint(type("Module", (), {"MAIN_ENDPOINT": "gone"}), app), "list")
        self.assertIsNone(report.main_endpoint(None, {"endpoints": []}))

    def test_a_file_without_the_servers_cpu_has_no_such_table_row_or_chart(self):
        for doc in (without_cpu(fixture.results()), fixture.first_format(without_cpu(fixture.results()))):
            rep = rep_of(doc)
            page = "\n".join(rep["lines"])
            self.assertNotIn("CPU per request", page)
            self.assertNotIn("CPU the server used", page)
            self.assertNotIn("cpu", rep["charts"])
            self.assertFalse([m for m in rep["metrics"] if m["group"] == "CPU per request"])
            self.assertNotIn("CPU per request", " ".join(r["metric"]["short"] for r in rep["rows"]))
            self.assertIn("requests per second", rep["verdicts"]["groups"])
        files, block = build(without_cpu(fixture.results()))
        self.assertNotIn("charts/invoices-cpu-light.svg", files)
        self.assertNotIn("invoices-cpu", block)

    def test_one_run_without_it_does_not_take_the_others_with_it(self):
        doc = fixture.results()
        runs = doc["apps"]["invoices"]["implementations"]["axum"]["load"]["default"]["ping"]["runs"]
        del runs[0]["server_cpu_cores"]
        rep = rep_of(doc)
        ping = next(m for m in rep["metrics"] if m["label"].startswith("CPU per request") and "ping" in m["label"])
        self.assertAlmostEqual(ping["values"]["axum"], 4.0 * 20.0 / 1000 * 1e6)  # the median of the two runs that have it


class FailedResponses(unittest.TestCase):
    def failing(self, failed=3, stack="rails", setup="all cores", endpoint="list"):
        doc = fixture.results()
        doc["apps"]["invoices"]["implementations"][stack]["load"][setup][endpoint]["runs"][0]["failed_responses"] = failed
        return doc

    def test_the_harness_and_the_report_name_one_limit(self):
        import run

        self.assertEqual(run.FAILED_RESPONSES_ALLOWED, report.FAILED_RESPONSES_ALLOWED)
        self.assertIn("more than one in 1,000 fails", report.FAILED_RULE)

    def test_requests_per_second_are_of_the_responses_that_were_answered_rightly(self):
        runs = [
            {"requests_per_second": 1000.0, "requests": 20000, "seconds": 20.0, "failed_responses": 20},
            {"requests_per_second": 990.0, "requests": 19800, "seconds": 20.0, "failed_responses": 0},
            {"requests_per_second": 980.0, "requests": 19600, "seconds": 20.0},  # a run from before failures were counted
        ]
        node = {"load": {"default": {"list": {"requests_per_second": 990.0, "latency_ms": {}, "runs": runs}}}}
        report.count_answered(node)
        self.assertEqual([r["requests_per_second"] for r in runs], [999.0, 990.0, 980.0])
        self.assertEqual(runs[0]["requests_per_second_sent"], 1000.0)
        self.assertNotIn("requests_per_second_sent", runs[1])
        self.assertEqual(node["load"]["default"]["list"]["requests_per_second"], 990.0)
        report.count_answered(node)  # a second pass takes nothing off again
        self.assertEqual(runs[0]["requests_per_second"], 999.0)
        # The median is taken again from the corrected runs.
        two = {"requests_per_second": 1500.0, "runs": [{"requests_per_second": 2000.0, "requests": 1000, "failed_responses": 1}, {"requests_per_second": 1000.0, "requests": 1000}]}
        report.count_answered(two)
        self.assertEqual(two["requests_per_second"], 1499.0)
        # An app's own load runs, wherever it keeps them, are of the same shape and treated the same.
        own = {"content": {"uncached": {"article": {"requests_per_second": 500.0, "runs": [{"requests_per_second": 500.0, "requests": 1000, "failed_responses": 1}]}}}}
        report.count_answered(own)
        self.assertEqual(own["content"]["uncached"]["article"]["requests_per_second"], 499.5)
        # The CPU a request costs is per rightly answered request too.
        self.assertAlmostEqual(report.cpu_per_request({"server_cpu_cores": 1.0, "seconds": 10.0, "requests": 1000, "failed_responses": 500}), 20000.0)
        self.assertIsNone(report.cpu_per_request({"server_cpu_cores": 1.0, "seconds": 10.0, "requests": 10, "failed_responses": 10}))

    def test_failing_fast_makes_no_framework_look_faster(self):
        doc = fixture.results()
        impls = doc["apps"]["invoices"]["implementations"]
        # axum and Kumi answer the same number rightly; axum also fails one response in two thousand, fast.
        for run_ in impls["axum"]["load"]["default"]["ping"]["runs"]:
            mine = impls["kumi"]["load"]["default"]["ping"]["runs"][impls["axum"]["load"]["default"]["ping"]["runs"].index(run_)]
            run_.update(requests=2001, failed_responses=1, requests_per_second=round(mine["requests_per_second"] * 2001 / 2000, 1))
            mine["requests"] = 2000
        impls["axum"]["load"]["default"]["ping"]["requests_per_second"] = impls["axum"]["load"]["default"]["ping"]["runs"][1]["requests_per_second"]
        rep = rep_of(doc)
        ping = next(m for m in rep["metrics"] if m["label"].startswith("requests per second") and "ping" in m["label"])
        self.assertAlmostEqual(ping["values"]["axum"], ping["values"]["kumi"], delta=0.11)
        self.assertEqual(ping["flags"], {"axum": "3 of 6,003 responses failed, in 3 of 3 runs"})

    def test_the_figure_is_marked_and_the_count_is_said_on_the_page_in_the_headline_table_and_in_the_method(self):
        files, block = build(self.failing())
        said = "3 of 3,000 responses failed, in 1 of 3 runs"
        page = files["invoices.md"]
        row = next(line for line in table_lines(page) if line.startswith("| 4. `GET /list` |") and "–" in line and "(" in line and "†" in line)
        self.assertTrue(row.rstrip().endswith("† |"), row)  # Rails, the last column of the all-cores table
        self.assertEqual(row.count("†"), 1)
        self.assertIn(f"† In these runs responses failed: Rails, 4. `GET /list`: {said}. A response failed when it was not a 2xx or the connection broke.", page)
        for text in (block, files["README.md"], page):
            head = next(line for line in table_lines(text) if line.startswith("| `GET /list`<br><sub>requests per second, p50"))
            self.assertEqual(head.count("†"), 1)
            self.assertRegex(head, r"\| [\d,]+ †<br><sub>[^|]+</sub> \| [^|]+\|$")  # next to Rails' figure, the last framework column
            self.assertIn(f"† In these runs responses failed: Rails, `GET /list`: {said}.", text)
            self.assertIn("the harness refuses a run in which more than one in 1,000 fails", text)
        self.assertIn("- **Failed responses.** A response that is not a 2xx, or a connection that breaks, is a failed response. A load run in which more than one response in a thousand fails is refused", files["README.md"])
        self.assertIn("- Responses that failed (not 2xx, or a socket error) in the load runs that count: 3 of", files["README.md"])
        chart = rep_of(self.failing())["charts"]["requests"]
        rails = next(r for r in chart["panels"][3]["rows"] if r["id"] == "rails")
        self.assertEqual(rails["note"], "3 failed")
        # Only in the default start: marked in that table, and the headline table, which is of the all-cores runs, has no mark.
        files, block = build(self.failing(setup="default"))
        self.assertNotIn("†", block)
        self.assertEqual(sum(line.count("†") for line in table_lines(files["invoices.md"])), 1)

    def test_a_file_without_the_count_or_without_a_failure_has_no_mark(self):
        zero = fixture.results()
        for impl in zero["apps"]["invoices"]["implementations"].values():
            for by in impl["load"].values():
                for endpoint in by.values():
                    for run_ in endpoint["runs"]:
                        run_["failed_responses"] = 0
        for doc in (fixture.results(), zero, fixture.first_format(fixture.results())):
            files, block = report.build([report.normalize(doc, "x.json")])
            self.assertNotIn("†", block)
            self.assertNotIn("†", files["invoices.md"])
            self.assertNotIn("In these runs responses failed", files["README.md"])
        self.assertIn("in the load runs that count: 0 of", build(zero)[0]["README.md"])
        self.assertNotIn("Responses that failed (not 2xx", build(fixture.results())[0]["README.md"])  # never counted: nothing is claimed
        plain, counted = rep_of(fixture.results()), rep_of(zero)
        self.assertEqual([m["values"] for m in plain["metrics"]], [m["values"] for m in counted["metrics"]])


class Memory(unittest.TestCase):
    def test_one_process_is_its_resident_set_and_several_count_shared_pages_once(self):
        one = {"processes": 1, "rss": 30 * MB, "pss": 20 * MB, "hwm": 40 * MB}
        self.assertEqual((report.memory_mb(one), report.memory_mb(one, peak=True)), (30.0, 40.0))
        five = {"processes": 5, "rss": 400 * MB, "pss": 180 * MB, "hwm": 410 * MB}
        self.assertEqual((report.memory_mb(five), report.memory_mb(five, peak=True)), (180.0, 180.0))
        self.assertEqual(report.memory_text(five, peak=True), "180.0 MB in 5 processes (their resident sets add up to 400.0 MB)")
        self.assertEqual(report.memory_text(one), "30.0 MB")
        # A file from before the proportional set size was kept: the sum of the resident sets is all there is, and it is said to be several processes.
        old = {"processes": 5, "rss": 400 * MB, "hwm": 410 * MB}
        self.assertEqual((report.memory_mb(old, peak=True), report.memory_text(old, peak=True)), (400.0, "400.0 MB in 5 processes"))

    def test_all_three_looks_are_rows_and_verdicts_and_the_peak_is_there_per_setup(self):
        rep = rep_of(fixture.eight())
        page = "\n".join(rep["lines"])
        memory = [m["label"] for m in rep["metrics"] if m["group"] == "memory"]
        self.assertEqual(memory, ["memory after start", "memory after one request to each endpoint", "peak memory under load", "peak memory under load (all cores)"])
        listed = [item["label"] for where in ("behind", "level", "ahead") for item in rep["verdicts"][where]]
        for label in memory:
            self.assertIn(label, listed)
        rows = {line.split("|")[1].strip(): line for line in table_lines(page)}
        # Express: one process of 154 MB by default; with all cores five processes whose resident sets add up to 770 MB and share all but 308 MB.
        self.assertIn("| 154.0 MB |", rows["Peak memory under load"])
        self.assertIn("308.0 MB in 5 processes (their resident sets add up to 770.0 MB)", rows["Peak memory under load (all cores)"])
        peak = next(m for m in rep["metrics"] if m["label"] == "peak memory under load (all cores)")
        self.assertEqual((peak["values"]["express"], peak["values"]["kumi"]), (308.0, 12.0))
        self.assertEqual([p["label"] for p in rep["charts"]["memory"]["panels"]], ["2 s after start", "After one request to each endpoint", "At the peak under load (all cores)"])
        express = next(r for r in rep["charts"]["memory"]["panels"][2]["rows"] if r["id"] == "express")
        self.assertEqual((express["text"], express["note"]), ("308.0 MB", "5 processes"))


class Words(unittest.TestCase):
    def test_a_ratio_in_one_or_two_significant_digits(self):
        got = [report.fmt_times(x) for x in (1.14, 1.24, 2.94, 9.94, 9.96, 65.4, 99.6, 175.0, 1707.0)]
        self.assertEqual(got, ["1.1×", "1.2×", "2.9×", "9.9×", "10×", "65×", "100×", "180×", "1,700×"])

    def test_how_a_ratio_is_said_follows_the_measure(self):
        self.assertEqual(report.default_words("jobs per second, end to end", "jobs/s", True), ("more jobs", "fewer jobs"))
        self.assertEqual(report.default_words("requests per second", "req/s", True), ("more requests", "fewer requests"))
        self.assertEqual(report.default_words("start to the first page", "ms", False), ("faster", "slower"))
        self.assertEqual(report.default_words("memory with 1,000 pages open", "MB", False), ("less memory", "more memory"))
        self.assertEqual(report.default_words("size to deploy", "MB", False), ("smaller", "larger"))
        self.assertEqual(report.default_words("CPU with 1,000 pages open", "cores", False), ("less CPU", "more CPU"))
        self.assertEqual(report.default_words("hand-written lines", "lines", False), ("fewer", "more"))


class HeadlineTable(unittest.TestCase):
    def test_a_row_per_measure_in_one_order_and_the_best_is_bold(self):
        doc = report.normalize(fixture.results())
        rep = report.app_report(doc, "invoices")
        impls = doc["apps"]["invoices"]["implementations"]
        shorts = [r["metric"]["short"] for r in rep["rows"]]
        self.assertEqual(shorts[:5], ["Start-up to the first answer", "Memory after start", "Peak memory under load", "Size to deploy", "CPU per request, `GET /invoice_json`"])
        self.assertEqual(shorts[5:10], ["`GET /ping`", "`GET /invoice_json`", "`GET /invoice_html`", "`GET /list`", "`GET /add_line`"])
        self.assertEqual(shorts[10:], ["Edit one constant, then check", "Edit one constant, then all tests pass"])
        groups = report.table_groups(rep["rows"], impls)
        self.assertEqual(groups, [["kumi", "axum", "express", "rails"]])  # four frameworks: one table
        lines = report.headline_table(rep["rows"], impls, groups[0]).splitlines()
        self.assertEqual(lines[0], "| Measure | Kumi | axum | Express (Node) | Rails | Kumi against the best other |")
        self.assertEqual({line.count("|") for line in lines}, {7})
        nb = " "
        self.assertEqual(lines[2], f"| Start-up to the first answer | 9.0{nb}ms | **5.0{nb}ms** | 125{nb}ms | 900{nb}ms | 1.8× slower<br><sub>than{nb}axum</sub> |")
        self.assertIn(f"| **3.0{nb}MB** | 3.2{nb}MB |", lines[5])
        self.assertTrue(lines[5].endswith(f"| level<br><sub>with{nb}axum</sub> |"))
        # An endpoint: requests per second, and under it the p50 and p99 latency of the same runs.
        self.assertTrue(lines[7].startswith(f"| `GET /ping`<br><sub>requests per second, p50 / p99 latency in ms</sub> | 100,000<br><sub>1.00{nb}/{nb}0.64</sub> | **200,000**<br><sub>1.00{nb}/{nb}0.32</sub> |"), lines[7])
        self.assertTrue(lines[7].endswith(f"| 2.0× fewer requests<br><sub>than{nb}axum</sub> |"))
        self.assertTrue(lines[-1].endswith(f"| 1.9× faster<br><sub>than{nb}Express{nb}(Node)</sub> |"))

    def test_the_last_column_is_the_verdict_of_that_measure_whichever_way_it_falls(self):
        rep = rep_of(fixture.results())
        where = {item["label"]: key for key in ("behind", "level", "ahead") for item in rep["verdicts"][key]}
        seen = set()
        for r in rep["rows"]:
            self.assertEqual(r["vs"]["where"], where[r["metric"]["label"]], r["metric"]["label"])
            self.assertEqual(r["words"] == "level", r["vs"]["where"] == "level")
            seen.add(r["vs"]["where"])
        self.assertEqual(seen, {"behind", "level", "ahead"})  # a row where Kumi is behind is a row like any other
        behind = [r for r in rep["rows"] if r["vs"]["where"] == "behind"]
        self.assertTrue(all(r["words"].endswith(r["metric"]["words"][1]) for r in behind))

    def test_what_has_no_row_is_counted_and_named_where_kumi_is_behind(self):
        rep = rep_of(fixture.results())
        text = report.beyond_table(rep["verdicts"], rep["rows"])
        compared = sum(1 for m in rep["metrics"] if m["compared"])
        v = rep["verdicts"]
        self.assertTrue(text.startswith(f"Over all {compared} measures that are compared, Kumi is behind on {len(v['behind'])}, level on {len(v['level'])} and ahead on {len(v['ahead'])}."))
        self.assertIn("Behind on measures that are not in the table: p99 latency (2.0×); build (45×).", text)  # the cold build: 50 s against 1.1 s
        files, block = build(fixture.results())
        for page in (block, files["README.md"]):
            self.assertIn(text, page)

    def test_eight_frameworks_are_two_tables_with_the_same_rows_each_against_the_best_of_its_own(self):
        doc = report.normalize(fixture.eight())
        rep = report.app_report(doc, "invoices")
        impls = doc["apps"]["invoices"]["implementations"]
        first, second = report.table_groups(rep["rows"], impls)
        self.assertEqual((first[0], second[0]), ("kumi", "kumi"))
        self.assertEqual(len(first), 1 + report.TABLE_OTHERS)
        self.assertEqual(sorted(first[1:] + second[1:]), sorted(i for i in impls if i != "kumi"))
        # The ones that are the best other on a row are in the first table, with the two closest to them.
        self.assertEqual(first, ["kumi", "axum", "express", "hono", "laravel-rust"])
        self.assertEqual(second, ["kumi", "laravel", "nextjs", "rails"])
        files, block = build(fixture.eight())
        for page in (block, files["README.md"]):
            lines = table_lines(page)
            heads = [line for line in lines if line.startswith("| Measure |")]
            self.assertEqual(len(heads), 2)
            self.assertEqual([h.count("|") for h in heads], [8, 7])  # label, Kumi, four or three others, the last column
            for name in ("Kumi", "axum", "Express (Node)", "Hono (Bun)", "Laravel for Rust"):
                self.assertIn(f"| {name} |", heads[0])
            for name in ("Kumi", "Laravel (PHP)", "Next.js (Node)", "Rails"):
                self.assertIn(f"| {name} |", heads[1])
            # Both tables are open: no framework is behind a fold, in the README or on the results page.
            self.assertNotIn("<details><summary>The same rows", page)
            self.assertEqual(page.count("<details>"), page.count("<details><summary>Versions"))
            self.assertIn("**The figures.** 8 frameworks do not fit one table: the first has Kumi and the 4 others that do best on these rows, the second Kumi and Laravel (PHP), Next.js (Node) and Rails.\n", page)
            self.assertTrue(all(h.endswith("| Kumi against the best of these |") for h in heads))
            a, b = [[line for line in lines if line.startswith(f"| {start}")] for start in ("Start-up to the first answer |", "`GET /ping`<br><sub>requests per second, p50")]
            self.assertEqual((len(a), len(b)), (2, 2))
            # The last column of each table is against the best framework in that table: 9 ms against axum's 5 and against Laravel's 300.
            nb = "\u00a0"
            self.assertTrue(a[0].endswith(f"| 1.8× slower<br><sub>than{nb}axum</sub> |"), a[0])
            self.assertTrue(a[1].endswith(f"| 33× faster<br><sub>than{nb}Laravel{nb}(PHP)</sub> |"), a[1])
            self.assertTrue(b[1].endswith(f"| 3.7× more requests<br><sub>than{nb}Next.js{nb}(Node)</sub> |"), b[1])
            # The best of the whole run is bold in the table that has it, and only there.
            self.assertIn("**540,000**", b[0])
            self.assertNotIn("**", b[1].split("|", 2)[2])
            self.assertIn("The best of each row is bold, over both tables. The last column compares Kumi with the best other framework of its table on that row", page)
        # The app's own page has both tables open.
        self.assertEqual(len([line for line in table_lines(files["invoices.md"]) if line.startswith("| Measure |")]), 2)

    def test_five_frameworks_are_one_table(self):
        five = {k: v for k, v in fixture.EIGHT.items() if k in ("kumi", "axum", "express", "hono", "rails")}
        files, block = build(fixture.results(stacks=five))
        self.assertEqual(len([line for line in table_lines(block) if line.startswith("| Measure |")]), 1)
        self.assertNotIn("do not fit one table", block)
        self.assertIn("| Kumi against the best other |", block)  # one table: its frameworks are the run's
        self.assertNotIn("the best of these", block)

    def test_without_kumi_there_is_a_table_and_nothing_is_compared(self):
        others = {k: v for k, v in fixture.STACKS.items() if k != "kumi"}
        doc = report.normalize(fixture.results(stacks=others))
        rep = report.app_report(doc, "invoices")
        self.assertIsNone(rep["overview"])
        self.assertIsNone(rep["verdicts"])
        table = report.headline_table(rep["rows"], doc["apps"]["invoices"]["implementations"], ["axum", "express", "rails"])
        self.assertEqual(table.splitlines()[0], "| Measure | axum | Express (Node) | Rails |")
        files, block = build(fixture.results(stacks=others))
        self.assertNotIn("invoices-overview", block)

    def test_an_apps_own_headline_numbers_are_rows_without_being_told(self):
        doc = report.normalize(fixture.results())
        calls = []

        class Module:
            TITLE = "Invoices"

            @staticmethod
            def report(app, ids, metric, chart):
                metric("jobs per second, end to end", [10.0, 20.0, 5.0, 1.0], True, "jobs per second", ["10", "20", "5", "1"], headline=True, unit="jobs/s")
                metric("CPU with 1,000 pages open and nothing changing", [0.01, 0.02, 0.5, 0.4], False, "CPU with pages open", ["0.010 cores", "0.020 cores", "0.500 cores", "0.400 cores"], unit="cores")
                metric("a detail", [1.0, 2.0, 3.0, 4.0], False, "details", ["1", "2", "3", "4"], unit="ms")
                calls.append(ids)
                return []

        report._modules["invoices"], kept = Module, report._modules.get("invoices")
        try:
            rep = report.app_report(doc, "invoices")
        finally:
            report._modules["invoices"] = kept
        self.assertEqual(len(calls), 1)
        rows = {r["metric"]["short"]: r["words"] for r in rep["rows"]}
        self.assertEqual(rows["Jobs per second, end to end"], "2.0× fewer jobs")
        self.assertEqual(rows["CPU with 1,000 pages open and nothing changing"], "2.0× less CPU")
        self.assertNotIn("A detail", rows)
        shorts = list(rows)
        self.assertLess(shorts.index("Jobs per second, end to end"), shorts.index("Edit one constant, then check"))


class Matrix(unittest.TestCase):
    """Kumi against each framework: a ratio per cell, by the rule of the report, short enough for seven columns."""

    def rows_of(self, doc):
        doc = report.normalize(doc)
        rep = report.app_report(doc, "invoices")
        impls = doc["apps"]["invoices"]["implementations"]
        return rep, impls, report.matrix_table(rep["rows"], impls).splitlines()

    def test_one_figure_against_another_by_the_one_rule(self):
        self.assertEqual(report.compare(200.0, 100.0, True), {"where": "ahead", "times": 2.0})
        self.assertEqual(report.compare(100.0, 200.0, True), {"where": "behind", "times": 2.0})
        self.assertEqual(report.compare(100.0, 200.0, False), {"where": "ahead", "times": 2.0})
        self.assertEqual(report.compare(105.0, 100.0, True)["where"], "level")
        self.assertEqual(report.compare(100.0, 109.0, False)["where"], "level")
        self.assertEqual(report.compare(100.0, 111.0, True)["where"], "behind")
        self.assertIsNone(report.compare(None, 100.0, True))
        self.assertIsNone(report.compare(100.0, None, True))
        # Against the best of all, and against the best of some: the frameworks of one table.
        metric = {"values": {"kumi": 100.0, "axum": 300.0, "rails": 10.0, "hono": None}, "higher": True}
        self.assertEqual(report.against(metric), {"where": "behind", "times": 3.0, "rival": "axum"})
        self.assertEqual(report.against(metric, ["kumi", "rails", "hono"]), {"where": "ahead", "times": 10.0, "rival": "rails"})
        self.assertIsNone(report.against(metric, ["kumi", "hono"]))

    def test_ahead_is_the_ratio_in_bold_behind_is_said_and_level_is_level(self):
        rep, impls, lines = self.rows_of(fixture.results())
        self.assertEqual(lines[0], "| Kumi against | axum | Express<br>(Node) | Rails |")
        self.assertEqual(len(lines), 2 + len(rep["rows"]))
        self.assertEqual({line.count("|") for line in lines}, {5})
        # Start-up: 9 ms against 5, 125 and 900. Behind is the ratio with the word under it, never left out.
        self.assertEqual(lines[2], "| Start-up to the first answer<br><sub>faster is better</sub> | 1.8×<br><sub>behind</sub> | **14×** | **100×** |")
        # Size to deploy: 3.0 MB against 3.2 MB is level, by the 10 % of every other comparison.
        self.assertEqual(lines[5], "| Size to deploy<br><sub>smaller is better</sub> | level | **57×** | **43×** |")
        self.assertEqual(lines[3].split(" | ")[0], "| Memory after start<br><sub>less is better</sub>")
        # Requests per second: which way is good is said once, in the head of the row.
        self.assertEqual(lines[7], "| `GET /ping`<br><sub>requests per second, more is better</sub> | 2.0×<br><sub>behind</sub> | 1.5×<br><sub>behind</sub> | **8.3×** |")
        self.assertTrue(lines[-1].startswith("| Edit one constant, then all tests pass<br><sub>faster is better</sub> | **2.0×** |"))
        # Every cell agrees with `compare`, and the column against the best other is the worst of its row.
        for r, line in zip(rep["rows"], lines[2:]):
            cells = [c.strip() for c in line.strip("|").split(" | ")][1:]
            for i, cell in zip(("axum", "express", "rails"), cells):
                vs = report.compare(r["metric"]["values"]["kumi"], r["metric"]["values"][i], r["metric"]["higher"])
                self.assertEqual("behind" in cell, vs["where"] == "behind")
                self.assertEqual(cell.startswith("**"), vs["where"] == "ahead")
                self.assertEqual(cell == "level", vs["where"] == "level")

    def test_a_measured_zero_is_said_in_a_word_where_less_is_better(self):
        self.assertEqual(report.zero_cell(0, 1.7, False), "**ahead**<br><sub>at zero</sub>")
        self.assertEqual(report.zero_cell(14.0, 0, False), "behind<br><sub>the other at zero</sub>")
        self.assertEqual(report.zero_cell(0, 0.0, False), "level")
        self.assertEqual(report.zero_cell(None, 1.7, False), "–")
        self.assertEqual(report.zero_cell(0, None, False), "–")
        self.assertEqual(report.zero_cell(0, 5, True), "–")

    def test_a_missing_value_is_a_dash(self):
        doc = fixture.results()
        impls = doc["apps"]["invoices"]["implementations"]
        del impls["rails"]["load"]["all cores"]["list"]  # an endpoint one framework was not measured on
        del impls["rails"]["load"]["default"]["list"]
        rep, _, lines = self.rows_of(doc)
        row = next(line for line in lines if line.startswith("| `GET /list`"))
        self.assertTrue(row.endswith("| – |"), row)
        self.assertEqual(row.count("–"), 1)
        self.assertEqual(row.count("|"), 5)

    def test_seven_columns_with_short_heads_and_short_cells(self):
        rep, impls, lines = self.rows_of(fixture.eight())
        self.assertEqual(lines[0], "| Kumi against | axum | Express<br>(Node) | Hono<br>(Bun) | Laravel<br>(PHP) | Laravel<br>for Rust | Next.js<br>(Node) | Rails |")
        for line in lines[2:]:
            cells = [c.strip() for c in line.strip("|").split(" | ")][1:]
            self.assertEqual(len(cells), 7)
            for cell in cells:
                self.assertRegex(cell, r"^(\*\*[\d.,]+×\*\*|[\d.,]+×<br><sub>behind</sub>|level|–)$")
        files, block = build(fixture.eight())
        for page in (block, files["README.md"], files["invoices.md"]):
            self.assertIn("**Kumi against each framework.** How many times better Kumi is than each framework on each measure, in bold; where it says behind, how many times worse.", page)
            order = [page.index(x) for x in ("invoices-overview-light.svg", "invoices-each-light.svg", "| Kumi against |", "| Measure |")]
            self.assertEqual(order, sorted(order))

    def test_older_files_and_runs_without_a_matrix(self):
        # A file of the first format, and one from before the CPU and the failed responses were kept: a matrix all the same.
        for doc in (fixture.first_format(fixture.results()), without_cpu(fixture.results())):
            shaped = report.normalize(doc, "old.json")
            rep = report.app_report(shaped, "invoices")
            lines = report.matrix_table(rep["rows"], shaped["apps"]["invoices"]["implementations"]).splitlines()
            self.assertEqual(lines[0], "| Kumi against | axum | Express<br>(Node) | Rails |")
            self.assertEqual(len(lines), 2 + len(rep["rows"]))
            self.assertIn("| Kumi against |", report.build([shaped])[1])
        # One other framework: the last column of the table says it all. No Kumi: nothing to set against anything.
        for stacks in ({k: fixture.STACKS[k] for k in ("kumi", "axum")}, {k: v for k, v in fixture.STACKS.items() if k != "kumi"}):
            doc = report.normalize(fixture.results(stacks=stacks))
            rep = report.app_report(doc, "invoices")
            self.assertIsNone(report.matrix_table(rep["rows"], doc["apps"]["invoices"]["implementations"]))
            self.assertIsNone(rep["each"])
            files, block = build(fixture.results(stacks=stacks))
            self.assertNotIn("Kumi against each framework", block)
            self.assertNotIn("invoices-each", block)

    def test_the_chart_against_each_framework_has_the_telling_rows_and_agrees_with_the_matrix(self):
        rep, impls, lines = self.rows_of(fixture.eight())
        spec = rep["each"]
        self.assertEqual(spec["kind"], "versus")
        self.assertIn("log scale", spec["title"])
        groups = list(dict.fromkeys(r["group"] for r in spec["rows"]))
        self.assertEqual(groups, ["Start-up to the first answer", "Peak memory under load", "CPU per request, GET /invoice_json", "GET /invoice_json, req/s"])
        self.assertEqual(len(spec["rows"]), 4 * 7)
        self.assertEqual([r["label"] for r in spec["rows"][:7]], ["axum", "Express (Node)", "Hono (Bun)", "Laravel (PHP)", "Laravel for Rust", "Next.js (Node)", "Rails"])
        first = spec["rows"][0]
        self.assertEqual((first["where"], first["text"]), ("behind", "1.8× slower"))
        for theme in report.THEMES:
            svg = charts.render(spec, theme)
            self.assertEqual(svg, charts.render(copy.deepcopy(spec), theme))
            root = ET.fromstring(svg)
            texts = [t.text for t in root.iter(SVG + "text")]
            for group in groups:
                self.assertEqual(texts.count(group), 1)  # the name of a measure once, above its frameworks
            self.assertEqual(texts.count("Rails"), 4)
            ahead, behind = charts.colour(charts.FIXED_SLOTS["kumi"], theme), charts.OTHER[theme]
            self.assertEqual(svg.count(f'<path d="M') , sum(1 for r in spec["rows"] if r["where"] != "level"))
            self.assertEqual(len(re.findall(rf'<path [^>]*fill="{ahead}"', svg)), sum(1 for r in spec["rows"] if r["where"] == "ahead"))
            self.assertEqual(len(re.findall(rf'<path [^>]*fill="{behind}"', svg)), sum(1 for r in spec["rows"] if r["where"] == "behind"))


class Overview(unittest.TestCase):
    def test_it_draws_the_last_column_of_the_table(self):
        rep = rep_of(fixture.eight())
        spec = rep["overview"]
        self.assertEqual(spec["kind"], "versus")
        self.assertIn("log scale", spec["title"])
        self.assertEqual([(r["where"], r["text"]) for r in spec["rows"]], [(r["vs"]["where"], r["words"]) for r in rep["rows"]])
        self.assertIn("GET /ping, req/s", [r["label"] for r in spec["rows"]])
        for theme in report.THEMES:
            svg = charts.render(spec, theme)
            self.assertEqual(svg, charts.render(copy.deepcopy(spec), theme))
            root = ET.fromstring(svg)
            self.assertEqual(root.get("width"), str(charts.WIDTH))
            texts = [t.text for t in root.iter(SVG + "text")]
            for row in spec["rows"]:
                self.assertIn(row["label"], texts)
                self.assertIn(row["text"], texts)
            ahead, behind = charts.colour(charts.FIXED_SLOTS["kumi"], theme), charts.OTHER[theme]
            self.assertEqual(svg.count(f'fill="{ahead}"'), sum(1 for r in spec["rows"] if r["where"] == "ahead"))
            self.assertEqual(svg.count(f'fill="{behind}"'), sum(1 for r in spec["rows"] if r["where"] == "behind"))
            self.assertEqual(svg.count("<circle"), sum(1 for r in spec["rows"] if r["where"] == "level"))
            fills = set(re.findall(r'<text [^>]*fill="(#[0-9a-f]{6})"', svg))
            self.assertLessEqual(fills, {charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]})

    def test_equal_lengths_are_equal_ratios_on_both_sides(self):
        rows = [
            {"label": "a", "where": "ahead", "times": 2.0, "text": "2.0× faster"},
            {"label": "b", "where": "ahead", "times": 4.0, "text": "4.0× faster"},
            {"label": "c", "where": "behind", "times": 4.0, "text": "4.0× slower"},
            {"label": "d", "where": "behind", "times": 16.0, "text": "16× slower"},
            {"label": "e", "where": "level", "times": 1.05, "text": "level"},
        ]
        svg = charts.render({"kind": "versus", "title": "T (log scale)", "subtitle": "S.", "caption": "C", "rows": rows}, "light")
        paths = re.findall(r'<path d="M([\d.]+),[\d.]+H([\d.]+)A([\d.]+),', svg)
        lengths = [abs(float(x1) - float(x0)) + float(r) for x0, x1, r in paths]
        self.assertEqual(len(lengths), 4)
        self.assertAlmostEqual(lengths[1] / lengths[0], 2.0, places=1)  # 4× is twice as long as 2×
        self.assertAlmostEqual(lengths[2] / lengths[1], 1.0, places=1)  # 4× behind is as long as 4× ahead
        self.assertAlmostEqual(lengths[3] / lengths[2], 2.0, places=1)
        self.assertEqual(len({x0 for x0, _, _ in paths}), 1)  # every bar starts at 1×
        centre = float(paths[0][0])
        self.assertTrue(all(float(x1) > centre for _, x1, _ in paths[:2]) and all(float(x1) < centre for _, x1, _ in paths[2:]))
        for tick in ("2×", "10×", "1×"):
            self.assertIn(f">{tick}</text>", svg)

    def test_only_behind_or_only_ahead_is_drawn_too(self):
        for where in ("ahead", "behind", "level"):
            rows = [{"label": "a measure", "where": where, "times": 3.0 if where != "level" else 1.0, "text": "level" if where == "level" else "3.0× x"}]
            ET.fromstring(charts.render({"kind": "versus", "title": "T", "subtitle": "S.", "caption": "", "rows": rows}, "dark"))


class SmallCharts(unittest.TestCase):
    def test_the_readme_has_the_overview_the_tables_and_small_charts_side_by_side(self):
        files, block = build(fixture.eight())
        order = [block.index(x) for x in ("invoices-overview-light.svg", "| Measure |", "<p>\n<picture>", "invoices-requests-small-light.svg", "invoices-cpu-small-light.svg")]
        self.assertEqual(order, sorted(order))
        paragraph = block[block.index("<p>\n<picture>") : block.index("</p>")]
        self.assertEqual(re.findall(r'src="[^"]+/invoices-(\w+)-small-light.svg" width="(\d+)" align="top"', paragraph), [("requests", "404"), ("cpu", "404"), ("edit", "404"), ("memory", "404")])
        self.assertNotIn("\n\n", paragraph)  # one paragraph: they stand side by side where the page is wide enough, and wrap where it is not
        self.assertLessEqual(2 * charts.HALF + 8, 830)  # two of them in the width of a README on GitHub
        for key in ("requests", "cpu", "edit", "memory"):
            for theme in report.THEMES:
                self.assertIn(f"charts/invoices-{key}-small-{theme}.svg", files)

    def test_a_small_chart_is_the_same_chart_with_every_number(self):
        rep = rep_of(fixture.eight())
        for key in ("requests", "cpu", "memory", "edit"):
            full = rep["charts"][key]
            small = charts.compact(full)
            for theme in report.THEMES:
                svg = charts.render(small, theme)
                root = ET.fromstring(svg)
                self.assertEqual(root.get("width"), str(charts.HALF))
                texts = [t.text for t in root.iter(SVG + "text")]
                for panel in full["panels"]:
                    for row in panel["rows"]:
                        self.assertIn(row["text"], texts, f"{key}: {row['text']}")
                self.assertNotIn("beyond this scale", svg)
                self.assertFalse(any("Example CPU 9000" in t for t in texts))  # no caption: the README says the date and the machine once
                # Nothing runs out of the picture, by the same estimate of a text's width that lays the chart out.
                for t in root.iter(SVG + "text"):
                    if t.get("text-anchor") is None:
                        self.assertLessEqual(float(t.get("x")) + charts.text_width(t.text, float(t.get("font-size"))) * 0.97, charts.HALF, f"{key}: {t.text}")
                bars = len(re.findall(r"<path ", svg))
                self.assertEqual(bars, len(re.findall(r"<path ", charts.render({**full, "panels": full["panels"]}, theme))) - self.zoomed(full))

    def zoomed(self, spec):
        """Bars the full chart draws a second time, in its panels for the small values."""
        again = 0
        for panel in spec["panels"]:
            limit = charts.zoom_limit([r.get("value") for r in panel["rows"]])
            if limit is not None:
                again += sum(1 for r in panel["rows"] if r.get("value") is not None and r["value"] <= limit)
        return again

    def test_a_framework_has_one_colour_in_every_chart_of_a_run(self):
        doc = fixture.eight()
        board = copy.deepcopy(doc["apps"]["invoices"])
        del board["implementations"]["hono"]  # an app that one framework has no implementation of
        del board["implementations"]["laravel"]
        doc["apps"]["second"] = {**board, "title": "Second"}
        doc = report.normalize(doc)
        slots = report.run_slots(doc)
        self.assertEqual(len(set(slots.values())), 8)
        self.assertEqual({i: slots[i] for i in charts.FIXED_SLOTS}, charts.FIXED_SLOTS)
        for app in ("invoices", "second"):
            for key, spec in report.app_report(doc, app)["charts"].items():
                self.assertEqual(spec["slots"], slots, f"{app} {key}")
        spec = report.app_report(doc, "second")["charts"]["requests"]
        svg = charts.render(spec, "light")
        self.assertIn(charts.colour(slots["nextjs"], "light"), svg)
        self.assertNotIn(charts.colour(slots["laravel"], "light"), svg)  # its colour is not handed to another framework


class Older(unittest.TestCase):
    def test_a_file_from_before_every_new_field_renders(self):
        doc = without_cpu(fixture.results())
        for impl in doc["apps"]["invoices"]["implementations"].values():
            impl["start"]["idle_memory"].pop("pss")
            for by in impl["load"].values():
                for endpoint in by.values():
                    for run in endpoint["runs"]:
                        run["peak_memory"].pop("pss")
        for shaped in (doc, fixture.first_format(copy.deepcopy(doc))):
            files, block = build(shaped) if "apps" in shaped else report.build([report.normalize(shaped, "old.json")])
            self.assertIn("| Measure | Kumi | axum | Express (Node) | Rails | Kumi against the best other |", block)
            self.assertIn("| Memory 2 s after start |", files["invoices.md"])
            self.assertNotIn("Measured later and added to this run", files["README.md"])
            for name, text in files.items():
                if name.endswith(".svg"):
                    ET.fromstring(text)

    def test_a_file_with_every_new_field_renders_and_says_what_was_added_later(self):
        doc = fixture.eight()
        for impl in doc["apps"]["invoices"]["implementations"].values():
            for by in impl["load"].values():
                for endpoint in by.values():
                    for run in endpoint["runs"]:
                        run["server_cpu_seconds"] = round(run["server_cpu_cores"] * run["seconds"], 3)
        doc["extended"] = [{"started_utc": "2026-01-02T09:00:00Z", "finished_utc": "2026-01-02T10:00:00Z", "command": "python3 bench/compare/run.py --add-to x.json laravel nextjs", "kumi": {}, "apps": {"invoices": ["laravel", "nextjs"]}}]
        files, block = build(doc)
        self.assertIn("- Measured later and added to this run, on the same machine with the same settings (2026-01-02; `run.py --add-to`): Laravel (PHP), Next.js (Node), in Invoices.", files["README.md"])
        self.assertEqual(build(doc), build(copy.deepcopy(doc)))
        self.assertTrue(math.isfinite(next(m for m in rep_of(doc)["metrics"] if m["group"] == "CPU per request")["values"]["kumi"]))


if __name__ == "__main__":
    unittest.main()
