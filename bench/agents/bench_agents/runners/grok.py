"""Grok CLI (`grok -p`), non-interactive, events as JSON lines.

Isolation: the attempt's home directory is empty, so there are no user settings, no user rules,
no memory files, no plugins, and no MCP servers. `--always-approve`, `--disable-web-search`,
`--no-plan`, `--no-subagents`, and `--no-leader` keep every run single-process and inside the
harness's sandbox.

Credentials: subscription login only (`--login` copies ~/.grok/auth.json into the attempt's home).
"""

import json
import shutil
import subprocess
from pathlib import Path

from . import Runner, limit_in


class Grok(Runner):
    name = "grok"
    hosts = ("cli-chat-proxy.grok.com", "grok.com", "accounts.x.ai", "api.x.ai")
    credentials = ()
    login_file = (".grok/auth.json", ".grok/auth.json")
    _version = None

    def version(self):
        if Grok._version is None:
            Grok._version = subprocess.run(["grok", "--version"], capture_output=True, text=True).stdout.strip()
        return Grok._version

    @property
    def home_paths(self):
        found = shutil.which("grok")
        if not found:
            raise FileNotFoundError("grok is not installed")
        home = Path.home().resolve()
        for path in (Path(found).absolute(), Path(found).resolve()):
            if home in path.parents:
                return (path.relative_to(home).parts[0],)
        return ()

    def env(self):
        return {"GROK_HOME": "/work/home/.grok"}

    def prepare(self, attempt):
        (attempt.home / ".grok").mkdir(parents=True, exist_ok=True)

    def command(self, prompt, limits):
        cmd = [
            "grok",
            "-p",
            prompt,
            "--output-format",
            "stream-json",
            "--always-approve",
            "--permission-mode",
            "bypassPermissions",
            "--disable-web-search",
            "--no-plan",
            "--no-subagents",
            "--no-leader",
            "-m",
            self.model,
        ]
        if self.effort:
            cmd += ["--effort", self.effort]
        return cmd

    def steps(self, line):
        if b'"tool_call"' not in line or b'"completed"' not in line:
            return 0
        try:
            event = json.loads(line)
        except ValueError:
            return 0
        return 1 if event.get("type") == "tool_call" and event.get("subtype") == "completed" else 0

    def parse(self, transcript, home):
        turns = steps = 0
        usage, final, error, limit, config = {}, None, None, None, None
        for line in transcript.read_text(errors="replace").splitlines():
            try:
                event = json.loads(line)
            except ValueError:
                continue
            kind = event.get("type")
            if kind == "system" and event.get("subtype") == "init":
                config = {"api_key_source": event.get("apiKeySource"), "model": event.get("model")}
            elif kind == "tool_call" and event.get("subtype") == "completed":
                steps += 1
            elif kind == "assistant":
                turns += 1
                blocks = (event.get("message") or {}).get("content") or []
                text = "\n".join(b.get("text", "") for b in blocks if isinstance(b, dict) and b.get("type") == "text").strip()
                if text:
                    final = text
            elif kind == "result":
                if event.get("result"):
                    final = str(event.get("result"))
                if event.get("usage"):
                    usage = event["usage"]
                if event.get("is_error"):
                    msg = str(event.get("result") or event.get("error") or "")
                    if any(w in msg.lower() for w in ("401", "unauthorized", "not logged in", "sign in", "authentication")):
                        error = "auth"
                    elif limit_in(msg):
                        error, limit = "limit", {"message": msg[:300]}
                    else:
                        error = "error"
            elif kind == "error":
                msg = json.dumps(event)[:600]
                if any(w in msg.lower() for w in ("401", "unauthorized", "not logged in", "sign in", "authentication")):
                    error = "auth"
                elif limit_in(msg):
                    error, limit = "limit", {"message": msg[:300]}
                elif error != "limit":
                    error = "error"
        tokens = None
        if usage:
            tokens = {
                "input": int(usage.get("inputTokens", 0)),
                "cached_input": int(usage.get("cacheReadTokens", 0)),
                "cache_write": int(usage.get("cacheWriteTokens", 0)),
                "output": int(usage.get("outputTokens", 0)),
                "reasoning": int(usage.get("reasoningTokens", 0)),
            }
        return {
            "turns": turns,
            "steps": steps,
            "tokens": tokens,
            "cost_usd": None,
            "final": (final or "")[:2000],
            "tool_config": config,
            "error": error,
            "limit": limit,
        }
