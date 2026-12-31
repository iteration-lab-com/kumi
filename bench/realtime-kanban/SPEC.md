# Real-Time Kanban + Mini-ERP Stress Test — Shared Specification

A framework-agnostic specification for benchmarking real-time full-stack web architectures (e.g., Kumi SSE + SQLite/WAL vs. WebSocket-backed BaaS/Convex) on ERP-grade patterns rather than toy CRUD.

## 1. Data Model

- **Multi-tenant workspaces:** `teams(id, slug, name)` with `users(id, email, name, avatar_color)` and `team_members(team_id, user_id, role)` where `role ∈ {'admin', 'member', 'viewer'}`.
- **Boards & columns:** `boards(id, team_id, slug, name)`, `columns(id, board_id, slug, name, position, wip_limit)` — 4 columns per board (`Backlog`, `In Progress`, `Review`, `Done`).
- **Cards:** `cards(id, team_id, board_id, column_id, title, description, priority, assignee_id, position, version, created_at, updated_at, client_sent_at)`.
  - Indexed for per-column ordered display, priority/assignee filtering, and recency sorting.
  - Full-text search index over `(title, description)` (`FTS5` in SQLite, search index in Convex).
- **Comments:** `card_comments(id, team_id, card_id, author_id, body, created_at, client_sent_at)`.
- **Immutable audit log:** `audit_log(id, team_id, board_id, card_id, actor_id, action, detail, created_at)`.
- **Live presence:** `board_presence(board_id, session_key, user_id, user_name, avatar_color, active_card_id, last_seen_at)`.
- **Background job output:** `webhook_dispatches(id, team_id, board_id, card_id, event_type, payload, status, attempts, created_at, processed_at)`.

## 2. Core Capabilities Under Test

1. **Two-window real-time sync:**
   - Open `/boards/1` in Window A (e.g., Ada — Admin) and Window B (e.g., Bo — Member, or Clara — Viewer).
   - Drag/move cards across columns, edit title/priority/assignee/description, add comments, and observe live presence avatars (including which card the other window is viewing).
   - Every mutation stamps `client_sent_at` (epoch ms). Window B computes exact end-to-end propagation latency (ms) from Window A mutation to Window B DOM update and maintains rolling `last`, `p50`, and `p95` telemetry.
2. **Multi-tenant RBAC + atomic multi-row ERP transactions:**
   - Roles enforced server-side on every read/write:
     - `admin`: full read/write, seed/reset, delete cards.
     - `member`: read, create/move/edit/comment cards, seed/reset; cannot delete cards (`403`).
     - `viewer`: read + presence only; every card mutation returns `403`.
     - Cross-tenant access (Globex user requesting Acme board/card): returns `404`.
   - **Card move (`POST /api/cards/:id/move`)** executes in **one atomic database transaction**:
     1. Verify membership, role (`admin`/`member`), and `expected_version`.
     2. Re-index sibling `position` values in source and destination columns.
     3. Update `cards.column_id`, `position`, `version = version + 1`, `updated_at`, `client_sent_at`.
     4. Append an immutable `audit_log` row.
     5. Enqueue a durable background job (`jobs/dispatch_event`) that records delivery into `webhook_dispatches`.
3. **High-row-count live queries & full-text search (10,000+ cards):**
   - 1-click seeding (`POST /api/boards/:id/seed`) inserts **10,000 realistic ERP cards** (invoices, shipments, contracts, compliance reviews, onboarding) into the board and full-text index.
   - Live board renders paginated column slices + exact column totals; search/filter queries combine full-text search (`q`), `priority`, `assignee_id`, `column_id`, `sort`, and `page` over all 10,000+ rows.
4. **Optimistic UI & concurrent conflict detection:**
   - Drag-and-drop applies immediately in the source browser while the POST is in flight.
   - Simultaneous edits to the same card carry `expected_version`. A stale update returns **`409 Conflict`** with the current server card state (`current_version`, `current_title`, `current_description`, `current_priority`, `current_column_id`, `current_assignee_id`) so the user can reload or force-apply.
5. **Head-to-head scorecard (`bench.py`):**
   - Cold start time (ms) & idle / 10k-row loaded RSS (MB).
   - Read latency (`p50` / `p95` / `p99`) on live board SSR and FTS5 search over 10,000+ cards.
   - Write latency (`p50` / `p95` / `p99`) on atomic multi-row card moves (with re-indexing + audit log + job enqueue).
   - End-to-end real-time push latency (`p50` / `p95` / `p99`) from mutation request start to live SSE `patch`/`html` frame received by a second subscriber.
   - Build, test, and deploy wall-clock times + monthly hosting cost projection.
