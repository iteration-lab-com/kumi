# Real-Time Kanban + Mini-ERP Stress Test

Interactive benchmark app built with Kumi (SSE `live = true` + scoped `watch`, SQLite WAL + FTS5, ACID multi-row transactions, durable background jobs, RBAC, and optimistic concurrency).

See [SPEC.md](SPEC.md) for the framework-agnostic specification shared across twin implementations.

## Run locally

```bash
kumi test
kumi serve
```

Open two browser windows side-by-side at `http://127.0.0.1:3000/login` (e.g. one normal window as **Ada — Admin**, one incognito window as **Bo — Member** or **Clara — Viewer**) to test:
- Live drag-and-drop & cross-window SSE sync latency HUD (`Last sync`, `p50`, `p95`)
- Live multi-window presence avatars (with active card indicator)
- Multi-tenant RBAC (`admin` / `member` / `viewer` / separate tenant `Globex`)
- Atomic multi-row card move (re-index positions + append `audit_log` + enqueue `jobs/dispatch_event`)
- 1-click **Seed 10,000 Cards** + live FTS5 full-text search, filters, sorting, and pagination
- Optimistic UI & `409 Conflict` detection on concurrent card edits

## Run automated benchmark

```bash
kumi build --release
python3 bench.py
```

Each live move sample ends when the second window receives an HTML or patch event containing the moved card, destination column and returned version in one article tag. An unrelated or stale event cannot finish the sample. The reader records the arrival time before checking the payload. Run `python3 -m unittest test_bench` here to check those rules.
