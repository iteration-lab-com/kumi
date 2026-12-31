# Real-Time Kanban + Mini-ERP — Open-Source Self-Hosted Convex Twin

Faithful, idiomatic implementation of [`../realtime-kanban/SPEC.md`](../realtime-kanban/SPEC.md) running on the official open-source Apache-2.0 `convex-local-backend` native binary (zero Convex Cloud account required).

## Reproduce on identical hardware

```bash
# 1. Download official native Linux x86_64 convex-local-backend binary
mkdir -p "${TMPDIR:-/tmp}/convex-bench"
curl -fsSL -o "${TMPDIR:-/tmp}/convex-bench/convex-local-backend.zip" \
  https://github.com/convex/convex-backend/releases/download/precompiled-2026-12-18-6d69d68/convex-local-backend-x86_64-unknown-linux-gnu.zip
unzip -o "${TMPDIR:-/tmp}/convex-bench/convex-local-backend.zip" -d "${TMPDIR:-/tmp}/convex-bench"
chmod +x "${TMPDIR:-/tmp}/convex-bench/convex-local-backend"

# 2. Run the Kumi benchmark
(cd ../realtime-kanban && kumi build --release && python3 bench.py)

# 3. Run the Self-Hosted Convex benchmark on the same machine
bun run bench.ts
```

## Fairness notes
- Uses idiomatic Convex compound indexes (`by_board_col_pos`, `by_board_updated`), `searchIndex("search_title_desc")`, denormalized `columns.cardCount` counters, and `ctx.scheduler.runAfter(0, internal.jobs.dispatchEvent, ...)`.
- Measures **both** repeated identical queries (where Convex's in-memory query cache shines) **and** uncached varied search queries.
- Tests **both** the exact `SPEC.md` 10k-row sibling re-index move (which hits Convex's 4,096 document-read per-function execution limit) **and** an idiomatic O(1) fractional-position move.
