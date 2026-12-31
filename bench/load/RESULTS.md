# Load test results

Measured 2026-12-03 with [`run.py`](README.md). "Before" is the server as it was first written: one thread per connection with no bound on anything else. "After" is the connection layer as it was rebuilt that day. Raw output of every run is in [`results/`](results/).

**This is a record of 2026-12-03, not of the current server.** The connection layer has been rewritten since: a few worker threads now wait on all connections through `mio`, where the server measured here had a thread for each and one dependency. The proposals below are from that day too. What the server does now is in [docs/how-it-works.md](../../docs/how-it-works.md#the-connection-layer), and its current throughput in [bench/compare](../compare/results/README.md).

## The short version

Example app (`examples/invoicing`), server on 6 CPUs, database on disk unless noted.

| | Before | After |
|---|---|---|
| Static file, 64 connections | 82,728 req/s, p99 1.06 ms | 123,843 req/s, p99 0.53 ms |
| Page with four queries (JSON), 64 connections | 10,388 req/s, p99 8.60 ms | 44,788 req/s, p99 2.58 ms |
| The same, 1,024 connections | 4,301 req/s, p99 1,484 ms, 435 MB | 36,873 req/s, p99 33.75 ms, 122 MB |
| Write action, 64 connections | 8,351 req/s, p99 684 ms | 6,894 req/s, p99 29.56 ms |
| Write action, 1,024 connections | 8,131 req/s, p99 2,130 ms, 276 MB | 6,608 req/s, p99 180 ms, 39 MB |
| 1,000 live pages on one invoice, one write | all updated after 784 ms (median), 8.3 cores busy, 274 MB, 1,003 threads | all updated after 38 ms, 0.07 cores, 13 MB, 6 threads |
| A live client disconnects | its thread stays for 25 to 45 s | gone within 2 s |
| 5,000 idle keep-alive clients | 2,048 answered, 2,952 dropped; a new client is not served | all 5,000 answered; a new client is served in 0.14 ms |
| A connection beyond the limit while all are busy | closed without a word | `503` with `Retry-After` |
| A request head sent a byte every 250 ms | still accepted after 60 s | `408` after 10 s |

Writes on disk got slower in total throughput at 64 connections and more (17 to 26 %) and much more even; on memory-backed storage they got faster as well (20 to 34 %): see [Writes](#writes).

## Machine and method

- **Machine:** AMD Ryzen 5 3600 (6 cores, 12 threads), 62 GB of memory, Linux 7.0, a software-RAID disk shared with other work. Server and load generator on the same machine over loopback.
- **Load on the machine:** it was in use the whole time (compilers and test suites of other projects). The load average was between 5 and 48 at the start and end of the runs below. Every measured point records how many cores were busy with other work while it ran; the tables show that as "other cores".
- **Tools:** `wrk` 4.1.0 with keep-alive; Python sockets for the connection scenarios. Rust 1.98.1, SQLite as bundled by `rusqlite` 0.43, release builds.
- **Data:** a fresh database per endpoint (per point for writes), seeded with 10,000 draft invoices of three lines each for one user. Pages pick a random invoice; the write adds a line to a random invoice and recomputes its total (four statements in one transaction). Requests are signed in through the development header.
- **Each point:** a warm-up run that is thrown away, then three runs of 5 s; the reported run is the one with the median p99, the maximum is the largest of the three. At 1,024 connections: a 1 s warm-up and two runs of 3 s.
- **The cap:** in the throughput tables the server was pinned to 6 logical CPUs (three cores) and `wrk` to 2 (one other core), 8 of the machine's 12 threads, with a machine-wide lock so that no other benchmark ran at the same time. With 6 CPUs the server ran 24 requests at once (`KUMI_CONCURRENCY` defaults to four per CPU).
- **The connection scenarios** (idle, live pages, slow clients, the limit, timeouts, a connection per request) come from an earlier run of the same script without the cap and without the lock: `wrk` on 4 threads, the server free to use all 12, and another benchmark running on the machine for part of it. They count connections, threads, memory and seconds rather than requests per second, and they are reported from that run. Its throughput points were disturbed and are not used here; they are in `results/uncapped/` for completeness.

## Where the time went

`perf` was not permitted on the machine, so the profile is system-call counts per request (`strace -c -f`), the server's CPU time per request split into user and kernel, and experiments that change one thing.

**1. Pages under concurrency: one lock inside SQLite.** With 1 connection a page cost about 100 µs of CPU. With 64 it cost about 2,000 µs, 82 % of it in the kernel, and the server made 227 `futex` calls per request. SQLite keeps memory statistics under one process-wide mutex unless it is compiled with `SQLITE_DEFAULT_MEMSTATUS=0`, so every allocation of every connection queued behind every other. Rebuilding SQLite with that one flag and changing nothing else:

| Page as JSON, 64 connections, all 12 threads | req/s | p99 ms | CPU per request |
|---|---:|---:|---:|
| as bundled | 4,943 to 5,155 | 17.4 to 17.8 | 2,055 to 2,117 µs |
| `SQLITE_DEFAULT_MEMSTATUS=0` | 62,739 | 2.81 | 153 µs |

**2. Writes: writers polling for SQLite's lock.** SQLite has one writer at a time. A second one gets "busy" and retries after a sleep that grows to 100 ms, in no order (`clock_nanosleep` 2.7 times per request under 64 connections). The median was fine and the tail was not: p99 0.5 to 2.3 s, maximum up to 5 s, at any connection count from 64 up.

**3. No bound on work in flight.** Every connection ran its request at once, each with its own database connection: 435 MB and over 1,000 threads all runnable at 1,024 connections, where the p99 of a page was 1.5 s.

**4. Live pages: a thread and a render per client.** 1,000 live pages were 1,002 threads. A client that left was noticed only at the next 20-second ping. A write to a page that 1,000 clients watched woke 1,000 threads that each rendered the same page on their own database connection.

**5. Two writes per response.** Head and body went out separately: 2.0 `sendto` per request for a static file, now 1.0. CPU per static request went from 28 µs to 18 µs.

**6. The connection limit and the timeouts.** At 2,048 connections new ones were closed silently, including while the 2,048 were only idle. The only timeout was 30 s per read, which a byte every 29 s resets for ever.

System calls per request, 64 connections, before and after:

| | Before | After |
|---|---|---|
| Static file | `sendto` 2.00, `recvfrom` 1.00 | `sendto` 1.00, `recvfrom` 1.00 |
| Page | `futex` 227, `pread64` 4.0, `mprotect` 3.6, `sendto` 2.0 | `futex` 3.0, `recvfrom` 1.0, `sendto` 1.0, `pread64` 0.9, and `openat`, `read`, `fstat`, `close` once each (the per-call random seed, see [below](#measured-and-not-fixed)) |
| Write | `futex` 14.4, `pread64` 9.5, `pwrite64` 8.3, `fcntl` 7.8, `clock_nanosleep` 2.7, `sendto` 2.0 | `pread64` 8.9, `pwrite64` 7.1, `fcntl` 6.1, `futex` 4.2, `sendto` 1.0 |

## What changed, in order of effect

1. **SQLite is compiled without its memory statistics** (build driver). Pages under concurrency: 4 to 9 times the throughput.
2. **Requests run behind a gate**: four per CPU at once, the rest wait in arrival order (`KUMI_CONCURRENCY`). Memory under 1,024 connections went from 435 MB to 122 MB and the p99 of a page from 1.5 s to 34 ms. The setting was chosen by measurement: with pages at 256 connections on all 12 threads, 6 slots gave 36 to 45 thousand requests a second, 12 gave 49 to 56, 24 gave 55 to 60 and 48 gave 64 to 66; at 1,024 connections no bound at all gave 44 to 55 thousand with a p99 of 139 to 583 ms, against 31 to 52 ms with 48 slots.
3. **Writers queue in arrival order before SQLite's lock** (SQLite driver). p99 of a write at 64 connections: 684 ms to 30 ms.
4. **Live pages are held by one thread**, not one each; streams showing the same page to the same caller share one render; a client that left is dropped within a second.
5. **A response is one write.**
6. **Deadlines and the limit**: one thread enforces timeouts for idle connections, request heads, bodies and responses; at the limit the longest-idle connection makes room, and if none is idle the newcomer gets a `503`; the limit follows the process's open-file limit.
7. **A strict request parser** and the missing pieces of HTTP/1.1: pipelining, `HEAD` without a body, `Expect: 100-continue`, chunked request bodies, a `Date` header. This is correctness, not speed; the tests are in `crates/kumi/tests/net.rs`.

## Throughput and latency, before and after

Server on 6 CPUs, `wrk` on 2, database on disk. Latency in milliseconds.

- before: invoicing, started 2026-12-03 11:15:20 UTC, AMD Ryzen 5 3600 6-Core Processor (12 threads, 62 GB), load average 4.9 at the start and 47.6 at the end, database in /tmp, 3 runs of 5 s per point, server on 6 CPUs and wrk on 2
- after: invoicing, started 2026-12-03 11:20:05 UTC, AMD Ryzen 5 3600 6-Core Processor (12 threads, 62 GB), load average 40.6 at the start and 12.3 at the end, database in /tmp, 3 runs of 5 s per point, server on 6 CPUs and wrk on 2

**static**

| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 23,584 | 35,649 | 0.04 | 0.03 | 0.50 | 0.04 | 6.48 | 4.00 | 1.3 | 0.7 |
| 64 | 82,728 | 123,843 | 0.39 | 0.27 | 1.06 | 0.53 | 13.05 | 4.20 | 2.8 | 0.2 |
| 256 | 79,134 | 122,480 | 1.52 | 1.04 | 6.04 | 1.65 | 21.67 | 4.81 | 2.0 | 0.0 |
| 1,024 | 70,275 | 112,655 | 6.59 | 4.47 | 19.61 | 7.23 | 41.65 | 11.29 | 3.2 | 0.5 |

**page_json**

| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 8,718 | 10,705 | 0.11 | 0.09 | 0.16 | 0.49 | 4.35 | 4.05 | 0.6 | 1.2 |
| 64 | 10,388 | 44,788 | 6.09 | 1.42 | 8.60 | 2.58 | 43.67 | 14.08 | 2.0 | 0.4 |
| 256 | 6,596 | 40,932 | 38.26 | 6.19 | 47.71 | 8.05 | 117 | 46.74 | 0.7 | 0.5 |
| 1,024 | 4,301 | 36,873 | 106 | 26.44 | 1484 | 33.75 | 1976 | 95.38 | 2.6 | 1.4 |

**page_html**

| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 8,419 | 10,273 | 0.11 | 0.09 | 0.45 | 0.15 | 5.46 | 4.35 | 1.8 | 0.6 |
| 64 | 10,631 | 44,268 | 5.99 | 1.42 | 7.89 | 3.04 | 19.93 | 16.52 | 1.4 | 0.7 |
| 256 | 6,644 | 40,329 | 37.63 | 6.30 | 48.78 | 9.18 | 155 | 56.19 | 1.9 | 0.5 |
| 1,024 | 4,346 | 37,563 | 110 | 26.81 | 1666 | 45.56 | 1984 | 131 | 1.0 | 0.7 |

**write**

| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 5,540 | 6,621 | 0.11 | 0.08 | 16.16 | 16.17 | 39.32 | 34.42 | 2.3 | 1.0 |
| 64 | 8,351 | 6,894 | 6.27 | 4.88 | 684 | 29.56 | 1530 | 52.96 | 1.0 | 0.2 |
| 256 | 7,608 | 5,633 | 18.43 | 42.80 | 1194 | 80.13 | 3334 | 99.78 | 1.5 | 0.3 |
| 1,024 | 8,131 | 6,608 | 33.46 | 143 | 2130 | 180 | 2970 | 191 | 1.1 | 1.1 |

Memory at the peak of each point, in MB (the server idles at 10.5):

| Connections | static before | after | page_json before | after | page_html before | after | write before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 10 | 11 | 12 | 13 | 12 | 12 | 12 | 15 |
| 64 | 12 | 12 | 141 | 65 | 141 | 64 | 62 | 20 |
| 256 | 16 | 15 | 377 | 79 | 372 | 76 | 121 | 28 |
| 1,024 | 31 | 26 | 435 | 122 | 426 | 114 | 276 | 39 |

### Writes

The same write action with the database on memory-backed storage (`--db-dir /dev/shm`), which takes the shared disk out of the picture, and the write action of the generated 300-script app (`bench/gen_scale.py`: find a row, update it, insert into a ledger, count), also on memory-backed storage:

**The example app's write action, database on memory-backed storage**

- before: invoicing, started 2026-12-03 11:24:46 UTC, AMD Ryzen 5 3600 6-Core Processor (12 threads, 62 GB), load average 10.6 at the start and 6.5 at the end, database in /dev/shm, 3 runs of 5 s per point, server on 6 CPUs and wrk on 2
- after: invoicing, started 2026-12-03 13:06:58 UTC, AMD Ryzen 5 3600 6-Core Processor (12 threads, 62 GB), load average 6.5 at the start and 3.2 at the end, database in /dev/shm, 3 runs of 5 s per point, server on 6 CPUs and wrk on 2

| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 10,614 | 10,196 | 0.09 | 0.09 | 0.53 | 0.69 | 3.22 | 4.08 | 0.2 | 1.0 |
| 64 | 8,990 | 12,057 | 3.29 | 5.27 | 594 | 6.94 | 1329 | 16.30 | 0.4 | 0.9 |
| 256 | 9,932 | 11,903 | 18.39 | 21.36 | 1150 | 26.14 | 2350 | 30.51 | 0.7 | 0.7 |
| 1,024 | 10,220 | 13,416 | 33.54 | 74.24 | 1753 | 89.93 | 2986 | 91.99 | 1.4 | 0.2 |

**The 300-script app's write action, database on memory-backed storage**

- before: scale, started 2026-12-03 11:25:59 UTC, AMD Ryzen 5 3600 6-Core Processor (12 threads, 62 GB), load average 6.1 at the start and 3.8 at the end, database in /dev/shm, 3 runs of 5 s per point, server on 6 CPUs and wrk on 2
- after: scale, started 2026-12-03 13:08:06 UTC, AMD Ryzen 5 3600 6-Core Processor (12 threads, 62 GB), load average 3.2 at the start and 2.7 at the end, database in /dev/shm, 3 runs of 5 s per point, server on 6 CPUs and wrk on 2

| Connections | req/s before | after | p50 ms before | after | p99 ms before | after | max ms before | after | other cores before | after |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 11,799 | 14,034 | 0.07 | 0.06 | 0.76 | 0.78 | 4.00 | 4.01 | 1.5 | 1.3 |
| 64 | 17,757 | 19,672 | 3.22 | 3.04 | 587 | 4.43 | 1730 | 8.13 | 0.3 | 0.2 |
| 256 | 16,703 | 19,603 | 8.33 | 13.06 | 1069 | 13.86 | 2530 | 17.47 | 1.2 | 0.1 |
| 1,024 | 13,388 | 17,033 | 18.50 | 59.06 | 1645 | 66.71 | 2937 | 70.42 | 0.3 | 2.1 |

What these say:

- **The tail is fixed everywhere; the total depends on the storage.** One writer at a time is SQLite's design. In arrival order every writer waits about (writers ahead of it) × (one transaction), so at 256 connections that all write without pause the median is 43 ms on disk and nobody waits seconds. On memory-backed storage the total is also higher than before at 64 connections and more: 20 to 34 % for the example app (12,057 against 8,990 requests a second at 64 connections) and 11 to 27 % for the 300-script app, with the p99 at 64 connections down from about 590 ms to 7 ms and 4 ms.
- **On disk the total is 17 to 26 % lower than before at 64 connections and more.** Handing the write slot to the thread that has waited longest means that thread has to be woken and scheduled before the next write starts; before, a thread that was already running could take the lock again at once. That is the price of the order. It is not paid at 1 connection.
- **At 1 connection on disk the p99 is 16 ms, before and after.** On memory-backed storage it is under 1 ms. It did not change with SQLite's checkpoint interval (off, default, 10,000 pages). It is the disk, which other work was writing to; it was not pinned down further.

## Connections, before and after

From the run without the CPU cap (see [method](#machine-and-method)).

**5,000 idle keep-alive clients** (each makes one request and stays connected)

| | Before | After |
|---|---|---|
| Clients whose request was answered | 2,048 (2,952 were reset or closed) | 5,000 |
| Still connected a second later | 2,048 | 1,791 (the server sheds idle connections near its limit, oldest first) |
| A new client's request meanwhile | 0 of 30 served | 30 of 30, median 0.14 ms |
| Threads / memory with them connected | 2,050 / 38 MB | 1,795 / 36 MB |
| CPU while they sit there | 0.0 cores | 0.0 cores |
| Memory after they left | 22 MB | 22 MB |

**1,000 live pages, each client on its own invoice, 200 writes to random ones**

| | Before | After |
|---|---|---|
| Write to push arriving, median / p99 / max | 2.48 / 35.12 / 37.26 ms | 0.93 / 1.47 / 12.74 ms |
| Pushes missed | 0 | 0 |
| Threads / memory with the pages open | 1,002 / 25 MB | 5 / 14 MB |
| Open descriptors | 2,007 | 1,007 |
| After half the clients left: threads at 2 s, 25 s, 45 s | 1,002, 1,002, 502 | 5, 5, 5 |
| After half the clients left: descriptors at 2 s | 2,007 | 507 |
| A remaining client still gets its push | yes | yes |

**1,000 live pages all on the same invoice, 20 writes**

| | Before | After |
|---|---|---|
| The write itself, median | 44 ms | 0.85 ms |
| Until all 1,000 clients have the new page, median / max | 784 / 973 ms | 38 / 52 ms |
| Server CPU while it happens | 8.3 cores | 0.07 cores |
| Memory at the peak, and afterwards | 274 MB, 267 MB | 13 MB, 13 MB |

**Slow clients**

| | Before | After |
|---|---|---|
| A request head that never ends, a byte every 250 ms | still accepted after 60 s | `408` and closed after 10 s |
| 256 clients sending a byte a second: still connected after about 20 s | 256 | 0 |
| Ordinary clients meanwhile (static file, 64 connections) | 129,945 req/s, p99 3.0 ms | 130,287 req/s, p99 3.1 ms |

**At the limit of 2,048 connections**

| | Before | After |
|---|---|---|
| 200 more clients while all 2,048 are in the middle of a request | 200 closed without an answer | 200 answered `503` |
| 200 more clients while all 2,048 are idle | 200 closed without an answer | 200 served |
| Threads / memory at the limit | 2,050 / 38 MB | 2,052 / 36 MB |

**How long a silent connection is kept**

| | Before | After |
|---|---|---|
| Connected, sent nothing | 30 s | 75 s (`KUMI_IDLE_TIMEOUT`) |
| Idle after a request | 30 s | 75 s |
| Half a request head | `400` after 30 s | `408` after 10 s |
| Half a body | `400` after 30 s | `408` after 30 s (`KUMI_REQUEST_TIMEOUT`) |

**A new connection for every request** (64 clients, static file): 28,214 req/s with a p99 of 54.7 ms before, 29,167 req/s with a p99 of 7.0 ms after. A connection per request costs about 140 µs of server CPU (accepting it, starting its thread, closing it) against 18 µs for a request on a kept connection: let the proxy keep its connections to the app open.

## The 5 ms target

The design target is that a script call adds at most 5 ms at the 99th percentile, not counting the work of its queries. These numbers are whole requests, queries included, measured at the client:

| Page with four queries, after | p50 | p99 |
|---|---:|---:|
| 1 connection | 0.09 ms | 0.15 to 0.49 ms |
| 64 connections on 6 CPUs | 1.42 ms | 2.58 to 3.04 ms |
| 256 connections | 6.2 ms | 8.1 to 9.2 ms |
| 1,024 connections | 26.6 ms | 33.8 to 45.6 ms |

A page costs 76 to 155 µs of CPU in total. The target is met with room to spare whenever the server is not saturated. At 256 connections and more it is saturated by construction: every connection sends its next request the moment it has an answer, so 256 requests share 6 CPUs and each waits its turn (256 ÷ 41,000 per second is 6.2 ms, which is the median). That is queueing for CPU, in arrival order, not time added by the framework. What was **not** measured is latency at a fixed arrival rate below capacity over minutes; `wrk` cannot do that.

For writes the target is met at 1 connection on memory-backed storage (p99 0.5 to 0.8 ms) and is not met under concurrent writers, where the wait for the single writer is the latency: 30 ms p99 at 64 connections on disk.

## What the server is good for now, and what it is not

Good for:

- A small product behind a TLS proxy. On three cores of a 2019 desktop processor it served about 40,000 pages with four queries each per second, 110,000 to 120,000 static files per second, and 6,000 to 10,000 small write transactions per second, with no failed request at any connection count tested.
- Bursts. More requests than it can run wait in arrival order with bounded memory (122 MB at 1,024 busy connections), and are refused with a `503` only after 10 s in line.
- Live pages in the thousands: 1,000 open pages cost 3 MB and no threads, and a push arrives in about a millisecond.
- Clients that misbehave slowly or go away: every stage has a deadline, and nothing is left behind (tested).
- Requests that try to be read two ways: they are refused (tested).

Not good for, or not known:

- **Standing directly on the internet.** No TLS, no HTTP/2, no compression, no per-client limits. A client that opens 2,048 connections and keeps each one busy can still take every slot for as long as the deadlines allow (10 s for a head, 30 s for a body) and everyone else gets `503` meanwhile. A proxy is assumed.
- **Many thousands of connections at once.** Each connection that can send a request has a thread: 14 KB while it waits, about 60 KB once it has served pages, and a limit of 2,048 by default. Raising the limit works (it is a setting and an open-file limit), but this is not a design for 50,000 mostly idle clients. Live pages are the exception.
- **Write-heavy load.** One writer at a time. A transaction that takes long holds every other writer up, and a writer that waits 5 s gets an error.
- **Slow requests.** A request holds one of the slots (four per CPU) for as long as it runs. That many slow requests at once, and everything else waits in line.
- **Large bodies.** Requests are read into memory, 1 MB by default; responses are built in memory.
- **A change that touches thousands of *different* live pages at once.** One thread renders them one after another, about 0.1 ms each.
- **Stopping without cutting requests.** There is no graceful shutdown.
- **Not measured:** the Postgres driver under load; a real network (everything here is loopback); a proxy in front; runs longer than seconds; arrival at a fixed rate; machines with more than 12 threads; macOS.

## Measured and not fixed

Each with the file it lives in and a proposed fix, for whoever owns that file.

1. **Write throughput on disk is 17 to 26 % lower with the ordered writer queue at 64 connections and more** (`sqlite.rs`, `gate.rs`). Proposal: let the thread that just committed keep the slot for its next transaction if it asks within a few microseconds, or commit several waiting transactions under one lock hold. Either needs its own measurement of the tail, which is what the queue was added for.
2. **p99 of a single writer on disk is 16 ms, on memory-backed storage under 1 ms** (`sqlite.rs`). Not the connection layer and not the checkpoint interval. Proposal: measure on a disk nothing else writes to; if it stays, run checkpoints from the worker thread (`PRAGMA wal_autocheckpoint=0` on request connections) so no request pays for one.
3. **Four system calls per script call for the random seed** (`run.rs`, `fresh_seed`): `/dev/urandom` was opened, read and closed on every call. Fixed after these measurements: it is opened once and read per call, one system call instead of four. The tables above are from before that fix.
4. **A static file is copied on every request** (`server.rs`: `st.body.to_vec()`), as is `live.js`. Proposal: let `Resp` borrow a `&'static [u8]` body. Small files today, so this is a few microseconds.
5. **Database connections are never given up** (`server.rs`, the pool). After a burst the process stays at its peak: 64 MB with 24 slots, about 2 MB per connection. Proposal: cap the pool at `KUMI_CONCURRENCY` plus two (today a fixed 64), and close connections unused for a minute; or lower SQLite's page cache per connection (`PRAGMA cache_size`).
6. **Maximum latency of 200 to 860 ms at 1,024 connections in the uncapped run, before and after** (218, 431 and 858 ms: each double the last). That pattern is TCP retransmission when the listen queue overflows as 1,024 clients connect in the same millisecond; the standard library listens with a queue of 128 and offers no way to change it. Not verified beyond the pattern. It did not show in the capped run (maximum 11 ms for static files at 1,024 connections after).
7. **Requests of one connection run one at a time, and a pipelined second request waits for the first.** By design; noted because a proxy that multiplexes many users over few connections wants enough connections.

## A dependency or `unsafe`: what it would buy

The runtime has one dependency and forbids `unsafe`, so it cannot call `epoll`, set the listen queue, or raise its own open-file limit. Nothing was added. What the numbers say about each:

- **`epoll` (through `libc`, `rustix` or `mio`).** It would remove the thread per connection. The measured cost of those threads is memory: 14 KB per waiting connection, so 5,000 idle clients would cost about 70 MB, and no CPU (0.0 cores with 2,000 idle threads). Throughput with keep-alive is not held back by them at any connection count tested. The gain is real only for products with many thousands of mostly idle connections, which live pages already serve without threads. **Not proposed now.** Proposed if a product needs more than a few thousand simultaneous ordinary connections.
- **The listen queue (`socket2`, or `libc::listen`).** One call. It would remove the connect-burst stall in item 6 above, if that reading is right. **Worth a measurement first**: count listen-queue overflows (`nstat TcpExtListenOverflows`) across a 1,024-connection run. If confirmed, this is the cheapest of the three.
- **Raising the open-file limit at start (`setrlimit`).** Convenience only: the server already adapts to the limit it is given and says so. **Not proposed**; set it in the service unit.
