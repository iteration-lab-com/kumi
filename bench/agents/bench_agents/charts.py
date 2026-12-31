"""Charts of a run: cost, time and tasks solved per stack, a panel per model. Drawn with the
chart code of bench/compare (the same colours per framework, the same rules), from the numbers
of summary.json. SVG, written twice: for a light and for a dark page."""

import importlib.util
import math
from pathlib import Path

from . import paths

NAMES = {"kumi": "Kumi", "axum": "axum", "express": "Express", "hono": "Hono", "rails": "Rails"}


def drawing():
    spec = importlib.util.spec_from_file_location("compare_charts", paths.COMPARE / "charts.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def money(x):
    return f"${x:.4f}" if x < 0.01 else (f"${x:.3f}" if x < 1 else f"${x:.2f}")


def _geomean(values):
    pos = [v for v in values if v is not None and v > 0]
    return math.exp(sum(math.log(v) for v in pos) / len(pos)) if pos else None


def specs(s):
    """{key: chart dictionary} for a summary. With an earlier run beside this one, every panel has,
    per stack, the earlier runs' bars (oldest first) and then this run's, each named with its run:
    a stack that was run three times has three bars, never one in place of the others."""
    besides = s.get("beside") or []
    by = {(b["model"], b["stack"]): b for b in s["by_model_stack"]}
    earlier = [(b["name"], {(x["model"], x["stack"]): x for x in b["by_model_stack"]}) for b in besides]
    everything = list(by.values()) + [x for _, rows in earlier for x in rows.values()]
    attempts = sorted({b["attempts"] for b in everything})
    per = f"{attempts[0]}" if len(attempts) == 1 else f"{attempts[0]} to {attempts[-1]}"
    sub = f"{len(s['tasks'])} tasks on the same app in each stack; {per} attempts per model and stack."
    two = ""
    if besides:
        names = ", ".join(name for name, _ in earlier)
        two = f" Bars named after another run ({names}) are " + ("that earlier run's; it differs" if len(earlier) == 1 else "those earlier runs'; they differ") + " from this one as the report says."
    stacks = list(s["stacks"]) + sorted({k[1] for _, rows in earlier for k in rows} - set(s["stacks"]), key=lambda x: (x != "kumi", x))

    def panels(value, text, low=None, high=None):
        out = []
        for model in s["models"]:
            rows = []
            # Per stack: its earlier runs, oldest first, then this run. A stack that was run three times has three bars.
            series = []
            for stack in stacks:
                series += [(stack, rows_of[(model, stack)], name) for name, rows_of in earlier if (model, stack) in rows_of]
                if stack in s["stacks"]:
                    series.append((stack, by.get((model, stack)), "this run" if besides else ""))
            for stack, b, which in series:
                name = NAMES.get(stack, stack) + (f", {which}" if which else "")
                if b is None or value(b) is None:
                    rows.append({"id": stack, "name": name, "value": None, "text": "no attempt yet"})
                    continue
                row = {"id": stack, "name": name, "value": value(b), "text": text(b)}
                if low and high:
                    row["low"], row["high"] = low(b), high(b)
                rows.append(row)
            out.append({"label": model.split(":", 1)[1] + f" ({model.split(':', 1)[0]})", "rows": rows})
        return out

    # Aggregate overview across all tested models: one bar per stack (latest run per stack).
    latest = {}
    for _, rows_of in earlier:
        latest.update(rows_of)
    latest.update(by)
    agg_panels = []
    if len(s["models"]) >= 2:
        solved_rows, cost_rows, time_rows, round_rows = [], [], [], []
        for stack in stacks:
            items = [latest[(m, stack)] for m in s["models"] if (m, stack) in latest]
            name = NAMES.get(stack, stack)
            if not items:
                continue
            tot_s = sum(b["solved"] for b in items)
            tot_a = sum(b["attempts"] for b in items)
            rate = 100.0 * tot_s / tot_a if tot_a else None
            solved_rows.append({"id": stack, "name": name, "value": rate, "text": f"{tot_s} of {tot_a} ({rate:.0f}%)" if rate is not None else "no attempt"})
            gc = _geomean([b.get("median_cost") for b in items])
            cost_rows.append({"id": stack, "name": name, "value": gc, "text": money(gc) if gc is not None else "n/a"})
            gt = _geomean([b.get("median_seconds") for b in items])
            time_rows.append({"id": stack, "name": name, "value": gt, "text": f"{gt:.0f} s" if gt is not None else "n/a"})
            rds = [b.get("check_failed_per_attempt") for b in items if b.get("check_failed_per_attempt") is not None]
            mr = sum(rds) / len(rds) if rds else None
            round_rows.append({"id": stack, "name": name, "value": mr, "text": f"{mr:.2f}" if mr is not None else "n/a"})
        if solved_rows:
            agg_panels = [
                {"label": f"Tasks solved across all {len(s['models'])} models (longer is better)", "rows": solved_rows},
                {"label": f"Geometric mean cost across all {len(s['models'])} models ($, shorter is better)", "rows": cost_rows},
                {"label": f"Geometric mean time across all {len(s['models'])} models (s, shorter is better)", "rows": time_rows},
            ]
            if any(r["value"] is not None for r in round_rows):
                agg_panels.append({"label": f"Mean failed check rounds across all {len(s['models'])} models (shorter is better)", "rows": round_rows})

    charts = {}
    if agg_panels:
        charts["overview"] = {
            "kind": "bars",
            "unit": "",
            "title": "All models at a glance: Kumi vs other stacks",
            "subtitle": f"Aggregated across all {len(s['models'])} tested models (latest run per stack). " + sub,
            "caption": "Cost and time are geometric means of each model's median so every model has equal weight regardless of price tier. Per-model panels are below." + two,
            "panels": agg_panels,
        }
    charts.update(
        {
            "cost": {
                "kind": "bars", "unit": "$", "title": "Cost of one attempt at a task", "subtitle": "Median per attempt, in dollars at API list prices. Shorter is better. " + sub,
                "caption": "The runs were made on subscriptions: the figure is what the tokens an attempt used cost at the provider's list prices, not what was paid. Each model has its own scale." + two,
                "panels": panels(lambda b: b["median_cost"], lambda b: money(b["median_cost"])),
            },
            "time": {
                "kind": "bars", "unit": "s", "title": "Time of one attempt at a task", "subtitle": "Median wall time of the agent, in seconds. Shorter is better. " + sub,
                "caption": "Wall time on a machine that was doing other work. It is mostly the model's answering time: see the report for the CPU time of each stack." + two,
                "panels": panels(lambda b: b["median_seconds"], lambda b: f"{b['median_seconds']:.0f} s"),
            },
            "solved": {
                "kind": "bars", "unit": "%", "title": "Attempts that solved their task", "subtitle": "Every hidden check passed against the built and running app. Longer is better. " + sub,
                "caption": "The thin line is the 95 % interval of the rate. Where the lines of two stacks overlap, this run cannot rank them." + two,
                "panels": panels(lambda b: 100 * b["rate"], lambda b: f"{b['solved']} of {b['attempts']}", lambda b: 100 * b["low"], lambda b: 100 * b["high"]),
            },
        }
    )
    if any(b.get("check_failed_per_attempt") is not None for b in everything):
        charts["rounds"] = {
            "kind": "bars", "unit": "", "title": "Failed check rounds per attempt", "subtitle": "How often the agent ran the project's own build, check or tests and they failed, mean per attempt. Shorter is better. " + sub,
            "caption": "Counted from the transcripts, the same way for every stack: a non-zero exit code, or a failure in the words of the stack's tools." + two,
            "panels": panels(lambda b: b.get("check_failed_per_attempt"), lambda b: f"{b['check_failed_per_attempt']:.2f}"),
        }
    return charts


def picture(key, alt, width):
    return f'<picture>\n  <source media="(prefers-color-scheme: dark)" srcset="charts/{key}-dark.svg">\n  <img alt="{alt}" src="charts/{key}-light.svg" width="{width}">\n</picture>\n'


def write(out, s):
    """Write <out>/charts/*.svg; returns the markdown that shows them, or "" when there is nothing to draw."""
    if not s.get("by_model_stack") or (len(s.get("stacks") or []) < 2 and not s.get("beside")):
        return ""
    draw = drawing()
    folder = Path(out) / "charts"
    folder.mkdir(exist_ok=True)
    shown = []
    for key, spec in specs(s).items():
        for theme in ("light", "dark"):
            (folder / f"{key}-{theme}.svg").write_text(draw.render(spec, theme))
        shown.append(picture(key, spec["title"] + ", per stack and model", draw.WIDTH))
    return "\n".join(shown)
