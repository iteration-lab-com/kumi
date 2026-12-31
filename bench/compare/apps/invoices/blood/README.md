# Blood

The invoice app of [SPEC.md](../SPEC.md) written in [Blood](https://blood-lang.org/) (`v0.0.25`, pre-alpha) with its first-party packages only — zero `unsafe`, zero raw C FFI, and no external runtime dependencies beyond `libc` and `libm`.

## Stack

- **Compiler:** Blood `0.0.25` (release commit `427981f4d5a5`, LLVM `-O3` release build via `blood build --release`).
- **HTTP:** `pkg/http` (`http.App`, `http.RouterBuilder`, `http.serve` — automatically uses Linux `io_uring`, falling back to `epoll`).
- **Database:** `pkg/sql` + `pkg/sql.sqlite` over Blood's pure-Blood SQLite 3 engine `pkg/bsqlite` (not C `libsqlite3`). `sql.sqlite.Open` applies `PRAGMA journal_mode = WAL`, `PRAGMA synchronous = NORMAL`, `PRAGMA foreign_keys = ON`, `busy_ms = 5000`, and its default 64-entry per-connection prepared-statement LRU cache. Opens with `trusted: true` (standard for a local server-owned database, matching C `libsqlite3` by skipping full B-tree admission/certification walks on open and commit), and recomputes the invoice total inside `sql.tx_write` with an indexed `SELECT SUM(...)` followed by `UPDATE invoices SET total = $new_total WHERE id = $invoice_id` (a correlated scalar subquery inside `UPDATE` full-scanned `lines` in `bsqlite` 0.0.25).
- **Templates / HTML:** `pkg/html` (`html.Buffer`, context-aware HTML escaping).
- **JSON:** `std.json` (`@derive(std.Json)`).

## Single-core vs all-cores

- `./run.sh` starts `http.serve(port)` (`SHARDS=1`), the single-reactor default shown in `pkg/http`'s documentation.
- `./run-all-cores.sh` starts `SHARDS=$(nproc)` `SO_REUSEPORT` reactor tasks via `std.tasks.PoolTasks` sharing one `sql.sqlite.Open(db, readers: shards)` layer (one WAL reader per shard plus a serialized FIFO writer).

## Setup and commands

```sh
./prepare.sh      # fetches pinned Blood 0.0.25 + locked packages into $KUMI_BENCH_TOOLS
./build.sh        # release binary at .blood-build/compare-blood
./check.sh        # blood check --frozen
./test.sh         # blood test --frozen (all 11 SPEC tests on sql.sqlite.Memory)
PORT=8080 DB=app.db ./run.sh
```

## Notes

- All 11 tests of `SPEC.md`, including Test 11 (rollback after an `UPDATE` trigger failure), run in-process via `http.call` against fresh in-memory `sql.sqlite.Memory` databases.
- `BLOOD_DB` is placed outside the checkout (`$KUMI_BENCH_TOOLS/stores/invoices-<hash>`, since Blood refuses `--db` inside a git repository) and `BLOOD_OBJ_CACHE` defaults to `0` in `env.sh` and `build.sh`. `build.sh` tracks initialization with `.blood-build/.store-init`, so deleting `.blood-build` wipes `BLOOD_DB` for a clean cold build from downloaded dependencies (`BLOOD_OBJ_CACHE=0`). For the fresh-checkout measurement, `bench.json` sets `checkout_env: {"BLOOD_OBJ_CACHE": "1"}` so a wiped store builds against Blood's warm machine-level object cache.
