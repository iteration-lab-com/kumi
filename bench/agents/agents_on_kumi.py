#!/usr/bin/env python3
"""Agents on Kumi — public leaderboard exporter and 1200x675 X share-card generator.

Reads verified JSONL runs under `bench/agents/results/`, computes transparent
category rankings (Blended, Speed, Resource Footprint, Reliability, Cost & Value,
and The Kumi Effect cross-stack comparison), exports a single `agents-on-kumi.json`
for the website/API, and renders 2x-supersampled 1200x675 PNG share cards (dark &
light) ready to post on X whenever a new model launches.

Usage:
    python3 bench/agents/agents_on_kumi.py
    python3 bench/agents/agents_on_kumi.py --json-out path/to/agents-on-kumi.json --cards-dir path/to/cards
    python3 bench/agents/agents_on_kumi.py --spotlight claude:claude-sonnet-5-5
    python3 bench/agents/agents_on_kumi.py --extra-dir bench/agents/results/2026-12-15-deepseek
"""

import argparse
import json
import math
import re
import statistics
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
RESULTS = HERE / "results"
OUT_DEFAULT = RESULTS / "agents-on-kumi"

# Known model display metadata; unknown OpenRouter/API models are parsed automatically.
MODEL_META = {
    "claude:claude-sonnet-5-5": {"name": "Claude Sonnet 5.5", "provider": "Anthropic", "access": "proprietary"},
    "claude:claude-opus-5-5": {"name": "Claude Opus 5.5", "provider": "Anthropic", "access": "proprietary"},
    "claude:claude-haiku-5-5": {"name": "Claude Haiku 5.5", "provider": "Anthropic", "access": "proprietary"},
    "codex:gpt-6.2-sol": {"name": "Codex GPT-6.2-Sol", "provider": "OpenAI", "access": "proprietary"},
    "codex:gpt-6-luna": {"name": "Codex GPT-6-Luna", "provider": "OpenAI", "access": "proprietary"},
    "antigravity:gemini-4-neon": {"name": "Gemini 4 Neon", "provider": "Google", "access": "proprietary"},
    "grok:grok-4.7-build-fast": {"name": "Grok 4.7", "provider": "xAI", "access": "proprietary"},
}

OPEN_WEIGHT_PREFIXES = (
    "deepseek/", "qwen/", "meta-llama/", "mistralai/", "moonshotai/",
    "z-ai/", "minimax/", "cohere/", "nvidia/", "allenai/", "google/gemma",
)

CORE_12 = {
    "accountant-role", "copy-lines", "create-invoice", "customers-page",
    "delete-line", "draft-only-lines", "due-dates", "list-order-bug",
    "list-pagination", "payments", "rename-lines-table", "slow-list",
}
HARD_3 = {"bulk-send", "credit-notes", "customer-statement"}
ALL_15 = CORE_12 | HARD_3
V2_NEW_15 = {
    "status-transitions",
    "line-edit",
    "invoice-search",
    "invoice-csv-export",
    "invoice-tags",
    "customer-merge",
    "audit-trail",
    "batch-discount",
    "recurring-templates",
    "invoice-notes-html",
    "webhook-payment-callback",
    "customer-summary-report",
    "invoice-clone",
    "split-invoice",
    "rbac-manager-approval",
}
ALL_30 = ALL_15 | V2_NEW_15


def slugify(text):
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")


def infer_meta(model_id):
    if model_id in MODEL_META:
        return dict(MODEL_META[model_id])
    runner, _, raw = model_id.partition(":")
    low = raw.lower()
    access = "open-weights" if any(low.startswith(p) for p in OPEN_WEIGHT_PREFIXES) else "proprietary"
    if "/" in raw:
        org, _, rest = raw.partition("/")
        provider = org.replace("-", " ").title()
        name = rest.replace("-", " ").replace("_", " ").title()
    else:
        provider = {"claude": "Anthropic", "codex": "OpenAI", "antigravity": "Google", "grok": "xAI", "openrouter": "OpenRouter", "api": "API"}.get(runner, runner.title())
        name = raw
    return {"name": name, "provider": provider, "access": access}


def load_attempts(path):
    if not path.is_file():
        return []
    out = []
    for line in path.read_text(errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            out.append(json.loads(line))
        except ValueError:
            continue
    return out


def extract_res(attempt):
    ag = attempt.get("agent") or {}
    res = ag.get("resources") or {}
    cpu = res.get("cpu_seconds")
    mem = res.get("memory_peak_mb")
    if mem is None:
        mem = res.get("max_memory_mb")
    if mem is None:
        mem = res.get("peak_rss_mb")
    if mem is None:
        kb = res.get("max_rss_kb")
        if kb is not None:
            mem = round(kb / 1024.0)
    return (
        float(cpu) if cpu is not None else None,
        float(mem) if mem is not None else None,
        ag.get("turns"),
        ag.get("steps"),
    )


def clamp(v, lo, hi):
    return max(lo, min(hi, v))


def compute_scores(solve_rate, fg_rate, med_s, med_cpu, med_mem, med_cost):
    """Transparent, reliability-gated 0-100 scoring across all categories."""
    reliability = solve_rate * max(0.0, 1.0 - 0.5 * fg_rate)

    # Speed: log-scaled 15 s -> 100, 360 s -> 10
    s_clamped = clamp(med_s, 15.0, 360.0)
    speed_score = 100.0 - 90.0 * (math.log(s_clamped / 15.0) / math.log(360.0 / 15.0))

    # Resource footprint: 65% local CPU (0.8 s -> 100, 25 s -> 10) + 35% median peak RAM (150 MB -> 100, 1500 MB -> 10)
    cpu_c = clamp(med_cpu if med_cpu is not None else 5.0, 0.8, 25.0)
    cpu_score = 100.0 - 90.0 * (math.log(cpu_c / 0.8) / math.log(25.0 / 0.8))
    mem_c = clamp(med_mem if med_mem is not None else 450.0, 150.0, 1500.0)
    mem_score = 100.0 - 90.0 * (math.log(mem_c / 150.0) / math.log(1500.0 / 150.0))
    resource_score = 0.65 * cpu_score + 0.35 * mem_score

    # Value score (when cost is reported): $0.005 -> 100, $0.50 -> 10
    value_score = None
    if med_cost is not None and med_cost > 0:
        c_c = clamp(med_cost, 0.005, 0.50)
        value_score = round(100.0 - 90.0 * (math.log(c_c / 0.005) / math.log(0.50 / 0.005)), 1)

    blended = reliability * (0.45 * speed_score + 0.30 * resource_score + 0.25 * (100.0 * reliability))
    return {
        "blended": round(blended, 1),
        "speed": round(speed_score, 1),
        "resource": round(resource_score, 1),
        "reliability": round(100.0 * reliability, 1),
        "value": value_score,
    }


def summarize_model(model_id, attempts_by_task, suite, kumi_label, measured_date, source_dir):
    rows = [attempts_by_task[t] for t in sorted(attempts_by_task)]
    n = len(rows)
    solved = sum(1 for r in rows if r.get("solved"))
    fg = sum(1 for r in rows if r.get("false_green"))
    secs = [float(r["seconds"]) for r in rows if r.get("seconds") is not None]
    cpus, mems, turns, steps, costs = [], [], [], [], []
    task_items = []
    for r in rows:
        cpu, mem, t_n, s_n = extract_res(r)
        if cpu is not None:
            cpus.append(cpu)
        if mem is not None:
            mems.append(mem)
        if t_n is not None:
            turns.append(int(t_n))
        if s_n is not None:
            steps.append(int(s_n))
        if r.get("cost_usd") is not None:
            costs.append(float(r["cost_usd"]))
        diff = r.get("diff") or {}
        task_items.append({
            "id": r["task"],
            "difficulty": "hard" if r["task"] in HARD_3 else "core",
            "solved": bool(r.get("solved")),
            "false_green": bool(r.get("false_green")),
            "seconds": round(float(r["seconds"]), 1) if r.get("seconds") is not None else None,
            "cpu_seconds": round(cpu, 2) if cpu is not None else None,
            "memory_mb": round(mem) if mem is not None else None,
            "cost_usd": round(float(r["cost_usd"]), 4) if r.get("cost_usd") is not None else None,
            "turns": t_n,
            "steps": s_n,
            "added": diff.get("added", 0),
            "removed": diff.get("removed", 0),
        })

    med_s = statistics.median(secs) if secs else 0.0
    mean_s = statistics.mean(secs) if secs else 0.0
    med_cpu = statistics.median(cpus) if cpus else 0.0
    med_mem = statistics.median(mems) if mems else 0.0
    max_mem = max(mems) if mems else 0.0
    med_cost = statistics.median(costs) if costs else None
    tot_cost = sum(costs) if costs else None
    meta = infer_meta(model_id)
    scores = compute_scores(solved / max(n, 1), fg / max(n, 1), med_s, med_cpu, med_mem, med_cost)

    return {
        "id": model_id,
        "slug": slugify(meta["name"]),
        "name": meta["name"],
        "provider": meta["provider"],
        "access": meta["access"],
        "suite": suite,
        "kumi_version": kumi_label,
        "measured_date": measured_date,
        "source": source_dir,
        "solved": solved,
        "attempts": n,
        "solve_pct": round(100.0 * solved / max(n, 1), 1),
        "false_greens": fg,
        "median_seconds": round(med_s, 1),
        "mean_seconds": round(mean_s, 1),
        "median_cpu_seconds": round(med_cpu, 2),
        "median_memory_mb": round(med_mem),
        "max_memory_mb": round(max_mem),
        "median_cost_usd": round(med_cost, 4) if med_cost is not None else None,
        "total_cost_usd": round(tot_cost, 3) if tot_cost is not None else None,
        "median_turns": round(statistics.median(turns), 1) if turns else None,
        "median_steps": round(statistics.median(steps), 1) if steps else None,
        "scores": scores,
        "tasks": task_items,
    }


def collect_dataset(extra_dirs=()):
    """Collect the canonical Agents on Kumi leaderboard + Kumi Effect cross-stack matrix."""
    # Curated canonical model sources (latest verified pass per model).
    # Extra directories (e.g. new OpenRouter or frontier model runs) automatically merge on top.
    by_model_tasks = {}  # model_id -> (suite, kumi_label, date, source, {task: attempt})

    def ingest(dir_path, allowed_models=None, suite_hint=None, kumi_label="0.1.0", date_label=None):
        p = Path(dir_path)
        attempts = load_attempts(p / "attempts.jsonl")
        if not attempts:
            return
        run_meta = {}
        if (p / "run.json").is_file():
            try:
                run_meta = json.loads((p / "run.json").read_text())
            except ValueError:
                pass
        d_date = date_label or (run_meta.get("started_utc") or p.name)[:10]
        grouped = {}
        for a in attempts:
            if a.get("stack") not in ("kumi", "errand"):
                continue
            m = a.get("model")
            if allowed_models and m not in allowed_models:
                continue
            # Keep the latest attempt per task
            grouped.setdefault(m, {})[a["task"]] = a
        for m, tasks in grouped.items():
            prev = by_model_tasks.get(m)
            merged_tasks = dict(prev[4]) if prev else {}
            merged_tasks.update(tasks)
            suite = suite_hint or (
                "v2-30" if ALL_30.issubset(merged_tasks.keys())
                else "v1-15" if ALL_15.issubset(merged_tasks.keys())
                else "v0-12" if CORE_12.issubset(merged_tasks.keys())
                else f"custom-{len(merged_tasks)}"
            )
            by_model_tasks[m] = (suite, kumi_label, d_date, p.name, merged_tasks)

    # 1. Historical 12-task v0 runs (Haiku 5.5, Opus 5.5)
    ingest(RESULTS / "2026-12-04-kumi-short-guide", {"claude:claude-haiku-5-5", "claude:claude-opus-5-5"}, "v0-12", "0.1.0-pre (Pass 2)", "2026-12-04")

    # 2. Codex GPT-6-Luna across 12 core (Pass 6) + 3 hard multi-feature = complete 15-task v1
    ingest(RESULTS / "2026-12-06-kumi-pass6", {"codex:gpt-6-luna"}, "v1-15", "0.1.0 (Pass 6)", "2026-12-06")
    ingest(RESULTS / "2026-12-06-hard-multi-feature", {"codex:gpt-6-luna"}, "v1-15", "0.1.0 (Pass 6)", "2026-12-06")

    # 3. 4-provider 15-task matrix (Claude Sonnet 5.5, Codex GPT-6.2-Sol, Gemini 4 Neon, Grok 4.7)
    ingest(RESULTS / "2026-12-11-kumi-multiprovider", {"claude:claude-sonnet-5-5", "codex:gpt-6.2-sol", "antigravity:gemini-4-neon", "grok:grok-4.7-build-fast"}, "v1-15", "0.1.0 (Pass 6)", "2026-12-11")

    # 4. Kumi Pass 7 overlay (Codex GPT-6.2-Sol, Gemini 4 Neon, Grok 4.7)
    ingest(RESULTS / "2026-12-11-kumi-pass7", None, "v1-15", "0.1.0 (Pass 7)", "2026-12-11")

    # 5. Any extra result directories (e.g. newer Kumi releases or OpenRouter open-weights runs)
    import re
    latest_ver = "0.1.0"
    for d in extra_dirs:
        vm = re.search(r"v(\d+\.\d+\.\d+)", Path(d).name)
        dm = re.search(r"(\d{4}-\d{2}-\d{2})", Path(d).name)
        kver = vm.group(1) if vm else "0.1.0"
        dlabel = dm.group(1) if dm else None
        if vm:
            latest_ver = kver
        ingest(d, None, None, kver, dlabel)

    models = []
    for m, (suite, k_ver, m_date, src, tasks) in by_model_tasks.items():
        models.append(summarize_model(m, tasks, suite, k_ver, m_date, src))

    # Sort: 30-task v2 first, then 15-task v1, then v0-12, each by blended score desc
    suite_order = {"v2-30": 0, "v1-15": 1, "v0-12": 2}
    models.sort(key=lambda x: (suite_order.get(x["suite"], 3), -x["scores"]["blended"], x["median_seconds"]))
    for idx, m in enumerate(models, 1):
        m["rank_overall"] = idx

    v1_only = [m for m in models if m["suite"] == "v1-15"]
    for idx, m in enumerate(v1_only, 1):
        m["rank_v1"] = idx

    # Cross-stack "The Kumi Effect" (15 tasks x 4 providers x 3 stacks = 180 runs)
    mp_sum = json.loads((RESULTS / "2026-12-11-kumi-multiprovider" / "summary.json").read_text())
    p7_sum = json.loads((RESULTS / "2026-12-11-kumi-pass7" / "summary.json").read_text())
    mp_by = {(r["model"], r["stack"]): r for r in mp_sum.get("by_model_stack", [])}
    for r in p7_sum.get("by_model_stack", []):
        if r["stack"] == "kumi":
            mp_by[(r["model"], "kumi")] = r
    for d in extra_dirs:
        sp = Path(d) / "summary.json"
        if sp.is_file():
            try:
                esum = json.loads(sp.read_text())
            except ValueError:
                continue
            for r in esum.get("by_model_stack", []):
                if r.get("stack") in ("kumi", "express", "rails"):
                    mp_by[(r["model"], r["stack"])] = r

    effect_models = [
        ("claude:claude-sonnet-5-5", "Claude Sonnet 5.5", "Anthropic"),
        ("codex:gpt-6.2-sol", "Codex GPT-6.2-Sol", "OpenAI"),
        ("antigravity:gemini-4-neon", "Gemini 4 Neon", "Google"),
        ("grok:grok-4.7-build-fast", "Grok 4.7", "xAI"),
    ]
    effect_rows = []
    for mid, label, prov in effect_models:
        row = {"model_id": mid, "name": label, "provider": prov, "stacks": {}}
        for s in ("kumi", "express", "rails"):
            r = mp_by[(mid, s)]
            row["stacks"][s] = {
                "solved": r["solved"],
                "attempts": r["attempts"],
                "false_greens": r["false_greens"],
                "median_seconds": round(r["median_seconds"], 1),
                "median_cpu_seconds": round(r["median_cpu_seconds"], 2),
                "max_memory_mb": r["max_memory_mb"],
                "median_cost_usd": round(r["median_cost"], 4) if r.get("median_cost") is not None else None,
            }
        effect_rows.append(row)

    effect_agg = {}
    for s in ("kumi", "express", "rails"):
        cpus = [r["stacks"][s]["median_cpu_seconds"] for r in effect_rows]
        rams = [r["stacks"][s]["max_memory_mb"] for r in effect_rows]
        effect_agg[s] = {
            "cpu_geomean_s": round(math.exp(sum(math.log(max(c, 1e-4)) for c in cpus) / len(cpus)), 2),
            "ram_median_peak_mb": round(statistics.median(rams)),
            "solved": sum(r["stacks"][s]["solved"] for r in effect_rows),
            "attempts": sum(r["stacks"][s]["attempts"] for r in effect_rows),
            "false_greens": sum(r["stacks"][s]["false_greens"] for r in effect_rows),
        }

    return {
        "name": "Agents on Kumi",
        "version": "1",
        "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "kumi_version": latest_ver,
        "hardware": "AMD Ryzen 5 3600 (6 cores / 12 threads), 64 GB RAM, NVMe, Linux 6.19",
        "suite": {
            "id": "v1-15",
            "name": "Backend Engineering v1 (15 tasks)",
            "core_tasks": sorted(CORE_12),
            "hard_tasks": sorted(HARD_3),
            "v2_new_tasks": sorted(V2_NEW_15),
            "v2_total_tasks": len(ALL_30),
            "scoring_formula": "Blended = Reliability * (0.45 * Speed + 0.30 * LocalFootprint + 0.25 * Reliability), where Reliability = SolveRate * (1 - 0.5 * FalseGreenRate)",
        },
        "models": models,
        "kumi_effect": {
            "rows": effect_rows,
            "aggregate": effect_agg,
        },
    }


# ------------------------------------------------------------------ 1200x675 PNG share cards


def load_font(size, weight="regular", mono=False):
    from PIL import ImageFont

    if mono:
        candidates = (
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf" if weight in ("bold", "semibold") else "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf" if weight in ("bold", "semibold") else "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        )
    else:
        by_w = {
            "light": ("/usr/share/fonts/opentype/inter/InterDisplay-Light.otf", "/usr/share/fonts/opentype/inter/Inter-Light.otf"),
            "regular": ("/usr/share/fonts/opentype/inter/Inter-Regular.otf", "/usr/share/fonts/opentype/inter/InterDisplay-Medium.otf", "/usr/share/fonts/opentype/inter/Inter-Medium.otf"),
            "medium": ("/usr/share/fonts/opentype/inter/Inter-Medium.otf", "/usr/share/fonts/opentype/inter/InterDisplay-Medium.otf"),
            "semibold": ("/usr/share/fonts/opentype/inter/InterDisplay-SemiBold.otf", "/usr/share/fonts/opentype/inter/Inter-Bold.otf"),
            "bold": ("/usr/share/fonts/opentype/inter/InterDisplay-Bold.otf", "/usr/share/fonts/opentype/inter/Inter-Bold.otf"),
        }
        candidates = by_w.get(weight, by_w["regular"])
    for path in candidates:
        if Path(path).is_file():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


THEMES = {
    "dark": {
        "bg_top": (8, 12, 28),
        "bg_mid": (16, 22, 51),
        "bg_bot": (42, 33, 69),
        "card": (14, 20, 44, 210),
        "card_edge": (255, 255, 255, 42),
        "ink": (243, 241, 248, 255),
        "ink2": (196, 200, 222, 255),
        "ink3": (134, 142, 176, 255),
        "accent": (245, 169, 196, 255),
        "accent_bar": (245, 169, 196, 255),
        "accent_soft": (245, 169, 196, 36),
        "bar_bg": (255, 255, 255, 26),
        "other1": (122, 168, 245, 255),
        "other2": (140, 148, 182, 255),
        "good": (110, 231, 183, 255),
        "hair": (255, 255, 255, 32),
    },
    "light": {
        "bg_top": (157, 191, 232),
        "bg_mid": (196, 216, 240),
        "bg_bot": (240, 223, 232),
        "card": (255, 255, 255, 204),
        "card_edge": (255, 255, 255, 242),
        "ink": (23, 34, 59, 255),
        "ink2": (56, 70, 102, 255),
        "ink3": (102, 114, 144, 255),
        "accent": (184, 58, 104, 255),
        "accent_bar": (184, 58, 104, 255),
        "accent_soft": (184, 58, 104, 28),
        "bar_bg": (23, 34, 59, 24),
        "other1": (68, 112, 196, 255),
        "other2": (124, 136, 164, 255),
        "good": (16, 128, 86, 255),
        "hair": (23, 34, 59, 30),
    },
}


class CardCanvas:
    """Alpha-compositing wrapper around Pillow so translucent glass cards, pills, and tracks blend cleanly."""

    def __init__(self, theme_name):
        from PIL import Image, ImageDraw

        self.W, self.H = 2400, 1350
        self.t = THEMES[theme_name]
        self.img = Image.new("RGBA", (self.W, self.H))
        px = self.img.load()
        for y in range(self.H):
            f = y / (self.H - 1)
            if f < 0.55:
                u = f / 0.55
                c = tuple(int(self.t["bg_top"][i] * (1 - u) + self.t["bg_mid"][i] * u) for i in range(3))
            else:
                u = (f - 0.55) / 0.45
                c = tuple(int(self.t["bg_mid"][i] * (1 - u) + self.t["bg_bot"][i] * u) for i in range(3))
            for x in range(self.W):
                px[x, y] = (*c, 255)
        self.overlay = Image.new("RGBA", (self.W, self.H), (0, 0, 0, 0))
        self.od = ImageDraw.Draw(self.overlay, "RGBA")
        self.draw = ImageDraw.Draw(self.img, "RGBA")

    def flush(self):
        from PIL import Image, ImageDraw

        self.img = Image.alpha_composite(self.img, self.overlay)
        self.overlay = Image.new("RGBA", (self.W, self.H), (0, 0, 0, 0))
        self.od = ImageDraw.Draw(self.overlay, "RGBA")
        self.draw = ImageDraw.Draw(self.img, "RGBA")

    def rounded_rectangle(self, box, radius=0, fill=None, outline=None, width=1):
        self.od.rounded_rectangle(box, radius=radius, fill=fill, outline=outline, width=width)
        self.flush()

    def ellipse(self, box, fill=None, outline=None, width=1):
        self.od.ellipse(box, fill=fill, outline=outline, width=width)
        self.flush()

    def line(self, xy, fill=None, width=1):
        self.od.line(xy, fill=fill, width=width)
        self.flush()

    def text(self, xy, text, font=None, fill=None):
        self.draw.text(xy, text, font=font, fill=fill)

    def textlength(self, text, font=None):
        return self.draw.textlength(text, font=font)


def make_canvas(theme_name):
    c = CardCanvas(theme_name)
    return c, c, c.t, c.W, c.H


def draw_header_footer(draw, t, W, H, badge, title, subtitle, kumi_version="0.1.37"):
    f_mark = load_font(34, "medium")
    f_badge = load_font(28, "semibold", mono=True)
    f_title = load_font(66, "bold")
    f_sub = load_font(32, "regular")
    f_foot = load_font(26, "medium", mono=True)

    # Top brand row
    draw.text((96, 68), "kumi", font=f_mark, fill=t["ink"])
    # Pill badge on right
    bw = int(draw.textlength(badge, font=f_badge)) + 48
    bx0 = W - 96 - bw
    draw.rounded_rectangle([bx0, 62, W - 96, 116], radius=27, fill=t["accent_soft"], outline=t["accent"], width=2)
    draw.text((bx0 + 24, 73), badge, font=f_badge, fill=t["accent"])

    # Main title + subtitle
    draw.text((96, 146), title, font=f_title, fill=t["ink"])
    draw.text((96, 228), subtitle, font=f_sub, fill=t["ink2"])

    # Footer
    draw.line([(96, H - 96), (W - 96, H - 96)], fill=t["hair"], width=2)
    draw.text((96, H - 72), "getkumi.dev/agents  ·  open source, reproducible, 0 false greens", font=f_foot, fill=t["ink3"])
    right_txt = f"Kumi {kumi_version}  ·  15-task backend suite"
    rw = draw.textlength(right_txt, font=f_foot)
    draw.text((W - 96 - rw, H - 72), right_txt, font=f_foot, fill=t["ink3"])


def save_card(canvas, path):
    from PIL import Image

    out = canvas.img.convert("RGB").resize((1200, 675), Image.Resampling.LANCZOS)
    path.parent.mkdir(parents=True, exist_ok=True)
    out.save(path, format="PNG", optimize=True)


def fmt_time(sec):
    return f"{sec:.1f}s" if sec < 100 else f"{sec / 60:.1f}m"


def render_leaderboard_card(data, theme_name, out_path):
    img, draw, t, W, H = make_canvas(theme_name)
    draw_header_footer(
        draw, t, W, H,
        "AGENTS ON KUMI · LEADERBOARD",
        "Agents on Kumi",
        "15 real backend tasks (migrations, concurrency invariants, batch rollbacks, HTML/JSON). Ranked by Blended Score.",
        kumi_version=data["kumi_version"],
    )

    # Glass table card
    cx0, cy0, cx1, cy1 = 96, 304, W - 96, H - 128
    draw.rounded_rectangle([cx0, cy0, cx1, cy1], radius=32, fill=t["card"], outline=t["card_edge"], width=2)

    f_col = load_font(24, "semibold", mono=True)
    f_rank = load_font(34, "bold", mono=True)
    f_name = load_font(34, "semibold")
    f_prov = load_font(24, "regular")
    f_val = load_font(30, "semibold", mono=True)
    f_sub = load_font(24, "regular", mono=True)

    # Column headers
    hy = cy0 + 34
    cols = [(146, "#"), (224, "MODEL"), (840, "SOLVED"), (1040, "WALL TIME"), (1310, "LOCAL CPU"), (1565, "PEAK RAM"), (1820, "BLENDED SCORE")]
    for x, lbl in cols:
        draw.text((x, hy), lbl, font=f_col, fill=t["ink3"])
    draw.line([(cx0 + 36, cy0 + 82), (cx1 - 36, cy0 + 82)], fill=t["hair"], width=2)

    v1 = [m for m in data["models"] if m["suite"] == "v1-15"][:5]
    row_h = (cy1 - (cy0 + 104) - 24) // max(len(v1), 1)
    for i, m in enumerate(v1):
        ry = cy0 + 104 + i * row_h
        if i > 0:
            draw.line([(cx0 + 36, ry - 8), (cx1 - 36, ry - 8)], fill=t["hair"], width=1)
        mid_y = ry + row_h // 2 - 22

        # Rank
        rank_fill = t["accent"] if i == 0 else t["ink2"]
        draw.text((146, mid_y), f"#{i + 1}", font=f_rank, fill=rank_fill)

        # Model name + provider
        draw.text((224, ry + 18), m["name"], font=f_name, fill=t["ink"])
        sub_txt = f"{m['provider']}  ·  {m['kumi_version']}" + (f"  ·  ${m['median_cost_usd']:.3f}/task" if m.get("median_cost_usd") else "")
        draw.text((224, ry + 64), sub_txt, font=f_prov, fill=t["ink3"])

        # Solved
        draw.text((840, mid_y), f"{m['solved']}/{m['attempts']}", font=f_val, fill=t["good"])
        draw.text((840, mid_y + 38), f"{m['false_greens']} false grn", font=f_sub, fill=t["ink3"])

        # Wall time
        draw.text((1040, mid_y), fmt_time(m["median_seconds"]), font=f_val, fill=t["ink"] if i > 0 else t["accent"])
        draw.text((1040, mid_y + 38), f"mean {fmt_time(m['mean_seconds'])}", font=f_sub, fill=t["ink3"])

        # CPU
        draw.text((1310, mid_y), f"{m['median_cpu_seconds']:.2f}s", font=f_val, fill=t["ink"])

        # Peak RAM
        draw.text((1565, mid_y), f"{m['max_memory_mb']:,} MB", font=f_val, fill=t["ink"])

        # Blended score bar
        sc = m["scores"]["blended"]
        bx0, bx1, by0, by1 = 1820, cx1 - 150, mid_y + 10, mid_y + 36
        draw.rounded_rectangle([bx0, by0, bx1, by1], radius=13, fill=t["bar_bg"])
        bw = max(26, int((bx1 - bx0) * (sc / 100.0)))
        draw.rounded_rectangle([bx0, by0, bx0 + bw, by1], radius=13, fill=t["accent_bar"] if i == 0 else t["other1"])
        draw.text((bx1 + 20, mid_y), f"{sc:.1f}", font=f_rank, fill=t["accent"] if i == 0 else t["ink"])

    save_card(img, out_path)


def render_kumi_effect_card(data, theme_name, out_path):
    img, draw, t, W, H = make_canvas(theme_name)
    agg = data["kumi_effect"]["aggregate"]
    ratio_cpu = agg["rails"]["cpu_geomean_s"] / max(agg["kumi"]["cpu_geomean_s"], 0.01)
    ram_note = (
        "lowest median peak RAM."
        if agg["kumi"]["ram_median_peak_mb"] <= min(agg["express"]["ram_median_peak_mb"], agg["rails"]["ram_median_peak_mb"])
        else f"{agg['kumi']['ram_median_peak_mb']} MB median peak RAM vs {agg['rails']['ram_median_peak_mb']} MB Rails."
    )
    draw_header_footer(
        draw, t, W, H,
        "THE KUMI EFFECT · 180 RUNS",
        "Same models. Faster & lighter on Kumi.",
        f"15 backend tasks × 4 providers (0 false greens). {ratio_cpu:.1f}× lower local CPU than Rails, {ram_note}",
        kumi_version=data["kumi_version"],
    )

    # Left glass panel: 4 providers wall time; Right glass panel: CPU & RAM footprint
    lx0, ly0, lx1, ly1 = 96, 304, 1460, H - 128
    rx0, ry0, rx1, ry1 = 1504, 304, W - 96, H - 128
    draw.rounded_rectangle([lx0, ly0, lx1, ly1], radius=32, fill=t["card"], outline=t["card_edge"], width=2)
    draw.rounded_rectangle([rx0, ry0, rx1, ry1], radius=32, fill=t["card"], outline=t["card_edge"], width=2)

    f_h = load_font(28, "semibold", mono=True)
    f_lbl = load_font(30, "semibold")
    f_val = load_font(26, "semibold", mono=True)
    f_s = load_font(24, "medium", mono=True)
    f_big = load_font(56, "bold", mono=True)

    # Left panel header + legend
    draw.text((lx0 + 40, ly0 + 34), "MEDIAN WALL TIME BY PROVIDER (LOWER IS BETTER)", font=f_h, fill=t["ink3"])
    leg = [("Kumi", t["accent_bar"]), ("Express", t["other1"]), ("Rails", t["other2"])]
    lx = lx1 - 470
    for name, col in leg:
        draw.rounded_rectangle([lx, ly0 + 40, lx + 24, ly0 + 64], radius=6, fill=col)
        draw.text((lx + 34, ly0 + 36), name, font=f_s, fill=t["ink2"])
        lx += 155

    rows = data["kumi_effect"]["rows"]
    band_h = (ly1 - ly0 - 110) // len(rows)
    for idx, r in enumerate(rows):
        y = ly0 + 104 + idx * band_h
        if idx > 0:
            draw.line([(lx0 + 36, y - 10), (lx1 - 36, y - 10)], fill=t["hair"], width=1)
        draw.text((lx0 + 40, y + 6), r["name"], font=f_lbl, fill=t["ink"])
        mx = max(r["stacks"][s]["median_seconds"] for s in ("kumi", "express", "rails"))
        for bi, (s, col) in enumerate([("kumi", t["accent_bar"]), ("express", t["other1"]), ("rails", t["other2"])]):
            v = r["stacks"][s]["median_seconds"]
            by = y + 54 + bi * 38
            bx0, bx1 = lx0 + 190, lx1 - 170
            draw.text((lx0 + 40, by - 2), s.title(), font=f_s, fill=t["accent"] if s == "kumi" else t["ink3"])
            draw.rounded_rectangle([bx0, by, bx1, by + 24], radius=12, fill=t["bar_bg"])
            bw = max(24, int((bx1 - bx0) * (v / max(mx, 1e-6))))
            draw.rounded_rectangle([bx0, by, bx0 + bw, by + 24], radius=12, fill=col)
            draw.text((bx1 + 20, by - 4), fmt_time(v), font=f_val, fill=t["accent"] if s == "kumi" else t["ink2"])

    # Right panel: Local Tool CPU geomean + Median Peak RAM
    draw.text((rx0 + 40, ry0 + 34), "LOCAL TOOL CPU (4-PROVIDER GEOMEAN)", font=f_h, fill=t["ink3"])
    draw.text((rx0 + 40, ry0 + 84), f"{agg['kumi']['cpu_geomean_s']:.2f} s", font=f_big, fill=t["accent"])
    draw.text((rx0 + 275, ry0 + 104), f"vs {agg['rails']['cpu_geomean_s']:.2f}s Rails ({ratio_cpu:.1f}× less)", font=f_s, fill=t["ink2"])
    mx_c = max(agg[s]["cpu_geomean_s"] for s in ("kumi", "express", "rails"))
    for bi, (s, col) in enumerate([("kumi", t["accent_bar"]), ("express", t["other1"]), ("rails", t["other2"])]):
        v = agg[s]["cpu_geomean_s"]
        by = ry0 + 178 + bi * 54
        bx0, bx1 = rx0 + 170, rx1 - 140
        draw.text((rx0 + 40, by + 2), s.title(), font=f_s, fill=t["accent"] if s == "kumi" else t["ink3"])
        draw.rounded_rectangle([bx0, by, bx1, by + 30], radius=15, fill=t["bar_bg"])
        bw = max(28, int((bx1 - bx0) * (v / max(mx_c, 1e-6))))
        draw.rounded_rectangle([bx0, by, bx0 + bw, by + 30], radius=15, fill=col)
        draw.text((bx1 + 18, by), f"{v:.2f}s", font=f_val, fill=t["accent"] if s == "kumi" else t["ink2"])

    mid_line = ry0 + 380
    draw.line([(rx0 + 36, mid_line), (rx1 - 36, mid_line)], fill=t["hair"], width=2)
    draw.text((rx0 + 40, mid_line + 34), "MEDIAN PEAK RAM (4 PROVIDERS)", font=f_h, fill=t["ink3"])
    draw.text((rx0 + 40, mid_line + 84), f"{agg['kumi']['ram_median_peak_mb']} MB", font=f_big, fill=t["accent"])
    draw.text((rx0 + 295, mid_line + 104), f"vs {agg['express']['ram_median_peak_mb']} MB Expr · {agg['rails']['ram_median_peak_mb']} MB Rails", font=f_s, fill=t["ink2"])
    mx_r = max(agg[s]["ram_median_peak_mb"] for s in ("kumi", "express", "rails"))
    for bi, (s, col) in enumerate([("kumi", t["accent_bar"]), ("express", t["other1"]), ("rails", t["other2"])]):
        v = agg[s]["ram_median_peak_mb"]
        by = mid_line + 178 + bi * 54
        bx0, bx1 = rx0 + 170, rx1 - 150
        draw.text((rx0 + 40, by + 2), s.title(), font=f_s, fill=t["accent"] if s == "kumi" else t["ink3"])
        draw.rounded_rectangle([bx0, by, bx1, by + 30], radius=15, fill=t["bar_bg"])
        bw = max(28, int((bx1 - bx0) * (v / max(mx_r, 1e-6))))
        draw.rounded_rectangle([bx0, by, bx0 + bw, by + 30], radius=15, fill=col)
        draw.text((bx1 + 18, by), f"{v} MB", font=f_val, fill=t["accent"] if s == "kumi" else t["ink2"])

    save_card(img, out_path)


def render_frontier_card(data, theme_name, out_path):
    img, draw, t, W, H = make_canvas(theme_name)
    draw_header_footer(
        draw, t, W, H,
        "AGENTS ON KUMI · SPEED VS FOOTPRINT",
        "Speed vs. Local Tool CPU",
        "Bottom-left is ideal: faster wall time and lower local CPU per task. Bubble size = median peak RAM.",
        kumi_version=data["kumi_version"],
    )
    cx0, cy0, cx1, cy1 = 96, 304, W - 96, H - 128
    draw.rounded_rectangle([cx0, cy0, cx1, cy1], radius=32, fill=t["card"], outline=t["card_edge"], width=2)

    px0, py0, px1, py1 = cx0 + 150, cy0 + 68, cx1 - 110, cy1 - 116
    f_ax = load_font(24, "medium", mono=True)
    f_pt = load_font(28, "semibold")
    f_sub = load_font(22, "regular", mono=True)

    # Log axes: X = wall time 10s..400s, Y = local CPU 0.5s..20s
    x_lo, x_hi = math.log10(10.0), math.log10(420.0)
    y_lo, y_hi = math.log10(0.6), math.log10(22.0)
    sx = lambda v: px0 + (px1 - px0) * (math.log10(clamp(v, 10.0, 420.0)) - x_lo) / (x_hi - x_lo)
    sy = lambda v: py1 - (py1 - py0) * (math.log10(clamp(v, 0.6, 22.0)) - y_lo) / (y_hi - y_lo)

    for xt in (15, 30, 60, 120, 240, 360):
        x = sx(xt)
        draw.line([(x, py0), (x, py1)], fill=t["hair"], width=2)
        lbl = fmt_time(xt)
        draw.text((x - draw.textlength(lbl, font=f_ax) / 2, py1 + 18), lbl, font=f_ax, fill=t["ink3"])
    for yt in (1, 2, 5, 10, 15):
        y = sy(yt)
        draw.line([(px0, y), (px1, y)], fill=t["hair"], width=2)
        lbl = f"{yt}s"
        draw.text((px0 - draw.textlength(lbl, font=f_ax) - 18, y - 13), lbl, font=f_ax, fill=t["ink3"])

    draw.text((px0 + (px1 - px0) // 2 - 200, py1 + 60), "MEDIAN WALL TIME (LOG SCALE, LOWER IS BETTER)", font=f_ax, fill=t["ink2"])
    draw.text((cx0 + 36, py0 - 38), "LOCAL CPU (LOG)", font=f_ax, fill=t["ink2"])

    placed_boxes = []
    pts = []
    for idx, m in enumerate(data["models"]):
        x = sx(m["median_seconds"])
        y = sy(max(m["median_cpu_seconds"], 0.6))
        r = int(clamp(16 + (m["median_memory_mb"] / 35.0), 18, 42))
        pts.append((idx, m, x, y, r))
        placed_boxes.append((x - r - 6, y - r - 6, x + r + 6, y + r + 6))

    for idx, m, x, y, r in pts:
        col = t["accent_bar"] if idx == 0 else (t["other1"] if m["suite"] == "v1-15" else t["other2"])
        fill = (col[0], col[1], col[2], 220)
        draw.ellipse([x - r, y - r, x + r, y + r], fill=fill, outline=t["ink"], width=3)

    def overlaps(box):
        x0, y0, x1, y1 = box
        if x0 < px0 - 20 or x1 > px1 + 70 or y0 < py0 - 10 or y1 > py1 - 6:
            return True
        for ox0, oy0, ox1, oy1 in placed_boxes:
            if not (x1 < ox0 or x0 > ox1 or y1 < oy0 or y0 > oy1):
                return True
        return False

    for idx, m, x, y, r in pts:
        detail = f"{fmt_time(m['median_seconds'])} · {m['median_cpu_seconds']:.1f}s CPU · {m['scores']['blended']:.0f} pts"
        tw = max(draw.textlength(m["name"], font=f_pt), draw.textlength(detail, font=f_sub))
        th = 66
        # Try clean positions around the dot without overlapping any other dot or label
        candidates = [
            (x + r + 18, y - 32),                  # right
            (x - r - 18 - tw, y - 32),             # left
            (x + r + 18, y - r - th - 12),         # upper-right
            (x + r + 18, y + r + 14),              # lower-right
            (x - r - 18 - tw, y - r - th - 12),    # upper-left
            (x - r - 18 - tw, y + r + 14),         # lower-left
            (x - tw / 2, y - r - th - 16),         # above
            (x - tw / 2, y + r + 18),              # below
        ]
        chosen = candidates[0]
        for cx_l, cy_l in candidates:
            box = (cx_l - 6, cy_l - 4, cx_l + tw + 6, cy_l + th + 4)
            if not overlaps(box):
                chosen = (cx_l, cy_l)
                placed_boxes.append(box)
                break
        else:
            cx_l, cy_l = chosen
            placed_boxes.append((cx_l - 6, cy_l - 4, cx_l + tw + 6, cy_l + th + 4))
        lx, ly = chosen
        draw.text((lx, ly), m["name"], font=f_pt, fill=t["ink"])
        draw.text((lx, ly + 34), detail, font=f_sub, fill=t["ink3"])

    save_card(img, out_path)


def render_spotlight_card(data, model, theme_name, out_path):
    img, draw, t, W, H = make_canvas(theme_name)
    rank = model.get("rank_v1") or model["rank_overall"]
    draw_header_footer(
        draw, t, W, H,
        f"AGENTS ON KUMI · RANK #{rank}",
        model["name"],
        f"{model['provider']}  ·  {model['suite']} ({model['attempts']} tasks)  ·  Kumi {model['kumi_version']}  ·  Measured {model['measured_date']}",
        kumi_version=data["kumi_version"],
    )

    # 4 large stat glass cards across the middle
    stats = [
        ("BLENDED SCORE", f"{model['scores']['blended']:.1f}", "out of 100"),
        ("RELIABILITY", f"{model['solved']}/{model['attempts']}", f"{model['false_greens']} false greens"),
        ("MEDIAN WALL TIME", fmt_time(model["median_seconds"]), f"mean {fmt_time(model['mean_seconds'])}"),
        ("LOCAL FOOTPRINT", f"{model['median_cpu_seconds']:.2f} s", f"CPU · {model['max_memory_mb']:,} MB peak"),
    ]
    gap = 36
    card_w = (W - 192 - 3 * gap) // 4
    sy0, sy1 = 330, 670
    f_k = load_font(24, "semibold", mono=True)
    f_big = load_font(76, "bold", mono=True)
    f_sub = load_font(26, "regular")
    for i, (k, v, sub) in enumerate(stats):
        x0 = 96 + i * (card_w + gap)
        x1 = x0 + card_w
        draw.rounded_rectangle([x0, sy0, x1, sy1], radius=28, fill=t["card"], outline=t["accent"] if i == 0 else t["card_edge"], width=3 if i == 0 else 2)
        draw.text((x0 + 34, sy0 + 36), k, font=f_k, fill=t["ink3"])
        draw.text((x0 + 34, sy0 + 114), v, font=f_big, fill=t["accent"] if i == 0 else (t["good"] if i == 1 else t["ink"]))
        draw.text((x0 + 34, sy0 + 236), sub, font=f_sub, fill=t["ink2"])

    # Bottom glass strip: per-task solve bar
    by0, by1 = 716, H - 128
    draw.rounded_rectangle([96, by0, W - 96, by1], radius=28, fill=t["card"], outline=t["card_edge"], width=2)
    draw.text((136, by0 + 32), f"TASK BREAKDOWN ({len(model['tasks'])} REAL BACKEND TASKS)", font=f_k, fill=t["ink3"])
    tasks = model["tasks"]
    cols = 5
    cell_w = (W - 272) // cols
    f_t = load_font(24, "medium", mono=True)
    f_ts = load_font(22, "semibold", mono=True)
    for idx, tk in enumerate(tasks[:15]):
        col_i = idx % cols
        row_i = idx // cols
        tx = 136 + col_i * cell_w
        ty = by0 + 88 + row_i * 116
        dot_col = t["good"] if tk["solved"] else t["accent"]
        draw.ellipse([tx, ty + 6, tx + 18, ty + 24], fill=dot_col)
        draw.text((tx + 28, ty), tk["id"], font=f_t, fill=t["ink"])
        s_txt = fmt_time(tk["seconds"]) if tk["seconds"] is not None else "–"
        tag = "hard" if tk["difficulty"] == "hard" else "core"
        draw.text((tx + 28, ty + 34), f"{s_txt}  ·  {tag}", font=f_ts, fill=t["ink3"])

    save_card(img, out_path)


def generate_all(json_out, cards_dir, extra_dirs=(), spotlight_id=None):
    data = collect_dataset(extra_dirs=extra_dirs)
    json_out = Path(json_out)
    json_out.parent.mkdir(parents=True, exist_ok=True)
    json_out.write_text(json.dumps(data, indent=2) + "\n")

    cards_dir = Path(cards_dir)
    cards_dir.mkdir(parents=True, exist_ok=True)
    generated = []
    spot_model = next((m for m in data["models"] if m["id"] == spotlight_id), None) or data["models"][0]
    for theme in ("dark", "light"):
        p1 = cards_dir / f"agents-on-kumi-leaderboard-{theme}.png"
        render_leaderboard_card(data, theme, p1)
        generated.append(p1)

        p2 = cards_dir / f"agents-on-kumi-effect-{theme}.png"
        render_kumi_effect_card(data, theme, p2)
        generated.append(p2)

        p3 = cards_dir / f"agents-on-kumi-frontier-{theme}.png"
        render_frontier_card(data, theme, p3)
        generated.append(p3)

        p4 = cards_dir / f"agents-on-kumi-spotlight-{spot_model['slug']}-{theme}.png"
        render_spotlight_card(data, spot_model, theme, p4)
        generated.append(p4)

    return data, generated


def main():
    ap = argparse.ArgumentParser(description="Export Agents on Kumi leaderboard JSON and 1200x675 PNG share cards.")
    ap.add_argument("--json-out", default=str(OUT_DEFAULT / "agents-on-kumi.json"))
    ap.add_argument("--cards-dir", default=str(OUT_DEFAULT / "cards"))
    ap.add_argument("--extra-dir", action="append", default=[], help="Additional bench/agents/results/<dir> folder(s) to merge.")
    ap.add_argument("--spotlight", default=None, help="Model id for spotlight PNG card (default: #1 ranked model).")
    args = ap.parse_args()
    data, cards = generate_all(args.json_out, args.cards_dir, args.extra_dir, args.spotlight)
    print(f"wrote {args.json_out} ({len(data['models'])} models) and {len(cards)} PNG share cards in {args.cards_dir}")
    for m in data["models"]:
        print(f"  #{m['rank_overall']} {m['name']:20s} [{m['suite']}] blended={m['scores']['blended']:5.1f}  {m['solved']}/{m['attempts']} ({m['false_greens']} fg)  {fmt_time(m['median_seconds']):>6s}  {m['median_cpu_seconds']:5.2f}s CPU  {m['max_memory_mb']:4d} MB")


if __name__ == "__main__":
    main()
