#!/usr/bin/env python3
"""Print the results of bench/load/run.py as Markdown tables, one run or two side by side.

usage: report.py [--compact] <run.json> [<other run.json>]

--compact  with two runs: one narrow table per endpoint, before and after next to each other
"""
import json, sys


def ms(us):
    return f"{us / 1000:.2f}" if us < 100_000 else f"{us / 1000:.0f}"


def http_tables(runs, names):
    out = []
    endpoints = list(runs[0].get("http", {}))
    for ep in endpoints:
        out.append(f"\n**{ep}**\n")
        head = "| Connections |"
        rule = "|---|"
        for n in names:
            head += f" {n}: req/s | p50 ms | p99 ms | max ms | not 2xx | CPU µs/req | peak MB | other cores |"
            rule += "---:|---:|---:|---:|---:|---:|---:|---:|"
        out += [head, rule]
        for conns in runs[0]["http"][ep]:
            row = f"| {conns} |"
            for r in runs:
                p = r.get("http", {}).get(ep, {}).get(conns)
                if not p:
                    row += " | | | | | | | |"
                    continue
                bad = p["non_2xx"] + p["err_connect"] + p["err_read"] + p["err_write"] + p["err_timeout"]
                # The scale app's "not_found" endpoint answers 404 on purpose.
                bad = 0 if ep == "not_found" and bad == p["non_2xx"] else bad
                row += f" {p['rps']:,} | {ms(p['p50_us'])} | {ms(p['p99_us'])} | {ms(p['max_us'])} | {bad} | {p['server_cpu_us_per_req']:.0f} | {p['peak_rss_mb']:.0f} | {p['other_cores']:.1f} |"
            out.append(row)
    return out


def compact_tables(runs):
    """Before and after next to each other, the four numbers that matter per point."""
    out = []
    for ep in runs[0].get("http", {}):
        out += [f"\n**{ep}**\n", "| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |", "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
        for conns, b in runs[0]["http"][ep].items():
            a = runs[1].get("http", {}).get(ep, {}).get(conns)
            if not a:
                continue
            out.append(f"| {int(conns):,} | {b['rps']:,} | {a['rps']:,} | {ms(b['p50_us'])} | {ms(a['p50_us'])} | {ms(b['p99_us'])} | {ms(a['p99_us'])} | {ms(b['max_us'])} | {ms(a['max_us'])} | {b['other_cores']:.1f} | {a['other_cores']:.1f} |")
    return out


def flat(d, prefix=""):
    rows = {}
    for k, v in d.items():
        if isinstance(v, dict):
            rows.update(flat(v, f"{prefix}{k}."))
        else:
            rows[f"{prefix}{k}"] = v
    return rows


def scenario_table(runs, names, key):
    cols = [flat(r.get(key, {})) for r in runs]
    keys = list(dict.fromkeys(k for c in cols for k in c))
    if not keys:
        return []
    out = [f"\n**{key}**\n", "| Measure | " + " | ".join(names) + " |", "|---|" + "---|" * len(names)]
    for k in keys:
        if k.endswith("_runs") or k.endswith("_runs_us"):
            continue
        out.append(f"| {k} | " + " | ".join(str(c.get(k, "")) for c in cols) + " |")
    return out


def main():
    paths = [a for a in sys.argv[1:] if not a.startswith("--")]
    compact = "--compact" in sys.argv and len(paths) == 2
    if not paths:
        sys.exit(__doc__)
    runs = [json.load(open(p)) for p in paths]
    names = ["before", "after"] if len(runs) == 2 else ["run"]
    for n, r in zip(names, runs):
        m = r["machine"]
        end = r.get("load_average_at_end", ["?"])[0]
        end = f"{end:.1f}" if isinstance(end, float) else end
        cap = f", server on {len(r['server_cpus'])} CPUs and wrk on {len(r['wrk_cpus'])}" if "server_cpus" in r else ", no CPU cap"
        print(f"- {n}: {r['app']}, started {r['started']}, {m['cpu']} ({m['threads']} threads, {m['memory_gb']} GB), load average {m['load_average'][0]:.1f} at the start and {end} at the end, database in {r.get('db_dir', 'the temp folder')}, {r['repeat']} runs of {r['seconds']} s per point{cap}")
    print("\n".join(compact_tables(runs) if compact else http_tables(runs, names)))
    for key in ("churn", "idle", "live", "slow", "limit", "timeouts"):
        print("\n".join(scenario_table(runs, names, key)))


if __name__ == "__main__":
    main()
