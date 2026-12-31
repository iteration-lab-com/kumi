"""An agent loop over any OpenAI-compatible chat API (OpenRouter by default): `api:<model id>`.

For models that have no command-line tool of their own. The loop is `agent_loop.py` in this
folder: it runs inside the sandbox like any other tool, and reaches only the API's host.

Credentials: OPENROUTER_API_KEY, or OPENAI_COMPAT_API_KEY with OPENAI_COMPAT_BASE_URL for another
endpoint. Cost is what the endpoint reports per request (OpenRouter does); otherwise prices.json.
"""

import json
import os
from pathlib import Path
from urllib.parse import urlparse

from . import Runner

LOOP = Path(__file__).resolve().parent / "agent_loop.py"


class OpenAICompat(Runner):
    name = "api"
    credentials = ("OPENROUTER_API_KEY", "OPENAI_COMPAT_API_KEY")

    @property
    def base_url(self):
        return os.environ.get("OPENAI_COMPAT_BASE_URL", "https://openrouter.ai/api/v1")

    @property
    def hosts(self):
        return (urlparse(self.base_url).hostname or "",)

    def version(self):
        return f"agent_loop.py over {urlparse(self.base_url).hostname}"

    def tools(self):
        return {"agent_loop.py": LOOP}

    def command(self, prompt, limits):
        cmd = ["python3", "/work/tools/agent_loop.py", "--model", self.model, "--base-url", self.base_url, "--max-turns", str(limits.get("turns") or 100)]
        if self.effort:
            cmd += ["--effort", self.effort]
        return cmd + [prompt]

    def steps(self, line):
        return 1 if line.startswith(b'{"type": "tool"') else 0

    def parse(self, transcript, home):
        steps, result, error = 0, None, None
        for line in transcript.read_text(errors="replace").splitlines():
            try:
                event = json.loads(line)
            except ValueError:
                continue
            if event.get("type") == "tool":
                steps += 1
            elif event.get("type") == "result":
                result = event
        tokens = None
        if result:
            u = result["usage"]
            tokens = {"input": u["prompt_tokens"] - u["cached_tokens"], "cached_input": u["cached_tokens"], "cache_write": 0, "output": u["completion_tokens"], "reasoning": u["reasoning_tokens"]}
            if result["stop"] != "completed":
                error = result["stop"]
        return {"turns": (result or {}).get("turns"), "steps": steps, "tokens": tokens, "cost_usd": (result or {}).get("cost_usd"), "final": ((result or {}).get("final") or "")[:2000], "error": error}


class OpenRouter(OpenAICompat):
    """First-class OpenRouter alias (`openrouter:<org>/<model>`) for open-weights and API models."""

    name = "openrouter"
    credentials = ("OPENROUTER_API_KEY",)

    @property
    def base_url(self):
        return "https://openrouter.ai/api/v1"

    def version(self):
        return "agent_loop.py over openrouter.ai"
