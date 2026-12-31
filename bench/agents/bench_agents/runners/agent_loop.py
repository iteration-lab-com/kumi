#!/usr/bin/env python3
"""A small coding agent over an OpenAI-compatible chat API. Runs inside the sandbox, in the project.

    agent_loop.py --model <id> --base-url https://openrouter.ai/api/v1 [--max-turns 100] "<prompt>"

The key comes from OPENROUTER_API_KEY or OPENAI_COMPAT_API_KEY. The model gets four tools: run a
shell command, read a file, write a file, replace text in a file. It works until it answers
without calling a tool, or until the turn limit. Every request and every tool call is printed as
one JSON line; the last line is the result with the tokens used.

Deliberately plain: no memory, no planning layer, no compaction. What is measured through this
runner is the model with the least a tool can be, the same for every stack.
"""

import argparse
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request

OUTPUT_LIMIT = 12000

SYSTEM = (
    "You are a coding agent working in a software project in the current directory. "
    "Use the tools to read the project, change it and run its checks and tests. "
    "Work until the task is complete, then answer with a short summary of what you did and stop. "
    "Do not ask questions: nobody will answer."
)

TOOLS = [
    {"type": "function", "function": {"name": "run_command", "description": "Run a shell command in the project folder. Returns its exit code and its output (the end of it when it is long).",
     "parameters": {"type": "object", "properties": {"command": {"type": "string"}, "timeout_seconds": {"type": "integer", "description": "default 300"}}, "required": ["command"]}}},
    {"type": "function", "function": {"name": "read_file", "description": "Read a text file. Lines are numbered from 1.",
     "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "first_line": {"type": "integer"}, "last_line": {"type": "integer"}}, "required": ["path"]}}},
    {"type": "function", "function": {"name": "write_file", "description": "Create a file or replace its whole content. Folders are created as needed.",
     "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}}, "required": ["path", "content"]}}},
    {"type": "function", "function": {"name": "replace_in_file", "description": "Replace one exact piece of text in a file. Fails when the text is not there or is there more than once.",
     "parameters": {"type": "object", "properties": {"path": {"type": "string"}, "old": {"type": "string"}, "new": {"type": "string"}}, "required": ["path", "old", "new"]}}},
]


def emit(event):
    print(json.dumps(event), flush=True)


def clip(text):
    return text if len(text) <= OUTPUT_LIMIT else f"[{len(text) - OUTPUT_LIMIT} characters left out]\n" + text[-OUTPUT_LIMIT:]


def run_command(command, timeout_seconds=300):
    try:
        p = subprocess.run(["bash", "-lc", command], capture_output=True, text=True, errors="replace", timeout=max(1, min(int(timeout_seconds), 1800)), stdin=subprocess.DEVNULL)
        return f"exit code {p.returncode}\n" + clip(p.stdout + p.stderr)
    except subprocess.TimeoutExpired as e:
        out = (e.stdout or b"").decode("utf-8", "replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
        return f"stopped after {timeout_seconds} seconds\n" + clip(out)


def read_file(path, first_line=None, last_line=None):
    with open(path, errors="replace") as f:
        lines = f.read().split("\n")
    lo, hi = max(1, int(first_line or 1)), min(len(lines), int(last_line or len(lines)))
    return clip("\n".join(f"{n}\t{line}" for n, line in zip(range(lo, hi + 1), lines[lo - 1 : hi])))


def write_file(path, content):
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w") as f:
        f.write(content)
    return f"wrote {path} ({len(content)} characters)"


def replace_in_file(path, old, new):
    with open(path, errors="replace") as f:
        text = f.read()
    count = text.count(old)
    if count != 1:
        return f"not replaced: the text is in {path} {count} times, it has to be there exactly once"
    with open(path, "w") as f:
        f.write(text.replace(old, new, 1))
    return f"replaced in {path}"


CALLS = {"run_command": run_command, "read_file": read_file, "write_file": write_file, "replace_in_file": replace_in_file}


def call_tool(name, raw_arguments):
    try:
        arguments = json.loads(raw_arguments or "{}")
        if name not in CALLS:
            return f"there is no tool {name}"
        return CALLS[name](**arguments)
    except Exception as e:  # the model sees its mistake and can correct it
        return f"{type(e).__name__}: {e}"


def chat(base_url, key, body):
    request = urllib.request.Request(base_url.rstrip("/") + "/chat/completions", data=json.dumps(body).encode(), method="POST")
    request.add_header("Content-Type", "application/json")
    request.add_header("Authorization", f"Bearer {key}")
    with urllib.request.urlopen(request, timeout=600) as response:
        return json.loads(response.read())


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--base-url", required=True)
    ap.add_argument("--max-turns", type=int, default=100)
    ap.add_argument("--effort")
    ap.add_argument("prompt")
    opts = ap.parse_args()
    key = os.environ.get("OPENROUTER_API_KEY") or os.environ.get("OPENAI_COMPAT_API_KEY") or ""
    system = SYSTEM
    if os.path.isfile("AGENTS.md"):
        with open("AGENTS.md", errors="replace") as f:
            system += "\n\nThe project's AGENTS.md:\n\n" + f.read()
    messages = [{"role": "system", "content": system}, {"role": "user", "content": opts.prompt}]
    usage = {"prompt_tokens": 0, "cached_tokens": 0, "completion_tokens": 0, "reasoning_tokens": 0}
    cost, cost_known = 0.0, True
    turns, stop, final = 0, "turn_limit", ""
    while turns < opts.max_turns:
        body = {"model": opts.model, "messages": messages, "tools": TOOLS}
        if opts.effort:
            body["reasoning_effort"] = opts.effort
        if "openrouter.ai" in opts.base_url:
            body["usage"] = {"include": True}  # asks OpenRouter to report what the request cost
        try:
            answer = chat(opts.base_url, key, body)
        except urllib.error.HTTPError as e:
            detail = e.read().decode("utf-8", "replace")[:500]
            emit({"type": "error", "status": e.code, "detail": detail})
            stop = "auth" if e.code in (401, 403) else "error"
            break
        except (urllib.error.URLError, OSError, ValueError) as e:
            emit({"type": "error", "detail": f"{type(e).__name__}: {e}"})
            stop = "error"
            break
        turns += 1
        u = answer.get("usage") or {}
        usage["prompt_tokens"] += u.get("prompt_tokens", 0)
        usage["completion_tokens"] += u.get("completion_tokens", 0)
        usage["cached_tokens"] += (u.get("prompt_tokens_details") or {}).get("cached_tokens", 0) or 0
        usage["reasoning_tokens"] += (u.get("completion_tokens_details") or {}).get("reasoning_tokens", 0) or 0
        if isinstance(u.get("cost"), (int, float)):
            cost += u["cost"]
        else:
            cost_known = False
        message = (answer.get("choices") or [{}])[0].get("message") or {}
        emit({"type": "request", "turn": turns, "usage": u, "text": message.get("content")})
        calls = message.get("tool_calls") or []
        messages.append({k: v for k, v in message.items() if k in ("role", "content", "tool_calls", "reasoning_details") and v is not None} | {"role": "assistant"})
        if not calls:
            stop, final = "completed", message.get("content") or ""
            break
        for call in calls:
            function = call.get("function") or {}
            output = call_tool(function.get("name"), function.get("arguments"))
            emit({"type": "tool", "name": function.get("name"), "arguments": function.get("arguments"), "output": output[:2000]})
            messages.append({"role": "tool", "tool_call_id": call.get("id"), "content": output})
    emit({"type": "result", "stop": stop, "turns": turns, "usage": usage, "cost_usd": round(cost, 6) if cost_known and turns else None, "final": final})
    sys.exit(0 if stop == "completed" else 1)


if __name__ == "__main__":
    main()
