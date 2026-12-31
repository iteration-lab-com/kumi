"""SVG charts for the comparison suite. Python 3 standard library only.

A chart is drawn from a plain dictionary (see `render`) that report.py builds from a results file.
Nothing here reads a clock, a random number or the environment: the same dictionary gives the same
bytes. Every chart is written twice, for a light and a dark page.

The rules every chart follows:

- Bars start at zero on a linear axis. There is no log axis for bars.
- Where two or more values of a panel are under a fifth of the largest, a second panel below it
  repeats the small ones on an axis of their own (again linear, from zero) and says in words which
  values do not fit on it. Nothing is clipped and no bar is broken.
- Latency is drawn as dots on a log axis, and the title says "log scale". A number over the sizes
  of an app is drawn as one line per framework on log axes, and its title says "log scale" too.
- Every axis ends with its unit. Every bar and dot has its number next to it.
- The lowest and highest run are a thin line with end caps across the end of the bar.
- One colour per framework, the same in every chart; the order of the frameworks is the same in
  every panel. Text is never in a series colour.
- A chart for the project README is the same chart drawn small ("compact": HALF wide, so that two
  stand side by side on a wide screen and one fills a phone): every bar keeps its number, and the
  axis labels, the second panel for small values and the caption are left to the full chart.
- The overview ("versus") is the one chart of ratios: Kumi against the best other framework on
  each measure, on a log axis around 1x, its title says so, and every bar has its ratio in words.
"""

import math
from xml.sax.saxutils import escape

WIDTH = 540
HALF = 404  # two of these fit side by side in a README on a wide screen; one fills a phone
PAD = 16
FONT = "-apple-system,BlinkMacSystemFont,'Segoe UI','Noto Sans',Helvetica,Arial,sans-serif"

# Surfaces are GitHub's page backgrounds. The chart paints its own background, so it also reads on
# a page of the other colour (a README shown somewhere that does not honour <picture>).
THEMES = {
    "light": {"surface": "#ffffff", "ink": "#1f2328", "muted": "#59636e", "grid": "#d8dee4", "axis": "#8c959f"},
    "dark": {"surface": "#0d1117", "ink": "#f0f6fc", "muted": "#9198a1", "grid": "#2a313c", "axis": "#656c76"},
}
# Eight hues in a fixed order, each at least 3:1 against its surface (tests/test_charts.py checks).
PALETTE = {
    "light": ["#2a78d6", "#eb6834", "#199e70", "#c98500", "#d55181", "#008300", "#6250d6", "#e34948"],
    "dark": ["#3987e5", "#d95926", "#199e70", "#c98500", "#d55181", "#0ca30c", "#9085e9", "#e66767"],
}
OTHER = {"light": "#6e7781", "dark": "#8b949e"}  # a ninth framework and beyond: grey, told apart by its label
# A framework keeps its colour for good: these never move, whatever else is in a chart.
FIXED_SLOTS = {"kumi": 0, "axum": 1, "express": 2, "hono": 3, "rails": 4, "laravel": 5}  # Laravel (PHP)
FIXED_SLOTS["nextjs"] = 6  # Next.js (Node)
FIXED_SLOTS["laravel-rust"] = 7  # Laravel for Rust


def slots(ids):
    """Colour slot per framework id. Known frameworks have theirs; others take the free ones in name order."""
    free = [n for n in range(len(PALETTE["light"])) if n not in FIXED_SLOTS.values()]
    out = {i: FIXED_SLOTS[i] for i in ids if i in FIXED_SLOTS}
    for i in sorted(set(ids) - set(FIXED_SLOTS)):
        out[i] = free.pop(0) if free else None
    return out


def colour(slot, theme):
    return OTHER[theme] if slot is None else PALETTE[theme][slot]


# ---------------------------------------------------------------- text and numbers

NARROW = set("iljtfrI.,:;'|!()[] ·")
WIDE = set("mwMW%@—")


def text_width(text, size, bold=False):
    """An estimate, a little generous: there are no font metrics here, and the reader's font is unknown."""
    units = 0.0
    for ch in text:
        if ch in NARROW:
            units += 0.33
        elif ch in WIDE:
            units += 0.89
        elif ch.isdigit():
            units += 0.58
        elif ch.isupper():
            units += 0.70
        else:
            units += 0.56
    return units * size * (1.06 if bold else 1.0)


def wrap(text, size, width):
    lines, line = [], ""
    for word in text.split():
        trial = f"{line} {word}".strip()
        if line and text_width(trial, size) > width:
            lines.append(line)
            line = word
        else:
            line = trial
    return lines + [line] if line else lines


def num(x):
    """A coordinate: at most two decimals, no trailing zeros, never '-0'."""
    s = f"{x:.2f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def tick_text(v):
    if v >= 1000:
        return f"{v:,.0f}"
    return f"{v:.2f}".rstrip("0").rstrip(".") if v != int(v) else str(int(v))


def nice_axis(top, width, unit, size=11):
    """Ticks from zero to a round number at or above `top`: as many as fit side by side, five at most."""
    top = top if top > 0 else 1.0
    chosen = None
    for target in (5, 4, 3, 2, 1):
        raw = top / target
        mag = 10 ** math.floor(math.log10(raw))
        step = next(m * mag for m in (1, 2, 2.5, 5, 10) if m * mag >= raw * (1 - 1e-9))
        count = math.ceil(top / step - 1e-9)
        ticks = [round(step * n, 10) for n in range(count + 1)]
        labels = [tick_text(t) for t in ticks]
        labels[-1] += f" {unit}"
        chosen = (ticks, labels)
        if all(text_width(a, size) / 2 + text_width(b, size) / 2 + 10 <= width / count for a, b in zip(labels, labels[1:])):
            break
    return chosen


def zoom_limit(values):
    """Where a second panel is needed: the largest of the values under a fifth of the maximum, if there are two or more."""
    known = [v for v in values if v is not None]
    if len(known) < 3:
        return None
    small = [v for v in known if v < max(known) / 5]
    return max(small) if len(small) >= 2 and max(small) > 0 else None


# ---------------------------------------------------------------- drawing


class Canvas:
    def __init__(self, theme, width=WIDTH):
        self.theme, self.t, self.items, self.y, self.w = theme, THEMES[theme], [], 0.0, width

    def add(self, item):
        self.items.append(item)

    def text(self, x, y, text, size=13, fill="ink", anchor="start", weight=None):
        attrs = f'x="{num(x)}" y="{num(y)}" font-size="{num(size)}" fill="{self.t[fill]}"'
        if anchor != "start":
            attrs += f' text-anchor="{anchor}"'
        if weight:
            attrs += f' font-weight="{weight}"'
        self.add(f"<text {attrs}>{escape(text)}</text>")

    def line(self, x1, y1, x2, y2, stroke="grid", width=1.0):
        colour_ = self.t.get(stroke, stroke)
        self.add(f'<line x1="{num(x1)}" y1="{num(y1)}" x2="{num(x2)}" y2="{num(y2)}" stroke="{colour_}" stroke-width="{num(width)}"/>')

    def bar(self, x, y, w, h, fill, opacity=None, leftwards=False):
        """Square at the axis, rounded at the data end. `leftwards`: the bar runs from x to x - w."""
        r = min(3.0, w / 2, h / 2)
        extra = f' fill-opacity="{num(opacity)}"' if opacity is not None else ""
        if w <= 0:
            return
        if leftwards:
            d = f"M{num(x)},{num(y)}H{num(x - w + r)}A{num(r)},{num(r)} 0 0 0 {num(x - w)},{num(y + r)}V{num(y + h - r)}A{num(r)},{num(r)} 0 0 0 {num(x - w + r)},{num(y + h)}H{num(x)}Z"
        else:
            d = f"M{num(x)},{num(y)}H{num(x + w - r)}A{num(r)},{num(r)} 0 0 1 {num(x + w)},{num(y + r)}V{num(y + h - r)}A{num(r)},{num(r)} 0 0 1 {num(x + w - r)},{num(y + h)}H{num(x)}Z"
        self.add(f'<path d="{d}" fill="{fill}"{extra}/>')

    def spread(self, x1, x2, y, half=3.5):
        """Lowest to highest run: a thin line with end caps."""
        self.line(x1, y, x2, y, "ink", 1.25)
        self.line(x1, y - half, x1, y + half, "ink", 1.25)
        self.line(x2, y - half, x2, y + half, "ink", 1.25)

    def heading(self, title, subtitle):
        self.y = PAD + 15
        for line in wrap(title, 15, (self.w - 2 * PAD) / 1.06):
            self.text(PAD, self.y, line, 15, weight="600")
            self.y += 20
        self.y -= 3
        for line in wrap(subtitle, 12, self.w - 2 * PAD):
            self.text(PAD, self.y, line, 12, "muted")
            self.y += 16
        self.y += 4

    def finish(self, caption, title, desc):
        self.y += 6
        for line in wrap(caption or "", 11, self.w - 2 * PAD):
            self.text(PAD, self.y + 8, line, 11, "muted")
            self.y += 15
        height = math.ceil(self.y + PAD - 4)
        head = (
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{self.w}" height="{height}" viewBox="0 0 {self.w} {height}" role="img" font-family="{FONT}">\n'
            f"<title>{escape(title)}</title>\n<desc>{escape(desc)}</desc>\n"
            f'<rect width="{self.w}" height="{height}" fill="{self.t["surface"]}"/>\n'
        )
        return head + "\n".join(self.items) + "\n</svg>\n"


def describe(spec):
    """The chart in words, for a reader who cannot see it."""
    parts = []
    for panel in spec.get("panels", []):
        rows = ", ".join(f"{r['name']} {r['text']}" for r in panel["rows"] if r.get("value") is not None)
        parts.append(f"{panel['label']}: {rows}." if panel.get("label") else f"{rows}.")
    return " ".join(parts)


ROW = 22
THICK = 14
ABOVE = 16  # a row whose label stands above its bar is this much taller
LIGHT = 0.55  # the lighter shade: a second bar of a framework that is not its headline figure
# The sizes of a bar chart: the full one, and the small one for the project README.
FULL = {"row": ROW, "thick": THICK, "above": ABOVE, "name": 13, "value": 13, "note": 12, "panel": 12.5, "base": 4.5}
COMPACT = {"row": 19, "thick": 12, "above": 15, "name": 12.5, "value": 12.5, "note": 11.5, "panel": 12.5, "base": 4.3}


def geometry(spec):
    return COMPACT if spec.get("compact") else FULL


def compact(spec, width=HALF):
    """The same chart for the project README: HALF wide, one short line under the title, no caption."""
    first = spec.get("subtitle", "").split(". ")[0].rstrip(".") + "."
    own = " Each group has its own scale." if len(spec.get("panels", [])) > 1 and spec.get("kind", "bars") == "bars" else ""
    return {**spec, "compact": True, "width": width, "subtitle": first + own, "caption": ""}


def colours_of(spec, ids):
    """Colour slot per framework id: the run's own table when the report gives one (the same colour in every chart of a run), else by `slots`."""
    given = spec.get("slots")
    return {i: given[i] for i in ids} if given and all(i in given for i in ids) else slots(ids)


def row_tops(rows, g=FULL):
    """y offset of each row's top inside a panel, and the panel's height."""
    tops, y = [], 0.0
    for r in rows:
        tops.append(y)
        y += g["row"] + (g["above"] if r.get("above") else 0)
    return tops, y


def columns(spec):
    """x of the plot's left edge and its width: what is left between the names and the widest value label."""
    g, total = geometry(spec), spec.get("width", WIDTH)
    rows = [r for p in spec["panels"] for r in p["rows"]]
    names = max([text_width(r["name"], g["name"]) for r in rows if not r.get("above")] or [0.0])
    values = max(text_width(r["text"] + ("  " + r["note"] if r.get("note") else ""), g["value"]) for r in rows)
    left = PAD + names + 10
    width = max(total - PAD - left - values - 12, 150 if total >= WIDTH else 90)
    return left, width


def bar_panel(c, spec, panel, left, width, colours, limit=None):
    """One panel of bars. With `limit`, the zoom: only rows up to it are drawn, the others are named."""
    g, small = geometry(spec), bool(spec.get("compact"))
    row, thick = g["row"], g["thick"]
    rows = panel["rows"]
    inside = [r for r in rows if r.get("value") is not None and (limit is None or r["value"] <= limit)]
    top = max([max(r["value"], r.get("high") or 0) for r in inside] or [1.0])
    if small:
        ticks, labels = [0, top if top > 0 else 1.0], []  # no axis labels: every bar has its number
    else:
        ticks, labels = nice_axis(top, width, spec["unit"])
    scale = width / ticks[-1]
    label = panel.get("label", "")
    if limit is not None:
        label = f"{label}: the small ones again, on a scale of their own" if label else "The small ones again, on a scale of their own"
    if label:
        for line in wrap(label, g["panel"], (c.w - 2 * PAD) / 1.06):
            c.text(PAD, c.y + 12, line, g["panel"], "ink" if limit is None else "muted", weight="600" if limit is None else None)
            c.y += 16
        c.y += 4
    y0 = c.y
    tops, height = row_tops(rows, g)
    if not small:
        for t in ticks[1:]:
            c.line(left + t * scale, y0, left + t * scale, y0 + height)
    for n, r in enumerate(rows):
        mid = y0 + tops[n] + row / 2
        base = mid + g["base"]
        if r.get("above"):
            # A second bar of the framework in the row before: its label stands above it, in the plot, so that it cannot be read as a framework of its own.
            c.text(left + 6, y0 + tops[n] + 13, r["name"], g["note"], "muted")
            mid += g["above"]
            base += g["above"]
        else:
            c.text(left - 10, base, r["name"], g["name"], anchor="end")
        if r.get("value") is None:
            c.text(left + 6, base, r.get("text") or "not measured", g["note"], "muted")
            continue
        if r not in inside:
            c.text(left + 6, base, f"{r['text']}: beyond this scale", g["note"], "muted")
            continue
        fill = colour(colours[r["id"]], c.theme)
        end = left + r["value"] * scale
        parts = r.get("parts")
        if parts:
            # One bar in parts (the first solid, the rest lighter), with a gap of the surface between them.
            x = left
            for k, part in enumerate(parts):
                w = part * scale
                if k == len(parts) - 1:
                    c.bar(x, mid - thick / 2, max(w, 0.5), thick, fill, None if k == 0 else 0.55)
                else:
                    opacity = "" if k == 0 else ' fill-opacity="0.55"'
                    c.add(f'<rect x="{num(x)}" y="{num(mid - thick / 2)}" width="{num(max(w - 2, 0.5))}" height="{thick}" fill="{fill}"{opacity}/>')
                x += w
        else:
            c.bar(left, mid - thick / 2, max(end - left, 0.75), thick, fill, LIGHT if r.get("light") else None)
        tip = end
        if r.get("low") is not None and r.get("high") is not None and r["high"] > r["low"]:
            c.spread(left + r["low"] * scale, left + r["high"] * scale, mid, 3.5 if not small else 3.0)
            tip = max(tip, left + r["high"] * scale)
        c.text(tip + 6, base, r["text"], g["value"])
        if r.get("note"):
            c.text(tip + 6 + text_width(r["text"] + "  ", g["value"]), base, r["note"], g["note"], "muted")
    c.line(left, y0, left, y0 + height, "axis")
    c.y = y0 + height
    if small:
        c.y += 10
        return
    for t, text in zip(ticks, labels):
        c.text(left + t * scale, c.y + 13, text, 11, "muted", anchor="middle" if t else "start")
    c.y += 26


def bar_chart(spec, theme):
    c = Canvas(theme, spec.get("width", WIDTH))
    c.heading(spec["title"], spec["subtitle"])
    left, width = columns(spec)
    colours = colours_of(spec, [r["id"] for p in spec["panels"] for r in p["rows"]])
    for panel in spec["panels"]:
        bar_panel(c, spec, panel, left, width, colours)
        limit = None if spec.get("compact") else zoom_limit([r.get("value") for r in panel["rows"]])
        if limit is not None:
            bar_panel(c, spec, panel, left, width, colours, limit)
    return c.finish(spec["caption"], spec["title"], describe(spec))


VERSUS_TICKS = (2, 5, 10, 100, 1000, 10000, 100000)


def versus_chart(spec, theme):
    """The framework under test against the best other one, a row per measure, on one log axis around 1x.

    A bar to the right, in the framework's colour, is how many times better it is than the best of the
    others on that measure; a bar to the left, grey, how many times worse. Equal lengths are equal
    ratios. A row that is level (see the report's rule) has a ring on the line and no bar. The ratio
    stands in words at the end of every row.
    """
    c = Canvas(theme, spec.get("width", WIDTH))
    c.heading(spec["title"], spec["subtitle"])
    rows = spec["rows"]
    grouped = any(r.get("group") for r in rows)
    size, row, thick = (12.5, 20, 12) if grouped else (12.5, 24, 14)  # a row per framework under each measure: closer together
    label_w = min(max(text_width(r["label"], size) for r in rows), c.w * 0.42)
    words_w = max(text_width(r["text"], size) for r in rows)
    left, right = PAD + label_w + 12, c.w - PAD - words_w - 12
    span = lambda where: math.log10(max([r["times"] for r in rows if r["where"] == where] or [1.0]))
    behind, ahead = span("behind"), span("ahead")
    # Each side is as long as its largest ratio needs, on one scale for both; a side without a bar keeps a margin.
    margin = 14.0
    unit = (right - left - 2 * margin) / ((behind + ahead) or 1.0)
    centre = left + margin + behind * unit
    x = lambda times, sign: centre + sign * math.log10(times) * unit
    top = c.y + (26 if grouped else 18)
    lines = [wrap(r["label"], size, label_w + 1) for r in rows]
    # Rows may come in groups (a measure, with a row per framework): a group's name stands above its first row.
    heads = [bool(r.get("group")) and (n == 0 or rows[n - 1].get("group") != r["group"]) for n, r in enumerate(rows)]
    head = 30
    heights = [row + 14 * (len(l) - 1) + (head if h else 0) for l, h in zip(lines, heads)]
    bottom = top + sum(heights)
    name = spec.get("name", "Kumi")
    if behind:
        c.text(centre - 8, top - (15 if grouped else 7), f"{name} is behind", 11.5, "muted", anchor="end")
    if ahead:
        c.text(centre + 8, top - (15 if grouped else 7), f"{name} is ahead", 11.5, "muted")
    free = {-1: centre - 12, 1: centre + 12}
    for sign, extent in ((-1, behind), (1, ahead)):
        for t in VERSUS_TICKS:
            if math.log10(t) > extent + 1e-9:
                break
            c.line(x(t, sign), top, x(t, sign), bottom)
            text = f"{t:,}×"
            half = text_width(text, 11) / 2
            if (x(t, sign) - half >= free[1]) if sign > 0 else (x(t, sign) + half <= free[-1]):
                c.text(x(t, sign), bottom + 14, text, 11, "muted", anchor="middle")
                free[sign] = x(t, sign) + sign * (half + 8)
    c.text(centre, bottom + 14, "1×", 11, "muted", anchor="middle")
    fills = {"ahead": colour(spec.get("slot", 0), theme), "behind": OTHER[theme]}
    y, zones = top, []
    for r, label, height, first in zip(rows, lines, heights, heads):
        if first:
            # The grid stops for the name of a group: a band of the surface, and the line at 1× is drawn group by group.
            c.add(f'<rect x="{num(PAD)}" y="{num(y - (10 if y == top else 0))}" width="{num(c.w - 2 * PAD)}" height="{num(head + (10 if y == top else 0))}" fill="{c.t["surface"]}"/>')
            c.text(PAD, y + 21, r["group"], 12.5, weight="600")
            y, height = y + head, height - head
        if r.get("divider"):
            c.line(PAD, y - 1, c.w - PAD, y - 1, "grid", 1.0)
        zones.append((y, y + height))
        mid = y + height / 2
        wgt = "600" if r.get("bold") else None
        for k, line in enumerate(label):
            c.text(left - 12, mid + 4.5 + 14 * (k - (len(label) - 1) / 2), line, size, anchor="end", weight=wgt)
        if r["where"] == "level":
            c.add(f'<circle cx="{num(centre)}" cy="{num(mid)}" r="4" fill="{c.t["surface"]}" stroke="{c.t["axis"]}" stroke-width="1.5"/>')
        else:
            sign = 1 if r["where"] == "ahead" else -1
            c.bar(centre, mid - thick / 2, max(abs(x(r["times"], sign) - centre), 1.5), thick, fills[r["where"]], leftwards=sign < 0)
        c.text(right + 12, mid + 4.5, r["text"], size, "muted" if r["where"] == "level" else "ink", weight=wgt)
        y += height
    if grouped:
        spans = []
        for a, b in zones:  # one stretch of the line per group
            if spans and abs(spans[-1][1] - a) < 0.01:
                spans[-1][1] = b
            else:
                spans.append([a, b])
        for a, b in spans:
            c.line(centre, a - 1, centre, b + 1, "axis", 1.25)
    else:
        c.line(centre, top - 2, centre, bottom + 2, "axis", 1.25)
    c.y = bottom + 26
    desc = " ".join(f"{r['label']}: {r['text']}." for r in rows)
    return c.finish(spec.get("caption", ""), spec["title"], desc)


def log_ticks(low, high, width):
    """Decades covering low..high, with 2 and 5 between them when there is room for their labels."""
    first, last = math.floor(math.log10(low) + 1e-9), math.ceil(math.log10(high) - 1e-9)
    if last == first:
        last += 1
    steps = (1, 2, 5) if width / (last - first) >= 100 else (1,)
    ticks = [m * 10.0**d for d in range(first, last) for m in steps] + [10.0**last]
    return 10.0**first, 10.0**last, ticks


def dot_chart(spec, theme):
    """Dots on one log axis shared by every panel. For values that span orders of magnitude."""
    c = Canvas(theme)
    c.heading(spec["title"], spec["subtitle"])
    left, width = columns(spec)
    rows_all = [r for p in spec["panels"] for r in p["rows"] if r.get("value")]
    colours = colours_of(spec, [r["id"] for p in spec["panels"] for r in p["rows"]])
    low = min(min(r["value"], r.get("low") or r["value"]) for r in rows_all)
    high = max(max(r["value"], r.get("high") or r["value"]) for r in rows_all)
    lo, hi, ticks = log_ticks(low, high, width)
    x = lambda v: left + width * (math.log10(v) - math.log10(lo)) / (math.log10(hi) - math.log10(lo))
    for panel in spec["panels"]:
        rows = panel["rows"]
        if panel.get("label"):
            c.text(PAD, c.y + 12, panel["label"], 12.5, weight="600")
            c.y += 20
        y0 = c.y
        for t in ticks:
            c.line(x(t), y0, x(t), y0 + ROW * len(rows), "axis" if t == lo else "grid")
        for n, r in enumerate(rows):
            mid = y0 + n * ROW + ROW / 2
            c.text(left - 10, mid + 4.5, r["name"], 13, anchor="end")
            if not r.get("value"):
                c.text(left + 6, mid + 4.5, r.get("text") or "not measured", 12, "muted")
                continue
            tip = x(r["value"]) + 5
            if r.get("low") and r.get("high") and r["high"] > r["low"]:
                c.spread(x(r["low"]), x(r["high"]), mid)
                tip = max(tip, x(r["high"]))
            c.add(f'<circle cx="{num(x(r["value"]))}" cy="{num(mid)}" r="5" fill="{colour(colours[r["id"]], theme)}" stroke="{c.t["surface"]}" stroke-width="1.5"/>')
            c.text(tip + 6, mid + 4.5, r["text"], 13)
        c.y = y0 + ROW * len(rows)
        # Tick labels from the right: the last one carries the unit and is always there, one that would touch it is left out.
        free = WIDTH
        for t in reversed(ticks):
            text = tick_text(t) + (f" {spec['unit']}" if t == ticks[-1] else "")
            half = text_width(text, 11) / 2
            if t != lo and x(t) + half + 6 > free:
                continue
            c.text(x(t), c.y + 13, text, 11, "muted", anchor="middle" if t != lo else "start")
            free = x(t) - half
        c.y += 26
    return c.finish(spec["caption"], spec["title"], describe(spec))


def spread_labels(wanted, gap, top, bottom):
    """Move label positions apart so that none is closer than `gap` to the next, keeping their order."""
    order = sorted(range(len(wanted)), key=lambda i: (wanted[i], i))
    placed = [0.0] * len(wanted)
    y = top
    for i in order:
        y = max(wanted[i], y)
        placed[i] = y
        y += gap
    over = max(placed[order[-1]] - bottom, 0) if order else 0
    y = bottom + gap
    for i in reversed(order):  # push back up from the bottom if the stack ran over
        y = min(placed[i], y - gap) if over else placed[i]
        placed[i] = y
    return placed


def trend_chart(spec, theme):
    """One number over the runs on one machine, each framework against its own first run (= 100 %)."""
    c = Canvas(theme)
    c.heading(spec["title"], spec["subtitle"])
    runs, series = spec["runs"], [s for s in spec["series"] if any(v for v in s["values"])]
    colours = colours_of(spec, [s["id"] for s in spec["series"]])
    index = {}
    for s in series:
        base = next(v for v in s["values"] if v)
        index[s["id"]] = [None if v is None else 100.0 * v / base for v in s["values"]]
    flat = [v for vs in index.values() for v in vs if v is not None] + [100.0]
    lo, hi = min(flat), max(flat)
    pad = max((hi - lo) * 0.12, 4.0)
    lo, hi = lo - pad, hi + pad
    raw = (hi - lo) / 4
    mag = 10 ** math.floor(math.log10(raw))
    step = next(m * mag for m in (1, 2, 2.5, 5, 10) if m * mag >= raw * (1 - 1e-9))
    ticks = [round(step * n, 10) for n in range(math.ceil(lo / step - 1e-9), math.floor(hi / step + 1e-9) + 1)]
    labels = {s["id"]: f"{s['name']}  {s['text']}" for s in series}
    left = PAD + max(text_width(tick_text(abs(t)) + " %", 11) for t in ticks) + 8
    right = WIDTH - PAD - max(text_width(t, 12) for t in labels.values()) - 22
    top, height = c.y + 6, 132.0
    y = lambda v: top + height * (hi - v) / (hi - lo)
    x = lambda n: left + 10 + (right - left - 20) * (n / (len(runs) - 1) if len(runs) > 1 else 0.5)
    for t in ticks:
        c.line(left, y(t), right, y(t), "axis" if t == 100 else "grid")
        c.text(left - 6, y(t) + 4, f"{tick_text(abs(t)) if t >= 0 else '-' + tick_text(-t)} %", 11, "muted", anchor="end")
    for n, run in enumerate(runs):
        every = max(1, math.ceil(len(runs) / 6))
        if n % every == 0 or n == len(runs) - 1:
            c.text(x(n), top + height + 15, run["label"], 11, "muted", anchor="middle")
            if run.get("sub"):
                c.text(x(n), top + height + 28, run["sub"], 10, "muted", anchor="middle")
    ends = []
    for s in series:
        fill = colour(colours[s["id"]], theme)
        pts = [(x(n), y(v)) for n, v in enumerate(index[s["id"]]) if v is not None]
        if len(pts) > 1:
            c.add(f'<polyline points="{" ".join(f"{num(px)},{num(py)}" for px, py in pts)}" fill="none" stroke="{fill}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>')
        for px, py in pts:
            c.add(f'<circle cx="{num(px)}" cy="{num(py)}" r="4" fill="{fill}" stroke="{c.t["surface"]}" stroke-width="1.5"/>')
        ends.append((s["id"], pts[-1], fill))
    placed = spread_labels([p[1] for _, p, _ in ends], 15, top + 2, top + height)
    for (sid, (px, py), fill), ly in zip(ends, placed):
        c.line(px + 6, py, right + 8, ly, fill, 1.0)
        c.add(f'<circle cx="{num(right + 12)}" cy="{num(ly)}" r="3.5" fill="{fill}"/>')
        c.text(right + 20, ly + 4, labels[sid], 12)
    c.y = top + height + 34
    desc = " ".join(f"{s['name']}: " + ", ".join("no value" if v is None else f"{v:.0f} %" for v in index[s["id"]]) + "." for s in series)
    return c.finish(spec["caption"], spec["title"], desc)


def line_chart(spec, theme):
    """One line per framework over the panels, which are the points of the x axis (an app's size, say).

    Both axes are logarithmic when every panel's label starts with a number ("300 endpoints"): the
    number places the point and the rest of the label is the unit of the x axis. Each line ends with
    its framework's name and its last value; every value is in the description and in the table the
    page puts under the chart.
    """
    c = Canvas(theme)
    c.heading(spec["title"], spec["subtitle"])
    panels = spec["panels"]
    # A line is a framework, or a second figure of one ("series"): that one takes its framework's colour and is dashed.
    line_of = lambda r: r.get("series") or r["id"]
    order, names, owner = [], {}, {}
    for panel in panels:
        for r in panel["rows"]:
            if line_of(r) not in names:
                order.append(line_of(r))
                names[line_of(r)] = r["name"]
                owner[line_of(r)] = r["id"]
    by_framework = colours_of(spec, list(owner.values()))
    colours = {sid: by_framework[owner[sid]] for sid in order}
    dashed = {sid for sid in order if sid != owner[sid]}
    at = lambda panel, sid: next((r for r in panel["rows"] if line_of(r) == sid and r.get("value")), None)
    series = {sid: [at(panel, sid) for panel in panels] for sid in order}
    drawn = [sid for sid in order if any(series[sid])]
    values = [r["value"] for sid in drawn for r in series[sid] if r]
    parsed = [_leading_number(panel.get("label", "")) for panel in panels]
    numeric = all(x is not None and x[0] > 0 for x in parsed) and len({x[0] for x in parsed}) == len(parsed)
    last = {sid: next(r for r in reversed(series[sid]) if r) for sid in drawn}
    labels = {sid: f"{names[sid]}  {last[sid]['text']}" for sid in drawn}
    lo, hi, ticks = log_ticks(min(values), max(values), 160.0)
    left = PAD + max(text_width(tick_text(t) + f" {spec['unit']}", 11) for t in ticks) + 8
    right = WIDTH - PAD - max(text_width(t, 12) for t in labels.values()) - 22
    top, height = c.y + 8, 190.0
    y = lambda v: top + height * (math.log10(hi) - math.log10(v)) / (math.log10(hi) - math.log10(lo))
    if numeric:
        xs = [math.log10(x[0]) for x in parsed]
    else:
        xs = [float(n) for n in range(len(panels))]
    span = (max(xs) - min(xs)) or 1.0
    x = lambda n: left + 12 + (right - left - 24) * ((xs[n] - min(xs)) / span if len(xs) > 1 else 0.5)
    for t in ticks:
        c.line(left, y(t), right, y(t), "axis" if t == lo else "grid")
        c.text(left - 6, y(t) + 4, tick_text(t) + (f" {spec['unit']}" if t == ticks[-1] else ""), 11, "muted", anchor="end")
    # The last label carries the unit ("1,000 endpoints"). Where long line labels leave the plot too narrow for it next to
    # the label before, it is the number alone like the others, and the unit stands on a line of its own under it.
    number = lambda n: panels[n]["label"][: parsed[n][1]].strip()
    unit_below = numeric and len(panels) > 1 and x(len(panels) - 1) + 10 - text_width(panels[-1]["label"], 11) < x(len(panels) - 2) + text_width(number(len(panels) - 2), 11) / 2 + 6
    for n, panel in enumerate(panels):
        c.line(x(n), top + height, x(n), top + height + 4, "axis")
        text = panel.get("label", "") if not numeric or (n == len(panels) - 1 and not unit_below) else number(n)
        anchor = "end" if n == len(panels) - 1 and len(panels) > 1 and not unit_below else "middle"
        c.text(x(n) + (10 if anchor == "end" else 0), top + height + 17, text, 11, "muted", anchor=anchor)
    if unit_below:
        c.text(x(len(panels) - 1) + 10, top + height + 31, panels[-1]["label"][parsed[-1][1] :].strip(), 11, "muted", anchor="end")
    ends = []
    for sid in drawn:
        fill = colour(colours[sid], theme)
        pts = [(x(n), y(r["value"])) for n, r in enumerate(series[sid]) if r]
        dash = ' stroke-dasharray="6 4"' if sid in dashed else ""
        if len(pts) > 1:
            c.add(f'<polyline points="{" ".join(f"{num(px)},{num(py)}" for px, py in pts)}" fill="none" stroke="{fill}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"{dash}/>')
        for px, py in pts:
            # A dashed line's points are rings, so that the two lines of one framework are told apart without colour.
            if sid in dashed:
                c.add(f'<circle cx="{num(px)}" cy="{num(py)}" r="3.5" fill="{c.t["surface"]}" stroke="{fill}" stroke-width="2"/>')
            else:
                c.add(f'<circle cx="{num(px)}" cy="{num(py)}" r="4" fill="{fill}" stroke="{c.t["surface"]}" stroke-width="1.5"/>')
        ends.append((sid, pts[-1], fill))
    placed = spread_labels([p[1] for _, p, _ in ends], 15, top + 2, top + height)
    for (sid, (px, py), fill), ly in zip(ends, placed):
        c.line(px + 6, py, right + 8, ly, fill, 1.0)
        if sid in dashed:
            c.add(f'<circle cx="{num(right + 12)}" cy="{num(ly)}" r="3" fill="{c.t["surface"]}" stroke="{fill}" stroke-width="1.5"/>')
        else:
            c.add(f'<circle cx="{num(right + 12)}" cy="{num(ly)}" r="3.5" fill="{fill}"/>')
        c.text(right + 20, ly + 4, labels[sid], 12)
    c.y = top + height + (40 if unit_below else 26)
    return c.finish(spec["caption"], spec["title"], describe(spec))


def _leading_number(label):
    """("1,000 endpoints") -> (1000.0, 5): the number a label starts with and where it ends; None without one."""
    n = 0
    while n < len(label) and (label[n].isdigit() or label[n] in ",."):
        n += 1
    try:
        return float(label[:n].replace(",", "")), n
    except ValueError:
        return None


def scorecard_chart(spec, theme):
    """Proportional stacked bars of ahead / level / behind measure counts across the whole suite.

    Each row is 100 % of the measures compared for that row: Kumi's colour for ahead, the
    axis grey for level (under 10 % either way), and a darker neutral (OTHER) for behind,
    with the exact counts written next to every bar.
    """
    c = Canvas(theme, spec.get("width", WIDTH))
    c.heading(spec["title"], spec["subtitle"])
    rows = spec["rows"]
    size, row_h, thick = 12.5, 24, 14
    label_w = min(max(text_width(r["label"], size) for r in rows), c.w * 0.40)
    words_w = max(text_width(r["text"], size) for r in rows)
    left, right = PAD + label_w + 12, c.w - PAD - words_w - 12
    bar_w = max(right - left, 60.0)
    right = left + bar_w
    ahead_c = colour(spec.get("slot", 0), theme)
    level_c = c.t["grid"]
    behind_c = OTHER[theme]
    # Compact legend above the bars: swatch + plain ink/muted text (never text in a series colour).
    ly = c.y + 14
    lx = left
    for swatch, name in ((ahead_c, "Ahead"), (level_c, "Level"), (behind_c, "Behind")):
        c.add(f'<rect x="{num(lx)}" y="{num(ly - 9)}" width="10" height="10" rx="2" fill="{swatch}"/>')
        c.text(lx + 14, ly, name, 11.5, "muted")
        lx += 14 + text_width(name, 11.5) + 14
    y = ly + 14
    lines = [wrap(r["label"], size, label_w + 1) for r in rows]
    for r, label in zip(rows, lines):
        h = row_h + 14 * (len(label) - 1)
        mid = y + h / 2
        for k, line in enumerate(label):
            c.text(left - 12, mid + 4.5 + 14 * (k - (len(label) - 1) / 2), line, size, anchor="end", weight="600" if r.get("bold") else None)
        total = max(r["ahead"] + r["level"] + r["behind"], 1)
        x = left
        segs = [(r["ahead"], ahead_c), (r["level"], level_c), (r["behind"], behind_c)]
        active = [(n, fill) for n, fill in segs if n > 0]
        for idx, (count, fill) in enumerate(active):
            w = bar_w * (count / total)
            if idx == len(active) - 1:
                w = max(left + bar_w - x, 0.0)
            if w > 0:
                c.add(f'<rect x="{num(x)}" y="{num(mid - thick / 2)}" width="{num(w)}" height="{num(thick)}" fill="{fill}"/>')
                x += w
        c.text(right + 12, mid + 4.5, r["text"], size, "ink" if r.get("bold") else "muted")
        y += h
        if r.get("divider"):
            c.line(PAD, y + 4, c.w - PAD, y + 4, "grid", 1.0)
            y += 10
    c.y = y + 10
    desc = " ".join(f"{r['label']}: {r['text']}." for r in rows)
    return c.finish(spec.get("caption", ""), spec["title"], desc)


def grid_bars_chart(spec, theme):
    """A 2-column grid of zero-based horizontal bar panels inside one cohesive figure.

    Used for multi-metric aggregate views (such as the AI agent benchmark: wall time, API cost
    and local CPU across stacks) where each panel has its own unit and linear axis from zero.
    """
    c = Canvas(theme, spec.get("width", 680))
    c.heading(spec["title"], spec["subtitle"])
    panels = spec["panels"]
    colours = colours_of(spec, [r["id"] for p in panels for r in p["rows"]])
    cols = 2
    gutter = 28.0
    col_w = (c.w - 2 * PAD - gutter) / cols
    row_h, thick, name_size, val_size = 22.0, 13.0, 12.0, 11.5
    c.y += 6
    for row_start in range(0, len(panels), cols):
        row_panels = panels[row_start : row_start + cols]
        max_rows = max(len(p["rows"]) for p in row_panels)
        y_head = c.y
        y_bars = y_head + 22.0
        panel_bottom = y_bars + row_h * max_rows
        for col_idx, panel in enumerate(row_panels):
            px0 = PAD + col_idx * (col_w + gutter)
            px1 = px0 + col_w
            c.text(px0, y_head + 13, panel["label"], 12.5, weight="600")
            rows = panel["rows"]
            name_w = min(max(text_width(r["name"], name_size) for r in rows), col_w * 0.30)
            val_w = max(text_width(r["text"], val_size) for r in rows)
            left = px0 + name_w + 8
            bar_w = max(px1 - left - val_w - 10, 40.0)
            vals = [r["value"] for r in rows if r.get("value") is not None]
            top = max(vals) if vals else 1.0
            ticks, labels = nice_axis(top, bar_w, panel.get("unit", ""), size=10.5)
            axis_top = ticks[-1] or 1.0
            scale = bar_w / axis_top
            y0 = y_bars
            y1 = y0 + row_h * len(rows)
            for t, lbl in zip(ticks, labels):
                tx = left + t * scale
                c.line(tx, y0, tx, y1, "axis" if t == 0 else "grid")
                anchor = "start" if t == 0 else ("end" if t == ticks[-1] else "middle")
                c.text(tx, y1 + 13, lbl, 10.5, "muted", anchor=anchor)
            for idx, r in enumerate(rows):
                mid = y0 + idx * row_h + row_h / 2
                bold = "600" if r["id"] == "kumi" else None
                c.text(left - 8, mid + 4, r["name"], name_size, anchor="end", weight=bold)
                v = r.get("value")
                if v is None:
                    c.text(left + 6, mid + 4, r["text"], val_size, "muted")
                else:
                    w = max(v * scale, 1.5) if v > 0 else 0.0
                    if w > 0:
                        c.bar(left, mid - thick / 2, w, thick, colour(colours[r["id"]], theme))
                    c.text(left + w + 6, mid + 4, r["text"], val_size, "ink" if bold else "muted", weight=bold)
        c.y = panel_bottom + 32.0
    desc = " ".join(f"{p['label']}: " + ", ".join(f"{r['name']} {r['text']}" for r in p["rows"]) + "." for p in panels)
    return c.finish(spec.get("caption", ""), spec["title"], desc)


def render(spec, theme):
    """spec["kind"]: "bars" (default), "dots" (log axis), "lines" (log axes, one line per framework over the panels),
    "trend", "versus" (the framework under test against the best other, a row per measure), "scorecard"
    (proportional stacked ahead/level/behind bars) or "grid_bars" (2-column grid of zero-based bar panels).

    Every kind: "slots": {framework id: colour slot} gives the colours (else `slots` decides from the ids).
    bars only: "width" and "compact" (see `compact`) draw the small chart for the project README.

    bars and dots:  title, subtitle, unit, caption, panels: [{label, rows: [{id, name, value, text,
                    low?, high?, note?, parts?}]}]   (value None: the row says `text` and has no mark)
                    bars: a row with above=True is a second bar of the framework before it: its name stands
                    above the bar, and light=True draws it in the lighter shade of the framework's colour.
                    lines: a row with series="<key>" is a second line of its framework: same colour, dashed.
    trend:          title, subtitle, caption, runs: [{label, sub?}], series: [{id, name, values, text}]
    versus:         title, subtitle, caption, rows: [{label, where: "ahead" | "behind" | "level", times (>= 1), text, group?, bold?, divider?}]
                    (rows that follow each other with one "group" stand under that name: a measure, a row per framework)
    scorecard:      title, subtitle, caption, rows: [{label, ahead, level, behind, text, bold?, divider?}]
    grid_bars:      title, subtitle, caption, width?, panels: [{label, unit, rows: [{id, name, value, text}]}]
    """
    kind = spec.get("kind", "bars")
    return {
        "bars": bar_chart,
        "dots": dot_chart,
        "lines": line_chart,
        "trend": trend_chart,
        "versus": versus_chart,
        "scorecard": scorecard_chart,
        "grid_bars": grid_bars_chart,
    }[kind](spec, theme)
