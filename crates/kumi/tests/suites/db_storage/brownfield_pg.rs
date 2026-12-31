//! Brownfield PostgreSQL & Stage 1 adoption end-to-end tests:
//! 1. Text/UUID `Actor.sub` across `sign_in_sub`, `end_all_sub`, `x-kumi-actor`, `[api_keys]`,
//!    `{{ actor.sub }}` in layouts, `[[example]] actor = { sub = "..." }`, and `kumi test --quick`.
//! 2. `/.well-known/*` routes, `WWW-Authenticate` emitted strictly on `401` (omitted on `200`),
//!    and per-page `[headers] "Cache-Control"` overriding `KUMI_ETAG=1`'s `private, no-cache`.
//! 3. `[db] migrations = "external"` & `runtime_schema = "kumi"` validation and live PostgreSQL
//!    execution (zero-DDL `KUMI_MIGRATE=off` read-only startup, isolated `kumi.*` tables leaving
//!    `public` untouched, plain `TIMESTAMP` OID 1114 native `DateTime`, PG array `to_json` hint,
//!    and keyset+optional-filter query passing E106 vs unbounded optional-filter E106 hint).
use crate::pgkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::postgres::{Config, PgConn};
use pgkit::{Pg, Server, build_plain, kumi, request, tmp};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn write_file(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, body).unwrap();
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn http_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

struct LocalServer {
    child: Child,
    port: u16,
}

impl LocalServer {
    fn start(bin: &Path, db: &Path, extra_env: &[(&str, &str)]) -> LocalServer {
        let port = free_port();
        let mut cmd = Command::new(bin);
        cmd.env("KUMI_ADDR", format!("127.0.0.1:{port}"))
            .env("KUMI_DB", db)
            .env("KUMI_DEV", "1")
            .env("KUMI_SECRET", "test-secret-brownfield-0123456789")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn app binary");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return LocalServer { child, port };
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("server on port {port} did not become ready");
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn actor_sub_well_known_www_authenticate_and_cdn_headers() {
    let root = tmp("brownfield_sqlite");
    let _ = std::fs::remove_dir_all(&root);

    write_file(
        &root,
        "kumi.toml",
        r#"name = "bfapp"

[api_keys]
query = "SELECT user_sub, role FROM api_keys WHERE key_hash = :key_hash AND revoked = 0"
"#,
    );
    write_file(
        &root,
        "schema.sql",
        r#"CREATE TABLE users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL
);
CREATE TABLE api_keys (
    id INTEGER PRIMARY KEY,
    user_sub TEXT NOT NULL,
    role TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    revoked INTEGER NOT NULL DEFAULT 0
);
"#,
    );
    write_file(
        &root,
        "layouts/main.html",
        "<!doctype html><html><head><title>{{ title }}</title></head><body>{% if actor %}<span id=\"who\">{{ actor.sub }}:{{ actor.role }}</span>{% end %}{{ content }}</body></html>",
    );

    // 1. Login action using sign_in_sub
    write_file(
        &root,
        "scripts/auth/login/spec.toml",
        r#"kind = "action"
route = "POST /login"
actor = "public"

[input]
user_id = { type = "uuid" }
role = { type = "text", max = 40 }

[output]
sub = "text"

[effects]
session = true

[[example]]
name = "signs in with uuid subject"
input = { user_id = "550e8400-e29b-41d4-a716-446655440000", role = "admin" }
ok = { sub = "550e8400-e29b-41d4-a716-446655440000" }
session = "signed_in"
"#,
    );
    write_file(
        &root,
        "scripts/auth/login/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.session.sign_in_sub(&input.user_id, &input.role);
    Ok(Output { sub: input.user_id })
}
"#,
    );

    // 2. Protected page reading cx.actor.sub + {{ actor.sub }} + WWW-Authenticate on 401 only
    write_file(
        &root,
        "scripts/auth/me/spec.toml",
        r#"kind = "page"
route = "GET /me"
actor = "user"
layout = "main"
title = "Profile"

[output]
sub = "text"
role = "text"

[headers]
"WWW-Authenticate" = 'Bearer resource_metadata="https://example.com/.well-known/oauth-protected-resource"'

[[example]]
name = "shows uuid subject in output and layout"
actor = { sub = "550e8400-e29b-41d4-a716-446655440000", role = "admin" }
ok = { sub = "550e8400-e29b-41d4-a716-446655440000", role = "admin" }
html_contains = ["550e8400-e29b-41d4-a716-446655440000:admin"]

[[example]]
name = "anonymous gets 401 with www-authenticate"
anonymous = true
err = "unauthorized"
headers_contain = ["www-authenticate: Bearer resource_metadata="]
"#,
    );
    write_file(
        &root,
        "scripts/auth/me/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { sub: cx.actor.sub.clone(), role: cx.actor.role.clone() })
}
"#,
    );
    write_file(&root, "scripts/auth/me/view.html", "<p>{{ sub }}</p>");

    // 3. Revoke sessions by sub
    write_file(
        &root,
        "scripts/auth/revoke/spec.toml",
        r#"kind = "action"
route = "POST /revoke"
actor = "user"

[output]
revoked = "bool"

[effects]
session = true

[[example]]
name = "revokes all sessions for uuid subject"
actor = { sub = "550e8400-e29b-41d4-a716-446655440000", role = "admin" }
ok = { revoked = true }
db = [{ sql = "SELECT COUNT(*) FROM kumi_session_ends", is = 1 }]
"#,
    );
    write_file(
        &root,
        "scripts/auth/revoke/body.rs",
        r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.session.end_all_sub(&cx.actor.sub);
    Ok(Output { revoked: true })
}
"#,
    );

    // 4. /.well-known/oauth-protected-resource route + public CDN Cache-Control override
    write_file(
        &root,
        "scripts/meta/oauth_resource/spec.toml",
        r#"kind = "page"
route = "GET /.well-known/oauth-protected-resource"
actor = "public"
format = "json"

[output]
resource = "text"

[headers]
"Cache-Control" = "public, s-maxage=3600, stale-while-revalidate=86400"

[[example]]
name = "serves oauth protected resource metadata"
ok = { resource = "https://example.com" }
headers_contain = ["cache-control: public, s-maxage=3600, stale-while-revalidate=86400"]
"#,
    );
    write_file(
        &root,
        "scripts/meta/oauth_resource/body.rs",
        r#"pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output { resource: "https://example.com".to_string() })
}
"#,
    );

    // Fast interpreter (`--quick`) AND compiled `kumi test` must both pass.
    let (ok, out) = kumi(&root, &["test", "--quick"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    let (ok, out) = kumi(&root, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Build and verify live HTTP behavior (cookie round-trip, x-kumi-actor UUID, API key UUID,
    // WWW-Authenticate strictly on 401, /.well-known/*, and Cache-Control override under KUMI_ETAG=1).
    let bin = build_plain(&root);
    let db = root.join("live.db");
    let srv = LocalServer::start(&bin, &db, &[("KUMI_ETAG", "1")]);

    // Anonymous GET /me -> 401 WITH WWW-Authenticate (also proves startup DB setup has completed).
    let r401 = http_raw(srv.port, "GET /me HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    assert!(r401.starts_with("HTTP/1.1 401 "), "{r401}");
    assert!(r401.to_ascii_lowercase().contains("www-authenticate: bearer resource_metadata="), "{r401}");

    // Seed an API key whose user_sub is a UUID.
    let key_plain = "kumi_test_key_0123456789abcdef";
    let key_hash = kumi_rt::sha::sha256_hex(key_plain);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO api_keys (user_sub, role, key_hash, revoked) VALUES (?1, 'editor', ?2, 0)",
        rusqlite::params!["11111111-2222-4333-8444-555555555555", key_hash],
    )
    .unwrap();
    drop(conn);

    // POST /login -> Set-Cookie -> GET /me -> 200 WITHOUT WWW-Authenticate
    let body = r#"{"user_id":"550e8400-e29b-41d4-a716-446655440000","role":"admin"}"#;
    let rlogin = http_raw(
        srv.port,
        &format!(
            "POST /login HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(rlogin.starts_with("HTTP/1.1 200 "), "{rlogin}");
    let cookie = rlogin
        .lines()
        .find_map(|l| l.strip_prefix("set-cookie: ").or_else(|| l.strip_prefix("Set-Cookie: ")))
        .and_then(|v| v.split(';').next())
        .expect("set-cookie header");

    let rme = http_raw(srv.port, &format!("GET /me HTTP/1.1\r\nHost: 127.0.0.1\r\nCookie: {cookie}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"));
    assert!(rme.starts_with("HTTP/1.1 200 "), "{rme}");
    assert!(rme.contains("550e8400-e29b-41d4-a716-446655440000:admin"), "{rme}");
    assert!(!rme.to_ascii_lowercase().contains("www-authenticate:"), "WWW-Authenticate must not appear on 200:\n{rme}");

    // Dev header x-kumi-actor with UUID subject
    let rdev = http_raw(
        srv.port,
        "GET /me HTTP/1.1\r\nHost: 127.0.0.1\r\nx-kumi-actor: 99999999-aaaa-4bbb-8ccc-dddddddddddd:owner\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
    );
    assert!(rdev.starts_with("HTTP/1.1 200 ") && rdev.contains("99999999-aaaa-4bbb-8ccc-dddddddddddd"), "{rdev}");

    // API key with UUID user_sub
    let rkey = http_raw(
        srv.port,
        &format!("GET /me HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {key_plain}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"),
    );
    assert!(rkey.starts_with("HTTP/1.1 200 ") && rkey.contains("11111111-2222-4333-8444-555555555555") && rkey.contains("editor"), "{rkey}");

    // /.well-known/oauth-protected-resource + CDN Cache-Control overriding KUMI_ETAG=1 private, no-cache
    let rwk =
        http_raw(srv.port, "GET /.well-known/oauth-protected-resource HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    let low = rwk.to_ascii_lowercase();
    assert!(rwk.starts_with("HTTP/1.1 200 ") && rwk.contains("https://example.com"), "{rwk}");
    assert!(low.contains("cache-control: public, s-maxage=3600, stale-while-revalidate=86400"), "{rwk}");
    assert!(!low.contains("private, no-cache"), "must not emit private, no-cache when [headers] sets Cache-Control:\n{rwk}");
    assert!(low.contains("etag:"), "{rwk}");

    drop(srv);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn db_section_validation_rejects_invalid_combinations() {
    let root = tmp("brownfield_db_val");
    let _ = std::fs::remove_dir_all(&root);

    write_file(&root, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write_file(
        &root,
        "scripts/items/ping/spec.toml",
        "kind = \"action\"\nroute = \"GET /ping\"\nactor = \"public\"\n[output]\nok = \"bool\"\n[[example]]\nname = \"ok\"\nok = { ok = true }\n",
    );
    write_file(&root, "scripts/items/ping/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n");

    // 1. runtime_schema on SQLite is rejected with E003.
    write_file(&root, "kumi.toml", "name = \"val\"\n[db]\nmigrations = \"external\"\nruntime_schema = \"kumi\"\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E003") && out.contains("runtime_schema"), "{out}");

    // 2. migrations = "external" alongside migrations/ folder is rejected with E003.
    write_file(&root, "kumi.toml", "name = \"val\"\n[db]\nmigrations = \"external\"\n");
    write_file(&root, "migrations/0001_init.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    let (ok, out) = kumi(&root, &["check"]);
    assert!(!ok && out.contains("E003") && out.contains("migrations/"), "{out}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn postgres_brownfield_external_schema_timestamp_arrays_and_filters() {
    let Some(pg) = Pg::start("brownfield_pg") else { return };
    let root = tmp("brownfield_pg_app");
    let _ = std::fs::remove_dir_all(&root);

    write_file(
        &root,
        "kumi.toml",
        r#"name = "bfpg"
database = "postgres"

[db]
migrations = "external"
runtime_schema = "kumi"
"#,
    );
    let schema = r#"CREATE TABLE companies (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL,
    status TEXT NOT NULL,
    tags TEXT[] NOT NULL DEFAULT '{}',
    created_at TIMESTAMP NOT NULL
);
CREATE INDEX companies_created_at_idx ON companies (created_at DESC);
"#;
    write_file(&root, "schema.sql", schema);

    // Script reading plain TIMESTAMP as DateTime, PG array via to_json() as Json,
    // and using keyset cursor + optional residual filter (passes E106 without allow_scan!).
    write_file(
        &root,
        "scripts/companies/list/spec.toml",
        r#"kind = "page"
route = "GET /companies"
actor = "public"
format = "json"

[input]
status = { type = "text?", max = 40 }
cursor = { type = "datetime?" }

[output]
items = "rows:list"

[effects]
read = ["companies"]

[query.list]
sql = """
SELECT id, name, status, to_json(tags) AS tags, created_at
FROM companies
WHERE created_at < COALESCE(:cursor, '9999-12-31T23:59:59Z'::timestamp)
  AND (:status::text IS NULL OR status = :status)
ORDER BY created_at DESC
LIMIT 20
"""
args = { cursor = "datetime?", status = "text?" }
cols = { tags = "json" }
returns = "many"

[[example]]
name = "reads plain timestamp and json array with keyset filter"
seed = """
INSERT INTO companies (id, name, status, tags, created_at) VALUES
  ('550e8400-e29b-41d4-a716-446655440001', 'Acme', 'active', ARRAY['saas','dk'], '2026-06-01 10:30:00'),
  ('550e8400-e29b-41d4-a716-446655440002', 'Beta', 'paused', ARRAY['retail'], '2026-06-02 12:00:00');
"""
input = { status = "active" }
ok = {}
json_contains = ["Acme", "2026-06-01T10:30:00.000Z", "saas"]
json_lacks = ["Beta"]
"#,
    );
    write_file(
        &root,
        "scripts/companies/list/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let items = cx.db.list(input.cursor, input.status.as_deref())?;
    Ok(Output { items })
}
"#,
    );

    let (ok, out) = pg.kumi(&root, &["check"]);
    assert!(ok, "kumi check failed:\n{out}");

    let (ok, out) = pg.kumi(&root, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Verify E103 tailored PG array hint and E106 tailored optional-filter hint.
    let bad_root = tmp("brownfield_pg_hints");
    let _ = std::fs::remove_dir_all(&bad_root);
    write_file(&bad_root, "kumi.toml", "name = \"bfhints\"\ndatabase = \"postgres\"\n");
    write_file(&bad_root, "schema.sql", schema);
    write_file(
        &bad_root,
        "scripts/companies/raw/spec.toml",
        r#"kind = "page"
route = "GET /raw"
actor = "public"
format = "json"

[input]
status = { type = "text?", max = 40 }

[output]
n = "int"

[effects]
read = ["companies"]

[query.raw]
sql = "SELECT id, tags FROM companies WHERE (:status::text IS NULL OR status = :status)"
args = { status = "text?" }
returns = "many"

[[example]]
name = "noop"
ok = { n = 0 }
"#,
    );
    write_file(&bad_root, "scripts/companies/raw/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 0 }) }\n");
    let (ok, out) = pg.kumi(&bad_root, &["check"]);
    assert!(!ok, "expected E103 and E106:\n{out}");
    assert!(out.contains("E103") && out.contains("to_json(tags)"), "expected tailored array hint:\n{out}");
    assert!(out.contains("E106") && out.contains("COALESCE(:cursor"), "expected tailored optional-filter hint:\n{out}");
    let _ = std::fs::remove_dir_all(&bad_root);

    // Build binary and test external schema adoption against a pre-populated PG database.
    let (ok, out) = pg.kumi(&root, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let binary = std::path::PathBuf::from(out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary named in:\n{out}")));
    let base_url = pg.url();
    let db_url = pg.db("bf_external");

    // Pre-populate foreign tables directly inside `bf_external` (no kumi_* tables, no kumi_migrations).
    let mut base_admin = PgConn::connect(&Config::parse(&base_url).unwrap()).unwrap();
    base_admin.batch("DROP SCHEMA IF EXISTS bf_external CASCADE; DROP SCHEMA IF EXISTS kumi CASCADE; CREATE SCHEMA bf_external;").unwrap();
    drop(base_admin);
    let mut admin = PgConn::connect(&Config::parse(&db_url).unwrap()).unwrap();
    admin.batch(schema).unwrap();
    admin
        .batch(
            "INSERT INTO companies (id, name, status, tags, created_at) VALUES \
             ('550e8400-e29b-41d4-a716-446655440099', 'Nordic Co', 'active', ARRAY['b2b'], '2026-07-15 08:45:00')",
        )
        .unwrap();

    // 1. Start with KUMI_MIGRATE=off -> ZERO DDL (neither `kumi` schema nor `kumi_*` tables created).
    let srv_ro = Server::start(&binary, &db_url, "ro", &[("KUMI_MIGRATE", "off")]).expect("read-only start should succeed with zero DDL");
    let (st, _, body) = request(&srv_ro.addr, "GET", "/companies", &[("accept", "application/json")], "");
    assert!(st == 200 && body.contains("Nordic Co") && body.contains("2026-07-15T08:45:00.000Z"), "{st}: {body}");
    let kumi_ns = admin.query("SELECT nspname::text FROM pg_namespace WHERE nspname = 'kumi'", &[]).unwrap();
    assert!(kumi_ns.is_empty(), "KUMI_MIGRATE=off must not create `kumi` schema: {kumi_ns:?}");
    let app_kumi = admin
        .query(
            "SELECT relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'bf_external' AND relname LIKE 'kumi_%'",
            &[],
        )
        .unwrap();
    assert!(app_kumi.is_empty(), "app schema must have zero kumi_* tables: {app_kumi:?}");
    drop(srv_ro);

    // 2. Start normally -> creates `kumi` schema with `kumi_*` tables, leaving `bf_external` untouched.
    let srv_rw = Server::start(&binary, &db_url, "rw", &[]).expect("external start with runtime_schema=kumi should succeed");
    let (st, _, body) = request(&srv_rw.addr, "GET", "/companies", &[("accept", "application/json")], "");
    assert!(st == 200 && body.contains("Nordic Co"), "{st}: {body}");
    let kumi_tables: Vec<String> = admin
        .query(
            "SELECT relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'kumi' AND relkind = 'r' ORDER BY relname",
            &[],
        )
        .unwrap()
        .into_iter()
        .filter_map(|r| match r.first() {
            Some(Val::Text(s)) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert!(kumi_tables.iter().any(|t| t == "kumi_jobs") && kumi_tables.iter().any(|t| t == "kumi_meta"), "expected kumi_* in kumi schema: {kumi_tables:?}");
    assert!(!kumi_tables.iter().any(|t| t == "kumi_migrations"), "external mode must not create kumi_migrations: {kumi_tables:?}");
    let app_kumi = admin
        .query(
            "SELECT relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'bf_external' AND relname LIKE 'kumi_%'",
            &[],
        )
        .unwrap();
    assert!(app_kumi.is_empty(), "app schema must remain completely free of kumi_* tables: {app_kumi:?}");
    let pub_triggers = admin.query("SELECT tgname::text FROM pg_trigger WHERE tgname = 'kumi_live'", &[]).unwrap();
    assert!(pub_triggers.is_empty(), "external app with no live pages must install zero triggers: {pub_triggers:?}");
    drop(srv_rw);

    // 3. External tool alters foreign table directly -> Kumi restarts cleanly without checksum errors.
    admin.batch("ALTER TABLE companies ADD COLUMN extra_note TEXT").unwrap();
    let srv_after = Server::start(&binary, &db_url, "after_alter", &[]).expect("restart after external DDL must succeed");
    let (st, _, body) = request(&srv_after.addr, "GET", "/companies", &[("accept", "application/json")], "");
    assert!(st == 200 && body.contains("Nordic Co"), "{st}: {body}");
    drop(srv_after);

    // 4. Materialized view declared `WITH NO DATA` (as pg_dump --schema-only emits) works in `kumi check` and `kumi test`.
    let mv_root = tmp("brownfield_pg_matview");
    let _ = std::fs::remove_dir_all(&mv_root);
    write_file(&mv_root, "kumi.toml", "name = \"bfmv\"\ndatabase = \"postgres\"\n\n[db]\nmigrations = \"external\"\n");
    write_file(
        &mv_root,
        "schema.sql",
        "CREATE TABLE items (id BIGINT PRIMARY KEY, name TEXT NOT NULL);\n\
         CREATE MATERIALIZED VIEW items_mv AS SELECT id, name FROM items WITH NO DATA;\n\
         CREATE UNIQUE INDEX items_mv_id ON items_mv (id);\n",
    );
    write_file(
        &mv_root,
        "scripts/items/get/spec.toml",
        r#"kind = "page"
route = "GET /items/:id"
actor = "public"
format = "json"

[input]
id = { type = "int", min = 1 }

[output]
name = "text?"

[errors]
not_found = 404

[effects]
read = ["items_mv"]

[query.one]
sql = "SELECT name FROM items_mv WHERE id = :id"
args = { id = "int" }
returns = "one?"

[[example]]
name = "empty materialized view returns not_found"
input = { id = 1 }
err = "not_found"

[[example]]
name = "seeded base table automatically refreshes materialized view"
seed = "INSERT INTO items (id, name) VALUES (42, 'Widget');"
input = { id = 42 }
ok = { name = "Widget" }
"#,
    );
    write_file(
        &mv_root,
        "scripts/items/get/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { let r = cx.db.one(input.id)?.ok_or(Error::NotFound)?; Ok(Output { name: r.name }) }\n",
    );
    let (ok, out) = pg.kumi(&mv_root, &["check"]);
    assert!(ok, "matview kumi check failed:\n{out}");
    let (ok, out) = pg.kumi(&mv_root, &["test", "--fresh"]);
    assert!(ok, "matview kumi test failed:\n{out}");
    let _ = std::fs::remove_dir_all(&mv_root);

    let _ = std::fs::remove_dir_all(&root);
}
