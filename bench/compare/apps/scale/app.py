"""The scale app (SPEC.md next to this file), as the harness needs to know it.

run.py loads this file and calls `verify` and `measure` with itself as `h`; report.py reads the
constants and calls `report`. See ../../README.md, "Adding an app".

The folder of each framework is two things: the generator of its implementation (`gen.py`) and the
generator's output for six endpoints, which the harness builds and verifies like any implementation.
`measure` is the sweep: it generates each implementation at every size into the work folder and
times the commands a developer runs after a checkout and after an edit.
"""

import json
import os
import re
import resource
import shutil
import sqlite3
import statistics
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import scale_gen  # noqa: E402

ORDER = 5
TITLE = "Scale"
SUMMARY = "One generated app at 20 to 1,000 endpoints, laid out as a team would in each framework: how the time from an edit to a check and to passing tests grows with the size of the app."
ENDPOINTS = []  # nothing is loaded with wrk: this app measures the development loop
SEED_ROWS = {**{table: 100 for table in scale_gen.TABLES}, "ledger": 0}
HEADLINE_CHARTS = ("scale-own", "scale-everything")

SIZES = (20, 100, 300, 1000)
QUICK_SIZES = (20, 100)
# The measures of the sweep that are a median of several edits: key, the scripts run after the edit, how the report names it.
EDIT_KINDS = [
    ("check", ["check.sh"], "Edit one endpoint, then check the whole project"),
    ("check_one", ["check-one.sh"], "Edit one endpoint, then check only what it affects"),
    ("test_one", ["test-one.sh"], "Edit one endpoint, then its tests pass"),
    ("test_all", ["test.sh"], "Edit one endpoint, then all tests pass"),
    ("everything", ["check.sh", "test.sh"], "Edit one endpoint, then everything checked and tested"),
]
NARROW = {"check-one.sh", "test-one.sh"}  # these take the edited endpoint's domain and name

HOW_TO_READ = [
    "**The app** is generated: [SPEC.md](../apps/scale/SPEC.md) describes it, and each framework's generator writes it for a number of endpoints, in domains of 25, laid out the way a team would lay out an app of that size in that framework. Every endpoint has its own handler, its own four SQL statements and its own three tests.",
    "**A fresh checkout** has the machine's package caches warm: packages or gems installed, crates downloaded, Kumi's runtime and SQLite compiled. Nothing of the app itself has been checked, compiled or tested before.",
    "**An edit** sets the upper limit of one endpoint's `amount` to a value never used before. The time runs from starting the command to its end; the harness makes the edit and brings the app back to \"checked and tested\" before the next group of edits.",
    "**Its tests** are what each stack's own tooling runs for the edited endpoint: a test file (the 75 tests of its domain for Hono and Express, its own 3 for Rails), a crate with a name filter (axum), or what `kumi test` decides by itself (the 100 tests of the edited shard). **All tests** is the whole suite. Both are given for every stack.",
    "**The two charts** are on log axes in both directions: equal steps are equal ratios. A line that stays flat is a loop that does not get slower as the app grows.",
]
CAVEATS = [
    "A generated app: its endpoints are alike. A real app of 300 endpoints has shared code that an edit can touch, and such an edit rebuilds or retests more in every stack, Kumi included. This measures an edit to one endpoint and to ten.",
    "Each framework is laid out and run as its documentation sets a new project up. A team with a large app may have gone further: TypeScript project references, a preloader for Rails, a faster linker for Rust. Each implementation's README lists these.",
    "Kumi runs four tests per endpoint (three examples and a generated property test), the others three.",
    "The sample in each generator's folder has six endpoints; its build, start-up and size figures on this page are about that sample.",
]


# ---------------------------------------------------------------- checking the answers


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def verify(h, impl, work, ports):
    """Check the running implementation against SPEC.md on its first, middle and last endpoint.

    Returns {} (no endpoint of this app is loaded). Raises h.Fail with every difference found.
    """
    manifest = json.loads((impl.dir / "scale.json").read_text())
    eps = scale_gen.endpoints(manifest["endpoints"], manifest["per_domain"])
    db = h.fresh_db(impl, work)
    con = sqlite3.connect(db)
    wrong = []
    posted = 0
    me = {"x-kumi-actor": "1:user", "Content-Type": "application/json", "Accept": "application/json"}
    signed_out = {"Content-Type": "application/json", "Accept": "application/json"}

    def check(what, got, want):
        if got != want:
            wrong.append(f"{what}: got {str(got)[:300]!r}, expected {str(want)[:300]!r}")

    def error(what, path, headers, body, status, code=None):
        got_status, _, got = h.request(port, "POST", path, headers, compact(body))
        check(f"{what}: status", got_status, status)
        if got_status == status:
            try:
                answer = json.loads(got)
            except ValueError:
                answer = None
            if not isinstance(answer, dict) or not isinstance(answer.get("error"), str):
                wrong.append(f"{what}: the error body is not JSON with an `error` field: {got[:200]!r}")
            elif code:
                check(f"{what}: error code", answer["error"], code)

    def ok(what, e, row, body):
        """A valid request: the exact bytes of the answer, from what the database held before."""
        nonlocal posted
        amount = con.execute(f"SELECT amount FROM {e.table} WHERE id = ?", (row,)).fetchone()[0]
        entries = con.execute("SELECT COUNT(*) FROM ledger WHERE source = ? AND ref_id = ?", (e.table, row)).fetchone()[0]
        status, ctype, got = h.request(port, "POST", f"{e.path}/{row}", me, compact(body))
        check(what, (status, got), (200, compact({"id": row, "total": amount + body["amount"], "entries": entries + 1})))
        check(f"{what}: content type", ctype.split(";")[0], "application/json")
        posted += status == 200

    port = ports.take()
    p, _ = h.start_server(impl, db, port, work)
    try:
        status, ctype, body = h.request(port, "GET", "/ping", {"Accept": "application/json"})
        check("ping", (status, body), (200, b'{"ok":true}'))
        check("ping: content type", ctype.split(";")[0], "application/json")
        for e in dict.fromkeys((eps[0], eps[len(eps) // 2], eps[-1])):
            name, good = f"{e.domain}/{e.name}", {"amount": 50, "note": "verify"}
            ok(f"{name} adjusts a row", e, 1, good)
            ok(f"{name} adjusts it again", e, 1, {"amount": -7, "note": ""})
            ok(f"{name} takes the largest amount and the longest note", e, 11, {"amount": e.max, "note": "x" * 200})
            ok(f"{name} takes the smallest amount", e, 11, {"amount": e.min, "note": "é" * 200})
            error(f"{name} another user's row", f"{e.path}/2", me, good, 404, "not_found")
            error(f"{name} a row that does not exist", f"{e.path}/999999", me, good, 404, "not_found")
            error(f"{name} a zero amount", f"{e.path}/1", me, {"amount": 0, "note": "a"}, 422, "zero_amount")
            bad = {
                "an amount above the limit": {**good, "amount": e.max + 1},
                "an amount below the limit": {**good, "amount": e.min - 1},
                "a note of 201 characters": {**good, "note": "x" * 201},
                "a missing amount": {"note": "a"},
                "a missing note": {"amount": 5},
                "an amount that is text": {**good, "amount": "five"},
                "a note that is a number": {**good, "note": 5},
            }
            for what, body in bad.items():
                error(f"{name} {what}", f"{e.path}/1", me, body, 422)
            error(f"{name} signed out", f"{e.path}/1", signed_out, good, 401, "unauthorized")
    finally:
        h.stop(p)
    check("ledger rows after the valid requests", con.execute("SELECT COUNT(*) FROM ledger").fetchone()[0], posted)
    check("ledger rows with a zero amount", con.execute("SELECT COUNT(*) FROM ledger WHERE amount = 0").fetchone()[0], 0)
    check("the journal mode", con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
    con.close()
    if wrong:
        raise h.Fail(f"{impl.id} does not follow SPEC.md:\n  " + "\n  ".join(wrong))
    return {}


# ---------------------------------------------------------------- the sweep


def sizes_for(quick):
    chosen = os.environ.get("SCALE_SIZES")
    if chosen:
        return tuple(int(x) for x in chosen.split(",") if x.strip())
    return QUICK_SIZES if quick else SIZES


def spread(n, count=10):
    """`count` endpoint numbers spread evenly over an app of n endpoints: the ten edits."""
    return [(k * n) // count for k in range(min(count, n))]


def machine_env(h, impl, folder):
    """What a fresh checkout finds on a machine that has built this framework's sample before: the
    variables that point a generated app at the machine's installed gems, at Kumi's compiled runtime."""
    env = {}
    if impl.id == "kumi":
        env["KUMI"] = os.environ.get("KUMI") or str(h.HERE.parents[1] / "target" / "release" / "kumi")
        env["KUMI_CACHE"] = str(folder / ".cache")
    if impl.id == "rails":
        env["SCALE_GEMS"] = os.environ.get("SCALE_GEMS") or str(impl.dir / "vendor" / "bundle")
    return env


def warm_machine_cache(impl, folder):
    """Kumi keeps one cache per machine. A generated app gets a cache folder of its own that holds only
    what is not the app's: the compiled runtime and SQLite, linked from the cache the sample was built with."""
    if impl.id != "kumi":
        return
    source = Path(os.environ.get("SCALE_KUMI_CACHE") or impl.dir / ".cache")
    cache = folder / ".cache"
    cache.mkdir(mode=0o700, exist_ok=True)
    cache.chmod(0o700)  # kumi refuses a cache folder that its group or others can write to, whatever the umask made it
    for part in ("deps", "rt"):
        if (source / part).exists() and not (cache / part).exists():
            (cache / part).symlink_to((source / part).resolve(), target_is_directory=True)


def timed(h, g, argv, work, env):
    """Run commands of a generated app one after the other, pinned like every check of the suite.
    Wall seconds and CPU seconds of their process trees; h.Fail when one exits non-zero."""
    seconds = cpu = others = 0.0
    parts = []
    for command in argv:
        log = work / f"{g.key}-sweep.log"
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        all0, t0 = h.machine_cpu(), time.perf_counter()
        p = h.spawn(h.pinned(command, h.PIN["all"]), g.dir, g.env(env), log, fresh=True)
        code = p.wait()
        took = time.perf_counter() - t0
        all_cpu = h.machine_cpu() - all0
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        h.stop(p)
        if code != 0:
            tail = "".join(open(log, errors="replace").readlines()[-25:])
            raise h.Fail(f"scale/{g.id} ({g.dir.parent.name} endpoints): {' '.join(command)} exited {code}\n{tail}")
        used = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
        seconds, cpu, others = seconds + took, cpu + used, others + max(all_cpu - used, 0)
        parts.append(round(took, 3))
    out = {"seconds": round(seconds, 3), "cpu_seconds": round(cpu, 2), "other_cpu_cores": round(others / seconds, 2)}
    if len(parts) > 1:
        out["parts"] = parts
    return out


class Editor:
    """Changes the constant scale.json names for an endpoint, each time to a value no run has used."""

    def __init__(self, folder, manifest):
        self.folder, self.edits = folder, manifest["edits"]
        self.next = 200_000 + (time.time_ns() // 1_000_000) % 1_000_000_000

    def change(self, name):
        where = self.edits[name]
        path = self.folder / where["file"]
        lines = path.read_text().split("\n")
        hits = [i for i, line in enumerate(lines) if where["line"] in line]
        if len(hits) != 1:
            raise ValueError(f"{where['file']}: {len(hits)} lines contain {where['line']!r}, expected one")
        self.next += 1
        lines[hits[0]], changed = re.subn(r"\d+(?=\D*$)", str(self.next), lines[hits[0]], count=1)
        if not changed:
            raise ValueError(f"{where['file']}: the line with {where['line']!r} has no integer to change")
        path.write_text("\n".join(lines))


def code_size(h, g):
    code = h.measure_code(g)
    return {"application": code["application"], "tests": code["tests"], "total": code["total"], "files": len(code["files"])}


def delete_loop_output(g):
    for rel in g.cfg.get("loop_output", []):
        path = g.inside(rel)
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
        else:
            path.unlink(missing_ok=True)


def measure_size(h, app, impl, n, root, work, calm, edits):
    """One implementation at one size: generate it, then every measure of SPEC.md's table, in its order."""
    folder = root / str(n) / impl.id
    shutil.rmtree(folder, ignore_errors=True)
    folder.parent.mkdir(parents=True, exist_ok=True)
    made = subprocess.run([sys.executable, str(impl.dir / "gen.py"), str(folder), str(n)], capture_output=True, text=True)
    if made.returncode != 0:
        raise h.Fail(f"scale/{impl.id}: the generator failed for {n} endpoints\n{made.stdout}{made.stderr}")
    g = h.Impl(app, folder)
    manifest = json.loads((folder / "scale.json").read_text())
    env = machine_env(h, impl, folder)
    label = f"scale/{impl.id} at {n}"
    run = lambda what, *scripts: calm.run(f"{label}: {what}", lambda: timed(h, g, [[f"./{s}"] for s in scripts], work, env), retries=1)
    target = scale_gen.Endpoint(n // 2, manifest["per_domain"])
    command = lambda script: [f"./{script}", *((target.domain, target.name) if script in NARROW else ())]
    # "Checked and tested", outside the measurement: every command the edits are timed with has run once since the last
    # change. (A command's first run can cost more than its later ones: cargo, for one, compiles some dependencies again
    # the first time one crate is checked alone, because the features that selects differ from the workspace's.)
    settle = lambda: timed(h, g, [command(s) for s in ("check.sh", "test.sh", "check-one.sh", "test-one.sh")], work, env)
    out = {"endpoints": n, "domains": len(manifest["domains"]), "tests_per_endpoint": manifest.get("tests_per_endpoint"), "code": code_size(h, g)}
    try:
        warm_machine_cache(impl, folder)
        out["setup"] = calm.run(f"{label}: set-up after a checkout", lambda: timed(h, g, [["./setup.sh"]], work, env), retries=0)

        def cold(script):
            # Inside what the quiet-moment rule repeats: a repeated cold run must be cold again.
            delete_loop_output(g)
            warm_machine_cache(impl, folder)
            return timed(h, g, [[f"./{script}"]], work, env)

        out["cold_check"] = calm.run(f"{label}: cold check", lambda: cold("check.sh"), retries=1)
        out["cold_test"] = calm.run(f"{label}: cold test", lambda: cold("test.sh"), retries=1)
        settle()
        out["unchanged"] = {"check": run("nothing changed, check", "check.sh"), "test": run("nothing changed, test", "test.sh")}

        editor = Editor(folder, manifest)
        out["edited"] = f"{target.domain}/{target.name}"

        def edit_then(*scripts):
            editor.change(target.name)
            return timed(h, g, [command(s) for s in scripts], work, env)

        for key, scripts, what in EDIT_KINDS:
            h.say(f"  {impl.id} at {n}: {what[0].lower() + what[1:]}, {edits} times")
            samples = [calm.run(f"{label}: {what}", lambda: edit_then(*scripts)) for _ in range(edits)]
            out[key] = {"samples": samples, "median_seconds": statistics.median(s["seconds"] for s in samples)}
            settle()  # back to "checked and tested" before the next group

        if (folder / h.QUICK_SCRIPT).exists():
            # A quick answer that is not the verdict (./quick.sh): the same edit, as often, under the same quiet-moment rule.
            h.say(f"  {impl.id} at {n}: edit one endpoint, then the quick answer (not the verdict), {edits} times")
            log = work / f"{g.key}-sweep.log"
            h.timed_quick(folder, g.env(env), log)  # outside the samples: none of them is the command's first run

            def quick_then():
                editor.change(target.name)
                return h.timed_quick(folder, g.env(env), log)

            out["quick"] = h.quick_medians([calm.run(f"{label}: edit one endpoint, then the quick answer", quick_then) for _ in range(edits)])
            settle()

        names = [scale_gen.Endpoint(i, manifest["per_domain"]) for i in spread(n)]
        h.say(f"  {impl.id} at {n}: ten edits, then everything green")
        samples = []
        for _ in range(min(edits, 3)):

            def ten():
                for e in names:
                    editor.change(e.name)
                return timed(h, g, [["./check.sh"], ["./test.sh"]], work, env)

            samples.append(calm.run(f"{label}: ten edits", ten, retries=1))
        out["ten_edits"] = {"samples": samples, "median_seconds": statistics.median(s["seconds"] for s in samples), "edits": len(names), "domains": len({e.domain for e in names})}
    finally:
        if not os.environ.get("SCALE_KEEP"):
            shutil.rmtree(folder, ignore_errors=True)
    return out


def measure(h, app, impls, results, ctx):
    """The sweep: every implementation at every size. Adds results[impl]["scale"] = {"sizes": {"20": {...}, ...}}."""
    opts, calm, work = ctx["opts"], ctx["calm"], ctx["work"]
    root = work / "scale"
    edits = int(os.environ.get("SCALE_EDITS") or opts.edits)
    sizes = sizes_for(opts.quick)
    for impl in impls:
        results[impl.id]["scale"] = {"edits": edits, "sizes": {}}
    for k, n in enumerate(sizes):
        # Alternate the order, so that drift in what else the machine is doing does not favour one side.
        for impl in impls if k % 2 == 0 else list(reversed(impls)):
            h.say(f"scale/{impl.id}: {n} endpoints")
            results[impl.id]["scale"]["sizes"][str(n)] = measure_size(h, app, impl, n, root, work, calm, edits)
            # A sweep is long: what is measured so far is kept in the work folder, in case a later size fails.
            (work / "scale-progress.json").write_text(json.dumps({i.id: results[i.id]["scale"] for i in impls}, indent=1) + "\n")
    shutil.rmtree(root, ignore_errors=True)


# ---------------------------------------------------------------- the report


def fmt_seconds(s):
    return f"{s * 1000:.0f} ms" if s < 1 else f"{s:.2f} s" if s < 10 else f"{s:.1f} s"


def fmt_quick(s):
    """A quick answer is tens of milliseconds: one decimal under 100 ms."""
    return f"{s * 1000:.1f} ms" if s < 0.1 else fmt_seconds(s)


def table(header, rows):
    out = ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
    return "\n".join(out + ["| " + " | ".join(r) + " |" for r in rows])


def bold_best(values, texts):
    known = [v for v in values if v is not None]
    if len(known) < 2:
        return texts
    return [f"**{t}**" if v == min(known) else t for v, t in zip(values, texts)]


def report(app, ids, metric, chart):
    """The sweep's tables and its two charts: time against the size of the app, one line per framework."""
    impls = app["implementations"]
    if not all("scale" in impls[i] for i in ids):
        return []
    names = [impls[i]["name"] for i in ids]
    by = {i: impls[i]["scale"]["sizes"] for i in ids}
    sizes = sorted({int(n) for i in ids for n in by[i]})
    if not sizes:
        return []
    edits = impls[ids[0]]["scale"].get("edits")
    at = lambda i, n: by[i].get(str(n))
    L = []
    add = L.append

    def figures(n, pick):
        values = []
        for i in ids:
            try:
                values.append(pick(at(i, n)))
            except (KeyError, TypeError):
                values.append(None)
        return values

    def rows_for(label, short, pick, chart_key=None, headline=False, spread_of=None, also=None):
        """One table row per size, and one compared number per size and framework. `also(n)`: more lines of the chart at that size."""
        rows = []
        for n in sizes:
            values = figures(n, pick)
            texts = [fmt_seconds(v) if v is not None else "–" for v in values]
            lows = highs = None
            if spread_of:
                each = figures(n, lambda r: [s["seconds"] for s in r[spread_of]["samples"]])
                lows, highs = [min(x) if x else None for x in each], [max(x) if x else None for x in each]
            metric(f"{short}, {n:,} endpoints", values, False, short, texts, unit="s", chart_key=chart_key, panel=f"{n:,} endpoints", low=lows, high=highs, headline=headline and n == sizes[-1], **({"also": also(n)} if also else {}))
            rows.append([f"{n:,} endpoints"] + bold_best(values, texts))
        add(f"**{label}**\n")
        add(table([""] + names, rows) + "\n")

    median = lambda key: lambda r: r[key]["median_seconds"]

    def domains_of(n):
        d = len({scale_gen.Endpoint(i, scale_gen.PER_DOMAIN).domain for i in spread(n)})
        return f"in {d} domain{'s' if d != 1 else ''}"

    log = "Both axes are logarithmic: equal steps are equal ratios, and a flat line is a loop that does not slow down as the app grows."
    # A quick answer (./quick.sh) is not a verdict: a dashed line and a table of its own, never compared.
    quick = [i for i in ids if any("quick" in (at(i, n) or {}) for n in sizes)]
    quick_of = lambda i, n, key: ((at(i, n) or {}).get("quick") or {}).get(key)
    dashed = f" The dashed line is {' and '.join(impls[i]['name'] for i in quick)}'s quick answer (interpreter + type check), which is not its verdict: the solid line is." if quick else ""

    def quick_lines(n):
        return [{"id": i, "series": f"{i}-quick", "name": f"{impls[i]['name']}, quick (not the verdict)", "value": quick_of(i, n, "median_seconds"), "text": fmt_quick(quick_of(i, n, "median_seconds"))} for i in quick if quick_of(i, n, "median_seconds")]

    chart("scale-own", "Edit one endpoint, then its tests pass, by app size (log scale)", f"Lower is better. One constant of one endpoint is changed, then each stack runs the tests of that endpoint the way its own tooling does: median of {edits} edits. {log}{dashed}", "s", "lines")
    chart("scale-everything", "Edit one endpoint, then everything checked and tested, by app size (log scale)", f"Lower is better. The same edit, then the whole project's check and its whole test suite: median of {edits} edits. {log}", "s", "lines")

    add("### The development loop by app size\n")
    add(f"The app of [SPEC.md](../apps/scale/SPEC.md), generated at {', '.join(f'{n:,}' for n in sizes[:-1])}{' and ' if len(sizes) > 1 else ''}{sizes[-1]:,} endpoints for each framework. Seconds from starting the command to its end, median of {edits} edits where an edit is made; the best of each row is bold.\n")
    add("@@chart scale-own@@")
    rows_for("Edit one endpoint, then its tests pass (`./test-one.sh`)", "edit, then its tests pass", median("test_one"), "scale-own", True, "test_one", also=quick_lines if quick else None)
    for i in quick:
        name = impls[i]["name"]
        add(f"**{name} only, quick (`./quick.sh`): interpreter + type check, not the verdict**\n")
        cell = lambda v: fmt_quick(v) if v is not None else "–"
        add(table(["", "Edit, then the first answer", "Edit, then quick and type check done", "For comparison, its verdict: edit, then its tests pass"], [[f"{n:,} endpoints", cell(quick_of(i, n, "first_answer_median_seconds")), cell(quick_of(i, n, "median_seconds")), fmt_seconds(at(i, n)["test_one"]["median_seconds"]) if at(i, n) else "–"] for n in sizes]) + "\n")
        last = max(n for n in sizes if quick_of(i, n, "median_seconds"))
        for what, key in (("edit, then the first answer", "first_answer_median_seconds"), ("edit, then quick and type check done", "median_seconds")):
            only = lambda v: [v if j == i else None for j in ids]
            metric(f"{name}, quick: {what}, {last:,} endpoints", only(quick_of(i, last, key)), False, "quick answer, not a verdict", only(fmt_quick(quick_of(i, last, key))), aside=True, unit="s")
        samples = at(i, last)["quick"]["samples"]
        said = ", then ".join(f"its {part['engine']} (proves {part['proves']})" for part in samples[-1]["parts"])
        add(
            f"**The quick figures are not a verdict.** Every table above is each stack's real command run to its end, {name}'s too: its solid line and its rows there are `kumi test`, its verdict, and only those are compared. "
            f"These two columns time `./quick.sh` (`kumi test --quick`) after the same edit, as often and under the same rule for a quiet machine: {name}'s interpreter runs the examples and the property tests of what changed straight from the source while the compiler type-checks the code. No test is built and the code that runs in production is not run; the command says of itself that it is not a verdict, and the harness requires that. "
            f"\"The first answer\" is the time from the edit until its first part is printed, the other column until the command ends. At {last:,} endpoints it printed {said}.\n"
        )
    add("@@chart scale-everything@@")
    rows_for("Edit one endpoint, then everything checked and tested (`./check.sh`, then `./test.sh`)", "edit, then everything checked and tested", median("everything"), "scale-everything", True, "everything")
    rows_for("Edit one endpoint, then all tests pass (`./test.sh`)", "edit, then all tests pass", median("test_all"))
    rows_for("Edit one endpoint, then check the whole project (`./check.sh`)", "edit, then check the whole project", median("check"))
    rows_for("Edit one endpoint, then check only what it affects (`./check-one.sh`)", "edit, then check what it affects", median("check_one"))
    rows_for("Ten edits spread over the app, then everything checked and tested", "ten edits, then everything checked and tested", median("ten_edits"))
    rows_for("Nothing changed: check again", "nothing changed, check", lambda r: r["unchanged"]["check"]["seconds"])
    rows_for("Nothing changed: all tests again", "nothing changed, all tests", lambda r: r["unchanged"]["test"]["seconds"])
    rows_for("Cold check: the first `./check.sh` in a fresh checkout, package caches warm", "cold check", lambda r: r["cold_check"]["seconds"])
    rows_for("Cold test: the first `./test.sh`, nothing left from the check", "cold test", lambda r: r["cold_test"]["seconds"])

    add("**Set-up after a checkout (`./setup.sh`), not part of any figure above**\n")
    add(table([""] + names, [[f"{n:,} endpoints"] + [fmt_seconds(v) if v is not None else "–" for v in figures(n, lambda r: r["setup"]["seconds"])] for n in sizes]) + "\n")
    add("**The code the tools have to check: lines that are not blank, application + tests**\n")
    lines = lambda r: f"{r['code']['application']:,} + {r['code']['tests']:,} = {r['code']['total']:,} in {r['code']['files']:,} files"
    add(table([""] + names, [[f"{n:,} endpoints"] + [v or "–" for v in figures(n, lines)] for n in sizes]) + "\n")

    add("**How this was measured.** " + " ".join([
        "For each size and framework the harness generated the app into a new folder and ran, one command at a time on the hardware threads the run was pinned to: `./setup.sh`; the first `./check.sh`; after deleting everything checks and tests leave behind, the first `./test.sh`; both again with nothing changed; then the edits.",
        "An edit sets the upper limit of the middle endpoint's `amount` to a value never used before.",
        "Before each group of edits the app was checked and tested outside the measurement, with each of the four commands, so that no sample is a command's first run.",
        "The ten edits change ten endpoints spread evenly over the app (" + ", ".join(f"{domains_of(n)} at {n:,}" for n in sizes) + ").",
        "Compiler caches shared between projects were off. What each stack's fresh checkout has and lacks is in [SPEC.md](../apps/scale/SPEC.md#what-the-harness-measures).",
    ]) + "\n")
    return L
