# Load test

`run.py` starts a Kumi server binary on a fresh, seeded database and measures it. `report.py` prints one run, or two side by side, as Markdown tables. What was measured so far, and what it means, is in [RESULTS.md](RESULTS.md).

Needs Linux, Python 3 and `wrk`.

```
kumi build --release --dir examples/invoicing
python3 bench/load/run.py --bin examples/invoicing/.kumi/release/invoicing --out /tmp/run.json
python3 bench/load/report.py /tmp/run.json

# the generated 300-script app
python3 bench/gen_scale.py /tmp/scale && (cd /tmp/scale && kumi build --release)
python3 bench/load/run.py --app scale --bin /tmp/scale/.kumi/release/scale --out /tmp/scale.json

# two builds side by side
python3 bench/load/report.py /tmp/before.json /tmp/after.json
```

## Rules it follows, and you should too

A load test on a machine other people use hurts them, and their work spoils its numbers.

- **One benchmark at a time.** `run.py` holds an exclusive lock on `/tmp/kumi-bench.lock` for its whole run, and prints `waiting for another benchmark to finish` while another process has it. Anything else that measures performance on the same machine (a bare `wrk`, a timing loop, another project's benchmark) must run under the same lock: `flock /tmp/kumi-bench.lock <command>`. Builds and tests that measure nothing do not need it.
- **A cap on what it takes.** The server is pinned to `--server-cpus` logical CPUs and `wrk` to `--wrk-cpus` others: half and a sixth of the machine by default, so 8 of 12 threads. They are whole cores, and the server never shares a core with `wrk`. Points with 1,000 connections or more run for 3 seconds twice instead of the full length three times, and the idle-connection scenario holds its connections for about two seconds.
- **Measure when there is a change to evaluate**, not in a loop. Every point has a warm-up run that is thrown away.
- Each result records how many cores were busy with *other* work while it ran (`other cores`). A point where that number is high is a point to distrust.

## Scenarios

| Name | What it does |
|---|---|
| `http` | `wrk` with keep-alive at 1, 64, 256 and 1,024 connections against: a static file, a page with four queries as JSON and as HTML, and an action that writes (insert a line, recompute the invoice total). Latency at p50, p99 and the maximum; requests per second; server CPU per request; memory and threads before, at the peak and after. The reported run is the one with the median p99. |
| `churn` | 64 clients that open a new connection for every request. |
| `idle` | 5,000 clients that make one request and stay connected. Can a new client still get a page? |
| `live` | 1,000 open live pages (server-sent events). Once with every client on its own page and writes to random ones, once with all on the same page. Time from a write to the push arriving, memory, threads, and what is left after half the clients disconnect. |
| `slow` | A client that sends its request head a byte at a time, and 256 of them at once while ordinary clients are served. |
| `limit` | More connections than the server allows, first while all are busy, then while all are idle. |
| `timeouts` | How long the server keeps a connection that sent nothing, half a head, half a body, or one request. |

The example app is seeded with 10,000 invoices of three lines each for one user; the generated app with 2,000 rows per table. Requests carry `x-kumi-actor: 1:user`, which signs in user 1 when the server runs with `KUMI_DEV=1`.

`--db-dir /dev/shm` puts the database on memory-backed storage, which takes the disk out of the measurement. `--env K=V` passes a setting to the server.
