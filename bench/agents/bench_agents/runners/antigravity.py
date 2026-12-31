"""Antigravity CLI (`antigravity -p`), non-interactive, events as JSON lines.

Supports Gemini 4 (`gemini-4-neon`, `gemini-4-carbon`, `gemini-4-hydrogen`) and Claude
(`claude-opus-5-5`, `claude-sonnet-5-5`) via an Antigravity subscription login (`--login`).

Isolation: runs with `--dangerously-skip-permissions` and `--disable-slash-commands` inside the
harness's empty attempt home directory and sandbox.
"""

import json
import shutil
import subprocess
from pathlib import Path

from . import Runner, limit_in
from .. import sandbox


def find_antigravity():
    found = shutil.which("antigravity") or shutil.which("agy")
    if found:
        return Path(found).resolve()
    raise FileNotFoundError("antigravity CLI is not on PATH")


class Antigravity(Runner):
    name = "antigravity"
    hosts = (
        "cloudcode-pa.googleapis.com",
        "daily-cloudcode-pa.googleapis.com",
        "daily-cloudcode-pa.sandbox.googleapis.com",
        "antigravity.googleapis.com",
        "oauth2.googleapis.com",
        "www.googleapis.com",
        "generativelanguage.googleapis.com",
    )
    credentials = ()
    _version = None

    @property
    def login_file(self):
        # agy >= 1.5.28 stores OAuth credentials in antigravity-oauth-token; older versions used oauth_creds.json.
        for rel in (
            ".gemini/antigravity-cli/antigravity-oauth-token",
            ".gemini/antigravity-cli/oauth_creds.json",
        ):
            if (sandbox.real_home() / rel).is_file():
                return (rel, rel)
        return (
            ".gemini/antigravity-cli/antigravity-oauth-token",
            ".gemini/antigravity-cli/antigravity-oauth-token",
        )

    def secrets(self, home):
        values = super().secrets(home)
        token_path = home / self.login_file[1]
        if token_path.is_file():
            raw = token_path.read_text(errors="replace").strip()
            if len(raw) >= 12 and " " not in raw and not raw.startswith("{") and raw not in values:
                values.append(raw)
        return values

    def version(self):
        if Antigravity._version is None:
            exe = str(find_antigravity())
            Antigravity._version = subprocess.run([exe, "--version"], capture_output=True, text=True).stdout.strip()
        return Antigravity._version

    def tools(self):
        return {"antigravity": find_antigravity()}

    def prepare(self, attempt):
        (attempt.home / ".gemini" / "antigravity-cli").mkdir(parents=True, exist_ok=True)

    def command(self, prompt, limits):
        cmd = [
            "antigravity",
            "-p",
            prompt,
            "--output-format",
            "stream-json",
            "--dangerously-skip-permissions",
            "--disable-slash-commands",
            "--model",
            self.model,
        ]
        if self.effort:
            cmd += ["--effort", self.effort]
        return cmd

    def steps(self, line):
        if b'"tool_use"' not in line and b'"tool_call"' not in line and b'"step_update"' not in line:
            return 0
        try:
            event = json.loads(line)
        except ValueError:
            return 0
        # agy >= 1.5.28 stream-json format: {"event": "step_update", "step_update": {"state": "DONE", "step_type": ...}}
        if event.get("event") == "step_update":
            su = event.get("step_update") or {}
            stype = str(su.get("step_type") or "")
            if su.get("state") == "DONE" and stype not in ("", "user_input", "agent_response", "thinking", "thought"):
                return 1
            return 0
        kind = event.get("type")
        if kind == "tool_call" and event.get("subtype") == "completed":
            return 1
        if kind == "assistant":
            blocks = (event.get("message") or {}).get("content") or []
            return sum(1 for b in blocks if isinstance(b, dict) and b.get("type") == "tool_use")
        return 0

    def parse(self, transcript, home):
        turns = steps = 0
        usage, final, error, limit = {}, None, None, None
        seen_steps = set()
        summed = {}
        for line in transcript.read_text(errors="replace").splitlines():
            try:
                event = json.loads(line)
            except ValueError:
                continue
            ev_name = event.get("event")
            if ev_name == "step_update":
                su = event.get("step_update") or {}
                idx = su.get("step_index")
                stype = str(su.get("step_type") or "")
                if su.get("state") == "DONE":
                    if stype == "agent_response":
                        turns += 1
                    elif stype not in ("", "user_input", "thinking", "thought"):
                        if idx is None or idx not in seen_steps:
                            steps += 1
                            if idx is not None:
                                seen_steps.add(idx)
                    u = su.get("usage") or {}
                    if u:
                        for k, v in u.items():
                            if isinstance(v, int):
                                summed[k] = summed.get(k, 0) + v
                continue
            if ev_name == "result":
                res = event.get("result") or {}
                if isinstance(res, dict):
                    if res.get("response"):
                        final = str(res["response"])
                    if res.get("num_turns"):
                        turns = int(res["num_turns"])
                    if res.get("usage"):
                        usage = res["usage"]
                    status = str(res.get("status") or "").upper()
                    if status and status != "SUCCESS":
                        msg = str(res.get("error") or res.get("response") or status)
                        if any(w in msg.lower() for w in ("401", "unauthorized", "sign in", "not logged in", "authentication")):
                            error = "auth"
                        elif limit_in(msg):
                            error, limit = "limit", {"message": msg[:300]}
                        else:
                            error = "error"
                continue
            if ev_name == "error":
                msg = json.dumps(event)[:600]
                if any(w in msg.lower() for w in ("401", "unauthorized", "sign in", "not logged in", "authentication")):
                    error = "auth"
                elif limit_in(msg):
                    error, limit = "limit", {"message": msg[:300]}
                elif error != "limit":
                    error = "error"
                continue

            kind = event.get("type")
            if kind == "tool_call" and event.get("subtype") == "completed":
                steps += 1
            elif kind == "assistant":
                turns += 1
                blocks = (event.get("message") or {}).get("content") or []
                steps += sum(1 for b in blocks if isinstance(b, dict) and b.get("type") == "tool_use")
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
                    if any(w in msg.lower() for w in ("401", "unauthorized", "sign in", "not logged in", "authentication")):
                        error = "auth"
                    elif limit_in(msg):
                        error, limit = "limit", {"message": msg[:300]}
                    else:
                        error = "error"
            elif kind == "error":
                msg = json.dumps(event)[:600]
                if any(w in msg.lower() for w in ("401", "unauthorized", "sign in", "not logged in", "authentication")):
                    error = "auth"
                elif limit_in(msg):
                    error, limit = "limit", {"message": msg[:300]}
                elif error != "limit":
                    error = "error"
        if not usage and summed:
            usage = summed
        tokens = None
        if usage:
            tokens = {
                "input": int(usage.get("input_tokens", usage.get("inputTokens", 0))),
                "cached_input": int(usage.get("cache_read_tokens", usage.get("cache_read_input_tokens", usage.get("cacheReadTokens", 0)))),
                "cache_write": int(usage.get("cache_creation_input_tokens", usage.get("cacheWriteTokens", 0))),
                "output": int(usage.get("output_tokens", usage.get("outputTokens", 0))),
                "reasoning": int(usage.get("thinking_tokens", usage.get("reasoning_tokens", usage.get("reasoningTokens", 0)))),
            }
        return {"turns": turns, "steps": steps, "tokens": tokens, "cost_usd": None, "final": (final or "")[:2000], "error": error, "limit": limit}
