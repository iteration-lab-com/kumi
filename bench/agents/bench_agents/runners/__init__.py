"""Runners: one coding agent, started once, non-interactively, in one working copy.

A runner is a small class. It says what its tool needs in the sandbox (`tools`, `home_paths`), which
hosts the tool must reach (`hosts`), how to start it (`command`), and how to read what it printed
(`steps`, `parse`). Everything else is the same for every runner and lives in `run_agent` below:
the sandbox, the allow-list proxy, the time and step limits, stopping the process tree, removing
secrets from the transcript.

To add a tool: a file in this folder with a subclass of `Runner`, and a line in RUNNERS.
"""

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from .. import limits as quota
from .. import procs, sandbox
from ..netproxy import Proxy

PREAMBLE = (
    "You are working in the project in the current folder. Its README says how to build, check and test it. "
    "Make the change described below. You are done when the change is complete and the project's own checks "
    "and tests pass. Nobody will answer questions: where the request leaves something open, decide yourself."
)


def full_prompt(task_prompt):
    return f"{PREAMBLE}\n\n---\n\n{task_prompt}\n"


class Unavailable(Exception):
    """This runner cannot make this attempt (no credentials, no reference solution for the stack)."""


class Runner:
    name = ""  # the part before the colon in runner:model
    builtin = False  # True: no agent, no cost, no sandbox (the reference and no-op runners)
    hosts = ()  # hosts the tool may reach through the proxy
    home_paths = ()  # folders under the real home the tool is installed in
    credentials = ()  # environment variables passed to the tool when they are set
    login_file = None  # (path under the real home, path under the sandbox home) of the tool's stored login

    def __init__(self, model, effort=None, use_login=False):
        self.model, self.effort, self.use_login = model, effort, use_login

    @property
    def id(self):
        return f"{self.name}:{self.model}" + (f"@{self.effort}" if self.effort else "")

    # ---- what a subclass provides

    def tools(self):
        """{name: host path} of binaries to show at /work/tools/<name>."""
        return {}

    def version(self):
        return ""

    def env(self):
        """Environment for the tool besides its credentials."""
        return {}

    def prepare(self, attempt):
        """Write what the tool needs into the working copy or the fresh home (never user configuration)."""

    def command(self, prompt, limits):
        raise NotImplementedError

    def steps(self, line):
        """How many actions (commands run, files edited, tools called) this line of output reports."""
        return 0

    def parse(self, transcript, home):
        """Read the finished transcript: {"turns", "steps", "tokens": {...}, "cost_usd", "error", "final"}."""
        raise NotImplementedError

    # ---- credentials, the same way for every tool

    def secrets(self, home):
        """Every secret value this attempt can see, to keep out of what is stored."""
        values = [os.environ[name] for name in self.credentials if os.environ.get(name)]
        if self.login_file and (home / self.login_file[1]).is_file():
            values += long_strings((home / self.login_file[1]).read_text())
        return [v for v in values if len(v) >= 12]

    def auth(self):
        """Which credential will be used: the name of a variable, "login", or raises Unavailable."""
        for name in self.credentials:
            if os.environ.get(name):
                return name
        if self.use_login and self.login_file and (sandbox.real_home() / self.login_file[0]).is_file():
            return "login"
        need = " or ".join(self.credentials)
        raise Unavailable(f"{self.name}: no credentials. Set {need}" + (", or pass --login to use the tool's own stored login" if self.login_file else ""))

    def install_login(self, home):
        src, dst = sandbox.real_home() / self.login_file[0], home / self.login_file[1]
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dst)
        os.chmod(dst, 0o600)
        return file_hash(src)

    def return_login(self, home, hash_before):
        """If the tool renewed its login during the attempt, the stored one gets the renewed copy
        (a renewed token usually makes the old one invalid). Only if nobody else changed it meanwhile."""
        src, dst = sandbox.real_home() / self.login_file[0], home / self.login_file[1]
        if not dst.is_file():
            return
        if file_hash(dst) != hash_before and file_hash(src) == hash_before:
            tmp = src.with_name(src.name + ".bench-tmp")
            shutil.copyfile(dst, tmp)
            os.chmod(tmp, 0o600)
            os.replace(tmp, src)
        dst.unlink()


def file_hash(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def long_strings(text):
    """The string values of a JSON document that are long enough to be tokens."""
    out = []

    def walk(v):
        if isinstance(v, dict):
            for x in v.values():
                walk(x)
        elif isinstance(v, list):
            for x in v:
                walk(x)
        elif isinstance(v, str) and len(v) >= 20 and " " not in v:
            out.append(v)

    try:
        walk(json.loads(text))
    except ValueError:
        pass
    return out


def redact(path, secrets):
    """Replace every secret in a stored file. Returns how many were found."""
    if not secrets or not Path(path).is_file():
        return 0
    data = Path(path).read_bytes()
    found = 0
    for secret in secrets:
        b = secret.encode()
        if b in data:
            found += data.count(b)
            data = data.replace(b, b"[removed by the harness: a credential]")
    if found:
        Path(path).write_bytes(data)
    return found


def run_agent(runner, attempt, prompt, limits, transcript):
    """Run the agent to its end or to a limit. Returns the "agent" part of an attempt's record.

    limits: {"seconds", "steps", "turns", "usd", "memory_mb", "cpu_seconds"}; None means no limit of that kind.
    """
    record = {"runner": runner.name, "model": runner.model, "effort": runner.effort, "version": runner.version(), "limits": limits}
    home = attempt.home
    record["auth"] = runner.auth()
    hash_before = runner.install_login(home) if record["auth"] == "login" else None
    runner.prepare(attempt)
    net = Path(tempfile.mkdtemp(prefix="eba-", dir="/tmp"))  # a short path: a Unix socket's name is limited to about 100 bytes
    proxy = Proxy(net / "proxy.sock", runner.hosts)
    sb = attempt.stack.sandbox(attempt.app, home, extra_home_paths=runner.home_paths, extra_tools=runner.tools())
    creds = {name: os.environ[name] for name in runner.credentials if os.environ.get(name)}
    argv, env = sb.command(runner.command(prompt, limits), network="proxy", proxy_dir=net, extra_env={**runner.env(), **creds})
    secrets = runner.secrets(home)
    steps, exit_state = 0, None
    t0 = time.monotonic()
    out = open(transcript, "wb")
    err = open(str(transcript) + ".stderr", "wb")
    argv, env = quota.wrap(procs.pinned(argv, attempt.cpus), env, limits.get("memory_mb"))
    p = procs.spawn(argv, env=env, stdout=subprocess.PIPE, stderr=err, nice=attempt.nice)
    err.close()
    os.set_blocking(p.stdout.fileno(), False)
    buffer = b""
    meter, next_look = None, 0.0
    try:
        while True:
            if time.monotonic() >= next_look:
                # The scope exists once systemd-run has moved the process into it: look until it does.
                if meter is None or meter.dir is None:
                    meter = quota.Meter(p.pid)
                used = meter.read().get("cpu_seconds")
                next_look = time.monotonic() + (1.0 if meter.dir is not None else 0.05)
                if limits.get("cpu_seconds") and used is not None and used > limits["cpu_seconds"]:
                    exit_state = "cpu_limit"
                    break
            chunk = p.stdout.read(65536)
            if chunk:
                out.write(chunk)
                out.flush()  # so that a run can be watched while it goes
                buffer += chunk
                *lines, buffer = buffer.split(b"\n")
                for line in lines:
                    steps += runner.steps(line)
            elif p.poll() is not None:
                break
            else:
                time.sleep(0.05)
            if limits.get("seconds") and time.monotonic() - t0 > limits["seconds"]:
                exit_state = "timeout"
                break
            if limits.get("steps") and steps > limits["steps"]:
                exit_state = "step_limit"
                break
    finally:
        record["resources"] = {"limited_by": quota.how(), **(meter.read() if meter else {})}
        procs.stop(p)
        rest = p.stdout.read() if p.stdout else None
        if rest:
            out.write(rest)
        out.close()
        record["seconds"] = round(time.monotonic() - t0, 1)
        record["network"] = proxy.close()
        shutil.rmtree(net, ignore_errors=True)
        if hash_before:
            runner.return_login(home, hash_before)
    record["exit_code"] = p.returncode
    parsed = runner.parse(Path(transcript), home)
    record["credentials_removed_from_transcript"] = redact(transcript, secrets) + redact(str(transcript) + ".stderr", secrets)
    record.update({k: parsed.get(k) for k in ("turns", "tokens", "tokens_by_model", "cost_usd", "final", "tool_config", "limit", "subscription")})
    record["steps"] = parsed.get("steps", steps)
    if parsed.get("error") == "limit":
        exit_state = "limit"  # whatever else stopped the run, the provider had stopped answering
    if exit_state is None:
        exit_state = parsed.get("error") or ("completed" if p.returncode == 0 else "error")
        if exit_state == "error" and record["resources"].get("stopped_for_memory"):
            exit_state = "memory_limit"  # the tool itself was what the kernel stopped
    record["exit"] = exit_state
    return record


LIMIT_WORDS = ("usage limit", "rate limit", "rate_limit", "hit your limit", "limit reached", "limit will reset", "too many requests", "quota", "overloaded", "at capacity")


def limit_in(text, status=None):
    """Is this the provider saying "not now" (a subscription's usage limit, a rate limit, an overloaded
    service)? Such a run says nothing about the task or the stack: the harness does not count it."""
    low = (text or "").lower()
    return status in (429, 529) or any(word in low for word in LIMIT_WORDS)


def parse_model(spec, use_login=False):
    """`runner:model` or `runner:model@effort` -> a Runner."""
    from .antigravity import Antigravity
    from .builtin import NoOp, Reference, Wrong
    from .claude import Claude
    from .codex import Codex
    from .grok import Grok
    from .openai_compat import OpenAICompat, OpenRouter

    runners = {r.name: r for r in (Antigravity, Claude, Codex, Grok, OpenAICompat, OpenRouter, Reference, NoOp, Wrong)}
    name, _, model = spec.partition(":")
    if name not in runners or not model:
        raise procs.Fail(f"a model is written runner:model-id, and the runners are {', '.join(runners)}: got {spec!r}")
    model, _, effort = model.partition("@")
    return runners[name](model, effort or None, use_login)
