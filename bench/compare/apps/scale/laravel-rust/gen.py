#!/usr/bin/env python3
"""Write the Laravel for Rust implementation of the scale app (../SPEC.md): one application crate,
laid out as the framework's skeleton lays one out, with a folder of handlers, a route file and a
test file per domain.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]

Cargo.lock does not depend on the size (the application is one package) and is copied.
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402

# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["src/http/handlers", "src/routes", "tests/g*.rs", "scale.json"]
BUILD_OUTPUT = ["target", "*.db*"]

# The line of a handler's file that holds the endpoint's limits: text that only that line of it has.
LIMITS = "#[validate(required, min_value("


def handler(e):
    t = e.table
    marker = " // bench-edit" if e.n == 0 else ""
    return f'''//! `POST {e.path}/{{id}}`: adjust a row in `{t}` and post the change to the ledger.
use laravel::config::Section;
use laravel::db;
use laravel::prelude::*;
use serde::Serialize;

use crate::config::writes::Writes;
use crate::http::errors::ZeroAmount;
use crate::http::guards::Actor;

/// The change. The note may be empty, which Laravel's middleware hands over as nothing.
#[laravel::input]
#[validate(anyone)]
pub struct Adjustment {{
    #[validate(required, min_value({e.min}), max_value({e.max}))]{marker}
    amount: i64,
    #[validate(present, max_length({scale_gen.MAX_NOTE}))]
    note: Option<String>,
}}

#[derive(db::FromRow)]
struct Row {{
    id: i64,
    amount: i64,
}}

#[derive(Serialize)]
pub struct Adjusted {{
    id: i64,
    total: i64,
    entries: i64,
}}

pub async fn adjust(
    Authenticated(actor): Authenticated<Actor>,
    Params(id): Params<i64>,
    writes: Section<Writes>,
    Valid(input): Valid<Adjustment>,
) -> laravel::Result<Json<Adjusted>> {{
    if input.amount == 0 {{
        return Err(ZeroAmount.into());
    }}
    let (owner, note) = (actor.id, input.note.unwrap_or_default());
    let connection = match writes.connection.as_deref() {{
        Some(name) if !name.is_empty() => db::connection(name)?,
        _ => db::default_connection()?,
    }};
    let adjusted = connection
        .transaction(async |tx| {{
            let row: Option<Row> = db::query!(tx, "SELECT id, amount FROM {t} WHERE id = {{id}} AND owner_id = {{owner}}")
                .select_one_as()
                .await?;
            let Some(row) = row else {{
                return Ok(None);
            }};
            let total = row.amount.saturating_add(input.amount);
            db::query!(tx, "UPDATE {t} SET amount = {{total}} WHERE id = {{row.id}}").update().await?;
            db::query!(
                tx,
                "INSERT INTO ledger (source, ref_id, amount, note) VALUES ('{t}', {{row.id}}, {{input.amount}}, {{note}})"
            )
            .insert()
            .await?;
            let entries = db::query!(tx, "SELECT COUNT(*) FROM ledger WHERE source = '{t}' AND ref_id = {{row.id}}")
                .scalar::<i64>()
                .await?
                .unwrap_or(0);

            Ok(Some(Adjusted {{ id: row.id, total, entries }}))
        }})
        .await?
        .or_abort(404)?;

    Ok(Json(adjusted))
}}
'''


def handlers_of(domain, eps):
    return f"//! The {domain} domain: its endpoints, one module each.\n" + "".join(f"pub mod {e.name};\n" for e in eps)


def routes_of(domain, eps):
    routes = "".join(f'    route.post("{e.path}/{{id}}", {domain}::{e.name}::adjust);\n' for e in eps)
    return f'''use laravel::prelude::*;

use crate::http::handlers::{domain};

/// The routes under /{domain}.
pub fn routes(route: &mut Router) {{
{routes.rstrip()}
}}
'''


def all_routes(domains):
    mods = "".join(f"pub mod {d};\n" for d in domains)
    calls = "".join(f"        {d}::routes(route);\n" for d in domains)
    return f'''//! The whole app: `GET /ping` and every domain's routes, behind the guard that reads the caller.
{mods}
use laravel::auth::Authenticate;
use laravel::prelude::*;
use serde_json::json;

use crate::http::guards::ActorHeader;

pub fn routes(route: &mut Router) {{
    route.get("/ping", async || Json(json!({{ "ok": true }})));

    route.middleware(Authenticate::via::<ActorHeader>()).group(|route| {{
{calls.rstrip()}
    }});

    route.fallback(async || laravel::abort(404));
}}
'''


def tests_of(domain, eps):
    row = lambda e, owner: f"INSERT INTO {e.table} (id, owner_id, amount, note) VALUES (1, {owner}, 100, 'x')"
    modules = "".join(
        f'''
mod {e.name} {{
    use super::*;

    #[laravel::test]
    async fn adds_and_posts(app: Application) -> laravel::Result<()> {{
        db::query!("{row(e, 7)}").insert().await?;

        let response = app.post("{e.path}/1").header("x-kumi-actor", "7:user").json(json!({{ "amount": 50, "note": "a" }})).await;

        response.assert_ok();
        assert_eq!(response.text(), r#"{{"id":1,"total":150,"entries":1}}"#);
        app.assert_database_has("{e.table}", json!({{ "id": 1, "amount": 150 }})).await;

        Ok(())
    }}

    #[laravel::test]
    async fn hides_other_owners(app: Application) -> laravel::Result<()> {{
        db::query!("{row(e, 8)}").insert().await?;

        app.post("{e.path}/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({{ "amount": 50, "note": "a" }}))
            .await
            .assert_not_found()
            .assert_json_path("error", "not_found");

        Ok(())
    }}

    #[laravel::test]
    async fn rejects_a_zero_change(app: Application) -> laravel::Result<()> {{
        db::query!("{row(e, 7)}").insert().await?;

        app.post("{e.path}/1")
            .header("x-kumi-actor", "7:user")
            .json(json!({{ "amount": 0, "note": "a" }}))
            .await
            .assert_unprocessable()
            .assert_json_path("error", "zero_amount");

        Ok(())
    }}
}}
'''
        for e in eps
    )
    return f'''//! The tests of the {domain} domain: a module per endpoint, three tests each, every test on a
//! database of its own, in memory, with its own row.
use laravel::db;
use laravel::testing::prelude::*;
{modules}'''


def generate(out, eps, per):
    domains = scale_gen.by_domain(eps)
    for domain, own in domains.items():
        out.write(f"src/http/handlers/{domain}/mod.rs", handlers_of(domain, own))
        for e in own:
            out.write(f"src/http/handlers/{domain}/{e.name}.rs", handler(e))
            out.edit(e, f"src/http/handlers/{domain}/{e.name}.rs", LIMITS)
        out.write(f"src/routes/{domain}.rs", routes_of(domain, own))
        out.write(f"tests/{domain}.rs", tests_of(domain, own))
    out.write("src/http/handlers/mod.rs", "".join(f"pub mod {d};\n" for d in domains))
    out.write("src/routes/mod.rs", all_routes(domains))
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
