"""The report: report.md for people, summary.json for whatever draws charts.

Everything here is computed from attempts.jsonl (and gaps.jsonl, run.json), so a report can be
rewritten at any time (`run.py --report`). Dollars are computed here, from the tokens of each
attempt and the prices in prices.json as they are when the report is written: a corrected price
corrects every attempt.
"""

import datetime
import json
import math
import statistics
from pathlib import Path

from . import paths, prices, tasks


def read(out):
    records = []
    file = Path(out) / "attempts.jsonl"
    if file.is_file():
        for line in file.read_text().splitlines():
            if line.strip():
                r = json.loads(line)
                if r.get("finished"):
                    records.append(price(r))
    return records


def price(r):
    """Dollars of an attempt at the list prices of prices.json, whatever the record said when it was written."""
    if r.get("builtin"):
        return r
    agent = r["agent"]
    computed = prices.cost_of_run(agent.get("model"), agent.get("tokens"), agent.get("tokens_by_model"))
    if computed is not None:
        r["cost_usd"], r["cost_source"] = computed, "prices.json"
    elif agent.get("cost_usd") is not None:
        r["cost_usd"], r["cost_source"] = agent["cost_usd"], "tool"
    else:
        r["cost_usd"], r["cost_source"] = None, "unknown"
    return r


def read_gaps(out):
    file = Path(out) / "gaps.jsonl"
    return [json.loads(line) for line in file.read_text().splitlines() if line.strip()] if file.is_file() else []


def wilson(k, n, z=1.96):
    """The 95 % Wilson interval for k successes in n attempts, as (low, high) fractions."""
    if n == 0:
        return 0.0, 1.0
    p = k / n
    centre = p + z * z / (2 * n)
    spread = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n))
    return max(0.0, (centre - spread) / (1 + z * z / n)), min(1.0, (centre + spread) / (1 + z * z / n))


def median(values):
    values = [v for v in values if v is not None]
    return statistics.median(values) if values else None


def pct(x):
    return f"{100 * x:.0f} %"


def secs(x):
    return "–" if x is None else (f"{x:.0f} s" if x < 120 else f"{x / 60:.1f} min")


def usd(x):
    return "–" if x is None else (f"${x:.3f}" if x < 1 else f"${x:.2f}")


def num(x, digits=1):
    return "–" if x is None else f"{x:.{digits}f}"


def group(records, *fields):
    out = {}
    for r in records:
        out.setdefault(tuple(r[f] for f in fields), []).append(r)
    return out


def own_seconds(r):
    """What the project's own build, check and tests took when the harness ran them after the agent."""
    s = (r.get("judge") or {}).get("seconds") or {}
    parts = [s.get(k) for k in ("build", "check", "test")]
    return round(sum(p for p in parts if p is not None), 2) if any(p is not None for p in parts) else None


def stats(rs):
    """What a set of attempts says."""
    n = len(rs)
    solved = [r for r in rs if r["solved"]]
    low, high = wilson(len(solved), n)
    costs = [r.get("cost_usd") for r in rs]
    tokens = [sum((r["agent"].get("tokens") or {}).get(k, 0) for k in ("input", "cached_input", "cache_write", "output")) for r in rs if r["agent"].get("tokens")]
    res = [r["agent"].get("resources") or {} for r in rs]
    own = [x for x in (own_seconds(r) for r in rs) if x is not None]
    return {
        "attempts": n,
        "solved": len(solved),
        "rate": len(solved) / n if n else 0,
        "low": low,
        "high": high,
        "median_seconds": median([r["seconds"] for r in rs]),
        "median_cost": median(costs),
        "median_seconds_solved": median([r["seconds"] for r in solved]),
        "median_cost_solved": median([r.get("cost_usd") for r in solved]),
        "median_tokens": median(tokens),
        "median_steps": median([r["agent"].get("steps") for r in rs]),
        "check_failed_per_attempt": (lambda xs: round(statistics.mean(xs), 2) if xs else None)([r["agent"]["check_failed"] for r in rs if r["agent"].get("check_failed") is not None]),
        "check_runs_per_attempt": (lambda xs: round(statistics.mean(xs), 2) if xs else None)([r["agent"]["check_runs"] for r in rs if r["agent"].get("check_runs") is not None]),
        # Calls of a framework's own `docs` command, where the stack has one and the attempts were counted for it.
        "docs_counted": sum(1 for r in rs if r["agent"].get("docs_runs") is not None),
        "docs_attempts": sum(1 for r in rs if r["agent"].get("docs_runs")),
        "docs_runs": sum(r["agent"].get("docs_runs") or 0 for r in rs),
        "docs_bytes": sum(r["agent"].get("docs_bytes") or 0 for r in rs),
        "median_cpu_seconds": median([x.get("cpu_seconds") for x in res]),
        "max_memory_mb": max([x["memory_peak_mb"] for x in res if x.get("memory_peak_mb") is not None], default=None),
        "median_own_checks_seconds": median([own_seconds(r) for r in rs]),
        "own_checks_seconds_range": [min(own, default=None), max(own, default=None)],
        "median_judge_build_seconds": median([((r.get("judge") or {}).get("seconds") or {}).get("build") for r in rs]),
        "median_load": median([(r.get("load_before") or [None])[0] for r in rs]),
        "false_greens": sum(1 for r in rs if r["false_green"]),
        "stopped_red": sum(1 for r in rs if not r["own_green"]),
        "agent_not_completed": sum(1 for r in rs if r["agent"].get("exit") != "completed"),
        "exits": {e: sum(1 for r in rs if r["agent"].get("exit") == e) for e in sorted({r["agent"].get("exit") or "?" for r in rs}) if e != "completed"},
        "total_cost": sum(c for c in costs if c is not None),
        "cost_unknown": sum(1 for c in costs if c is None),
    }


def stack_order(stacks):
    return sorted(stacks, key=lambda s: (s != "kumi", s))


def summary(out):
    records = read(out)
    run = {}
    if (Path(out) / "run.json").is_file():
        run = json.loads((Path(out) / "run.json").read_text())
    agents = [r for r in records if not r.get("builtin")] or records
    order = list(run.get("models") or {})
    models = sorted({r["model"] for r in agents}, key=lambda m: (order.index(m) if m in order else len(order), m))
    # What the run set out to do (run.json's plan), so that a report of an unfinished run shows what is missing.
    plan = run.get("plan") or {}
    stacks = stack_order({r["stack"] for r in agents} | set(plan.get("stacks") or []))
    known = {t.id: t for t in tasks.all_tasks()}
    wanted = {r["task"] for r in agents} | set(plan.get("tasks") or [])
    task_ids = [t for t in known if t in wanted] + sorted(wanted - set(known))
    cells = []
    for (model, stack, task), rs in sorted(group(agents, "model", "stack", "task").items()):
        cells.append({
            "model": model, "stack": stack, "task": task, "kind": rs[0]["kind"], "attempts": len(rs), "solved": sum(r["solved"] for r in rs),
            "false_greens": sum(r["false_green"] for r in rs), "stopped_red": sum(not r["own_green"] for r in rs),
            "seconds": [r["seconds"] for r in rs], "cost_usd": [r.get("cost_usd") for r in rs],
            "cpu_seconds": [(r["agent"].get("resources") or {}).get("cpu_seconds") for r in rs],
            "load": [(r.get("load_before") or [None])[0] for r in rs],
            "exits": [r["agent"].get("exit") for r in rs],
            "changed_nothing": sum(1 for r in rs if not r["solved"] and not (r.get("diff") or {}).get("files")),
            "checks": [f"{r['checks_passed']}/{r['checks_total']}" for r in rs],
            "failed_checks": sorted({c for r in rs for c in r["judge"]["checks_failed"]}),
        })
    by_model_stack = [{"model": m, "stack": s, **stats(rs)} for (m, s), rs in sorted(group(agents, "model", "stack").items())]
    by_kind = [{"model": m, "stack": s, "kind": k, **stats(rs)} for (m, s, k), rs in sorted(group(agents, "model", "stack", "kind").items())]
    # What the tools themselves said the runs cost, beside what the price table gives for their tokens.
    cost_check = []
    for model in models:
        both = [(r["cost_usd"], r["agent"]["cost_usd"]) for r in agents if r["model"] == model and r.get("cost_source") == "prices.json" and r["agent"].get("cost_usd") is not None]
        if both:
            cost_check.append({"model": model, "attempts": len(both), "computed": round(sum(a for a, _ in both), 4), "tool_reported": round(sum(b for _, b in both), 4)})
    gaps = read_gaps(out)
    # Earlier runs shown beside this one, oldest first (run.json holds one folder, or a list of them).
    beside = []
    for link in ([run["beside"]] if isinstance(run.get("beside"), str) else run.get("beside") or []):
        folder = (Path(out) / link).resolve()
        earlier = [r for r in read(folder) if not r.get("builtin") and r["model"] in models and r["task"] in task_ids]
        if earlier:
            info = json.loads((folder / "run.json").read_text()) if (folder / "run.json").is_file() else {}
            beside.append({"name": folder.name, "link": link, "note": info.get("note", ""), "attempts": len(earlier), "first": min(r["started"] for r in earlier),
                           "by_model_stack": [{"model": m, "stack": s, **stats(rs)} for (m, s), rs in sorted(group(earlier, "model", "stack").items())]})
    beside.sort(key=lambda b: b["first"])
    planned = {m: len(task_ids) * len(stacks) for m in models}
    return {
        "generated": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "run": run,
        "models": models,
        "stacks": stacks,
        "tasks": [{"id": t, "kind": known[t].kind if t in known else "", "difficulty": known[t].difficulty if t in known else "", "title": known[t].title if t in known else t} for t in task_ids],
        "attempts": len(agents),
        "first": min((r["started"] for r in agents), default=None),
        "last": max((r["started"] for r in agents), default=None),
        "cells_per_model": {m: {"with_an_attempt": len({(r["task"], r["stack"]) for r in agents if r["model"] == m}), "of": planned[m], "attempts": sum(1 for r in agents if r["model"] == m),
                                "tasks_complete": [t for t in task_ids if all(any(r["model"] == m and r["task"] == t and r["stack"] == st for r in agents) for st in stacks)],
                                "cells_missing": [f"{t} · {st}" for t in task_ids for st in stacks if not any(r["model"] == m and r["task"] == t and r["stack"] == st for r in agents)]} for m in models},
        "cost_sources": {src: sum(1 for r in agents if r.get("cost_source") == src) for src in sorted({r.get("cost_source") for r in agents if r.get("cost_source")})},
        "cost_check": cost_check,
        "load": {"median": median([(r.get("load_before") or [None])[0] for r in agents]), "lowest": min([r["load_before"][0] for r in agents if r.get("load_before")], default=None), "highest": max([r["load_before"][0] for r in agents if r.get("load_before")], default=None),
                 "lock_wait_seconds": round(sum(r.get("lock_wait_seconds") or 0 for r in agents), 1)},
        "gaps": gaps,
        "beside": beside,
        "cells": cells,
        "by_model_stack": by_model_stack,
        "by_stack": [{"stack": s, **stats(rs)} for (s,), rs in sorted(group(agents, "stack").items())],
        "by_kind": by_kind,
    }


def table(header, rows):
    lines = ["| " + " | ".join(header) + " |", "|" + "|".join("---" for _ in header) + "|"]
    lines += ["| " + " | ".join(str(c) for c in row) + " |" for row in rows]
    return "\n".join(lines)


def uncertainty(s):
    """In plain words: what a difference in this report means and what it does not."""
    per_cell = sorted({c["attempts"] for c in s["cells"]})
    lines = ["## What these numbers can and cannot show", ""]
    if not s["cells"]:
        return ""
    n = per_cell[0] if len(per_cell) == 1 else None
    lines.append("Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.")
    lines.append("")
    if n == 1:
        lo1, hi1 = wilson(1, 1)
        lo0, hi0 = wilson(0, 1)
        lines.append(f"- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from {pct(lo1)} to {pct(hi1)}; one that did not, with {pct(lo0)} to {pct(hi0)}. "
                     "So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.")
    elif n:
        examples = ", ".join(f"{k} of {n} is {pct(wilson(k, n)[0])} to {pct(wilson(k, n)[1])}" for k in sorted({0, n // 2, n}))
        lines.append(f"- **One cell of the matrix** (one task, one stack, one model) has {n} attempts. The 95 % interval of such a cell: {examples}. " + ("A single cell says almost nothing; do not compare cells." if n < 10 else "Compare cells only when their intervals do not overlap."))
    else:
        lines.append(f"- **Cells of the matrix** have between {per_cell[0]} and {per_cell[-1]} attempts (the run was stopped early, or is on its second round). A cell with one attempt shows that something can happen, not how often.")
    pooled = [b for b in s["by_model_stack"]]
    if pooled:
        biggest = max(b["attempts"] for b in pooled)
        # The smallest difference between two stacks with this many attempts each that a two-sided test at 5 % would call real, around 50 %.
        need = 1.96 * math.sqrt(2 * 0.25 / biggest)
        lines.append(f"- **A stack's total for one model** pools its tasks: up to {biggest} attempts. With that many, two stacks have to differ by about {100 * min(need, 1):.0f} percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.")
        for model in s["models"]:
            rows = sorted((b for b in pooled if b["model"] == model), key=lambda b: -b["rate"])
            if len(rows) < 2:
                continue
            best = rows[0]
            apart = [b["stack"] for b in rows[1:] if b["high"] < best["low"]]
            lines.append(f"- **{model}**: " + (f"{best['stack']} is ahead of {', '.join(apart)} by more than chance; no other pair of stacks can be ranked from this run." if apart else "no two stacks can be ranked from this run: every interval overlaps the best one's."))
    across = s.get("by_stack") or []
    if len(s["models"]) > 1 and len(across) > 1:
        rows = sorted(across, key=lambda b: -b["rate"])
        best = rows[0]
        apart = [b["stack"] for b in rows[1:] if b["high"] < best["low"]]
        lines.append(f"- **All models together** ({best['attempts']} attempts for the stack with the most): " + (f"{best['stack']} is ahead of {', '.join(apart)} by more than chance." if apart else "no two stacks can be ranked.") + " This sum mixes models and tools of different strength and is not a rate anyone will meet in practice; it is here only because it is the largest sample the run has.")
    lines.append("- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.")
    lines.append("- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.")
    lines.append("- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.")
    lines.append("- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.")
    return "\n".join(lines)


def machine_section(s):
    """Wall time on a machine that does other work: what was recorded, and what it does to a comparison of stacks."""
    load = s.get("load") or {}
    if load.get("median") is None:
        return []
    m = (s.get("run") or {}).get("machine") or {}
    threads = m.get("threads")
    out = ["## The machine, and what its load does to the times", ""]
    out.append(f"The machine did other work during the whole run. Its one-minute load average when an attempt started was between {num(load['lowest'])} and {num(load['highest'])}, median {num(load['median'])}" + (f", on {threads} hardware threads" if threads else "")
               + f" (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: {secs(load.get('lock_wait_seconds'))} in all, not part of any attempt's time.")
    out.append("")
    rows, share = [], {}
    for b in s.get("by_stack") or []:
        if b["median_cpu_seconds"] is not None and b["median_seconds"]:
            share[b["stack"]] = b["median_cpu_seconds"] / b["median_seconds"]
        lo, hi = b.get("own_checks_seconds_range") or (None, None)
        rows.append([b["stack"], b["attempts"], secs(b["median_seconds"]), num(b["median_cpu_seconds"]) + " s" if b["median_cpu_seconds"] is not None else "–", pct(share[b["stack"]]) if b["stack"] in share else "–",
                     (num(b["median_own_checks_seconds"]) + " s" if b["median_own_checks_seconds"] is not None else "–") + (f" ({num(lo)}–{num(hi)})" if lo is not None else ""), f"{b['max_memory_mb']} MB" if b["max_memory_mb"] is not None else "–", num(b["median_load"])])
    out += [table(["Stack", "Attempts", "Median wall time of the agent", "Median CPU time of the agent and everything it ran", "CPU time as a share of wall time", "The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest)", "Most memory any attempt used", "Median load at the start"], rows), ""]
    by = {b["stack"]: b for b in s.get("by_stack") or []}
    cpu = {k: v["median_cpu_seconds"] for k, v in by.items() if v["median_cpu_seconds"] is not None}
    if len(cpu) > 1:
        most, least = max(cpu, key=cpu.get), min(cpu, key=cpu.get)
        ranked = ", ".join(f"{k} {num(v)} s" for k, v in sorted(cpu.items(), key=lambda kv: -kv[1]))
        out.append(f"- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between {pct(min(share.values()))} and {pct(max(share.values()))} of the wall time. Per attempt, median: {ranked}.")
        out.append(f"- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for {most}, least for {least}. These wall times are therefore less favourable to {most} than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, {most}'s median attempt would be about {num(cpu[most] / 2)} s shorter on a quiet machine and {least}'s about {num(cpu[least] / 2)} s, of medians of {secs(by[most]['median_seconds'])} and {secs(by[least]['median_seconds'])}.")
        out.append("- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).")
        out.append("- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.")
        out.append("- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.")
    out.append("")
    return out


def gaps_section(s):
    gaps = s.get("gaps") or []
    out = ["## Gaps: when a provider said \"not now\"", ""]
    if not gaps:
        out += ["None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.", ""]
        return out
    out += ["An attempt that met a provider's usage or rate limit (or could not sign in) is not an attempt at the task: it is not in any table above, its time and tokens are counted nowhere, and it was made again from the start. They are listed here so that nobody takes them for failures of a stack.", ""]
    rows = [[g.get("at", ""), g.get("model", ""), (g.get("key") or "").split("|")[0] + " · " + ((g.get("key") or "||").split("|")[1]), g.get("kind", "limit"), g.get("try", ""), secs(g.get("seconds_lost")), str(g.get("message") or "").replace("|", "/").replace("\n", " ")[:160], g.get("then", "")] for g in gaps]
    out += [table(["When (UTC)", "Model", "Cell", "Kind", "Try", "Time lost", "What the tool said", "Then"], rows), ""]
    return out


def losses_section(s):
    """Every cell that was not solved, stack by stack, the first stack included: losses are reported like wins."""
    out = ["## Not solved, stack by stack", ""]
    lost = [c for c in s["cells"] if c["solved"] < c["attempts"]]
    if not lost:
        return out + ["Every attempt solved its task.", ""]
    out += ["Every cell with an attempt that did not solve its task. ⚑: the stack's own checks were green (a false green). Red: the agent stopped with the project's own checks failing. Changed nothing: the agent stopped without changing a file, so the green checks are those of the starting state and say nothing about the stack's checks. The checks are the hidden ones that failed (the first four).", ""]
    for stack in s["stacks"]:
        mine = [c for c in lost if c["stack"] == stack]
        total = sum(c["attempts"] for c in s["cells"] if c["stack"] == stack)
        missed = sum(c["attempts"] - c["solved"] for c in mine)
        out += [f"### {stack}: {missed} of {total} attempts not solved", ""]
        if not mine:
            out += ["None.", ""]
            continue
        rows = []
        for c in mine:
            marks = ("⚑ " if c["false_greens"] else "") + ("red " if c["stopped_red"] else "") + ("changed nothing " if c.get("changed_nothing") else "")
            exits = sorted({e for e in c["exits"] if e and e != "completed"})
            rows.append([c["model"], c["task"], f"{c['attempts'] - c['solved']} of {c['attempts']}", marks.strip() or "", ", ".join(exits), ", ".join(c["checks"]), "; ".join(c["failed_checks"][:4]) + (f"; and {len(c['failed_checks']) - 4} more" if len(c["failed_checks"]) > 4 else "")])
        out += [table(["Model", "Task", "Not solved", "", "Agent stopped by", "Hidden checks passed", "Failed"], rows), ""]
    return out


def standing_section(s):
    """Per model: the stacks in order by solved, by time and by cost, in the same words for whoever is first or last."""
    out = ["## In short", "", "Per model, the stacks from best to worst on each measure. Orders are of this sample; whether a difference is more than chance is in the last section.", ""]
    rows = []
    for model in s["models"]:
        mine = [b for b in s["by_model_stack"] if b["model"] == model]
        if len(mine) < 2:
            continue
        n = {b["attempts"] for b in mine}
        solved = ", ".join(f"{b['stack']} {b['solved']}/{b['attempts']}" for b in sorted(mine, key=lambda b: (-b["rate"], b["stack"])))
        timed = [b for b in mine if b["median_seconds"] is not None]
        times = ", ".join(f"{b['stack']} {secs(b['median_seconds'])}" for b in sorted(timed, key=lambda b: b["median_seconds"]))
        costed = [b for b in mine if b["median_cost"] is not None]
        costs = ", ".join(f"{b['stack']} {usd(b['median_cost'])}" for b in sorted(costed, key=lambda b: b["median_cost"]))
        greens = ", ".join(f"{b['stack']} {b['false_greens']}" for b in sorted(mine, key=lambda b: (b["false_greens"], b["stack"])))
        rows.append([model + ("" if len(n) == 1 else " (unequal numbers of attempts: incomplete)"), solved, times, costs, greens])
    if not rows:
        return []
    out += [table(["Model", "Solved (most first)", "Median time per attempt (fastest first)", "Median cost per attempt (cheapest first)", "False greens (fewest first)"], rows), ""]
    return out


def beside_rows(s, model):
    """For one model: every stack with its runs, the oldest run first and this run last, as
    (stack, which run, numbers). The stacks of this run come first."""
    rows = []
    mine = [x["stack"] for x in s["by_model_stack"] if x["model"] == model]
    seen = {x["stack"] for b in s.get("beside") or [] for x in b["by_model_stack"] if x["model"] == model}
    for stack in mine + sorted(seen - set(mine), key=lambda x: (x != "kumi", x)):
        for b in s.get("beside") or []:
            rows += [(stack, b["name"], x) for x in b["by_model_stack"] if x["model"] == model and x["stack"] == stack]
        rows += [(stack, "this run", x) for x in s["by_model_stack"] if x["model"] == model and x["stack"] == stack]
    return rows


def docs_cells(x):
    """Two cells: attempts that called a framework's `docs` command, and what it printed in all."""
    if not x.get("docs_counted"):
        return ["–", "–"]
    return [f"{x['docs_attempts']} of {x['docs_counted']}" + (f" ({x['docs_runs']} call{'s' if x['docs_runs'] != 1 else ''})" if x["docs_runs"] else ""), f"{x['docs_bytes'] / 1024:.1f} KB" if x["docs_bytes"] else "0"]


def beside_section(s):
    besides = s.get("beside") or []
    if not besides:
        return []
    mine = sorted({x["stack"] for x in s["by_model_stack"]})
    theirs = sorted({x["stack"] for b in besides for x in b["by_model_stack"]})
    only_earlier = [x for x in theirs if x not in mine]
    names = [b["name"] for b in besides]
    out = [f"## Beside the run{'s' if len(names) > 1 else ''} of {' and '.join(names)}", ""]
    out.append("The rows named after another run are from " + " and ".join(f"[{b['name']}]({b['link']}/report.md)" for b in besides) + ": other attempts, made at another time. **They are not a rerun.** What differs between the runs is in the note at the top of this report.")
    for b in besides:
        if b.get("note"):
            out.append(f"- The note of `{b['name']}`: \"{b['note']}\"")
    if only_earlier:
        out.append("")
        out.append(f"**{', '.join(only_earlier)} {'was' if len(only_earlier) == 1 else 'were'} not run again**: {'its' if len(only_earlier) == 1 else 'their'} rows are an earlier run's, on the tasks and models of this one. A difference between a row of this run and a row of an earlier one is a difference between two runs as well as between two stacks.")
    out.append("")
    counted = any(x.get("docs_counted") for x in s["by_model_stack"] + [x for b in besides for x in b["by_model_stack"]])
    for model in s["models"]:
        rows = []
        for stack, which, x in beside_rows(s, model):
            rows.append([stack, which, f"{x['solved']} of {x['attempts']}", secs(x["median_seconds"]), usd(x["median_cost"]), num(x.get("check_failed_per_attempt"), 2), x["false_greens"]] + (docs_cells(x) if counted else []))
        if rows:
            out += [f"### {model}", "", table(["Stack", "Run", "Solved", "Median time", "Median cost", "Failed check rounds per attempt", "False greens"] + (["Attempts that asked the framework's `docs` command", "What it printed, all attempts"] if counted else []), rows), ""]
    out += ["A failed check round is a run of the project's own build, check or tests by the agent that failed (counted from the transcripts, the same way for every stack; see `bench_agents/rounds.py`).", ""]
    if counted:
        out += ["The last two columns count, from the transcripts, the calls of a framework's own documentation command (`kumi docs ...`; the other four stacks have none) and the bytes they put into the agent's conversation. – : not counted for that run (its transcripts are not kept with the results, and the count was added later).", ""]
    return out


def render(s):
    run = s.get("run") or {}
    out = ["# Agents on the same tasks, stack by stack", ""]
    if run.get("note"):
        out += [f"**{run['note']}**", ""]
    m = run.get("machine") or {}
    settings = run.get("settings") or {}
    out.append(f"{s['attempts']} attempts{' so far, of a plan of' if (run.get('plan') and any(c['with_an_attempt'] != c['of'] for c in (s.get('cells_per_model') or {}).values())) else ':'} {len(s['tasks'])} tasks, {len(s['stacks'])} stacks ({', '.join(s['stacks'])}), {len(s['models'])} model{'s' if len(s['models']) != 1 else ''}. "
               + (f"First attempt started {s.get('first') or run.get('started', '')}, the last one {s.get('last', '')} (UTC), on {m.get('cpu', 'an unnamed CPU')} ({m.get('threads')} threads, {m.get('memory_gb')} GB), using {run.get('cpus_used')} threads. " if m else "")
               + (f"Limits per attempt: {settings.get('timeout')} s, {settings.get('max_steps')} actions, ${settings.get('attempt_usd')}" + (f", {settings.get('memory_mb')} MB of memory and {settings.get('cpu_seconds')} s of CPU time for the agent and everything it starts ({run.get('quota', '?')})" if settings.get("memory_mb") is not None else "") + ". " if settings else ""))
    out.append("")
    per_model = s.get("cells_per_model") or {}
    for model in s["models"]:
        info = (run.get("models") or {}).get(model) or {}
        c = per_model.get(model) or {}
        state = ""
        if c:
            rounds, rest = divmod(c["attempts"], c["of"]) if c["of"] else (0, 0)
            state = f": {c['with_an_attempt']} of {c['of']} cells have an attempt" + (" (complete)" if c["with_an_attempt"] == c["of"] else " (**incomplete**: the run was still going, or was stopped)") + (f"; {c['attempts']} attempts in all" if c["attempts"] != c["with_an_attempt"] else "")
        out.append(f"- `{model}`, {info.get('version') or info.get('runner') or ''}{state}")
        if c and c["with_an_attempt"] != c["of"]:
            done = c.get("tasks_complete") or []
            part = sorted({x.split(" · ")[0] for x in c.get("cells_missing") or []} - {t["id"] for t in s["tasks"] if t["id"] not in {r["task"] for r in s["cells"] if r["model"] == model}})
            out.append(f"  - Tasks attempted on every stack: {', '.join(done) or 'none'}." + (f" Attempted on some stacks only: {', '.join(part)} (compare stacks on the complete tasks only)." if part else ""))
    sources = s.get("cost_sources") or {}
    out.append("")
    if sources.get("prices.json"):
        out.append(f"**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read {run.get('prices_date', '?')} from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.")
    for c in s.get("cost_check") or []:
        diff = (c["computed"] - c["tool_reported"]) / c["tool_reported"] if c["tool_reported"] else 0
        out.append(f"- `{c['model']}`: the tool's own figure for the same {c['attempts']} attempts adds up to {usd(c['tool_reported'])}; the price table gives {usd(c['computed'])} ({'the same' if abs(diff) < 0.005 else f'{100 * diff:+.1f} %'}).")
    if sources.get("tool"):
        out.append(f"- The cost of {sources['tool']} attempt{'s' if sources['tool'] != 1 else ''} is the tool's own figure: the model has no price in `prices.json`.")
    if sources.get("unknown"):
        out.append(f"- The cost of {sources['unknown']} attempt{'s' if sources['unknown'] != 1 else ''} is unknown (no price for the model, or the tool reported no tokens).")
    out += ["", "A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.", ""]

    out += standing_section(s)
    out += beside_section(s)
    out += ["## By model and stack", "", "Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.", ""]
    rows = []
    for b in s["by_model_stack"]:
        rows.append([b["model"], b["stack"], f"{b['solved']} of {b['attempts']}", f"{pct(b['rate'])} ({pct(b['low'])}–{pct(b['high'])})",
                     f"{secs(b['median_seconds'])} ({secs(b['median_seconds_solved'])})", f"{usd(b['median_cost'])} ({usd(b['median_cost_solved'])})", num(b["median_cpu_seconds"]) + " s" if b["median_cpu_seconds"] is not None else "–",
                     num(b.get("check_failed_per_attempt"), 2), b["false_greens"], b["stopped_red"], ", ".join(f"{n} {e}" for e, n in b["exits"].items()) or "0", usd(b["total_cost"]) + (f" (+{b['cost_unknown']} unknown)" if b["cost_unknown"] else "")])
    out += [table(["Model", "Stack", "Solved", "Rate (95 % interval)", "Median time (solved only)", "Median cost per task (solved only)", "Median CPU time", "Failed check rounds per attempt", "False greens", "Stopped red", "Agent stopped by a limit or failed", "Total cost"], rows), ""]

    out += ["## The matrix", "", "Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.", ""]
    for model in s["models"]:
        cells = {(c["task"], c["stack"]): c for c in s["cells"] if c["model"] == model}
        rows = []
        for t in s["tasks"]:
            row = [t["id"], t["kind"], t["difficulty"]]
            for stack in s["stacks"]:
                c = cells.get((t["id"], stack))
                row.append("" if c is None else f"{c['solved']}/{c['attempts']}" + (" ⚑" if c["false_greens"] else ""))
            rows.append(row)
        total = ["**all**", "", ""]
        for stack in s["stacks"]:
            mine = [c for (t, st), c in cells.items() if st == stack]
            total.append(f"**{sum(c['solved'] for c in mine)}/{sum(c['attempts'] for c in mine)}**" if mine else "")
        out += [f"### {model}", "", table(["Task", "Kind", "Difficulty"] + s["stacks"], rows + [total]), ""]
        if any(c["false_greens"] for c in cells.values()):
            out += ["⚑ at least one false green.", ""]

    out += ["## Time and cost per cell", "", "Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).", ""]
    for model in s["models"]:
        cells = {(c["task"], c["stack"]): c for c in s["cells"] if c["model"] == model}
        rows = []
        for t in s["tasks"]:
            row = [t["id"]]
            for stack in s["stacks"]:
                c = cells.get((t["id"], stack))
                row.append("" if c is None else "; ".join(f"{secs(sec)}, {usd(cost)}" for sec, cost in zip(c["seconds"], c["cost_usd"])))
            rows.append(row)
        out += [f"### {model}", "", table(["Task"] + s["stacks"], rows), ""]

    out += ["## False greens", "", "The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:", ""]
    rows = []
    for b in s.get("by_stack") or []:
        not_solved = b["attempts"] - b["solved"]
        rows.append([b["stack"], b["attempts"], not_solved, b["false_greens"], b["stopped_red"], pct(b["false_greens"] / b["attempts"]) if b["attempts"] else "–"])
    out += [table(["Stack", "Attempts", "Not solved", "of them false green", "of them stopped red", "False greens of all attempts"], rows), ""]
    out += ["A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.", ""]

    out += ["## By kind of work", ""]
    for model in s["models"]:
        by = {(b["kind"], b["stack"]): b for b in s["by_kind"] if b["model"] == model}
        rows = []
        for kind in sorted({k for k, _ in by}):
            row = [kind]
            for stack in s["stacks"]:
                b = by.get((kind, stack))
                row.append("" if b is None else f"{b['solved']}/{b['attempts']}, {secs(b['median_seconds'])}, {usd(b['median_cost'])}" + (f", {b['false_greens']} false green" if b["false_greens"] else ""))
            rows.append(row)
        out += [f"### {model}", "", "Solved of attempts, median time and median cost per attempt.", "", table(["Kind"] + s["stacks"], rows), ""]

    out += losses_section(s)
    names = {}
    for c in s["cells"]:
        for name in c["failed_checks"]:
            names.setdefault((c["task"], name), set()).add(c["stack"])
    if names:
        out += ["## Hidden checks that failed, by name", "", "Each check that failed in at least one attempt, with the stacks it failed on (all models).", ""]
        rows = [[task, name, ", ".join(s2 for s2 in s["stacks"] if s2 in where)] for (task, name), where in sorted(names.items())]
        out += [table(["Task", "Check", "Failed on"], rows), ""]

    out += machine_section(s)
    out += gaps_section(s)
    out += [uncertainty(s), ""]
    out += ["Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.", ""]
    return "\n".join(out)


def write(out):
    out = Path(out)
    s = summary(out)
    (out / "summary.json").write_text(json.dumps(s, indent=2) + "\n")
    from . import charts

    text = render(s)
    shown = charts.write(out, s)
    if shown:
        text = text.replace("## In short\n", "## In short\n\n" + shown, 1)
    (out / "report.md").write_text(text)
    return s


def verify_verdict(out, plan):
    """For --verify: print whether each task is proven on each stack. Returns the exit code."""
    records = {r["key"]: r for r in read(out)}
    wrong = 0
    by = {}
    for task, stack, runner, n in plan:
        r = records.get(f"{task.id}|{stack}|{runner.id}|{n}")
        by.setdefault((task.id, stack), {})[runner.name] = r
    stacks = stack_order({s for _, s in by})
    print(f"\n{'task':22} " + " ".join(f"{s:>36}" for s in stacks))
    for task_id in dict.fromkeys(t for t, _ in by):
        cells = []
        for stack in stacks:
            got = by.get((task_id, stack), {})
            noop, ref = got.get("noop"), got.get("reference")
            parts = []
            if noop is None:
                parts.append("start ?")
            elif noop["solved"]:
                parts.append("START PASSES")
                wrong += 1
            elif not noop["own_green"]:
                parts.append("START RED")
                wrong += 1
            else:
                parts.append(f"start fails {noop['checks_total'] - noop['checks_passed']}")
            if ref is None:
                parts.append("no ref")
            elif ref["solved"] and ref["own_green"]:
                parts.append("ref ok")
            else:
                parts.append("REF FAILS")
                wrong += 1
            wrong_one = got.get("wrong")
            if wrong_one is not None:
                if wrong_one["solved"]:
                    parts.append("WRONG PASSES")
                    wrong += 1
                else:
                    parts.append("wrong caught" + ("" if wrong_one["own_green"] else " (own checks red)"))
            cells.append(", ".join(parts))
        print(f"{task_id:22} " + " ".join(f"{c:>36}" for c in cells))
    print("\n" + ("every task is proven where it has a reference: the hidden checks fail on the starting state and pass on the reference solution" if not wrong else f"{wrong} problems: see above and {out}"))
    return 1 if wrong else 0
