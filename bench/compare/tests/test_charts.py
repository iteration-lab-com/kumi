"""The charts: the same input gives the same bytes, and the rules in charts.py hold in what is drawn."""

import re
import unittest
import xml.etree.ElementTree as ET

import fixture  # noqa: F401  (puts bench/compare on the path)
import charts
import report

SVG = "{http://www.w3.org/2000/svg}"


def luminance(colour):
    channels = [int(colour[i : i + 2], 16) / 255 for i in (1, 3, 5)]
    r, g, b = [c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4 for c in channels]
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    hi, lo = sorted((luminance(a), luminance(b)), reverse=True)
    return (hi + 0.05) / (lo + 0.05)


def bars_spec(values, lows=None, highs=None):
    rows = [{"id": i, "name": i.capitalize(), "value": v, "text": f"{v} ms"} for i, v in zip(("kumi", "axum", "express", "hono", "rails"), values)]
    for n, row in enumerate(rows):
        if lows:
            row["low"], row["high"] = lows[n], highs[n]
    return {"title": "A title", "subtitle": "A subtitle.", "unit": "ms", "caption": "2026-01-01 · a machine", "panels": [{"label": "One panel", "rows": rows}]}


def bar_widths(svg):
    """Width of every bar drawn as a path, in order: a bar is `M x,y H x2 ...` and ends at x2 + its corner radius."""
    widths = []
    for d in re.findall(r'<path d="([^"]+)"', svg):
        x0, x1, radius = float(re.match(r"M([\d.]+),", d).group(1)), float(re.search(r"H([\d.]+)A", d).group(1)), float(re.search(r"A([\d.]+),", d).group(1))
        widths.append((x0, x1 + radius - x0))
    return widths


class Charts(unittest.TestCase):
    def setUp(self):
        doc = report.normalize(fixture.results())
        self.specs = report.app_report(doc, "invoices")["charts"]

    def test_every_chart_of_the_report_is_made(self):
        self.assertEqual(sorted(self.specs), ["build", "code", "cpu", "edit", "latency", "memory", "requests", "size", "startup"])

    def test_same_input_same_bytes(self):
        again = report.app_report(report.normalize(fixture.results()), "invoices")["charts"]
        for key, spec in self.specs.items():
            for theme in report.THEMES:
                self.assertEqual(charts.render(spec, theme), charts.render(again[key], theme), key)

    def test_well_formed_and_plain(self):
        for key, spec in self.specs.items():
            for theme in report.THEMES:
                svg = charts.render(spec, theme)
                root = ET.fromstring(svg)
                self.assertEqual(root.tag, SVG + "svg")
                self.assertEqual(root.get("width"), str(charts.WIDTH))
                self.assertEqual(root.find(SVG + "title").text, spec["title"])
                for banned in ("Gradient", "<filter", "<image", "<script", "href", "<style", "font-style"):
                    self.assertNotIn(banned, svg, f"{key}: {banned}")
                self.assertTrue(svg.endswith("</svg>\n"))
                self.assertNotIn("\r", svg)

    def test_light_and_dark_differ_only_in_colour(self):
        strip = lambda svg: re.sub(r"#[0-9a-f]{6}", "#", svg)
        for key, spec in self.specs.items():
            light, dark = charts.render(spec, "light"), charts.render(spec, "dark")
            self.assertNotEqual(light, dark)
            self.assertEqual(strip(light), strip(dark), key)

    def test_colours_have_contrast_on_both_surfaces(self):
        for theme, t in charts.THEMES.items():
            for colour in charts.PALETTE[theme] + [charts.OTHER[theme]]:
                self.assertGreaterEqual(contrast(colour, t["surface"]), 3.0, f"{theme} {colour}")
            self.assertGreaterEqual(contrast(t["ink"], t["surface"]), 7.0)
            self.assertGreaterEqual(contrast(t["muted"], t["surface"]), 4.5)
            self.assertEqual(len(set(charts.PALETTE[theme])), len(charts.PALETTE[theme]))

    def test_one_colour_per_framework_in_every_chart(self):
        seen = {}
        for key, spec in self.specs.items():
            ids = [row["id"] for panel in spec["panels"] for row in panel["rows"]]
            for i, slot in charts.slots(ids).items():
                self.assertEqual(seen.setdefault(i, slot), slot, f"{i} changes colour in {key}")
        self.assertEqual(charts.slots(["rails", "kumi"]), {"kumi": 0, "rails": 4})
        self.assertEqual(charts.slots(["laravel", "rails", "kumi"]), {"kumi": 0, "rails": 4, "laravel": 5})
        self.assertEqual(charts.slots(["laravel-rust", "kumi"]), {"kumi": 0, "laravel-rust": 7})
        # A framework that is not known yet takes a free slot, by name, and never one of the fixed ones.
        taken = set(charts.FIXED_SLOTS.values())
        free = [n for n in range(len(charts.PALETTE["light"])) if n not in taken]
        free += [None, None]  # past the palette a framework is grey (OTHER): with seven fixed, one hue is left
        self.assertEqual(charts.slots(["zeta", "kumi", "alpha"]), {"kumi": 0, "alpha": free[0], "zeta": free[1]})
        self.assertEqual(charts.slots(["nextjs", "kumi"]), {"kumi": 0, "nextjs": 6})
        self.assertEqual(charts.slots(["nextjs", "laravel", "kumi"]), {"kumi": 0, "laravel": 5, "nextjs": 6})

    def test_same_order_of_frameworks_in_every_panel(self):
        for key, spec in self.specs.items():
            orders = {tuple(row["id"] for row in panel["rows"]) for panel in spec["panels"]}
            self.assertEqual(len(orders), 1, key)
            self.assertEqual(next(iter(orders))[0], "kumi")

    def test_text_is_never_in_a_series_colour(self):
        for spec in self.specs.values():
            for theme in report.THEMES:
                fills = set(re.findall(r'<text [^>]*fill="(#[0-9a-f]{6})"', charts.render(spec, theme)))
                self.assertLessEqual(fills, {charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]})

    def test_every_value_is_printed_and_the_caption_is_there(self):
        for key, spec in self.specs.items():
            texts = [t.text for t in ET.fromstring(charts.render(spec, "light")).iter(SVG + "text")]
            for panel in spec["panels"]:
                for row in panel["rows"]:
                    self.assertTrue(any(row["text"] in t for t in texts), f"{key}: {row['text']}")
            self.assertTrue(any("2026-01-01" in t for t in texts), key)
            self.assertTrue(any("Example CPU 9000" in t for t in texts), key)

    def test_bars_start_at_zero_and_are_proportional(self):
        spec = bars_spec([100, 200, 50, 150, 80])
        left, _ = charts.columns(spec)
        widths = bar_widths(charts.render(spec, "light"))
        self.assertEqual(len(widths), 5)
        for (x0, width), row in zip(widths, spec["panels"][0]["rows"]):
            self.assertAlmostEqual(x0, left, places=1)
            self.assertAlmostEqual(width / widths[0][1], row["value"] / 100, places=2)

    def test_every_axis_has_its_unit_and_starts_at_zero(self):
        svg = charts.render(bars_spec([100, 200, 50, 150, 80]), "light")
        ticks = [t.text for t in ET.fromstring(svg).iter(SVG + "text") if t.get("font-size") == "11" and "·" not in t.text]
        self.assertEqual(ticks[0], "0")
        self.assertTrue(ticks[-1].endswith(" ms"))
        ticks_, labels = charts.nice_axis(218762, 300, "req/s")
        self.assertEqual(ticks_[0], 0)
        self.assertGreaterEqual(ticks_[-1], 218762)
        self.assertTrue(labels[-1].endswith(" req/s"))

    def test_the_spread_between_runs_is_drawn(self):
        plain = charts.render(bars_spec([100, 200, 50, 150, 80]), "light")
        spread = charts.render(bars_spec([100, 200, 50, 150, 80], [90, 190, 45, 140, 70], [110, 230, 55, 160, 90]), "light")
        ink = f'stroke="{charts.THEMES["light"]["ink"]}"'
        self.assertEqual(plain.count(ink), 0)
        self.assertEqual(spread.count(ink), 15)  # a line and two caps per bar

    def test_small_values_get_a_panel_of_their_own_and_nothing_is_hidden(self):
        self.assertIsNone(charts.zoom_limit([100, 200, 50, 150, 80]))
        self.assertIsNone(charts.zoom_limit([100, 200, 150, 1]))  # one small value: nothing to compare it with
        self.assertEqual(charts.zoom_limit([8.7, 5.5, 125, 22, 903]), 125)
        svg = charts.render(bars_spec([8.7, 5.5, 125, 22, 903]), "light")
        self.assertIn("the small ones again, on a scale of their own", svg)
        self.assertIn("903 ms: beyond this scale", svg)
        widths = bar_widths(svg)
        self.assertEqual(len(widths), 5 + 4)  # every bar in the first panel, the four small ones again in the second
        self.assertAlmostEqual(widths[4][1] / widths[2][1], 903 / 125, places=1)  # the first panel is to scale
        self.assertAlmostEqual(widths[5][1] / widths[7][1], 8.7 / 125, places=1)  # and so is the second

    def test_a_log_axis_is_in_the_title(self):
        for key, spec in self.specs.items():
            self.assertEqual(spec["kind"] == "dots", "log scale" in spec["title"], key)
        lo, hi, ticks = charts.log_ticks(2.4, 720.0, 300)
        self.assertEqual((lo, hi), (1.0, 1000.0))
        self.assertEqual(ticks, [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0])

    def test_a_missing_value_is_said_not_drawn(self):
        spec = bars_spec([100, 200, 50, 150, 80])
        spec["panels"][0]["rows"][1].update(value=None, text="not measured")
        svg = charts.render(spec, "light")
        self.assertEqual(len(bar_widths(svg)), 4)
        self.assertIn("not measured", svg)

    def test_trend_chart(self):
        spec = {
            "kind": "trend",
            "title": "Requests per second",
            "subtitle": "Each framework against its own first run.",
            "caption": "3 runs",
            "runs": [{"label": "01-01", "sub": "aaaaaaa"}, {"label": "01-02", "sub": "bbbbbbb"}, {"label": "01-03", "sub": ""}],
            "series": [{"id": "kumi", "name": "Kumi", "values": [100.0, 110.0, 150.0], "text": "150"}, {"id": "axum", "name": "axum", "values": [200.0, None, 200.0], "text": "200"}],
        }
        svg = charts.render(spec, "light")
        self.assertEqual(svg, charts.render(spec, "light"))
        ET.fromstring(svg)
        self.assertEqual(svg.count("<polyline"), 2)
        self.assertIn("Kumi: 100 %, 110 %, 150 %.", svg)
        self.assertIn("axum: 100 %, no value, 100 %.", svg)
        self.assertEqual(charts.spread_labels([10, 11, 12], 15, 0, 100), [10, 25, 40])
        self.assertEqual(charts.spread_labels([90, 95, 99], 15, 0, 100), [70, 85, 100])

    def test_scorecard_chart(self):
        spec = {
            "kind": "scorecard",
            "title": "Suite scorecard across all apps",
            "subtitle": "Share of shared headline measures where Kumi is ahead, level or behind.",
            "caption": "2 apps · 2026-01-01 · Example CPU 9000",
            "rows": [
                {"label": "vs best other", "ahead": 10, "level": 3, "behind": 1, "text": "10 / 3 / 1", "bold": True, "divider": True},
                {"label": "vs axum", "ahead": 12, "level": 2, "behind": 0, "text": "12 / 2 / 0"},
                {"label": "vs Rails", "ahead": 14, "level": 0, "behind": 0, "text": "14 / 0 / 0"},
            ],
        }
        strip = lambda svg: re.sub(r"#[0-9a-f]{6}", "#", svg)
        light, dark = charts.render(spec, "light"), charts.render(spec, "dark")
        self.assertEqual(light, charts.render(spec, "light"))
        self.assertNotEqual(light, dark)
        self.assertEqual(strip(light), strip(dark))
        for theme, svg in (("light", light), ("dark", dark)):
            root = ET.fromstring(svg)
            self.assertEqual(root.tag, SVG + "svg")
            self.assertEqual(root.get("width"), str(charts.WIDTH))
            fills = set(re.findall(r'<text [^>]*fill="(#[0-9a-f]{6})"', svg))
            self.assertLessEqual(fills, {charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]})
            for row in spec["rows"]:
                self.assertIn(row["text"], svg)

    def test_grid_bars_chart(self):
        spec = {
            "kind": "grid_bars",
            "width": 680,
            "title": "AI agent coding benchmark: Kumi vs 4 stacks",
            "subtitle": "Lower is better in every panel.",
            "caption": "2026-12-06 · Example CPU 9000",
            "panels": [
                {
                    "label": "Wall time (lower is better)",
                    "unit": "s",
                    "rows": [
                        {"id": "kumi", "name": "Kumi", "value": 37.1, "text": "37.1 s"},
                        {"id": "axum", "name": "axum", "value": 56.6, "text": "56.6 s"},
                    ],
                },
                {
                    "label": "API cost (lower is better)",
                    "unit": "¢",
                    "rows": [
                        {"id": "kumi", "name": "Kumi", "value": 6.9, "text": "$0.069"},
                        {"id": "axum", "name": "axum", "value": 7.1, "text": "$0.071"},
                    ],
                },
            ],
        }
        strip = lambda svg: re.sub(r"#[0-9a-f]{6}", "#", svg)
        light, dark = charts.render(spec, "light"), charts.render(spec, "dark")
        self.assertEqual(light, charts.render(spec, "light"))
        self.assertNotEqual(light, dark)
        self.assertEqual(strip(light), strip(dark))
        for theme, svg in (("light", light), ("dark", dark)):
            root = ET.fromstring(svg)
            self.assertEqual(root.tag, SVG + "svg")
            self.assertEqual(root.get("width"), "680")
            fills = set(re.findall(r'<text [^>]*fill="(#[0-9a-f]{6})"', svg))
            self.assertLessEqual(fills, {charts.THEMES[theme]["ink"], charts.THEMES[theme]["muted"]})
            for p in spec["panels"]:
                for row in p["rows"]:
                    self.assertIn(row["text"], svg)


if __name__ == "__main__":
    unittest.main()
