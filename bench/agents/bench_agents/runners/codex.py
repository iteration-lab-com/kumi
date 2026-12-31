"""Codex CLI (`codex exec`), non-interactive, events as JSON lines.

Isolation: a fresh CODEX_HOME in the attempt's empty home directory, so no user config.toml, no
AGENTS.md of the user, no memories, no MCP servers, no plugins; the features that add tools beyond
the shell and file editing are switched off by flag. Codex's own command sandbox is off
(`--dangerously-bypass-approvals-and-sandbox`), because the harness's sandbox is around the whole
tool: Codex's would also forbid the loopback sockets that tests and a local server need.

Credentials: CODEX_API_KEY or OPENAI_API_KEY from the environment, or with --login a copy of
~/.codex/auth.json (only that file).
"""

import json
import shutil
import subprocess
from pathlib import Path

from . import Runner, limit_in

# Features that give the agent tools a project does not have. Switched off where this version has them.
EXTRA_FEATURES = ["apps", "plugins", "remote_plugin", "browser_use", "browser_use_external", "computer_use", "image_generation", "in_app_browser", "memories", "skill_search", "skill_mcp_dependency_install"]
ACTIONS = {"command_execution", "file_change", "mcp_tool_call", "web_search", "patch_apply", "tool_call", "collab_tool_call"}


class Codex(Runner):
    name = "codex"
    hosts = ("api.openai.com", "chatgpt.com", "auth.openai.com")
    credentials = ("CODEX_API_KEY", "OPENAI_API_KEY")
    login_file = (".codex/auth.json", ".codex/auth.json")
    _version = _features = None

    def version(self):
        if Codex._version is None:
            Codex._version = subprocess.run(["codex", "--version"], capture_output=True, text=True).stdout.strip()
        return Codex._version

    def features(self):
        if Codex._features is None:
            out = subprocess.run(["codex", "features", "list"], capture_output=True, text=True).stdout
            Codex._features = {line.split()[0] for line in out.splitlines() if line.split()}
        return Codex._features

    @property
    def home_paths(self):
        """Codex is a Node package: when it is installed under the home directory (npm's user prefix),
        that folder has to be visible in the sandbox. Installed under /usr it already is."""
        found = shutil.which("codex")
        if not found:
            raise FileNotFoundError("codex is not installed")
        home = Path.home().resolve()
        for path in (Path(found).absolute(), Path(found).resolve()):
            if home in path.parents:
                return (path.relative_to(home).parts[0],)
        return ()

    def env(self):
        return {"CODEX_HOME": "/work/home/.codex"}

    def prepare(self, attempt):
        (attempt.home / ".codex").mkdir(parents=True, exist_ok=True)

    def command(self, prompt, limits):
        cmd = ["codex", "exec", "--json", "--skip-git-repo-check", "--ignore-rules", "--dangerously-bypass-approvals-and-sandbox", "-m", self.model]
        if self.effort:
            cmd += ["-c", f'model_reasoning_effort="{self.effort}"']
        for feature in EXTRA_FEATURES:
            if feature in self.features():
                cmd += ["--disable", feature]
        return cmd + [prompt]

    def steps(self, line):
        if b'"item.completed"' not in line:
            return 0
        try:
            event = json.loads(line)
        except ValueError:
            return 0
        return 1 if event.get("item", {}).get("type") in ACTIONS else 0

    def parse(self, transcript, home):
        turns = steps = 0
        usage, final, error, limit = {}, None, None, None
        for line in transcript.read_text(errors="replace").splitlines():
            try:
                event = json.loads(line)
            except ValueError:
                continue
            kind = event.get("type")
            if kind == "turn.completed":
                turns += 1
                for k, v in (event.get("usage") or {}).items():
                    if isinstance(v, int):
                        usage[k] = usage.get(k, 0) + v
            elif kind == "item.completed":
                item = event.get("item", {})
                if item.get("type") in ACTIONS:
                    steps += 1
                elif item.get("type") == "agent_message":
                    final = item.get("text")
            elif kind in ("error", "turn.failed"):
                message = json.dumps(event)[:600]
                if any(w in message.lower() for w in ("401", "unauthorized", "not logged in", "authentication")):
                    error = "auth"
                elif limit_in(message):
                    error, limit = "limit", {"message": str(event.get("message") or (event.get("error") or {}).get("message") or message)[:300]}
                elif error != "limit":
                    error = "error"
        if not usage:
            usage = last_token_count(home)  # a run that was stopped never printed its usage: the session file has it
        tokens = None
        if usage:
            cached = usage.get("cached_input_tokens", 0)
            tokens = {
                "input": usage.get("input_tokens", 0) - cached,  # Codex counts cached tokens inside input_tokens
                "cached_input": cached,
                "cache_write": usage.get("cache_write_input_tokens", 0),
                "output": usage.get("output_tokens", 0),  # includes reasoning
                "reasoning": usage.get("reasoning_output_tokens", 0),
            }
        return {"turns": turns, "steps": steps, "tokens": tokens, "cost_usd": None, "final": (final or "")[:2000], "error": error, "limit": limit}


def last_token_count(home):
    newest = None
    for path in (home / ".codex" / "sessions").rglob("rollout-*.jsonl") if (home / ".codex" / "sessions").is_dir() else []:
        if newest is None or path.stat().st_mtime > newest.stat().st_mtime:
            newest = path
    usage = {}
    if newest:
        for line in newest.read_text(errors="replace").splitlines():
            if '"token_count"' not in line:
                continue
            try:
                info = json.loads(line).get("payload", {}).get("info") or {}
            except ValueError:
                continue
            usage = info.get("total_token_usage") or usage
    return {k: v for k, v in usage.items() if isinstance(v, int)}
