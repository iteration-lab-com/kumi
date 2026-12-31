"""Claude Code (`claude -p`), non-interactive, events as JSON lines.

Isolation: the attempt's home directory is empty, so there are no user settings, no CLAUDE.md of
the user, no memory files, no plugins, no skills of the user and no MCP servers (also refused by
`--strict-mcp-config`). Permission prompts are off (`--dangerously-skip-permissions`): the
harness's sandbox is what confines the tool. WebSearch and WebFetch run on the model provider's
side, where the sandbox cannot stop them, so they are taken away by flag.

Older versions of Claude Code read CLAUDE.md and not AGENTS.md, so the working copy gets a CLAUDE.md
that is a link to its AGENTS.md: every version reads the same guidance as the other tools. Current
versions read AGENTS.md themselves; with the link the file is still loaded once (the first request
has the same size with and without it, measured on 2.1.325).

Credentials: ANTHROPIC_API_KEY or CLAUDE_CODE_OAUTH_TOKEN (from `claude setup-token`) from the
environment, or with --login a copy of ~/.claude/.credentials.json (only that file).
"""

import json
import os
import shutil
import subprocess
from pathlib import Path

from . import Runner, limit_in
from .. import prices


class Claude(Runner):
    name = "claude"
    hosts = ("api.anthropic.com", "platform.claude.com", "console.anthropic.com")
    credentials = ("ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN")
    login_file = (".claude/.credentials.json", ".claude/.credentials.json")
    _version = None

    def version(self):
        if Claude._version is None:
            Claude._version = subprocess.run(["claude", "--version"], capture_output=True, text=True).stdout.strip()
        return Claude._version

    def tools(self):
        found = shutil.which("claude")
        if not found:
            raise FileNotFoundError("claude is not installed")
        return {"claude": Path(found).resolve()}

    def env(self):
        return {
            "CLAUDE_CONFIG_DIR": "/work/home/.claude",
            "DISABLE_AUTOUPDATER": "1",
            "DISABLE_TELEMETRY": "1",
            "DISABLE_ERROR_REPORTING": "1",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        }

    def prepare(self, attempt):
        (attempt.home / ".claude").mkdir(parents=True, exist_ok=True)
        link = attempt.app / "CLAUDE.md"
        if (attempt.app / "AGENTS.md").is_file() and not link.exists():
            os.symlink("AGENTS.md", link)
            # Not part of the project: keep it out of the agent's diff and of the harness's.
            for exclude in (attempt.app / ".git" / "info" / "exclude", attempt.meta / "info" / "exclude"):
                exclude.parent.mkdir(parents=True, exist_ok=True)
                with open(exclude, "a") as f:
                    f.write("/CLAUDE.md\n")

    def command(self, prompt, limits):
        cmd = ["claude", "-p", prompt, "--output-format", "stream-json", "--verbose", "--model", self.model]
        cmd += ["--dangerously-skip-permissions", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence"]
        cmd += ["--disallowedTools", "WebSearch", "WebFetch"]
        if self.effort:
            cmd += ["--effort", self.effort]
        if limits.get("turns"):
            cmd += ["--max-turns", str(limits["turns"])]
        if limits.get("usd"):
            cmd += ["--max-budget-usd", f"{limits['usd']:.2f}"]
        return cmd

    def steps(self, line):
        if b'"tool_use"' not in line or b'"type":"assistant"' not in line.replace(b" ", b""):
            return 0
        try:
            event = json.loads(line)
        except ValueError:
            return 0
        return sum(1 for block in event.get("message", {}).get("content", []) if isinstance(block, dict) and block.get("type") == "tool_use")

    def parse(self, transcript, home):
        steps, result, config, error, limit, subscription = 0, None, None, None, None, None
        seen, summed, requests = set(), {}, {}
        for line in transcript.read_text(errors="replace").splitlines():
            try:
                event = json.loads(line)
            except ValueError:
                continue
            kind = event.get("type")
            if kind == "system" and event.get("subtype") == "init":
                config = {
                    "api_key_source": event.get("apiKeySource"),
                    "mcp_servers": len(event.get("mcp_servers") or []),
                    "plugins": len(event.get("plugins") or []),
                    "memory_paths": event.get("memory_paths"),
                    "tools": len(event.get("tools") or []),
                }
            elif kind == "rate_limit_event":
                # With a subscription the tool says where the account stands in its usage windows.
                info = event.get("rate_limit_info") or {}
                subscription = {"status": info.get("status"), "window": info.get("rateLimitType"), "utilization": info.get("utilization"), "resets_at": info.get("resetsAt")}
                if info.get("status") == "rejected":
                    limit = {"message": f"the subscription's {info.get('rateLimitType')} window is used up", "resets_at": info.get("resetsAt")}
            elif kind == "assistant":
                message = event.get("message", {})
                if event.get("error") == "authentication_failed":
                    error = "auth"
                elif event.get("error") and limit_in(str(event.get("error")) + " " + text_of(message), event.get("api_error_status")):
                    limit = limit or {"message": text_of(message)[:300] or str(event.get("error"))}
                steps += sum(1 for block in message.get("content", []) if isinstance(block, dict) and block.get("type") == "tool_use")
                if message.get("usage") and message.get("id"):
                    requests[message["id"]] = (message.get("model"), message["usage"])  # one message can arrive as several lines: the last one counts
                if message.get("id") not in seen:
                    seen.add(message.get("id"))
                    for k, v in (message.get("usage") or {}).items():
                        if isinstance(v, int):
                            summed[k] = summed.get(k, 0) + v
            elif kind == "result":
                result = event
        usage = (result or {}).get("usage") or summed
        tokens = None
        if usage:
            tokens = {
                "input": usage.get("input_tokens", 0),  # Claude counts cached tokens beside input_tokens, not inside
                "cached_input": usage.get("cache_read_input_tokens", 0),
                "cache_write": usage.get("cache_creation_input_tokens", 0),
                # The part of cache_write kept for an hour instead of five minutes: it has its own price.
                "cache_write_1h": (usage.get("cache_creation") or {}).get("ephemeral_1h_input_tokens", 0),
                "output": usage.get("output_tokens", 0),
                "reasoning": (usage.get("output_tokens_details") or {}).get("thinking_tokens", 0),
            }
        # The tool's own sum per model: the model asked for, and any smaller model the tool used beside it.
        by_model = {}
        for model, u in ((result or {}).get("modelUsage") or {}).items():
            by_model[u.get("canonicalModel") or model] = {
                "input": u.get("inputTokens", 0),
                "cached_input": u.get("cacheReadInputTokens", 0),
                "cache_write": u.get("cacheCreationInputTokens", 0),
                "cache_write_1h": u.get("cacheCreationEphemeral1hInputTokens", 0),
                "output": u.get("outputTokens", 0),
                "reasoning": u.get("thinkingTokens", 0),
                "tool_cost_usd": u.get("costUSD"),
            }
        if not by_model and requests:
            # A run that was stopped printed no sum: add up its requests.
            for model, u in requests.values():
                m = by_model.setdefault(model, {k: 0 for k in ("input", "cached_input", "cache_write", "cache_write_1h", "output", "reasoning")})
                m["input"] += u.get("input_tokens", 0)
                m["cached_input"] += u.get("cache_read_input_tokens", 0)
                m["cache_write"] += u.get("cache_creation_input_tokens", 0)
                m["cache_write_1h"] += (u.get("cache_creation") or {}).get("ephemeral_1h_input_tokens", 0)
                m["output"] += u.get("output_tokens", 0)
                m["reasoning"] += (u.get("output_tokens_details") or {}).get("thinking_tokens", 0)
        # A model whose price depends on the length of a request's prompt: the tokens of the requests above the line.
        largest = 0
        for model, u in requests.values():
            prompt = u.get("input_tokens", 0) + u.get("cache_read_input_tokens", 0) + u.get("cache_creation_input_tokens", 0)
            largest = max(largest, prompt)
            above = prices.long_prompt_above(model)
            if above and prompt > above and model in by_model:
                over = by_model[model].setdefault("over_long_prompt", {k: 0 for k in prices.KINDS})
                over["input"] += u.get("input_tokens", 0)
                over["cached_input"] += u.get("cache_read_input_tokens", 0)
                over["cache_write"] += u.get("cache_creation_input_tokens", 0)
                over["cache_write_1h"] += (u.get("cache_creation") or {}).get("ephemeral_1h_input_tokens", 0)
                over["output"] += u.get("output_tokens", 0)
        if by_model:
            tokens = {k: sum(u.get(k, 0) for u in by_model.values()) for k in ("input", "cached_input", "cache_write", "cache_write_1h", "output", "reasoning")}
        if tokens is not None:
            tokens["requests"], tokens["largest_prompt"] = len(requests), largest
        if result:
            subtype = result.get("subtype", "")
            if subtype == "error_max_turns":
                error = "turn_limit"
            elif subtype == "error_max_budget_usd":
                error = "cost_limit"
            elif result.get("is_error") and error is None:
                error = "error"
                if limit_in(str(result.get("result")), result.get("api_error_status")):
                    limit = limit or {"message": str(result.get("result"))[:300]}
        if limit and error in (None, "error") and (result is None or result.get("is_error")):
            error = "limit"
        return {
            "turns": (result or {}).get("num_turns"),
            "steps": steps,
            "tokens": tokens,
            "tokens_by_model": by_model or None,
            "cost_usd": (result or {}).get("total_cost_usd") if result and error != "auth" else None,
            "final": str((result or {}).get("result") or "")[:2000],
            "error": error,
            "tool_config": config,
            "limit": limit if error == "limit" else None,
            "subscription": subscription,
        }


def text_of(message):
    return " ".join(block.get("text", "") for block in message.get("content", []) if isinstance(block, dict) and block.get("type") == "text")
