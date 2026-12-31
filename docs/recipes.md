# Architecture Recipes

Patterns that combine Kumi's built-in primitives without custom middleware or external frameworks.

## 1. Headless identity (browser SDK + Kumi session exchange)

When an app delegates sign-up/sign-in UI to an external identity provider (such as an OIDC/JWT auth widget) while keeping every app route authenticated with Kumi's own HttpOnly session cookie:

1. **Declare a named vendor CSP bundle in `kumi.toml`** so third-party script/connect origins are allowed *only* on the login page rather than app-wide:

```toml
[vendors.auth]
script_src = ["https://auth.example.com"]
connect_src = ["https://auth.example.com"]
frame_src = ["https://auth.example.com"]
```

2. **Attach the vendor bundle and localized copy to the login page** (`scripts/auth/login/spec.toml`):

```toml
kind = "page"
route = "GET /login"
actor = "public"
vendors = ["auth"]

[words]
signing_in = "Signing you in..."
error_generic = "Could not finish sign-in. Please try again."
```

Kumi merges `[vendors.auth]` into only `/login`'s `Content-Security-Policy` header and embeds `[words]` as `<script type="application/json" id="kumi-words">`.

3. **Exchange the provider token in a dedicated `POST` action** (`scripts/auth/exchange/spec.toml`):
   - Declare `[effects] write = ["users"]`, `session = true`, and `http = [{ host = "auth.example.com" }]` to fetch JWKS before the first write.
   - Verify the JWT signature, `exp`, `nbf`, `iss`, and `azp` with `verify_rs256_jwt_with_leeway(&token, &jwks_json, cx.now, 60)` and reject non-active statuses (`revoked`, `ended`, `expired`, `removed`, `pending`).
   - Upsert the local user row and call `cx.session.sign_in(user.id, &user.role)`.
   - Optionally configure `[sessions] max_age` and `idle_timeout` in `kumi.toml` for sliding idle expiration.

4. **Handle webhooks (`user.deleted`, role changes)** in a signed public action (`[webhook]`) that calls `cx.session.end_all(user.id)` to revoke active sessions immediately.

## 2. Mirror of an outside service

When a Kumi app mirrors external records (payments, repos, social channels, cloud resources) into local SQL tables for instant reads, live pages, and offline-safe dashboards:

1. **Seal per-account credentials at rest**: declare `[effects] crypto = true` and seal OAuth/API tokens with `cx.crypto.seal(&token)` before inserting; read them back with `cx.crypto.try_open(&stored)`.
2. **Respect the read -> waited HTTP -> write order**:
   - Read local state (`cx.db.*`) first.
   - Call the remote API (`cx.http.bearer(&token).get(...)`) while no write transaction is open (Kumi closes the read transaction before touching the network so database locks never wait on remote latency).
   - Parse nested lists into owned values with `answer.items("data")` or `Json::parse(&answer.body)?.path_items("items")` and upsert in a single transaction afterwards.
   - Declare upstream failures cleanly under `[errors]` using `502`, `503`, or `504` (`upstream_unavailable = 503`).
3. **Avoid serialization hotspots on PostgreSQL**: high-frequency webhook/sync actions that update shared sync cursors can set `isolation = "read committed"` in `spec.toml` so concurrent deliveries do not contend on `SERIALIZABLE` predicate locks.
4. **Combine webhooks with a scheduled reconciliation job**:
   - Real-time updates arrive via a `[webhook]` action (using `jobs.push_once(...)` with a deterministic dedupe key to trigger a sync job).
   - A scheduled `kind = "job"` (`schedule = "every 15 minutes"`) reconciles missed events and can be inspected locally with `kumi jobs`.
   - Use `[effects] http = [{ host = "100.64.0.10", allow_private = true }]` when mirroring an internal service over a private/mesh network (leaving `{ host = "*" }` strictly SSRF-locked).

## 3. Brownfield PostgreSQL & UUID actors

When migrating an existing PostgreSQL application incrementally onto Kumi while the legacy stack still owns the database schema and uses UUID/text user IDs:

1. **Adopt the schema without taking over DDL** in `kumi.toml`:

```toml
database = "postgres"
schema = "schema.sql"

[db]
migrations = "external"
runtime_schema = "kumi"
```

   Snapshot the existing tables into `schema.sql` (`pg_dump --schema-only`) so `kumi check` and `kumi test` verify every query, column type (`TIMESTAMP`, `TIMESTAMPTZ`, `UUID`, `JSONB`, `NUMERIC`), and index against a local PostgreSQL instance. At runtime, Kumi never alters your tables and isolates any `kumi_*` tables inside `runtime_schema` (when several Kumi apps share one PostgreSQL database, give each app its own `runtime_schema`, e.g. `kumi_admin`, `kumi_api`, `kumi_app`, so `kumi_jobs`/`kumi_sessions` and startup advisory locks stay isolated); with `KUMI_MIGRATE=off`, a read-only Kumi service starts with zero DDL even on a read-only database role.

2. **Use text/UUID subjects on `Actor`**:
   - Sign users in with `cx.session.sign_in_sub(&user.id, &user.role)` and revoke sessions everywhere with `cx.session.end_all_sub(&user.id)`.
   - Read `&cx.actor.sub` in `body.rs` (passed directly into `:user_id` parameters of type `uuid` or `text`), `{{ actor.sub }}` in layouts, and `watch = ["items.user_id = actor.sub"]` on live pages.
   - `[api_keys]` queries may return a `UUID` or `TEXT` subject as their first column; dev mode accepts `x-kumi-actor: <uuid>:<role>`; examples use `actor = { sub = "550e8400-e29b-41d4-a716-446655440000", role = "admin" }`.
   - For PostgreSQL array columns (`text[]`, `uuid[]`), select `to_json(tags) AS tags` with `cols = { tags = "json" }` to work with typed JSON arrays in `body.rs`.

3. **MCP / OAuth 2.1 discovery endpoints**:
   - Standard `/.well-known/*` routes (for example `GET /.well-known/oauth-protected-resource`) are regular public pages or JSON actions.
   - Declaring `"WWW-Authenticate" = 'Bearer resource_metadata="https://example.com/.well-known/oauth-protected-resource"'` under `[headers]` emits that header strictly on `401 Unauthorized` answers and never on `200 OK`.

## 4. Public-page CDN caching

For high-traffic public SEO or catalogue pages behind Cloudflare, Fastly, or CloudFront (hundreds of thousands to millions of URLs):

1. **Set `Cache-Control` per page spec**: `[headers]` overrides Kumi's default `private, no-cache` header even when `KUMI_ETAG=1` is active:

```toml
kind = "page"
route = "GET /companies/:slug"
actor = "public"
cache = { until = "hour" }   # optional in-process hot cache for the busiest pages

[headers]
"Cache-Control" = "public, s-maxage=3600, stale-while-revalidate=86400"
```

2. **Pair with `KUMI_ETAG=1` and default public gzip**: when the CDN revalidates after `s-maxage`, Kumi returns `304 Not Modified` if the rendered bytes are unchanged, and compresses unauthenticated HTML/JSON responses by default (`KUMI_GZIP=0` if the CDN compresses at origin).
3. **Purge on write**: enqueue a background `cx.http.post_json_later(...)` call (or a deduplicated `cx.jobs.push_once(...)` job) from write actions to purge affected URLs or surrogate keys at the CDN API after commit.

## 5. Optional filters & pagination under `E106`

`E106` checks queries against PostgreSQL's generic `EXPLAIN` plan so an accidental full-table scan never reaches production. A query shaped like `WHERE (:status IS NULL OR status = :status)` cannot use an index on `status` in a generic plan (because `:status` may be `NULL`), so `E106` flags it. Three clean patterns keep list pages fast:

1. **Keyset cursor + optional residual filters (best for large tables)**: anchor the query on an indexed ordering column with a fallback bound so PostgreSQL enters the index on every page, including page 1:

```sql
SELECT id, name, status, created_at
FROM companies
WHERE created_at < COALESCE(:cursor, '9999-12-31T23:59:59Z'::timestamptz)
  AND (:status::text IS NULL OR status = :status)
ORDER BY created_at DESC
LIMIT :limit
```

2. **Focused indexed queries for selective filters**: declare 2–4 targeted `[query.*]` entries (`by_id`, `by_status`, `recent`) and branch on `input` in `body.rs` so every selective filter hits its exact composite index.
3. **Explicit `allow_scan = true`**: for small or bounded internal admin tables where scanning a few thousand rows with many optional filters is intentional, set `allow_scan = true` on that `[query.*]`. For simple "does any row exist?" checks, `SELECT EXISTS(SELECT 1 FROM t WHERE ...)` or `SELECT 1 FROM t LIMIT 1` avoids scanning the whole table.
4. **Deletes with `ON DELETE CASCADE`**: `[effects] write` declares only the table(s) your SQL statements directly mutate — do not add cascaded child tables (they trigger `E105` because the database performs the cascade implicitly).
