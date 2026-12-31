#!/usr/bin/env python3
"""Write the axum implementation of the scale app (../SPEC.md): a cargo workspace with one crate per domain.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]

Cargo.lock is put together here, because it names every crate of the workspace: the packages from
crates.io are in Cargo.lock.in (what `cargo generate-lockfile` wrote for these dependencies), and
the workspace's own crates are added to them.
"""

import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402

DOMAIN_DEPS = ["axum", "common", "rusqlite", "serde"]
DOMAIN_DEV_DEPS = ["testkit", "tokio"]
SERVER_DEPS = ["axum", "common", "serde", "tokio"]
SERVER_DEV_DEPS = ["testkit"]
# The static crates' dependencies, as crates/common/Cargo.toml and crates/testkit/Cargo.toml list them.
OWN = {
    "common": ["axum", "deadpool-sqlite", "rusqlite", "serde"],
    "testkit": ["axum", "common", "http-body-util", "rusqlite", "serde_json", "tempfile", "tower"],
}


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["crates/g*", "crates/server/Cargo.toml", "crates/server/src/lib.rs", "Cargo.lock", "scale.json"]
BUILD_OUTPUT = ["target", "*.db*"]


def handler(e):
    t = e.table
    marker = " // bench-edit" if e.n == 0 else ""
    row = lambda owner: f"INSERT INTO {t} (id, owner_id, amount, note) VALUES (1, {owner}, 100, 'x')"
    return f'''//! `POST {e.path}/{{id}}`: adjust a row in `{t}` and post the change to the ledger.
use axum::Json;
use axum::extract::State;
use common::auth::Actor;
use common::db::Db;
use common::error::{{AppError, AppJson, AppPath}};
use rusqlite::{{OptionalExtension, TransactionBehavior}};
use serde::{{Deserialize, Serialize}};

const MIN_AMOUNT: i64 = {e.min};
const MAX_AMOUNT: i64 = {e.max};{marker}
const MAX_NOTE: usize = {scale_gen.MAX_NOTE};

#[derive(Deserialize)]
pub struct Adjustment {{
    amount: i64,
    note: String,
}}

#[derive(Serialize)]
pub struct Adjusted {{
    id: i64,
    total: i64,
    entries: i64,
}}

pub async fn adjust(
    State(db): State<Db>,
    actor: Actor,
    AppPath(id): AppPath<i64>,
    AppJson(input): AppJson<Adjustment>,
) -> Result<Json<Adjusted>, AppError> {{
    if !(MIN_AMOUNT..=MAX_AMOUNT).contains(&input.amount) {{
        return Err(AppError::Invalid(format!("amount: must be from {{MIN_AMOUNT}} to {{MAX_AMOUNT}}")));
    }}
    if input.note.chars().count() > MAX_NOTE {{
        return Err(AppError::Invalid(format!("note: must be at most {{MAX_NOTE}} characters")));
    }}
    if input.amount == 0 {{
        return Err(AppError::ZeroAmount);
    }}
    db.write(move |conn| {{
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(i64, i64)> = tx
            .prepare_cached("SELECT id, amount FROM {t} WHERE id = ?1 AND owner_id = ?2")?
            .query_row((id, actor.id), |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((id, amount)) = row else {{ return Ok(None) }};
        let total = amount.saturating_add(input.amount);
        tx.prepare_cached("UPDATE {t} SET amount = ?1 WHERE id = ?2")?.execute((total, id))?;
        tx.prepare_cached("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('{t}', ?1, ?2, ?3)")?
            .execute((id, input.amount, &input.note))?;
        let entries: i64 =
            tx.prepare_cached("SELECT COUNT(*) FROM ledger WHERE source = '{t}' AND ref_id = ?1")?.query_row([id], |r| r.get(0))?;
        tx.commit()?;
        Ok(Some(Adjusted {{ id, total, entries }}))
    }})
    .await?
    .map(Json)
    .ok_or(AppError::NotFound)
}}

#[cfg(test)]
mod tests {{
    use testkit::{{StatusCode, TestApp, json}};

    #[tokio::test]
    async fn adds_and_posts() {{
        let t = TestApp::new(crate::routes(), "{row(7)}");
        let (status, body) = t.post("{e.path}/1", Some(7), json!({{"amount": 50, "note": "a"}})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{{"id":1,"total":150,"entries":1}}"#);
        assert_eq!(t.value("SELECT amount FROM {t} WHERE id = 1"), 150);
    }}

    #[tokio::test]
    async fn hides_other_owners() {{
        let t = TestApp::new(crate::routes(), "{row(8)}");
        let (status, body) = t.post("{e.path}/1", Some(7), json!({{"amount": 50, "note": "a"}})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.contains(r#""error":"not_found""#), "{{body}}");
    }}

    #[tokio::test]
    async fn rejects_a_zero_change() {{
        let t = TestApp::new(crate::routes(), "{row(7)}");
        let (status, body) = t.post("{e.path}/1", Some(7), json!({{"amount": 0, "note": "a"}})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body.contains(r#""error":"zero_amount""#), "{{body}}");
    }}
}}
'''


def domain_lib(domain, eps):
    mods = "".join(f"mod {e.name};\n" for e in eps)
    routes = "".join(f'        .route("{e.path}/{{id}}", post({e.name}::adjust))\n' for e in eps)
    return f'''//! The {domain} domain: its endpoints, one module each.
{mods}
use axum::Router;
use axum::routing::post;
use common::db::Db;

/// The routes under /{domain}.
pub fn routes() -> Router<Db> {{
    Router::new()
{routes.rstrip()}
}}
'''


def crate_manifest(name, deps, dev, extra=""):
    lines = lambda names: "".join(f"{n}.workspace = true\n" if n in WORKSPACE else f'{n} = {{ path = "../{n}" }}\n' for n in names)
    return f'''[package]
name = "{name}"
version.workspace = true
edition.workspace = true
publish.workspace = true

[lib]
doctest = false
{extra}
[dependencies]
{lines(deps)}
[dev-dependencies]
{lines(dev)}'''


WORKSPACE = {"axum", "common", "deadpool-sqlite", "http-body-util", "rusqlite", "serde", "serde_json", "tempfile", "testkit", "tokio", "tower"}


def server_lib(domains):
    merges = "".join(f"        .merge({d}::routes())\n" for d in domains)
    return f'''//! The whole app: `GET /ping` and every domain's routes.
use axum::routing::get;
use axum::{{Json, Router}};
use common::db::Db;
use serde::Serialize;

#[derive(Serialize)]
struct Ping {{
    ok: bool,
}}

async fn ping() -> Json<Ping> {{
    Json(Ping {{ ok: true }})
}}

pub fn routes() -> Router<Db> {{
    Router::new()
        .route("/ping", get(ping))
{merges.rstrip()}
}}

pub fn app(db: Db) -> Router {{
    routes().with_state(db)
}}
'''


def lock(domains):
    """Cargo.lock: the packages of Cargo.lock.in and the workspace's own, sorted by name as cargo writes them."""
    text = (HERE / "Cargo.lock.in").read_text()
    head, _, rest = text.partition("[[package]]")
    blocks = ["[[package]]" + b.rstrip("\n") + "\n" for b in rest.split("[[package]]")]
    names = [re.search(r'name = "([^"]+)"', b).group(1) for b in blocks]
    own = {**OWN, "server": sorted(SERVER_DEPS + SERVER_DEV_DEPS + list(domains))}
    own.update({d: sorted(DOMAIN_DEPS + DOMAIN_DEV_DEPS) for d in domains})
    for name, deps in own.items():
        for dep in deps:
            if dep not in own and names.count(dep) != 1:
                sys.exit(f"Cargo.lock.in has {names.count(dep)} packages named {dep}: gen.py must name its version")
        blocks.append(f'[[package]]\nname = "{name}"\nversion = "0.1.0"\ndependencies = [\n' + "".join(f' "{d}",\n' for d in sorted(deps)) + "]\n")
    key = lambda b: (re.search(r'name = "([^"]+)"', b).group(1), [int(x) if x.isdigit() else x for x in re.split(r"[.+-]", re.search(r'version = "([^"]+)"', b).group(1))])
    return head + "\n".join(sorted(blocks, key=key))


def generate(out, eps, per):
    domains = scale_gen.by_domain(eps)
    for domain, own in domains.items():
        out.write(f"crates/{domain}/Cargo.toml", crate_manifest(domain, DOMAIN_DEPS, DOMAIN_DEV_DEPS))
        out.write(f"crates/{domain}/src/lib.rs", domain_lib(domain, own))
        for e in own:
            out.write(f"crates/{domain}/src/{e.name}.rs", handler(e))
            out.edit(e, f"crates/{domain}/src/{e.name}.rs", "const MAX_AMOUNT: i64 =")
    binary = '\n[[bin]]\nname = "scale-axum"\npath = "src/main.rs"\ntest = false\n'
    out.write("crates/server/Cargo.toml", crate_manifest("server", SERVER_DEPS + list(domains), SERVER_DEV_DEPS, binary))
    out.write("crates/server/src/lib.rs", server_lib(domains))
    if (HERE / "Cargo.lock.in").exists():
        out.write("Cargo.lock", lock(domains))
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
