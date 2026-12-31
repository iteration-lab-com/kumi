"""Where things are. The comparison apps live in bench/compare/apps; everything that needs one of them
asks `locate`, so a move of that folder is a change to this one function."""

import json
from pathlib import Path

AGENTS = Path(__file__).resolve().parent.parent  # bench/agents
REPO = AGENTS.parent.parent  # the repository
COMPARE = AGENTS.parent / "compare"
TASKS = AGENTS / "tasks"
APPS = AGENTS / "apps"


def locate(app, stack=None):
    """The folder of an app in bench/compare (its SPEC.md, schema.sql, gen_seed.py), or of one
    implementation of it when `stack` is given. The app's name there is `compare` in its
    app.json when it differs from its name here."""
    root = COMPARE / "apps" / app_config(app).get("compare", app)
    if (root / "SPEC.md").is_file() and (stack is None or (root / stack).is_dir()):
        return root / stack if stack else root
    raise FileNotFoundError(f"{root} is not an app of bench/compare" + (f" with an implementation in {stack!r}" if stack else ""))


def app_config(app):
    """What bench/agents adds to an app: apps/<app>/app.json and one folder per stack."""
    return json.loads((APPS / app / "app.json").read_text())


def stack_dir(app, stack):
    return APPS / app / "stacks" / stack


def stack_config(app, stack):
    return json.loads((stack_dir(app, stack) / "stack.json").read_text())


def stacks_of(app):
    return sorted(p.parent.name for p in (APPS / app / "stacks").glob("*/stack.json"))


def apps():
    return sorted(p.parent.name for p in APPS.glob("*/app.json"))
