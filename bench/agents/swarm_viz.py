#!/usr/bin/env python3
"""Show a round of `run.py --together`: as data for an interactive replay, and as a video.

    swarm_viz.py replay results/<run>/together.jsonl --out results/<run>/swarm-replay.json
    swarm_viz.py video results/<run>/together.jsonl --left kumi --right express \\
                 --model claude:claude-sonnet-5-5 --out /tmp/kumi-vs-express.mp4 --stills /tmp/stills

Everything shown is read from together.jsonl; nothing is estimated. In the video both sides run on one
clock, sped up by the same factor, from the first start to the last finish. The merges come after
that, one by one in the order they were made, and that part is not to scale (the video says so).

`replay` needs Python alone. `video` needs Pillow and ffmpeg.
"""

import argparse
import collections
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
STACKS = {
    "kumi": ("Kumi", "Rust · Kumi"), "express": ("Express", "Node.js · Express"), "rails": ("Rails", "Ruby on Rails"),
    "hono": ("Hono", "Bun · Hono"), "axum": ("axum", "Rust · axum"), "blood": ("Blood", "Blood"),
}
MODELS = {
    "claude:claude-sonnet-5-5": ("claude-sonnet-5-5", "Claude Sonnet 5.5", "Anthropic"),
    "codex:gpt-6.2-sol": ("codex-gpt-6-2-sol", "Codex GPT-6.2-Sol", "OpenAI"),
}
PROVIDERS = {"claude": "Anthropic", "codex": "OpenAI", "antigravity": "Google", "grok": "xAI"}


def app_config(name):
    return json.loads((HERE / "apps" / name / "app.json").read_text())


def app_of(record):
    """The app's name in bench/compare, which is what the replay calls it."""
    name = record.get("app", "invoice")
    return app_config(name).get("compare", name)


def rounds_in(files):
    """The finished rounds of all files, by (app, model, stack). Of several rounds of one key the last one counts."""
    found = {}
    for file in files:
        for line in Path(file).read_text().splitlines():
            if line.strip():
                r = json.loads(line)
                if r.get("finished"):
                    found[(app_of(r), r["model"], r["stack"])] = r
    return found


def model_of(spec):
    if spec in MODELS:
        return MODELS[spec]
    runner, _, name = spec.partition(":")
    ident = re.sub(r"[^a-z0-9]+", "-", (name if name.startswith(runner) else f"{runner}-{name}").lower()).strip("-")
    return ident, name, PROVIDERS.get(runner, runner)


def state_of(record, info):
    """merged_passing | failed_judge | merge_conflict, of one task on the merged project."""
    if info["merge"] == "conflict":
        return "merge_conflict"
    return "merged_passing" if info["merged_solved"] else "failed_judge"


def counts(record):
    states = collections.Counter(state_of(record, i) for i in record["per_task"].values())
    return states["merged_passing"], states["merge_conflict"], states["failed_judge"]


def peak_ram(record):
    return (record.get("swarm") or {}).get("peak_anon_mb")


# ---- the replay


def task_text(task):
    folder = HERE / "tasks" / task
    title = json.loads((folder / "task.json").read_text())["title"]
    for part in re.split(r"\n\s*\n", (folder / "prompt.md").read_text()):
        text = " ".join(part.replace("`", "").replace("*", "").split())
        if text and not text.startswith(("#", "```")):
            return title, text if len(text) <= 200 else text[:199].rsplit(" ", 1)[0] + "…"
    return title, title


def note_of(record, info, earlier):
    alone = "Alone, its result passed every hidden check." if info["alone_solved"] else f"Alone, its result already failed {len(info['alone_checks_failed'])} hidden check(s)."
    if info["merge"] == "conflict":
        peers = f" with the merged results of {', '.join(earlier)}" if earlier else ""
        return f"Merge conflict in {', '.join(info.get('conflict_files', []))}{peers}; the merge was undone and left out. {alone}"
    if info["merged_solved"]:
        return "Merged without a conflict; every hidden check passes on the merged project."
    failed = info["merged_checks_failed"]
    if failed == ["the app builds and starts"]:
        return f"Merged without a conflict, but the merged project does not build and start. {alone}"
    return f"Merged without a conflict, but {len(failed)} hidden check(s) fail on the merged project, first: {failed[0] if failed else 'none ran'}. {alone}"


def lanes_of(record):
    merged, lanes = [], []
    for n, task in enumerate(record["tasks"], 1):
        i = record["per_task"][task]
        title, summary = task_text(task)
        conflicts = i.get("conflict_files", [])
        peers = [(agent, name) for agent, name, files in merged if set(files) & set(conflicts)]
        end = i["finished_offset_s"]
        state = state_of(record, i)
        lanes.append({
            "lane": n, "agent_id": f"agent-{n:02}", "task_id": task, "short_name": task, "task_title": title, "task_summary": summary,
            "start_s": i["started_offset_s"], "edit_end_s": i.get("last_check_started_s", end), "check_end_s": i.get("last_check_finished_s", end), "end_s": end, "duration_s": i["duration_s"],
            "status": state, "judge_verdict": {"merged_passing": "pass", "merge_conflict": "blocked_conflict", "failed_judge": "fail"}[state],
            "judge_note": note_of(record, i, [name for _, name in peers]),
            "local_cpu_s": i["cpu_seconds"], "peak_ram_mb": i["peak_ram_mb"], "cost_usd": i["cost_usd"], "touched_files": i["diff"].get("names", []),
            "conflict_at_s": end if conflicts else None, "conflict_files": conflicts, "collided_with": [agent for agent, _ in peers],
            "solved_alone": i["alone_solved"], "steps": i["steps"],
        })
        if i["merge"] == "clean":
            merged.append((f"agent-{n:02}", task, i["diff"].get("names", [])))
    return lanes


def replay(opts):
    found = rounds_in(opts.files)
    if not found:
        sys.exit("no finished round in the files given")
    records = list(found.values())
    apps = {}  # name -> (title, agents)
    for r in records:
        apps[app_of(r)] = (app_config(r.get("app", "invoice"))["title"], max(len(r["tasks"]), apps.get(app_of(r), ("", 0))[1]))
    stacks = sorted({r["stack"] for r in records}, key=lambda s: (s != "kumi", list(STACKS).index(s) if s in STACKS else 99))
    models = list(dict.fromkeys(r["model"] for r in records))
    videos = dict(v.split("=", 1) for v in opts.video)
    m = records[0].get("machine") or {}
    runs = []
    for app in apps:
        for model, stack in ((x, y) for x in models for y in stacks if (app, x, y) in found):
            r = found[(app, model, stack)]
            passing, conflicts, failed = counts(r)
            summary = {
                "agents_total": len(r["tasks"]), "merged_passing": passing, "merge_conflicts": conflicts, "failed_judge": failed,
                "false_greens": sum(bool(i["alone_own_green"] and not i["alone_solved"]) for i in r["per_task"].values()),
                "wall_seconds": r["wall_seconds"], "local_cpu_seconds": r["cpu_seconds"], "peak_swarm_ram_mb": peak_ram(r), "total_cost_usd": r["cost_usd"],
                "solved_alone": r["alone_solved"], "merged_project_builds": r["merged_builds"],
            }
            if r.get("queue"):
                summary["merge_queue"] = {k: r["queue"][k] for k in ("merged_solved", "conflicts", "refused")}
            runs.append({"id": f"{app}__{model_of(model)[0]}__{stack}", "app": app, "model": model_of(model)[0], "stack": stack, "stack_label": STACKS.get(stack, (stack,))[0], "video_url": None, "summary": summary, "lanes": lanes_of(r)})
    rivals = [s for s in stacks if s != "kumi"]
    versions = {v for r in records for name, v in (r.get("stack_tools") or {}).items() if name == "kumi"}
    data = {
        "schema_version": 1, "status": "measured",
        "status_note": "One round per stack and model. Merges were made after the last agent had finished, one by one in lane order, and a merge with conflicts was undone and left out: nobody resolved one. "
                       "A conflict is drawn at the end of its agent's lane (conflict_at_s = end_s). edit_end_s is when the agent's last run of the project's checks began, check_end_s when it ended. "
                       "Swarm memory is without file cache; a lane's peak_ram_mb includes it. CPU and memory include the agent tool itself.",
        "measured_date": max(r["started"] for r in records)[:10], "kumi_version": " / ".join(sorted(versions)) or None,
        "hardware": f"{m.get('cpu', 'unknown processor')}, {m.get('memory_gb', '?')} GB; {records[0]['cpus']} of {m.get('threads', '?')} hardware threads for all agents together" if m else "unknown",
        "source": "bench/agents/run.py --together", "video_url": opts.video_url, "video_poster_url": opts.poster_url,
        "videos": {f"{app}__{model_of(model)[0]}__{s}": videos.get(f"{app}__{model_of(model)[0]}__{s}") for app in apps for model in models for s in rivals if (app, model, s) in found},
        "defaults": {"app": next(iter(apps)), "model": model_of(models[0])[0], "rival": rivals[0] if rivals else None},
        "apps": [{"id": app, "label": f"{title} · {k} agents", "agents": k, "description": f"{k} features added to one app at the same moment, each by its own agent on its own copy, then merged."} for app, (title, k) in apps.items()],
        "models": [dict(zip(("id", "label", "provider"), model_of(x))) for x in models],
        "rivals": [{"id": s, "label": STACKS.get(s, (s, s))[0], "runtime": STACKS.get(s, (s, s))[1]} for s in rivals],
        "runs": runs,
    }
    opts.out.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n")
    print(f"{opts.out}: {len(runs)} runs, {opts.out.stat().st_size / 1024:.0f} KB")


# ---- the video

W, H, FPS = 1920, 1080, 30
BG, PANEL, TRACK, LINE = (15, 18, 23), (23, 27, 34), (34, 40, 49), (48, 55, 66)
TEXT, SOFT, FAINT = (236, 239, 243), (164, 172, 184), (118, 127, 140)
AMBER, AMBER_DONE, GREEN, RED = (226, 164, 52), (133, 104, 52), (61, 178, 119), (222, 87, 78)
FONTS = {
    "regular": ("Inter-Regular.otf", "Inter-Regular.ttf", "DejaVuSans.ttf"), "medium": ("Inter-Medium.otf", "Inter-Medium.ttf", "DejaVuSans.ttf"),
    "bold": ("Inter-SemiBold.otf", "Inter-SemiBold.ttf", "DejaVuSans-Bold.ttf"),
}


class Pen:
    """Text and boxes on one picture, with the fonts found on this machine."""

    def __init__(self, folder):
        from PIL import ImageFont

        self.lib, self.kept, self.files = ImageFont, {}, {}
        roots = [Path(folder)] if folder else [Path("/usr/share/fonts"), Path.home() / ".local/share/fonts", Path("/Library/Fonts"), Path("/System/Library/Fonts")]
        have = {p.name: p for root in reversed(roots) if root.is_dir() for p in root.rglob("*.[ot]tf")}
        for weight, names in FONTS.items():
            self.files[weight] = next((have[n] for n in names if n in have), None)
            if self.files[weight] is None:
                sys.exit(f"none of {', '.join(names)} was found: give a folder that has one with --fonts")

    def font(self, size, weight):
        if (size, weight) not in self.kept:
            self.kept[(size, weight)] = self.lib.truetype(str(self.files[weight]), size)
        return self.kept[(size, weight)]

    def on(self, image):
        from PIL import ImageDraw

        self.d = ImageDraw.Draw(image)
        return self

    def text(self, x, y, text, size=18, color=TEXT, weight="regular", anchor="lm", room=None):
        """`room`: the width it may take; longer text is cut with an ellipsis, never drawn over its neighbour."""
        font = self.font(size, weight)
        if room is not None and self.d.textlength(text, font=font) > room:
            while text and self.d.textlength(text + "…", font=font) > room:
                text = text[:-1]
            text = text.rstrip() + "…"
        self.d.text((x, y), text, font=font, fill=color, anchor=anchor)

    def number(self, x, y, text, size, color, weight="bold"):
        """Digits of one width, so that a running number does not shake."""
        font = self.font(size, weight)
        wide = max(self.d.textlength(c, font=font) for c in "0123456789")
        for c in text:
            w = wide if c.isdigit() else self.d.textlength(c, font=font)
            self.d.text((x + w / 2, y), c, font=font, fill=color, anchor="mm")
            x += w

    def box(self, x0, y0, x1, y1, color, radius=0):
        if x1 - x0 >= 1:
            self.d.rounded_rectangle((x0, y0, x1, y1), radius=min(radius, (x1 - x0) / 2), fill=color)


def clock(seconds):
    return f"{int(seconds) // 60}:{int(seconds) % 60:02}"


def at(samples, key, t):
    """A measured running total at time t, straight between two samples."""
    before = {"at_s": 0, key: 0}
    for s in samples:
        if s["at_s"] >= t:
            span = s["at_s"] - before["at_s"]
            return before[key] + (s[key] - before[key]) * ((t - before["at_s"]) / span if span else 1)
        before = s
    return before[key]


OUTCOME = {"merged_passing": ("merged, passing", GREEN), "merge_conflict": ("conflict", RED), "failed_judge": ("merged, but fails", RED)}
NAME_W, STATUS_W = 252, 208


def panel(pen, record, x, w, t, merged, scale):
    """One side at `t` seconds of the round, with `merged` results merged so far. `scale`: seconds of a full track."""
    tasks, info = record["tasks"], record["per_task"]
    top, k = 116, len(tasks)
    pen.box(x, top, x + w, H - 62, PANEL, 10)
    wall = record["wall_seconds"]
    label = STACKS.get(record["stack"], (record["stack"],))[0]
    pen.text(x + 24, top + 36, label, 32, weight="bold")
    seen = tasks[:merged]
    passing = sum(state_of(record, info[n]) == "merged_passing" for n in seen)
    conflicts = sum(info[n]["merge"] == "conflict" for n in seen)
    finished = [n for n in tasks if info[n]["finished_offset_s"] <= t]
    phase = f"{len(finished)} of {k} agents finished" if merged == 0 else f"{merged} of {k} merges tried"
    broken = merged == k and not record["merged_builds"]
    pen.text(x + w - 24, top + 36, "the merged app does not build" if broken else phase, 19, RED if broken else SOFT, "medium" if broken else "regular", anchor="rm")
    samples = (record.get("swarm") or {}).get("samples") or []
    cpu = record["cpu_seconds"] if t >= wall else at(samples, "cpu_seconds", t)
    cost = sum(info[n]["cost_usd"] or 0 for n in finished)
    tiles = [
        ("Merged & passing", f"{passing}/{k}" if merged else "–", (GREEN if passing else RED) if merged else SOFT), ("Merge conflicts", str(conflicts) if merged else "–", (RED if conflicts else TEXT) if merged else SOFT),
        ("Wall time", clock(t if t < wall else round(wall)), TEXT), ("Cost so far", f"${cost:.2f}", TEXT), ("Local CPU", f"{cpu:.0f} s" if cpu is not None else "–", TEXT),
    ]
    tw = (w - 48) / len(tiles)
    for n, (name, value, color) in enumerate(tiles):
        pen.text(x + 24 + n * tw, top + 80, name, 16, SOFT)
        pen.number(x + 24 + n * tw, top + 110, value, 30, color)
    y0 = top + 146
    row = (H - 62 - 12 - y0) / k
    tx, tw = x + 24 + NAME_W, w - 48 - NAME_W - STATUS_W
    for n, task in enumerate(tasks):
        i, y = info[task], y0 + row * n + row / 2
        start, end = i["started_offset_s"], i["finished_offset_s"]
        half = min(9, row * 0.3)
        pen.text(x + 24, y, task, 17, TEXT, room=NAME_W - 14)
        pen.box(tx, y - half, tx + tw, y + half, TRACK, 4)
        now = min(max(t, start), end)
        color, status, tint = AMBER, "working", AMBER
        if n < merged:
            state = state_of(record, i)
            status, color = OUTCOME[state]
            tint = color
            if state == "merge_conflict":
                files = i.get("conflict_files", [])
                status = f"conflict: {files[0].rsplit('/', 1)[-1]}" + (f" +{len(files) - 1}" if len(files) > 1 else "") if files else status
        elif t >= end:
            color, status, tint = AMBER_DONE, f"done in {i['duration_s']:.0f} s", SOFT
        elif t < start:
            status, tint = "waiting", FAINT
        else:
            steps = sum(s <= t for s in i.get("step_offsets_s", []))
            status = f"working, {steps} step{'' if steps == 1 else 's'}"
        pen.box(tx + tw * start / scale, y - half, tx + tw * now / scale, y + half, color, 4)
        pen.text(tx + tw + 14, y, status, 17, tint, "medium", room=STATUS_W - 14)


def frame(pen, image, sides, t, merged, scale, heading, note, foot):
    pen.on(image)
    pen.d.rectangle((0, 0, W, H), fill=BG)
    pen.text(40, 40, heading[0], 34, weight="bold")
    pen.text(40, 82, heading[1], 20, SOFT)
    pen.number(W - 40 - 118, 40, clock(t if t < scale else round(scale)), 44, TEXT)
    pen.text(W - 40, 82, note, 20, SOFT, anchor="rm")
    w = (W - 80 - 32) / 2
    for n, record in enumerate(sides):
        panel(pen, record, 40 + n * (w + 32), w, t, merged, scale)
    pen.text(40, H - 31, foot, 16, FAINT, room=W - 80)


def scoreboard(pen, image, sides, heading, foot):
    pen.on(image)
    pen.d.rectangle((0, 0, W, H), fill=BG)
    pen.text(W / 2, 92, heading[0], 44, weight="bold", anchor="mm")
    pen.text(W / 2, 146, heading[1], 23, SOFT, anchor="mm")
    k = len(sides[0]["tasks"])
    ram = lambda r: "–" if peak_ram(r) is None else f"{peak_ram(r) / 1024:.1f} GB"  # noqa: E731
    rows = [
        ("Solved alone, before merging", [r["alone_solved"] for r in sides], lambda v: f"{v}/{k}", 1), ("Merge conflicts", [counts(r)[1] for r in sides], str, -1),
        ("Merged & passing", [counts(r)[0] for r in sides], lambda v: f"{v}/{k}", 1),
    ]
    if all(r.get("queue") for r in sides):
        rows.append(("Passing after a merge queue that refuses red merges", [r["queue"]["merged_solved"] for r in sides], lambda v: f"{v}/{k}", 1))
    rows += [
        ("Wall time, all agents", [r["wall_seconds"] for r in sides], lambda v: clock(round(v)), -1), ("Total cost at list prices", [r["cost_usd"] for r in sides], lambda v: "–" if v is None else f"${v:.2f}", -1),
        ("Local CPU", [r["cpu_seconds"] for r in sides], lambda v: "–" if v is None else f"{v:.0f} s", -1), ("Peak RAM, all agents together", [peak_ram(r) for r in sides], None, -1),
    ]
    x0, xa, xb, y0 = 300, 1200, 1520, 226
    step = min(88, (H - 90 - y0 - 50) / len(rows))
    for x, r in zip((xa, xb), sides):
        pen.text(x, y0, STACKS.get(r["stack"], (r["stack"],))[0], 34, weight="bold", anchor="mm")
    for n, (name, values, show, better) in enumerate(rows):
        y = y0 + 62 + n * step + step / 2 - 14
        pen.d.line((x0, y - step / 2, W - x0, y - step / 2), fill=LINE, width=1)
        pen.text(x0, y, name, 26, SOFT)
        shown = [ram(r) for r in sides] if show is None else [show(v) for v in values]
        best = None if None in values or shown[0] == shown[1] else (max if better > 0 else min)(values)
        for x, v, s in zip((xa, xb), values, shown):
            pen.text(x, y, s, 36, GREEN if v == best else TEXT, "bold", "mm")
    pen.text(W / 2, H - 76, "Green: the better of the two. A merge with conflicts is undone and left out; nobody resolves it. One round per stack.", 18, SOFT, anchor="mm")
    pen.text(W / 2, H - 40, foot, 16, FAINT, anchor="mm", room=W - 80)


def video(opts):
    try:
        from PIL import Image
    except ImportError:
        sys.exit("`video` needs Pillow (pip install pillow)")
    if not shutil.which("ffmpeg"):
        sys.exit("`video` needs ffmpeg")
    found = rounds_in(opts.files)
    first = next(iter(found), None) or sys.exit("no finished round in the files given")
    app, model = opts.app or first[0], opts.model or first[1]
    sides = []
    for stack in (opts.left, opts.right):
        if (app, model, stack) not in found:
            sys.exit(f"no finished round of {app}, {model} on {stack}. There are: {'; '.join(', '.join(key) for key in found)}")
        sides.append(found[(app, model, stack)])
    if sides[0]["tasks"] != sides[1]["tasks"]:
        sys.exit("the two rounds were made with different tasks or in another order: they cannot be shown side by side")
    k, scale = len(sides[0]["tasks"]), max(r["wall_seconds"] for r in sides)
    race, turn, hold = opts.race, opts.merge / k, opts.hold
    speed = scale / race
    m = sides[0].get("machine") or {}
    names = [STACKS.get(r["stack"], (r["stack"],))[0] for r in sides]
    at_once = min(sides[0].get("workers", k), k)
    heading = (f"{k} agents, {k} features, one repository" if at_once == k else f"{k} features, {at_once} agents at once, one repository", f"{model_of(model)[1]}. The same tasks at the same moment on {names[0]} and {names[1]}, then merged with git")
    foot = f"Measured {sides[0]['started'][:10]} on {m.get('cpu', 'one machine')}, {sides[0]['cpus']} hardware threads for all agents. Kumi's open benchmark: bench/agents, run.py --together"
    pen, image = Pen(opts.fonts), Image.new("RGB", (W, H), BG)
    frames = [("race", n / (race * FPS) * scale, 0) for n in range(round(race * FPS))] + [("merge", scale, min(k, int(n / (turn * FPS)))) for n in range(round((opts.merge + 1.6) * FPS))]
    frames += [("score", scale, k)] * round(hold * FPS)
    stills = {"race": round(race * FPS * 0.55), "merged": len(frames) - round(hold * FPS) - 2, "score": len(frames) - 2}
    opts.out.parent.mkdir(parents=True, exist_ok=True)
    cmd = ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-", "-c:v", "libx264", "-threads", "2", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(opts.out)]
    if opts.stills:
        opts.stills.mkdir(parents=True, exist_ok=True)
    out = subprocess.Popen(cmd, stdin=subprocess.PIPE)
    drawn = data = None
    for n, (part, t, merged) in enumerate(frames):
        if (part, t, merged) != drawn:
            if part == "score":
                scoreboard(pen, image, sides, heading, foot)
            else:
                note = f"all agents, {speed:.1f}× speed" if part == "race" else "merging one by one, not to scale"
                frame(pen, image, sides, t, merged, scale, heading, note, foot)
            drawn, data = (part, t, merged), image.tobytes()
        if opts.stills and n in stills.values():
            image.save(opts.stills / f"{opts.out.stem}-{next(s for s, at_n in stills.items() if at_n == n)}.png")
        out.stdin.write(data)
    out.stdin.close()
    if out.wait() != 0:
        sys.exit("ffmpeg failed")
    print(f"{opts.out}: {len(frames) / FPS:.1f} s, {opts.out.stat().st_size / 1e6:.1f} MB")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="what", required=True)
    r = sub.add_parser("replay", help="write the data of an interactive replay")
    r.add_argument("--video", action="append", default=[], metavar="KEY=URL", help="the address of a video, for example invoices__claude-sonnet-5-5__express=/v.mp4")
    r.add_argument("--video-url")
    r.add_argument("--poster-url")
    v = sub.add_parser("video", help="render two stacks side by side")
    v.add_argument("--left", default="kumi")
    v.add_argument("--right", required=True)
    v.add_argument("--app", help="the app, by its name in bench/compare (default: the first one there)")
    v.add_argument("--model", help="as in together.jsonl (default: the first one there)")
    v.add_argument("--race", type=float, default=13, help="seconds of video for the agents' work (default 13)")
    v.add_argument("--merge", type=float, default=4, help="seconds of video for the merges (default 4)")
    v.add_argument("--hold", type=float, default=4, help="seconds of video for the scoreboard (default 4)")
    v.add_argument("--stills", type=Path, help="also write three frames as PNG into this folder")
    v.add_argument("--fonts", help="a folder with Inter or DejaVu Sans (default: the system's)")
    for p in (r, v):
        p.add_argument("files", nargs="+", type=Path, help="together.jsonl, one or more")
        p.add_argument("--out", type=Path, required=True)
    opts = ap.parse_args()
    (replay if opts.what == "replay" else video)(opts)


if __name__ == "__main__":
    main()
