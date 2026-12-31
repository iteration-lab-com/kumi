# Performance, Footprint & Agent-Efficiency Invariants

Kumi treats **speed, binary size, memory footprint, edit-loop latency, and AI-agent efficiency** as hard product invariants — not nice-to-haves. Adding a new framework feature must **never** degrade an existing app that does not use that feature.

This document defines the architectural rules, regression budgets, and engineering roadmap that govern every change to `crates/kumi` and `crates/kumi-rt`.

---

## Why these invariants exist

Between early December 2026 (`2026-12-07`) and `v0.1.34` (`2026-12-28`), new capabilities (error reporting, dashboard, hardening checks, Postgres/SMTP/TLS, live-page features, replay) caused measurable regressions on unchanged baseline benchmark apps (`bench/compare/apps/*` on AMD Ryzen 5 3600, 4 pinned server threads, 64 connections):

| Metric (baseline app) | 2026-12-07 | 2026-12-28 (`v0.1.34`) | Drift | Target (next wave) |
|---|---:|---:|---:|---:|
| `invoices` release binary | 2.21 MiB | 3.97 MiB | **+80%** (lost #1 to axum 3.2 MB) | **< 1.8 MiB** |
| `invoices` idle PSS / peak memory | 2.40 / 7.8 MB | 3.17 / 10.6 MB | **+32% / +36%** | **< 2.0 / < 5.5 MB** |
| `invoices` start-up median | 5.7 ms | 6.1 ms | +7% (tied with axum 6.1 ms) | **< 3.0 ms** |
| `invoices` `GET /invoices/:id` JSON | 126,163 req/s | 115,730 req/s | **-8.3%** | **> 250,000 req/s** |
| `invoices` `GET /invoices/:id` HTML | 126,110 req/s | 115,645 req/s | **-8.3%** | **> 250,000 req/s** |
| `invoices` `GET /ping` | 293,175 req/s | 293,555 req/s | flat | **> 500,000 req/s** |
| `invoices` `POST /invoices/:id/lines` | 35,410 req/s | 34,386 req/s | -2.9% | **> 70,000 req/s** |
| `jobs` `POST /accounts/:id/reports` | 35,347 req/s | 25,996 req/s (p99 124 ms) | **-26.5%** | **> 70,000 req/s** (p99 < 15 ms) |
| `desk` `POST /tickets/:id/replies` | 26,443 req/s | 20,371 req/s | **-23.0%** | **> 50,000 req/s** |
| `desk` `GET /tickets/:id` HTML | 111,617 req/s | 101,230 req/s | **-9.3%** | **> 200,000 req/s** |
| `board` `POST` update (no watchers) | 109,255 req/s | 99,677 req/s | **-8.8%** | **> 180,000 req/s** |
| `edit_check` / `edit_test` (`invoices`) | 8 / 17 ms | 9 / 18 ms (`content` 19 → 23 ms) | **+12% to +21%** | **< 4 / < 8 ms** |
| Cold build (`invoices` w/ prebuilt cache) | 1.10 s | 1.03 s | behind Hono 47 ms | **< 0.35 s** |
| AI agent coding (`bench/agents`, 4 models) | Behind Express on cost (all priced) & time (Gemini, Grok) | Needs re-run after improvements | Not #1 across all 4 models | **#1 in time, cost & turns across all 4 models** |

**Since then** (unreleased; the same machine, baseline and new build measured in turn on 2026-12-28 while it did other work):

| `invoices` | `v0.1.34` | now | what is left |
|---|---:|---:|---|
| Release binary (`mold` / `lld`) | 3.97 MiB / – | **1.79 / 1.96 MiB** | about 0.2 MB of it is the standard library's own backtrace printer |
| Idle PSS | 2.7–3.1 MiB | **2.0–2.1 MiB** | the binary itself is 1.7 MiB of that: less memory now means a smaller binary |
| Idle RSS | 4.7–5.0 MiB | **3.9–4.1 MiB** | 2.0 MiB is the C library, shared by every process: under 3 is out of reach while a release loads it |
| Peak RSS, `POST /invoices/:id/lines`, 64 connections | 10.0 MiB | **7.3 MiB** | 1.6 of it is the write connection's page cache, 2 MB since 2026-12-29 (see below; 5.4 with 500 KB); the reading endpoints stay under 4.9 (5.7 before) |
| CPU time a request, the same load | 43.9 µs | **41.8 µs** | level within 0.6 µs at the four other endpoints |
| Start, the program alone | 2.89 ms | **2.76 ms** | an empty server takes 1.17 ms; through the comparison's harness (`taskset`, a shell, `dirname`) it takes 7.0 ms and `invoices` 8.6, so that figure says little about the framework |

On `v0.1.37` (idle AMD Ryzen 5 3600, `bench/compare/results/2026-12-31-ryzen-5-3600-12t.json`): `invoices` release binary **1.77 MiB**, idle PSS / RSS **2.18 / 4.05 MiB**, peak RSS under 64 clients writing **7.2 MiB** (reading endpoints under 4.7 MiB).

**Reading from SQLite** (unreleased; medians of 8 to 10 alternating rounds of 2 s, 4 pinned server threads, 64 connections, the commit before the change against the one with it, 2026-12-28):

| Endpoint | req/s before | now | p50 / p99 before (µs) | now | CPU a request |
|---|---:|---:|---:|---:|---:|
| `invoices` `GET /invoices/:id` JSON | 115,075 | **164,583** | 545 / 718 | 376 / 559 | 33.7 → 24.4 µs |
| `invoices` `GET /invoices/:id` HTML | 105,680 | **150,795** | 558 / 2,856 | 372 / 2,606 | 34.6 → 25.7 µs |
| `invoices` list | 70,944 | **84,371** | 885 / 1,674 | 746 / 1,085 | 54.6 → 46.7 µs |
| `desk` `GET /tickets/:id` HTML | 96,817 | **131,875** | 645 / 822 | 475 / 588 | 40.1 → 30.6 µs |
| `content` article | 68,969 | **85,477** | 902 / 2,172 | 717 / 1,759 | 56.3 → 45.7 µs |
| `content` search | 25,950 | **27,628** | 2,440 / 3,202 | 2,288 / 3,021 | 152.7 → 144.3 µs |
| `content` tag | 21,714 | **22,346** | 2,930 / 3,311 | 2,853 / 3,252 | 184.5 → 179.5 µs |
| `content` home | 20,501 | **20,833** | 3,105 / 3,726 | 3,071 / 3,636 | 195.4 → 192.5 µs |
| `invoices` `GET /ping` | 287,961 | 285,214 | 116 / 244 | 135 / 354 | 13.4 → 13.3 µs |

What brought nearly all of it: the reads that are waiting on one thread share one read transaction ([how-it-works.md](how-it-works.md)). What it cost: 5 KB of release binary. Peak memory did not move (`invoices` 4.4 to 5.8 MiB, `desk` 5.9, before and after).

**`GET /ping` is at what this machine and load generator can do.** A server of 30 lines of C that answers every request with the same bytes reached 275,000 to 287,000 requests a second on the same processors with the same `wrk`. A request to Kumi makes the same two system calls, one `recv` and one `send`, and the system's share is 11.3 of its 13.3 µs. More on this endpoint takes fewer system calls a request, not less work in Kumi.

**Writing to SQLite for longer** (unreleased; alternating rounds of 12 s after a warm-up of 3, 4 pinned server threads, 64 connections, the commit before the change against the one with it, each run on a new copy of the database, 2026-12-29). A run of 2 s does not show this: an invoice has few lines then, and the sum over them fits any cache.

| Endpoint | rounds | req/s before | now | p99 before (ms) | now | peak RSS before | now |
|---|---:|---:|---:|---:|---:|---:|---:|
| `invoices` `POST /invoices/:id/lines` | 4 | 26,077 | **36,401** | 8.4 (4.8 to 27.3) | **3.4** (3.1 to 3.6) | 5.7 MiB | 7.3 MiB |
| `desk` `POST /tickets/:id/replies` | 4 | 24,744 | 24,874 | 143 (18 to 510) | **15.2** (14.7 to 32.3) | 7.2 MiB | 8.6 MiB |
| `jobs` `POST /accounts/:id/reports` | 3 | 27,155 | 31,456 | 125 (17 to 1,512) | 14.7 (14.5 to 180) | 7.8 MiB | 8.6 MiB |
| `board` `POST` update (no watchers) | 8 | 103,020 | 110,376 | 7.2 (1.9 to 455) | 4.3 (2.0 to 880) | 6.7 MiB | 7.0 MiB |

Medians, with the lowest and highest round in brackets; the peak is the highest of any round. The reading endpoints are level.

Two changes: 2 MB of page cache for the write connection alone, and a sync of the database file before the log is restarted, while writers still run. The first alone brought the requests a second and made the slowest ones slower; the second is what brought the p99 down. The first line of the table is the one to rely on: its rounds do not overlap. The p99 of the other three depends mostly on the drive. Of the 38 runs, ten had a p99 above 100 ms (seven before the change, three after), and in nine of those the drive took 1.7 to 28 ms over an average write, against a median of 1.0 in the others. So their requests a second are to be read as level, not as a gain.

**Measured and not taken**, for memory:

- **4 MB for the write connection**: no faster than 2 MB, and `invoices` peaked at 9.4 to 10.2 MiB instead of 7.3.
- **Less than 32 MB of the database file mapped per reading connection.** `content` peaks at 58 MiB of RSS because four connections map the same 13.4 MiB file and RSS counts it once for each; its PSS, which counts a shared page once, is 16 MiB. A cap below the size of the file costs its home page, which walks about 640 pages of the database for each request, most of its speed:

| Mapped per connection | `content` home, req/s | peak RSS |
|---:|---:|---:|
| 0 | 3,871 | 6.8 MiB |
| 6 MiB | 5,108 | 30.6 MiB |
| 8 MiB | 5,887 | 38.6 MiB |
| 12 MiB | 9,574 | 54.6 MiB |
| **32 MiB (kept)** | **20,214** | **58.2 MiB** |

(one run of 4 s each; the machine did other work during the 12 MiB one.)

**Measured and not taken**, for the same reading endpoints: app crates at `opt-level = 3` (level: 1.00 to 1.03 times the CPU time); ThinLTO over the runtime and the app (0.94 to 1.04 times and 52 KB less, but a release build of `desk` took 16.6 s instead of 4.7); SQLite's query code at `-O2` instead of `-Os` (0.91 to 0.99 times, 66 KB more, over the size budget of `invoices`).

None of the extra features that caused the bloat were even used by `invoices`. The root causes were architectural leaks — and every one of them is fixable permanently.

---

## The Five Engineering Invariants

### 1. Zero Cost for Undeclared Features (`CAPS` discipline)

Every optional subsystem in `kumi-rt` MUST be gated behind the compile-time capability bitmask (`CAPS`) computed by `codegen` from the app's `kumi.toml` and `scripts/**`:

- **Heavy subsystems that MUST dead-strip to 0 bytes when undeclared:**
  - Outbound TLS / HTTPS (`rustls`, `ring`, `webpki`) — linked ONLY when an app uses `effects.http`, `effects.mail` (TLS), `database = "postgres"` (TLS), JWKS/OIDC, or explicitly enables error reporting over HTTPS.
  - Error reporting (`KUMI_ERRORS_DSN`), the built-in dashboard (`kumi_rt_cold::dash`), replay (`replay_run`) and the call log (`calls::CODE`) — linked ONLY when `[ops]` in `kumi.toml` asks (`errors`, `dashboard`, `replay`, `call_log`; error reporting also comes with an app that has TLS for something else).
  - Postgres wire protocol, SMTP client, JWT/JWKS, webhooks, multipart/files, cron/schedules, call log, rate limiting, live push/SSE/WS, sessions/cookies, password hashing.
- **How a part is left out.** The linker drops what nothing refers to, so the runtime never names an optional part itself. There are two ways to hand one over, and neither costs a bit of `CAPS` (a bit means another server loop to compile for every app that sets it):
  - a part for the operator is a field of `server::Cold`, which the generated `main` passes to `server::set_cold` before anything else. `codegen::main_rs` writes the function's name there or `None`;
  - a part a script's spec asks for is stored by its own `declare_…` function (CORS, streams, flags, request details, effects), which the generated `main` calls only for the apps that have such a script.
  Development builds are not split and hand over everything, so `kumi serve` and the tests see no difference.
- **Invariant:** No runtime-only `KUMI_*` env var may pull a heavy dependency or dead-strip-blocking call graph into minimal release binaries. If an env var activates an optional subsystem at runtime without the corresponding compile-time capability enabled, the server logs a clear actionable warning at startup instead of silently bloating every binary that never sets it.

### 2. Zero Eager Allocation for Unused Runtime State

- Optional runtime state (call recorders, rate-limit tables, error buffers, job queues, live-page registries, session invalidation trackers, statement caches, write-coalescing queues) MUST NOT allocate memory on startup or per-worker unless that capability is active and used.
- Read-only / single-route / low-concurrency paths must keep per-worker and per-connection buffers tight (shrinking back after spikes rather than pinning high-water marks forever).
- Startup path (`main` → listening socket) must avoid unnecessary syscalls, regex/table initializations, or eager pool warming for unused features.

Measure startup through the first successful HTTP response. The listening line and `KUMI_READY` follow listener registration and shutdown setup (`security_round2.rs`). For direct binary timings, report the launch method separately from the comparison harness, which includes the runner script and readiness probes. Use a fresh copy of the checkpointed seed database for each run.

### 3. Fast-Path Protection on Every Hot Request

Security and correctness checks (HTTP/1.1 smuggling protection, RFC 8259 strict JSON, UTF-8 header validation, path normalization, SQLite WAL durability & single-open-FD lock safety) are **non-negotiable** — we never trade away safety for benchmark numbers.

Instead, every hot parser and encoder follows the **ASCII / fast-path-first** pattern:

- **HTTP request parsing (`net.rs` / `http.rs`):** Single-pass zero-allocation parsing over the socket read buffer; fast ASCII/SWAR validation for safe paths and header bytes, falling back to full percent-decoding / normalization only when `%`, `..`, `//`, or non-ASCII bytes are encountered.
- **Response writing & serialization (`json.rs`, `html.rs`, `codegen.rs`):** Serialize directly into the connection's reusable output buffer (`writev` / single syscall flush) without intermediate `String` / `Vec` allocations or redundant escapes on clean ASCII.
- **SQLite read path (`sqlite.rs`):** Direct column-to-output-buffer encoding where possible, zero-allocation statement binding for integer/borrowed-str params, minimal lock/atomic traffic on thread-local read connections.
- **SQLite write coalescing & jobs (`sqlite.rs`, `worker.rs`, `server.rs`):** Preserve strict durability (never answer before outer `COMMIT`, never open/close the DB file separately inside the server process), while eliminating per-job/per-write allocation, redundant SQL round-trips, lock contention between writer actor and worker threads, and tail-latency spikes (`p99`).
- **Live fan-out (`live.rs`, `net.rs`):** Render once per group, pre-frame SSE/WebSocket wire bytes once, and write shared slices across all subscribers without per-watcher heap allocations or lock holds across slow syscalls.

### 4. Sub-10ms Edit Loop & Sub-Second Cold Builds

Compiler and CLI latency directly compounds across both human development and every AI agent turn:

- **Zero wasted CLI startup work:** Avoid scanning, hashing, or opening SQLite/caches for shards that did not change; use `(mtime, len)` fast-path validation backed by content hashes so unchanged files avoid re-reading/re-hashing.
- **Keep `kumi check` and `kumi test --quick` under 5 ms / 10 ms** on small apps and proportionally flat on 300-script apps (`scale`): cache parsed specs/schema metadata cleanly, parallelize independent shard work, and keep interpreter overhead minimal.
- **Shrink cold builds (`1.03 s → < 0.35 s`):** Minimize generated Rust code size per shard (fewer monomorphized generics, thinner glue), reuse prebuilt runtime artifacts cleanly, and use the fastest available linker (`lld` / `mold` when present) with minimal link-time redundant work.

### 5. AI-Agent Efficiency as a First-Class Benchmark

Passing 100% of tasks is the baseline; winning on **total time, total tokens/cost, turns, and zero failed check rounds across every model family** (Claude, Codex/GPT, Gemini, Grok) is the target:

- **Compact, high-signal context:** Keep `docs/agents-short.md`, `kumi show`, and `kumi docs <topic>` scannable, dense, and free of ambiguity so models do not spend extra turns hunting files or misguessing syntax.
- **One-shot actionable diagnostics:** Every error message names the exact file, line, expected shape, and copy-pasteable fix so failed check rounds drop from `0.20` toward `0.00`.
- **Interpreter reach (`kumi test --quick`):** Maximize the share of real-world script bodies executed instantaneously by the interpreter so agents get sub-20ms behavioral feedback without waiting on `rustc`.
- **Single-command workflows:** Reduce multi-step scaffolding and repetitive round-trips (`kumi show`, `kumi new`, `kumi check`, `kumi test --quick`).

---

## Hard Regression Gates (`tools/gate.sh` & `tools/gate-budget.toml`)

Every performance invariant must be mechanically enforced so regressions cannot sneak back in between benchmark runs:

1. **Always-on deterministic checks (run on every PR / release gate):**
   - **Linkage audit and size test** (`crates/kumi/tests/minimal_binary.rs`, part of `cargo test`) — builds a small release and one with all of `[ops]`, and looks in the binaries for what each part leaves behind: `rustls`, `ring`, `webpki`, the dashboard, replay, error reporting, the call log, PostgreSQL, SMTP, uploads. The small one must have none of them and stay within `[minimal-binary]` in `tools/gate-budget.toml`; a budget more than 5 % above the size fails too, so a win is written down in the change that brings it.
   - **Size, idle memory and start** of `bench/compare/apps/invoices/kumi` (the `minimal` step of `tools/gate.sh`, `tools/gate_minimal.py`) — the size to the byte; memory before the first request and the time to listening with room for a machine that is doing other work.
2. **Machine-class timed gate (`tools/gate.sh --timings <class>`):**
   - Holds the 300-script `scale` app (`check_fresh`, `test_fresh`, `build_fresh`, `nothing_changed`, `edit_check`, `edit_test`, `edit_build`) AND `invoices` (`edit_check`, `edit_test`, `edit_quick`, `cold_build`, throughput smoke, peak RSS) against tight per-machine budgets in `tools/gate-budget.toml`.
   - When an optimization wins, **tighten the budget in the same commit** so gains ratchet forward permanently and never slip back.
3. **Full comparative & agent runs before every public milestone:**
   - Full `bench/compare` 6-app suite (`python3 bench/compare/run.py`) + `TREND.md` audit.
   - Full `bench/agents` 15-task × 4-model suite (`Claude`, `Codex`, `Gemini`, `Grok`) tracking pass rate, median time, median cost, and failed check rounds.

---

## Rules for Contributors & Agents

- **Before adding a feature to `kumi-rt`:** verify how it compiles out under `CAPS = 0`. Check `nm --size-sort` on a minimal release binary (`bench/compare/apps/invoices/kumi`) before and after.
- **Before touching `net.rs`, `http.rs`, `json.rs`, `html.rs`, `sqlite.rs`, `worker.rs`, or `live.rs`:** run a before/after benchmark on the relevant `bench/compare/apps/*` app (`invoices`, `board`, `jobs`, `content`, `desk`). Never accept a regression on an unrelated workload without an explicit, documented justification.
- **Before touching `spec.rs`, `sql.rs`, `driver.rs`, `codegen.rs`, or `interp/`:** measure `edit_check`, `edit_test`, `edit_quick`, and `cold_build` on `invoices` and the 300-script `scale` app.
- **Before updating `docs/agents-short.md`, `docs/topics.md`, `overview.rs`, or diagnostics:** keep `crates/kumi/tests/docs_lists.rs` and `show_all.rs` green and verify token/byte impact.
