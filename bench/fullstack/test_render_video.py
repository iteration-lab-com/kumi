"""Offline regression tests. Keep the synthetic film and stills for visual inspection."""

import contextlib
import io
import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import render_video as video
import run_swarm as swarm
from PIL import Image, ImageDraw
from run_swarm import DEFAULT_MODEL, HERE, SLICES, git, head, merge, parse_args


def screenshot(path, page, accent):
    im = Image.new("RGB", (1280, 720), "#f5f7fc")
    d = ImageDraw.Draw(im)
    d.rectangle((0, 0, 230, 720), "#192238")
    video.text(d, 24, 49, "◈  Orbit", 30, "white", True)
    for i, label in enumerate(SLICES):
        if label == page:
            video.card(d, 12, 88 + i * 54, 203, 44, accent)
        video.text(d, 33, 110 + i * 54, label.title(), 18, "white")
    video.text(d, 275, 60, page.title(), 36, "#192238", True)
    video.card(d, 1080, 35, 155, 48, accent)
    video.text(d, 1104, 59, "+ New item", 19, "white", True)
    for col, group in enumerate(("Backlog", "In progress", "Done")):
        x = 275 + col * 326
        video.text(d, x, 139, group, 22, "#334155", True)
        for i in range(3 if page == "foundation" else (SLICES.index(page) + col) % 3 + 1):
            y = 172 + i * 167
            video.card(d, x, y, 305, 149, "white", "#e2e8f0")
            video.card(d, x + 18, y + 21, 86, 10, [accent, "#ee9231", "#ef6461"][(i + col) % 3])
            video.text(
                d, x + 18, y + 67, ["Design review", "Import contacts", "Release notes"][i], 20, "#192238", True
            )
            video.text(d, x + 18, y + 115, f"ORB-{438 + col * 8 + i}    ·    Product", 16, "#64748b")
            d.ellipse((x + 247, y + 97, x + 280, y + 130), accent)
    im.save(path)


def synthetic(root, k):
    stack, name, accent = [("kumi", "Kumi", "#057f71"), ("nextjs", "Next.js", "#5a58d1")][k]
    folder = root / stack
    folder.mkdir()
    shots, rows, branches = {}, {}, {}
    for i, s in enumerate(["foundation", *SLICES]):
        path = folder / (s + ".png")
        screenshot(path, s, accent)
        shots[s] = {
            "ok": not (k and i in (4, 6, 9)),
            "screenshot": str(path.relative_to(root)),
            "error": "Expected updated project name",
        }
        if i:
            end = 178 + (i * 61) % 142 + k * 38
            rows[s] = {
                "start_s": 0.01,
                "edit_end_s": end - 56,
                "check_end_s": end - 17,
                "end_s": end,
                "cost_usd": 0.69 + 0.09 * i,
                "cpu_s": 70 + i,
                "solved_alone": not (k and i in (4, 9)),
            }
            branches[s] = {"conflict_files": ["schema.sql"] if k and i == 6 else []}
    foundation = {"wall_s": 143 + k * 43, "judge": {"slices": {"foundation": shots.pop("foundation")}}}
    judge = {"slices": shots, "live_sync_passed": not k, "live_sync_ms": 42 if not k else None}
    merged = {"judge": judge, "passed": 10 - 3 * k, "branches": branches, "deploy_bytes": 12150000 + 167000000 * k}
    samples = [
        {"at_s": i, "cpu_seconds": i * 2.7, "ram_mb": int((6700 + 4110 * k) * math.sin(i / 300 * math.pi))}
        for i in range(300)
    ]
    return {
        "synthetic": True,
        "stack": stack,
        "name": name,
        "model": DEFAULT_MODEL,
        "status": "complete",
        "selected": SLICES,
        "foundation": foundation,
        "slices": rows,
        "merged": merged,
        "queue": {"passed": 10 - k * 2},
        "wall_s": 615 + 125 * k,
        "cost_usd": 13.45 - k,
        "cpu_s": 900 + 20 * k,
        "peak_ram_mb": 6700 + 4110 * k,
        "swarm": {"samples": samples},
    }


class HarnessTest(unittest.TestCase):
    def test_arguments(self):
        default = parse_args([])
        self.assertEqual((default.stacks, default.workers, default.slices), (["kumi", "nextjs"], 10, SLICES))
        a = parse_args(
            [
                "--slices",
                "tasks,board",
                "--login",
                "--no-lock",
                "--resume",
                "--models",
                "codex:example@high,claude:example",
                "--stacks",
                "rails",
            ]
        )
        self.assertEqual((a.workers, a.slices), (2, ["board", "tasks"]))
        self.assertTrue(a.login and a.no_lock and a.resume)
        for pair in (["--slices", "typo"], ["--models", "bad"], ["--workers", "0"]):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                parse_args(pair)

    def test_conflict_and_queue(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            git(["init", "-q", "-b", "main"], repo)
            (repo / "schema.sql").write_text("base")
            git(["add", "."], repo)
            git(["commit", "-qm", "foundation"], repo)
            base = head(repo)
            names = ["overview", "board", "tasks", "projects"]
            for name, file in zip(names, ["bad", "schema.sql", "schema.sql", "good"]):
                git(["checkout", "-qb", "slice/" + name, base], repo)
                (repo / file).write_text(name)
                git(["add", "."], repo)
                git(["commit", "-qm", name], repo)
            git(["checkout", "main"], repo)
            plain = merge(repo, names)
            self.assertEqual(plain["tasks"]["conflict_files"], ["schema.sql"])
            self.assertTrue((repo / "bad").exists())
            git(["reset", "--hard", base], repo)
            queue = merge(repo, names, lambda _: {"checks": {"test": not (repo / "bad").exists()}})
            self.assertTrue(queue["overview"]["refused_by_queue"])
            self.assertEqual(queue["overview"]["head"], base)
            self.assertFalse((repo / "bad").exists())
            self.assertTrue((repo / "good").exists())
            self.assertEqual((repo / "schema.sql").read_text(), "board")
            self.assertEqual(git(["status", "--porcelain"], repo).stdout, "")

    def test_judge_exit_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            dest = out / "screenshots" / "example" / "merged"
            server = unittest.mock.Mock()
            server.poll.return_value = None
            run = unittest.mock.Mock(cpus=[], start=unittest.mock.Mock(return_value=server))

            def judge(cmd, **kwargs):
                shot = dest / "board.png"
                rows = {"board": {"ok": True, "screenshot": str(shot)}, "tasks": {"ok": False}}
                Path(cmd[-1]).write_text(json.dumps({"slices": rows, "passed": 1}))
                return 1, 0.2

            def health(url, timeout):
                response = unittest.mock.MagicMock()
                response.__enter__.return_value = unittest.mock.Mock(status=200, url=url)
                return response

            with (
                patch.object(swarm, "urlopen", health),
                patch.object(swarm, "idle_rss", return_value=42),
                patch.object(swarm.procs, "run", judge),
                patch.object(swarm.procs, "stop") as stop,
            ):
                r = swarm.browser(run, out / "log", dest, ["board", "tasks"])
            stop.assert_called_once_with(server)
            self.assertEqual(r["passed"], 1)
            self.assertEqual(r["judge"]["slices"]["board"]["screenshot"], "screenshots/example/merged/board.png")

    def test_failed_foundation(self):
        run = object.__new__(swarm.Round)
        run.args = parse_args([])
        run.base = Path(".")
        run.stack = unittest.mock.Mock(id="rails")
        run.stack.name = "Rails"
        run.cpus, run.model = [], DEFAULT_MODEL
        run.attempt = unittest.mock.Mock()
        run.capture = unittest.mock.Mock()
        run.edit = unittest.mock.Mock(
            return_value={"provider_gap": False, "cost_usd": None, "cpu_s": 1, "peak_ram_mb": 4}
        )
        run.verify = unittest.mock.Mock(return_value={"booted": False, "error": "Build failed"})
        run.race = unittest.mock.Mock()
        result = run.run()
        run.race.assert_not_called()
        self.assertEqual(result["status"], "foundation_failed")
        self.assertIsNone(result["cost_usd"])

    def test_round(self):
        # Exercise the actual branch import, parallel execution, merges, and failure gate.
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            image = work / "image"
            image.mkdir()
            (image / "base.txt").write_text("seed")
            a = parse_args(["--slices", "board,tasks", "--out", tmp])
            stack = type("Stack", (), {"id": "kumi", "name": "Kumi"})()
            with patch.object(Path, "read_text", return_value=""):
                run = swarm.Round(a, stack, DEFAULT_MODEL, image, work, [])
            barrier = swarm.threading.Barrier(2, timeout=5)

            def edit(attempt, name, start):
                if name != "foundation":
                    self.assertTrue((attempt.app / "foundation").exists())
                    barrier.wait()
                (attempt.app / name).write_text(name)
                return {"provider_gap": False, "cost_usd": 1, "cpu_s": 2, "peak_ram_mb": 3}

            def verify(repo, name, selected=None, revision=None, **kw):
                if kw.get("gate"):
                    return {"checks": {"build": name != "gate-board"}}
                if name in ("queue", "merged"):
                    self.assertEqual((repo / "board").exists(), name == "merged")
                    self.assertTrue((repo / "tasks").exists())
                return {"booted": True, "passed": 1}

            with patch.object(run, "edit", edit), patch.object(run, "verify", verify):
                result = run.run()
            self.assertEqual(result["cost_usd"], 3)
            self.assertEqual(result["slices"]["board"]["touched_files"], ["board"])
            self.assertTrue(result["queue"]["branches"]["board"]["refused_by_queue"])
            swarm.publish(work, [result])
            (work / "swarm.jsonl").write_text(json.dumps(result) + "\n")
            swarm.main(parse_args(["--resume", "--stacks", "kumi", "--out", tmp, "--slices", "board,tasks"]))
            self.assertEqual(len(json.loads((work / "fullstack-replay.json").read_text())["runs"]), 1)


class VideoTest(unittest.TestCase):
    def test_render(self):
        root = Path(tempfile.mkdtemp(prefix="fullstack-video-"))
        data, out = root / "swarm.jsonl", root / "synthetic.mp4"
        data.write_text("".join(json.dumps(synthetic(root, k)) + "\n" for k in range(2)))
        subprocess.run(
            [
                sys.executable,
                str(HERE / "render_video.py"),
                str(data),
                "--left",
                "kumi",
                "--right",
                "nextjs",
                "--model",
                DEFAULT_MODEL,
                "--out",
                str(out),
                "--stills",
                str(root),
            ],
            check=True,
        )
        probe = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_streams", "-of", "json", out]))
        stream = probe["streams"][0]
        self.assertEqual((stream["width"], stream["height"], stream["r_frame_rate"]), (1920, 1080, "30/1"))
        self.assertEqual((stream["codec_name"], stream["pix_fmt"]), ("h264", "yuv420p"))
        self.assertAlmostEqual(float(stream["duration"]), 30, places=2)
        data = out.read_bytes()
        self.assertLess(data.index(b"moov"), data.index(b"mdat"))
        print(f"{out} ({out.stat().st_size} bytes, H.264 yuv420p, 1920x1080, 30 fps, 30 s)")
        for act in video.ACTS:
            path = root / f"synthetic-{act}.png"
            with Image.open(path) as im:
                self.assertEqual(im.size, (1920, 1080))
                im.verify()
            print(path)


if __name__ == "__main__":
    unittest.main()
