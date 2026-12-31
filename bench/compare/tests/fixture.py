"""A made-up results file for the tests: the shape run.py writes, small round numbers, nothing random."""

import copy
import sys
from pathlib import Path

COMPARE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(COMPARE))

MACHINE = {"cpu": "Example CPU 9000 8-Core Processor", "cores": 8, "threads": 16, "memory_gb": 32, "kernel": "6.0.0", "os": "Example Linux 1", "architecture": "x86_64", "cpu_governor": "performance", "database_filesystem": "ext4"}
ENDPOINTS = ["ping", "invoice_json", "invoice_html", "list", "add_line"]
# name, requests per second on ping, megabytes after start, start-up ms, megabytes to deploy, cold build s, edit-to-check s, lines, version line
STACKS = {
    "kumi": ("Kumi", 100000, 6, 9, 3, 50, 0.15, 300, {"kumi: kumi": 'version = "0.0.1"'}),
    "axum": ("axum", 200000, 4, 5, 3.2, 60, 0.30, 590, {"axum: crates": ["compare-axum v0.1.0 (bench/compare/axum)", "axum v0.8.9", "tokio v1.54.1"]}),
    "express": ("Express (Node)", 50000, 77, 125, 170, 1.1, 0.28, 310, {"express: express": '"version": "5.3.0",', "express: node": "v26.13.1"}),
    "rails": ("Rails", 4000, 94, 900, 128, 11.5, 1.0, 350, {"rails: rails": "rails (8.1.4.1)", "rails: ruby": "ruby 3.3.8"}),
}
# Four more, for a run of eight frameworks: what a table and a chart must still hold.
EIGHT = {
    **STACKS,
    "hono": ("Hono (Bun)", 180000, 31, 21, 104, 0.4, 0.05, 280, {"hono: hono": '"hono@4.13.23"'}),
    "laravel": ("Laravel (PHP)", 3000, 60, 300, 90, 5.0, 0.9, 330, {"laravel: laravel": "laravel/framework 13.2.0"}),
    "laravel-rust": ("Laravel for Rust", 120000, 9, 12, 8, 70, 0.4, 500, {"laravel-rust: crates": ["laravel-rust v0.1.6"]}),
    "nextjs": ("Next.js (Node)", 9000, 120, 400, 139, 20, 1.5, 320, {"nextjs: next": '"version": "16.4.6",'}),
}
VERSIONS = {"kumi": "0.0.1", "axum": "0.8.9", "express": "5.3.0", "rails": "8.1.4.1", "hono": "4.13.23", "laravel": "13.2.0", "laravel-rust": "0.1.6", "nextjs": "16.4.6"}


def load(rps, runs=3):
    def endpoint(n):
        base = rps / (n + 1)
        each = [{"requests_per_second": round(base * f, 1), "latency_ms": {"p50": 1.0 + n, "p90": 2.0 + n, "p99": round(64000 / base * f, 3), "p999": 9.0, "mean": 1.5, "max": 20.0}, "requests": 1000, "seconds": 20.0, "bytes_per_response": 100.0, "timeouts": 0, "peak_memory": {"processes": 1, "rss": 30 << 20, "pss": 30 << 20, "hwm": 40 << 20}, "server_cpu_cores": 4.0, "wrk_cpu_cores": 1.0, "other_cpu_cores": 0.5, "load_average_before": 1.0, "command": "wrk -t4 -c64 -d20s", "disturbed": False} for f in (0.95, 1.0, 1.1)[:runs]]
        mid = sorted(each, key=lambda r: r["requests_per_second"])[len(each) // 2]
        return {"requests_per_second": mid["requests_per_second"], "latency_ms": mid["latency_ms"], "runs": each}

    return {"default": {key: endpoint(n) for n, key in enumerate(ENDPOINTS)}}


def quick(first=0.011, total=0.085, compiled=0):
    """What run.py records for a quick answer (./quick.sh) after the edits: `first` seconds to its first part, `total` to its end.
    `compiled`: scripts the interpreter does not run, whose compiled tests are then a third part."""
    part = lambda engine, proves, verdict, at: {"engine": engine, "proves": proves, "is_verdict": verdict, "ms": round(at * 1000), "at_seconds": round(at, 4)}

    def once(f):
        parts = [part("interpreter", "behaviour", False, first * f), part("compiler", "validity", False, (first + total) / 2 * f if compiled else total * f)]
        if compiled:
            parts.append(part("compiled", "tests", True, total * f))
        summary = {"ok": True, "behaved": True, "valid": True, "compiled_tests": "passed" if compiled else "not run", "is_verdict": False, "scripts_in_interpreter": 4 - compiled, "scripts_in_compiled_tests": compiled, "scripts_not_tested": 0, "disagreements": 0, "ms": round(total * f * 1000)}
        return {"seconds": round(total * f, 4), "first_answer_seconds": round(first * f, 4), "parts": parts, "summary": summary, "cpu_seconds": round(total * f, 2), "other_cpu_cores": 0.2, "disturbed": False}

    return {"samples": [once(f) for f in (0.9, 1.0, 1.2)], "median_seconds": total, "first_answer_median_seconds": first, "first_run": once(3.0)}


def with_quick(doc, app="invoices", stack="kumi", **how):
    """The results with a quick answer measured for one implementation's edit loop, as run.py adds it where there is a ./quick.sh."""
    doc["apps"][app]["implementations"][stack]["edit"]["quick"] = quick(**how)
    return doc


def implementation(key, faster=1.0):
    name, rps, idle, start, size, cold, check, lines, _ = EIGHT[key]
    timing = lambda s: {"seconds": s, "cpu_seconds": s, "other_cpu_cores": 0.2, "disturbed": False}
    impl = {
        "name": name,
        "summary": f"{name}, as its documentation says",
        "notes": {"build": f"A note about {name}."},
        "build": {"cold": [timing(cold)], "cold_seconds": cold, "load_average_before": 1.0},
        "edit": {
            "file": "src/x",
            "line": "const X = 1; // bench-edit",
            "first_check": {**timing(check * 2), "after_cold_build": True},
            "first_test": {**timing(check * 3), "after_cold_build": True},
            "check": {"samples": [timing(check * f) for f in (0.9, 1.0, 1.2)], "median_seconds": check},
            "test": {"samples": [timing(check * 2 * f) for f in (0.9, 1.0, 1.2)], "median_seconds": check * 2},
        },
        "size": {"bytes": int(size * 1048576), "files": 1 if size < 10 else 500, "what": ["x"]},
        "code": {"application": lines * 2 // 3, "tests": lines - lines * 2 // 3, "total": lines, "files": [], "sha256": "0" * 16},
        "verified": True,
        "start": {"milliseconds": [start * 0.9, start, start * 1.3], "median_ms": start, "min_ms": start * 0.9, "idle_memory": {"processes": 1, "rss": idle << 20, "pss": idle << 20, "hwm": idle << 20}, "load_average_before": 1.0},
        "load": load(rps * faster),
    }
    if key == "kumi":
        impl["build"]["fresh_checkout"] = timing(0.05)
    if key in ("express", "rails", "hono", "laravel", "nextjs"):  # one process by default: these have an all-cores start of their own
        impl["load"]["all cores"] = load(rps * 3)["default"]
    return impl


def results(date="2026-01-01", faster=1.0, commit="a" * 40, machine=None, server_cpus=(0, 1, 2, 3), note="", stacks=STACKS):
    """A results file in the current format. `faster` scales Kumi's requests per second."""
    tools = {k: v for key in stacks for k, v in EIGHT[key][8].items()}
    return {
        "format": 2,
        "date": date,
        "started_utc": f"{date}T10:00:00Z",
        "finished_utc": f"{date}T11:00:00Z",
        "command": "python3 bench/compare/run.py",
        "complete": True,
        "note": note,
        "machine": dict(machine or MACHINE),
        "settings": {"runs": 3, "duration": 20, "warmup": 5, "connections": 64, "threads": 4, "starts": 3, "edits": 3, "calm_cores": 4.0, "calm_scope": "pinned threads", "calm_retries": 4, "server_cpus": list(server_cpus), "wrk_cpus": [4, 5, 6, 7]},
        "environment": {},
        "kumi": {"commit": commit, "dirty": False, "source_tree": "b" * 40},
        "tools": {"wrk": "wrk 4.1.0", "python": "3.12.0"},
        "apps": {
            "invoices": {
                "title": "Invoices",
                "endpoints": [[e, f"{n + 1}. `GET /{e}`"] for n, e in enumerate(ENDPOINTS)],
                "measured": {key: {"name": EIGHT[key][0], "version": VERSIONS[key]} for key in stacks},
                "tools": tools,
                "implementations": {key: implementation(key, faster if key == "kumi" else 1.0) for key in stacks},
            }
        },
        "shared_machine": {"seconds_waited_for_quiet": 60, "measurements_repeated": {}, "seconds_waited_for_the_lock": 0},
    }


def first_format(doc):
    """The same results as the first format wrote them: one app, its implementations and tools at the top level."""
    old = copy.deepcopy(doc)
    app = old.pop("apps")["invoices"]
    old.pop("format")
    old.pop("kumi")
    old["implementations"] = app["implementations"]
    old["tools"] = {**old["tools"], **app["tools"]}
    return old


def eight():
    """A run of eight frameworks, with what makes them differ in the new rows: the CPU a request costs and, for the
    stacks that fork workers to use all cores, five processes whose resident sets share most of their pages."""
    doc = results(stacks=EIGHT)
    cost = {"kumi": 1.0, "axum": 1.2, "laravel-rust": 1.5, "hono": 1.4, "express": 4.0, "nextjs": 9.0, "rails": 30.0, "laravel": 40.0}
    for key, impl in doc["apps"]["invoices"]["implementations"].items():
        idle = impl["start"]["idle_memory"]
        impl["start"]["memory_after_requests"] = {**idle, "rss": idle["rss"] + (2 << 20), "pss": idle["pss"] + (2 << 20), "hwm": idle["hwm"] + (2 << 20)}
        for setup, by in impl["load"].items():
            for endpoint in by.values():
                for run in endpoint["runs"]:
                    run["requests"] = round(run["requests_per_second"] * run["seconds"])
                    run["server_cpu_cores"] = round(min(4.0, run["requests_per_second"] * cost[key] * 15e-6), 2)
                    one = idle["rss"] * 2
                    run["peak_memory"] = {"processes": 5, "rss": one * 5, "pss": one * 2, "hwm": one * 5} if setup == "all cores" else {"processes": 1, "rss": one, "pss": one, "hwm": one}
    return doc
