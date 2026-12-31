"""Check rounds: how often an agent ran the project's own build, check or tests, and how often
that run failed. Counted from the tool's transcript, the same way for every stack.

A check round is a command that runs one of the project's scripts (`./check.sh`, `./test.sh`,
`./build.sh`) or the stack's own tool for them (`kumi check`, `cargo test`, `bun test`,
`bin/rails test`, `eslint`, ...). It failed when the tool reports a non-zero exit code, or when
what the command printed says so in the words of one of these tools (`error[...]`, `test result:
FAILED`, `1 fail`, `2 failures,`, `3 offenses detected`): agents often pipe a check through `tail`
or chain it with `;`, which hides the exit code. The same patterns are applied to every stack and
both tools. It is a count from text, good for comparing stacks and runs, not exact.
"""

import json
import re
import shlex
import subprocess
from pathlib import Path

CHECK = re.compile(
    r"(\./check\.sh|\./test\.sh|\./build\.sh|\bkumi (check|test|build)\b|\bcargo (check|test|build|clippy)\b|\bblood (check|test|build|lint)\b|\bbun (test|x tsc|run (check|test|lint))\b|\btsc\b"
    r"|\bnpm (test|run (check|test|lint))\b|\bnode --test\b|\bbin/rails test\b|\brails test\b|\brubocop\b|\beslint\b)"
)

FAILED = re.compile(
    r"(?m)(^\s*error(\[|:| TS)|kumi (check|test|build): failed|tests failed in shard|test result: FAILED|^\s*[1-9]\d* fail\b|^# fail [1-9]"
    r"|\b[1-9]\d* (failures|errors), |\b[1-9]\d* offenses? detected|[1-9]\d* problems? \(|panicked at "
    r"|error: [1-9]\d* definition\(s\) refused|\bfailed=[1-9]\d*|^\[(?:check|access|parse)\] rejected)"
)


def text_of(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(str(x.get("text", "")) for x in content if isinstance(x, dict))
    return ""


def count(runner, transcript):
    """{"check_runs": n, "check_failed": m}, or {} when the transcript is not there or not readable."""
    path = Path(transcript)
    if not path.is_file():
        return {}
    runs = failed = 0
    asked = {}  # Claude Code: tool call id -> is it a check round
    for line in path.read_text(errors="replace").splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if runner == "codex":
            item = e.get("item") or {}
            if e.get("type") == "item.completed" and item.get("type") == "command_execution" and CHECK.search(item.get("command") or ""):
                runs += 1
                failed += item.get("exit_code") not in (0, None) or bool(FAILED.search(item.get("aggregated_output") or ""))
        elif runner == "claude":
            content = (e.get("message") or {}).get("content")
            if not isinstance(content, list):
                continue
            for block in content:
                if not isinstance(block, dict):
                    continue
                if e.get("type") == "assistant" and block.get("type") == "tool_use" and block.get("name") == "Bash":
                    asked[block.get("id")] = bool(CHECK.search((block.get("input") or {}).get("command") or ""))
                elif e.get("type") == "user" and block.get("type") == "tool_result" and asked.pop(block.get("tool_use_id"), False):
                    runs += 1
                    failed += bool(block.get("is_error")) or bool(FAILED.search(text_of(block.get("content"))))
        elif runner == "antigravity":
            if e.get("event") == "step_update":
                su = e.get("step_update") or {}
                if su.get("state") == "DONE" and su.get("tool_name") == "run_command":
                    ti = su.get("tool_info") or {}
                    cmd = (ti.get("parameters") or {}).get("CommandLine") or ""
                    if CHECK.search(cmd):
                        runs += 1
                        out = str(ti.get("output") or "")
                        bad_exit = "Command exited with code " in out and "Command exited with code 0." not in out
                        failed += bad_exit or bool(FAILED.search(out))
        elif runner == "grok":
            if e.get("type") == "tool_call" and e.get("subtype") == "completed":
                sc = (e.get("tool_call") or {}).get("shellToolCall") or {}
                cmd = (sc.get("args") or {}).get("command") or ""
                if CHECK.search(cmd):
                    runs += 1
                    res = sc.get("result") or {}
                    ok = res.get("success") or {}
                    err = res.get("error") or {}
                    out = "\n".join(str(x) for x in (ok.get("stdout"), ok.get("stderr"), err.get("stdout"), err.get("stderr"), err.get("message")) if x)
                    code = ok.get("exitCode", ok.get("exit_code"))
                    failed += bool(err) or (code not in (0, None)) or bool(FAILED.search(out))
        elif runner in ("api", "openrouter"):
            if e.get("type") == "tool" and e.get("name") in ("shell", "run_command", "bash"):
                cmd = (e.get("args") or {}).get("command") or ""
                if CHECK.search(cmd):
                    runs += 1
                    out = str(e.get("output") or "")
                    code = e.get("exit_code")
                    failed += (code not in (0, None)) or bool(FAILED.search(out))
        else:
            return {}
    return {"check_runs": runs, "check_failed": failed}


def commands(runner, transcript):
    """Every shell command of a transcript with what it printed, as (command, output)."""
    path = Path(transcript)
    if not path.is_file():
        return
    asked = {}
    for line in path.read_text(errors="replace").splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if runner == "codex":
            item = e.get("item") or {}
            if e.get("type") == "item.completed" and item.get("type") == "command_execution":
                yield item.get("command") or "", item.get("aggregated_output") or ""
        elif runner == "claude":
            content = (e.get("message") or {}).get("content")
            for block in content if isinstance(content, list) else []:
                if not isinstance(block, dict):
                    continue
                if e.get("type") == "assistant" and block.get("type") == "tool_use" and block.get("name") == "Bash":
                    asked[block.get("id")] = (block.get("input") or {}).get("command") or ""
                elif e.get("type") == "user" and block.get("type") == "tool_result" and block.get("tool_use_id") in asked:
                    yield asked.pop(block.get("tool_use_id")), text_of(block.get("content"))
        elif runner == "antigravity":
            if e.get("event") == "step_update":
                su = e.get("step_update") or {}
                if su.get("state") == "DONE" and su.get("tool_name") == "run_command":
                    ti = su.get("tool_info") or {}
                    cmd = (ti.get("parameters") or {}).get("CommandLine") or ""
                    yield cmd, str(ti.get("output") or "")
        elif runner == "grok":
            if e.get("type") == "tool_call" and e.get("subtype") == "completed":
                sc = (e.get("tool_call") or {}).get("shellToolCall") or {}
                cmd = (sc.get("args") or {}).get("command") or ""
                if cmd:
                    res = sc.get("result") or {}
                    ok = res.get("success") or {}
                    err = res.get("error") or {}
                    out = "\n".join(str(x) for x in (ok.get("stdout"), ok.get("stderr"), err.get("stdout"), err.get("stderr"), err.get("message")) if x)
                    yield cmd, out
        elif runner in ("api", "openrouter"):
            if e.get("type") == "tool" and e.get("name") in ("shell", "run_command", "bash"):
                cmd = (e.get("args") or {}).get("command") or ""
                if cmd:
                    yield cmd, str(e.get("output") or "")


def script_of(command):
    """The script a tool's shell wrapper was given: `/bin/bash -lc '<script>'` -> `<script>`."""
    if re.match(r"\S*\b(ba|z)?sh -l?c ", command):
        try:
            return shlex.split(command)[2]
        except (ValueError, IndexError):
            pass
    return command


_SIZES = {}


def printed_by(tool, words):
    """How many bytes `<tool> docs <words>` prints, asked of the tool itself (once per question)."""
    key = (str(tool), tuple(words))
    if key not in _SIZES:
        try:
            _SIZES[key] = len(subprocess.run([str(tool), "docs", *words], capture_output=True, timeout=20, stdin=subprocess.DEVNULL).stdout)
        except (OSError, subprocess.SubprocessError):
            _SIZES[key] = None
    return _SIZES[key]


def docs(tools, runner, transcript):
    """How often an agent asked a framework's command-line tool for documentation (`<tool> docs ...`,
    for the tools a stack puts on the PATH), and how many bytes came back. {} when the stack has no
    such tool or the transcript is not there.

    A command made only of such calls counts what it printed, pipes and all. In a command that
    chains a call with other commands the output is one text, so each call counts what the tool
    prints for that question when asked now (never more than the whole command printed)."""
    if not tools or not Path(transcript).is_file() or runner not in ("codex", "claude", "antigravity", "grok", "api", "openrouter"):
        return {}
    names = "|".join(re.escape(t) for t in tools)
    var_names = "|".join(re.escape(t.upper()) for t in tools)
    call = re.compile(
        r"""(?:^|(?<=[\s;&|(]))(?:(?:\./|\S*/)?(""" + names + r""")|"?\$\{?(?:""" + var_names + r""")\}?"?) docs\b([^|;&\n)]*)"""
    )
    runs = size = 0
    asked = []
    for command, output in commands(runner, transcript):
        script = script_of(command)
        parts = [p.strip() for p in re.split(r"&&|\|\||;|\n", script) if p.strip()]
        mine = [p for p in parts if call.match(p)]
        if not mine:
            continue
        printed = len(output.encode())
        total = 0
        for p in mine:
            m = call.match(p)
            tool_name = m.group(1) or next(iter(tools))
            try:
                words = shlex.split(m.group(2))
            except ValueError:
                words = m.group(2).split()
            words = [w for w in words if not re.fullmatch(r"\d*[<>].*", w)]
            asked.append(" ".join(words))
            runs += 1
            if len(mine) != len(parts):
                n = printed_by(tools[tool_name], words)
                total += printed if n is None else n
        size += printed if len(mine) == len(parts) else min(total, printed)
    return {"docs_runs": runs, "docs_bytes": size, "docs_asked": asked}
