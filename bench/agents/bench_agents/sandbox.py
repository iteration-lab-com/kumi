"""The sandbox every command of a working copy runs in: the warm-up build, the agent, and the
build, tests and server the harness runs afterwards.

Inside, the world looks the same for every stack and every attempt:

    /work/app    the project (the only thing an attempt can change that survives)
    /work/db     the database of the attempt (only mounted when the harness runs the app)
    /work/home   an empty home directory: no configuration of any tool, no memory files
    /work/tools  what the harness adds to PATH (a framework's command-line tool)
    /usr, /etc   the operating system, read-only
    ~/.cargo ... the stack's toolchain and its download caches, readable, writes thrown away

Not there: the repository (other stacks, the hidden checks, the reference solutions), the real
home directory, other attempts, /tmp of the machine. Needs bubblewrap (`bwrap`).
"""

import os
import shutil
from pathlib import Path

from .netproxy import RELAY, RELAY_PORT
from .procs import Fail

HOME = "/work/home"
APP = "/work/app"
DB_DIR = "/work/db"
TOOLS = "/work/tools"
NET = "/work/net"

BASE_ENV = {
    "HOME": HOME,
    "USER": "dev",
    "LOGNAME": "dev",
    "LANG": "C.UTF-8",
    "TERM": "dumb",
    "TZ": "UTC",
    "TMPDIR": "/tmp",
    "CI": "1",
    "NO_COLOR": "1",
    "GIT_AUTHOR_NAME": "dev",
    "GIT_AUTHOR_EMAIL": "dev@example.com",
    "GIT_COMMITTER_NAME": "dev",
    "GIT_COMMITTER_EMAIL": "dev@example.com",
    # No compiler cache shared between projects, as in bench/compare.
    "RUSTC_WRAPPER": "",
    "CARGO_BUILD_RUSTC_WRAPPER": "",
    "CCACHE_DISABLE": "1",
}


def available():
    return shutil.which("bwrap") is not None


def real_home():
    return Path(os.path.expanduser("~"))


class Sandbox:
    """Builds the bwrap command line for one working copy."""

    def __init__(self, app_dir, home_dir, home_paths=(), tools=None, env=None, cache_dirs=None, ro_dirs=None, overlay_dirs=None, extra_path=()):
        """
        app_dir      host folder mounted read-write at /work/app
        home_dir     host folder mounted read-write at /work/home (fresh per attempt)
        home_paths   paths under the real home (".cargo") shown at the same place under /work/home:
                     readable, and writes land in memory and are thrown away
        tools        {name: host file} made available as /work/tools/<name>
        cache_dirs   {path under /work/home: host folder} mounted read-write (a private cache)
        ro_dirs      {inside path: host folder} mounted read-only (e.g. a toolchain bundle)
        overlay_dirs {inside path: host folder} mounted read-only with a temporary writable overlay
        extra_path   extra inside directories prepended to PATH
        """
        if not available():
            raise Fail("bubblewrap (`bwrap`) is not installed: the benchmark does not run agents outside a sandbox")
        self.app_dir, self.home_dir = Path(app_dir), Path(home_dir)
        self.home_paths = list(home_paths)
        self.tools = dict(tools or {})
        self.env = dict(env or {})
        self.cache_dirs = dict(cache_dirs or {})
        self.ro_dirs = dict(ro_dirs or {})
        self.overlay_dirs = dict(overlay_dirs or {})
        self.extra_path = list(extra_path or ())

    def path_env(self):
        dirs = [TOOLS] + list(self.extra_path)
        for rel in self.home_paths:
            for sub in ("bin", ""):
                candidate = real_home() / rel / sub
                if sub == "bin" and candidate.is_dir():
                    dirs.append(f"{HOME}/{rel}/bin")
        dirs += ["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin"]
        seen, out = set(), []
        for d in dirs:
            if d not in seen:
                seen.add(d)
                out.append(d)
        return ":".join(out)

    def command(self, cmd, network="none", db_dir=None, extra_env=None, proxy_dir=None, cwd=APP, extra_binds=()):
        """Returns (argv, environment). The environment goes to the process, never onto the command
        line, where a key in it could be read from the machine's process list.

        network: "none" (loopback only), "host" (the machine's network, for the server the harness
        talks to), or "proxy" (loopback plus the allow-list proxy whose socket lives in `proxy_dir`).
        """
        args = ["bwrap", "--die-with-parent", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--hostname", "bench"]
        if network in ("none", "proxy"):
            args += ["--unshare-net"]
        for top in ("/usr", "/etc"):
            args += ["--ro-bind", top, top]
        for link in ("bin", "sbin", "lib", "lib64", "lib32", "libx32"):
            p = Path("/") / link
            if p.is_symlink():
                args += ["--symlink", os.readlink(p), str(p)]
            elif p.is_dir():
                args += ["--ro-bind", str(p), str(p)]
        for extra in ("/var/lib/gems", "/opt"):
            if Path(extra).is_dir():
                args += ["--ro-bind", extra, extra]
        args += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/var/tmp", "--tmpfs", "/run", "--dir", "/work"]
        args += ["--bind", str(self.home_dir), HOME, "--bind", str(self.app_dir), APP]
        for rel in self.home_paths:
            src = real_home() / rel
            if not src.exists():
                continue
            if src.is_dir():
                args += ["--overlay-src", str(src), "--tmp-overlay", f"{HOME}/{rel}"]
            else:
                args += ["--ro-bind", str(src), f"{HOME}/{rel}"]
        for rel, host in self.cache_dirs.items():
            Path(host).mkdir(parents=True, exist_ok=True)
            args += ["--bind", str(host), f"{HOME}/{rel}"]
        args += ["--dir", TOOLS]
        for name, host in self.tools.items():
            args += ["--ro-bind", str(host), f"{TOOLS}/{name}"]
        for inside, host in self.ro_dirs.items():
            if Path(host).exists():
                args += ["--ro-bind", str(host), inside]
        for inside, host in self.overlay_dirs.items():
            if Path(host).exists():
                args += ["--overlay-src", str(host), "--tmp-overlay", inside]
        if db_dir is not None:
            args += ["--bind", str(db_dir), DB_DIR]
        for host, inside, mode in extra_binds:
            args += ["--ro-bind" if mode == "ro" else "--bind", str(host), inside]
        env = dict(BASE_ENV)
        env["PATH"] = self.path_env()
        env.update(self.env)
        env.update(extra_env or {})
        if network == "proxy":
            relay = Path(proxy_dir) / "relay.py"
            relay.write_text(RELAY)
            args += ["--bind", str(proxy_dir), NET]
            proxy = f"http://127.0.0.1:{RELAY_PORT}"
            env.update({"HTTPS_PROXY": proxy, "https_proxy": proxy, "HTTP_PROXY": proxy, "http_proxy": proxy, "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"})
            cmd = ["python3", f"{NET}/relay.py", f"{NET}/proxy.sock", str(RELAY_PORT), "--"] + list(cmd)
        args += ["--chdir", cwd, "--"]
        return args + list(cmd), env
