"""Tasks. A task is a folder in bench/agents/tasks:

    task.json        app, kind, difficulty, what it is meant to reveal
    prompt.md        the request, in a product owner's words: the same text for every stack
    checks.py        hidden: checks(t), black-box over HTTP and a read-only look at the database
    seed.py          hidden, optional: seed(con) adds rows to the database every attempt starts from
    start/<stack>.patch      optional: a planted change (a bug, a slow query) on the base image
    solutions/<stack>.patch  hidden: a reference solution, to prove the checks on
    wrong/<stack>.patch      hidden, optional: a solution that passes the project's own checks and is wrong
"""

import importlib.util
import json
import sqlite3
import sys
from pathlib import Path

from . import paths
from .procs import Fail

KINDS = ["endpoint", "behaviour", "schema", "bug", "cross-cutting", "performance", "page", "refactor", "trap", "multi-feature", "security"]


def load_module(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Task:
    def __init__(self, folder):
        self.dir = Path(folder)
        self.id = self.dir.name
        try:
            self.cfg = json.loads((self.dir / "task.json").read_text())
            self.prompt = (self.dir / "prompt.md").read_text().strip()
        except (OSError, ValueError) as e:
            raise Fail(f"task {self.id}: {e}")
        self.app = self.cfg["app"]
        self.kind = self.cfg["kind"]
        if self.kind not in KINDS:
            raise Fail(f"task {self.id}: kind {self.kind!r} is not one of {KINDS}")
        self.difficulty = self.cfg["difficulty"]
        self.suite = self.cfg.get("suite", "v1")
        self.title = self.cfg["title"]
        self.reveals = self.cfg["reveals"]
        # A task whose starting state already passes its checks (a refactor) is solved only by a change.
        self.needs_change = bool(self.cfg.get("needs_change"))

    def start_patch(self, stack):
        p = self.dir / "start" / f"{stack}.patch"
        return p if p.is_file() else None

    def solution(self, stack):
        p = self.dir / "solutions" / f"{stack}.patch"
        return p if p.is_file() else None

    def wrong(self, stack):
        """A solution that looks right and is not (a trap sprung): the hidden checks must reject it."""
        p = self.dir / "wrong" / f"{stack}.patch"
        return p if p.is_file() else None

    def planted(self):
        return (self.dir / "start").is_dir()

    def start_inputs(self, stack):
        files = [(name, self.dir / name) for name in ("seed.py",) if (self.dir / name).is_file()]
        common = paths.APPS / self.app / f"{self.app}_common.py"
        if common.is_file():
            files.append(("common", common))
        if self.start_patch(stack):
            files.append(("start", self.start_patch(stack)))
        return files

    def _import_path(self):
        for p in (str(paths.AGENTS), str(paths.APPS / self.app)):
            if p not in sys.path:
                sys.path.insert(0, p)

    def seed(self, db):
        """Add the app's common rows and the task's own to a new database."""
        self._import_path()
        con = sqlite3.connect(db)
        try:
            common = paths.APPS / self.app / f"{self.app}_common.py"
            if common.is_file():
                load_module(common, f"{self.app}_common").seed(con)
            if (self.dir / "seed.py").is_file():
                load_module(self.dir / "seed.py", f"seed_{self.id.replace('-', '_')}").seed(con)
            con.commit()
        finally:
            con.close()

    def checks(self):
        self._import_path()
        return load_module(self.dir / "checks.py", f"checks_{self.id.replace('-', '_')}").checks


def all_tasks(apps=None, suite=None):
    tasks = [Task(p.parent) for p in sorted(paths.TASKS.glob("*/task.json"))]
    if apps:
        tasks = [t for t in tasks if t.app in apps]
    if suite == "v1":
        tasks = [t for t in tasks if t.suite == "v1"]
    elif suite == "v2-new":
        tasks = [t for t in tasks if t.suite == "v2"]
    return tasks


def find(names, apps=None, suite=None):
    tasks = all_tasks(apps, suite=None if names else suite)
    if not names:
        return tasks
    by_id = {t.id: t for t in tasks}
    missing = [n for n in names if n not in by_id]
    if missing:
        raise Fail(f"no such task: {', '.join(missing)} (there are: {', '.join(by_id)})")
    return [by_id[n] for n in names]
