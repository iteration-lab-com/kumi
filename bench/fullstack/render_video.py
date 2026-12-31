#!/usr/bin/env python3
"""Replay two measured swarm runs with their Chromium captures."""

import argparse
import json
import subprocess
from functools import lru_cache
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

BG, CARD, LINE = "#0b0f17", "#131a26", "#293548"
WHITE, MUTED, BLUE = "#f4f7fc", "#a3b2c8", "#84baff"
GREEN, RED, AMBER = "#10b981", "#ef4444", "#f59e0b"
FPS = 30
COLUMNS = (48, 984)
ACTS = ("foundation", "race", "assembly", "score")
STILLS = (3.2, 11.6, 24.5, 29.5)


@lru_cache(None)
def font(size, bold=False):
    inter = "Inter-" + ("Bold" if bold else "Regular") + ".otf"
    fallback = "DejaVuSans" + ("-Bold" if bold else "") + ".ttf"
    try:
        return ImageFont.truetype(inter, size)
    except OSError:
        return ImageFont.truetype(fallback, size)


def text(d, x, y, value, size=24, color=WHITE, bold=False, width=0, anchor="lm"):
    face = font(size, bold)
    s = str(value).replace("\n", " ")
    if width and face.getlength(s) > width:
        while s and face.getlength(s + "…") > width:
            s = s[:-1]
        s += "…"
    d.text((x, y), s, font=face, fill=color, anchor=anchor)


def card(d, x, y, w, h, fill=CARD, border=None, radius=14):
    d.rounded_rectangle((x, y, x + w - 1, y + h - 1), radius, fill, border, 2)


def ease(x):
    return 1 - (1 - min(1, max(0, x))) ** 3


def fmt(value, pattern):
    return "—" if value is None else pattern.format(value)


def route(name):
    return "/  Overview" if name == "overview" else "/" + name


def sync(r):
    judge = r.get("merged", {}).get("judge", {})
    if "board" not in r["selected"] or judge.get("live_sync_passed") is None:
        return None, "—"
    if not judge["live_sync_passed"]:
        return 0, "FAIL"
    ms = judge.get("live_sync_ms")
    return 1, "PASS" + (f"  ·  {ms:.0f} ms" if ms is not None else "")


def score(r):
    n = len(r["selected"])
    merged = r.get("merged", {})
    alone = sum(s["solved_alone"] for s in r["slices"].values()) if merged else None
    conflicts = sum(bool(b["conflict_files"]) for b in merged["branches"].values()) if merged else None
    deploy = merged.get("deploy_bytes")
    return [
        ("Foundation time", r["foundation"]["wall_s"], "{:.1f} s", -1),
        ("Slices solved alone", alone, "{}/" + str(n), 1),
        ("Merge conflicts", conflicts, "{}", -1),
        ("Screens passing in Chromium   /   plain merge", merged.get("passed"), "{}/" + str(n), 1),
        ("Screens passing   /   merge queue", r.get("queue", {}).get("passed"), "{}/" + str(n), 1),
        ("2-tab live sync   /   board", sync(r)[0], sync(r)[1], 1),
        ("Wall time", r["wall_s"], "{:,.1f} s", -1),
        ("Total cost", r["cost_usd"], "${:,.2f}", -1),
        ("Local CPU", r["cpu_s"], "{:,.1f} s", -1),
        ("Peak RAM", r["peak_ram_mb"], "{:,.0f} MiB", -1),
        ("Deploy size", deploy / 1e6 if deploy is not None else None, "{:,.2f} MB", -1),
    ]


class Film:
    def __init__(self, path, left, right, model):
        records = [json.loads(s) for s in path.read_text().splitlines() if s.strip()]
        valid = {r["stack"]: r for r in records if r["model"] == model and r["status"] != "provider_gap"}
        if left == right or not {left, right} <= valid.keys():
            raise ValueError("choose two different stacks with results for the same model")
        self.runs = valid[left], valid[right]
        self.model = model
        self.names = self.runs[0]["selected"]
        if self.names != self.runs[1]["selected"]:
            raise ValueError("both runs must use the same slices in the same order")
        self.root = path.parent
        self.duration = max((s["end_s"] for r in self.runs for s in r["slices"].values()), default=1)

    @lru_cache(32)  # noqa: B019 - bounded to one film per process
    def shot(self, file, w, h):
        with Image.open(self.root / file) as source:
            im = source.convert("RGB")
            im.thumbnail((w, h), Image.Resampling.LANCZOS)
            return im

    def capture(self, frame, row, x, y, w, h, scale):
        if not row.get("screenshot"):
            text(ImageDraw.Draw(frame), x + w // 2, y + h // 2, "No capture", 18, MUTED, anchor="mm")
            return
        im = self.shot(row["screenshot"], w, h)
        if scale < 1:
            im = im.resize(
                (max(1, int(im.width * scale)), max(1, int(im.height * scale))), Image.Resampling.LANCZOS
            )
        frame.paste(im, (x + (w - im.width) // 2, y + (h - im.height) // 2))

    @lru_cache(4)  # noqa: B019 - four static act backgrounds
    def banner(self, act):
        im = Image.new("RGB", (1920, 1080), BG)
        d = ImageDraw.Draw(im)
        n = len(self.names)
        titles = [
            f"From empty repo to full-stack app: {n + 1} parallel agents",
            f"{n} independent branches, one shared foundation",
            "Browser assembly   /   Plain merge",
            "Head to head   /   Final results",
        ]
        text(d, 48, 40, f"0{act + 1}   /   04       FULL-STACK SWARM", 20, BLUE, True)
        if any(r.get("synthetic") for r in self.runs):
            text(d, 960, 40, "SYNTHETIC DATA", 20, AMBER, True, anchor="mm")
        text(d, 1872, 40, self.model, 21, MUTED, width=1000, anchor="rm")
        text(d, 46, 105, titles[act], 49, WHITE, True)
        d.line((48, 151, 1872, 151), LINE, 2)
        if act != 3:
            for x, r in zip(COLUMNS, self.runs):
                text(d, x, 197, r["name"], 36, WHITE, True)
                if r["status"] == "foundation_failed":
                    text(d, x + 888, 197, "FOUNDATION FAILED", 20, RED, True, anchor="rm")
        return im

    def foundation(self, frame, d, x, r, t):
        f = r["foundation"]
        longest = max(a["foundation"]["wall_s"] for a in self.runs)
        progress = min(1, t * longest / (max(0.001, f["wall_s"]) * 2.45))
        row = f.get("judge", {}).get("slices", {}).get("foundation", {})
        color = AMBER if progress < 1 else GREEN if row.get("ok") else RED
        card(d, x, 251, 888, 113)
        text(d, x + 25, 289, "01    Shell, navigation & authentication", 25, WHITE, True)
        text(d, x + 860, 289, f"{progress * f['wall_s']:.1f} s", 25, color, True, anchor="rm")
        card(d, x + 25, 326, 838, 9, LINE)
        card(d, x + 25, 326, max(2, int(progress * 838)), 9, color)
        card(d, x, 392, 888, 558, CARD, LINE)
        text(d, x + 22, 425, "CHROMIUM     /     FOUNDATION", 18, MUTED, True)
        if progress < 1:
            text(d, x + 444, 687, "Building the foundation…", 28, AMBER, anchor="mm")
        else:
            label = "PASS" if row.get("ok") else f.get("error", "FAIL")
            text(d, x + 863, 425, label, 19, color, True, anchor="rm")
            scale = ease((t - 2.45 * f["wall_s"] / max(0.001, longest)) / 0.45)
            self.capture(frame, row, x + 16, 452, 856, 482, scale)

    def race(self, d, x, r, t):
        if not r["slices"]:
            return
        now = min(self.duration, (t - 3.5) / 11.7 * self.duration)
        rows = list(r["slices"].values())
        now = min(now, max(s["end_s"] for s in rows))
        samples = [v for v in r["swarm"]["samples"] if v["at_s"] <= now]
        costs = [s["cost_usd"] for s in rows if s["edit_end_s"] <= now]
        cpu = samples[-1]["cpu_seconds"] if samples else None
        if all(now >= s["edit_end_s"] and s["cpu_s"] is not None for s in rows):
            cpu = sum(s["cpu_s"] for s in rows)
        counters = [
            ("WALL TIME", f"{now:,.1f} s"),
            ("COST", fmt(sum(costs) if None not in costs else None, "${:.2f}")),
            ("LOCAL CPU", fmt(cpu, "{:,.1f} s")),
            ("PEAK RAM", fmt(max((v["ram_mb"] for v in samples), default=None), "{:,.0f} MiB")),
        ]
        for j, (label, value) in enumerate(counters):
            xx = x + 225 * j
            card(d, xx, 245, 213, 106)
            text(d, xx + 16, 274, label, 16, MUTED, True)
            text(d, xx + 16, 316, value, 26, WHITE, True, 185)
        for i, name in enumerate(self.names):
            s = r["slices"][name]
            y = 400 + i * 62
            card(d, x, y - 26, 888, 53)
            text(d, x + 16, y, route(name), 20, WHITE, True)
            bar = x + 179
            card(d, bar, y - 6, 518, 12, LINE)
            label, color = "Waiting", MUTED
            for key, end, stage, ink in [
                ("start_s", "edit_end_s", "Editing", AMBER),
                ("edit_end_s", "check_end_s", "Checks", BLUE),
                ("check_end_s", "end_s", "Chromium", "#bc9aff"),
            ]:
                if s[key] <= now:
                    label, color = stage, ink
                    a = int(518 * s[key] / self.duration)
                    b = int(518 * min(now, s[end]) / self.duration)
                    d.rectangle((bar + a, y - 6, bar + b, y + 5), fill=ink)
            if now >= s["end_s"]:
                color = GREEN if s["solved_alone"] else RED
                label = ("PASS" if s["solved_alone"] else "FAIL") + f"   {s['end_s']:.0f}s"
            text(d, x + 866, y, label, 19, color, True, anchor="rm")

    def assembly(self, frame, d, x, r, t):
        if not r["slices"]:
            return
        count = 0
        for i, name in enumerate(self.names):
            xx, yy = x + 450 * (i % 2), 236 + 145 * (i // 2)
            elapsed = t - 15.5 - 7 * i / len(self.names)
            if elapsed < 0:
                card(d, xx, yy, 438, 133, CARD, LINE)
                text(d, xx + 21, yy + 65, f"{i + 1:02}    {route(name)}", 22, MUTED)
                continue
            merged = r["merged"]
            files = merged["branches"][name]["conflict_files"]
            row = merged.get("judge", {}).get("slices", {}).get(name, {})
            ok = row.get("ok") and not files
            color = GREEN if ok else RED
            card(d, xx, yy, 438, 133, "#0b2523" if ok else "#311720", color)
            label_x = xx + 245 if ok else xx + 17
            card(d, label_x, yy + 17, 174, 36, BG)
            text(d, label_x + 12, yy + 35, route(name), 19, WHITE, True)
            if ok:
                count += 1
                self.capture(frame, row, xx + 6, yy + 5, 222, 123, ease(elapsed / 0.43))
                text(d, label_x + 9, yy + 89, "✓  PASS", 22, GREEN, True)
            else:
                text(d, label_x, yy + 78, "CONFLICT:" if files else "PLAYWRIGHT FAIL:", 18, RED, True)
                reason = files[0] if files else merged.get("error") or row.get("error") or "No result"
                text(d, label_x, yy + 106, str(reason)[:120], 18, WHITE, width=403)
        text(d, x + 888, 197, f"{count} / {len(self.names)} assembled", 23, GREEN, True, anchor="rm")
        if t >= 23 and "board" in self.names:
            passed, label = sync(r)
            card(d, x, 969, 888, 76, CARD, GREEN if passed else RED if passed == 0 else LINE)
            text(d, x + 22, 1007, "/board    ·    2-tab live sync", 24, WHITE, True)
            text(d, x + 863, 1007, label, 25, GREEN if passed else RED, True, anchor="rm")

    def scoreboard(self, d, t):
        complete = all(r["status"] == "complete" for r in self.runs)
        for x, r in zip((1125, 1624), self.runs):
            text(d, x, 203, r["name"], 35, WHITE, True, anchor="mm")
        for i, (a, b) in enumerate(zip(*map(score, self.runs))):
            if t < 25 + i * 0.08:
                break
            y = 271 + i * 68
            card(d, 48, y - 30, 1824, 61, CARD if i != 3 else "#1c2a3e", radius=9)
            text(d, 75, y, a[0], 26, WHITE if i in (3, 4) else MUTED, True)
            for x, row, other in [(1125, a, b), (1624, b, a)]:
                _, value, pattern, direction = row
                win = complete and None not in (value, other[1]) and direction * (value - other[1]) > 0
                if win:
                    card(d, x - 212, y - 25, 424, 50, "#0b302b", radius=8)
                text(d, x, y, fmt(value, pattern), 27, GREEN if win else WHITE, True, anchor="mm")
        note = (
            "Wall includes verification and both merges. CPU, RAM and cost cover coding agents."
            if complete
            else "Foundation failed on one or both stacks. Incomplete runs are unranked."
        )
        text(d, 48, 1030, note, 21, MUTED)

    def frame(self, t):
        act = sum(t >= boundary for boundary in (3.5, 15.5, 25))
        frame = self.banner(act).copy()
        d = ImageDraw.Draw(frame)
        if act == 3:
            self.scoreboard(d, t)
        else:
            for x, r in zip(COLUMNS, self.runs):
                if act == 0:
                    self.foundation(frame, d, x, r, t)
                elif act == 1:
                    self.race(d, x, r, t)
                else:
                    self.assembly(frame, d, x, r, t)
            if act == 1:
                text(
                    d,
                    48,
                    1032,
                    "Amber   Editing          Blue   Checks and wait          Violet   Browser          Cost updates as agents finish.",
                    20,
                    MUTED,
                )
        d.rectangle((0, 1074, int(t / 30 * 1920), 1079), GREEN)
        return frame


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jsonl", type=Path)
    for name in ("left", "right", "model"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--stills", type=Path)
    args = parser.parse_args()
    film = Film(args.jsonl, args.left, args.right, args.model)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    if args.stills:
        args.stills.mkdir(parents=True, exist_ok=True)
        for label, t in zip(ACTS, STILLS):
            film.frame(t).save(args.stills / f"{args.out.stem}-{label}.png")
    cmd = [
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        "1920x1080",
        "-r",
        str(FPS),
        "-i",
        "-",
        "-an",
        "-c:v",
        "libx264",
        "-threads",
        "2",
        "-preset",
        "veryfast",
        "-crf",
        "18",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(args.out),
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE) as encoder:
        for i in range(30 * FPS):
            encoder.stdin.write(film.frame(i / FPS).tobytes())
    if encoder.returncode:
        raise SystemExit(encoder.returncode)


if __name__ == "__main__":
    main()
