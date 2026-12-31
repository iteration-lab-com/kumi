#!/usr/bin/env python3
"""Write the Hono implementation of the scale app (../SPEC.md): a router file and a test file per domain.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["src/app.ts", "src/routes", "test/g*.test.ts", "scale.json"]
BUILD_OUTPUT = ["node_modules", "*.db*"]


def route(e):
    t, s = e.table, e.name
    up = s.upper()
    marker = " // bench-edit" if e.n == 0 else ""
    return f'''
  // POST /{e.domain}/{s}/:id: adjust a row in {t} and post the change to the ledger.
  const {up}_MIN_AMOUNT = {e.min};
  const {up}_MAX_AMOUNT = {e.max};{marker}
  const {s}Row = db.query<Row, [number, number]>("SELECT id, amount FROM {t} WHERE id = ?1 AND owner_id = ?2");
  const {s}SetAmount = db.query<null, [number, number]>("UPDATE {t} SET amount = ?1 WHERE id = ?2");
  const {s}Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('{t}', ?1, ?2, ?3)");
  const {s}Entries = db.query<{{ entries: number }}, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = '{t}' AND ref_id = ?1");
  const {s} = db.transaction((id: number, owner: number, input: Adjustment) => {{
    const row = {s}Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    {s}SetAmount.run(total, row.id);
    {s}Post.run(row.id, input.amount, input.note);
    return {{ id: row.id, total, entries: {s}Entries.get(row.id)!.entries }};
  }});
  app.post(
    "/{s}/:id{{[0-9]+}}",
    validator("json", (body, c) => {{
      const invalid = (message: string) => c.json({{ error: "invalid", message }}, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const {{ amount, note }} = body as Record<string, unknown>;
      if (!inRange(amount, {up}_MIN_AMOUNT, {up}_MAX_AMOUNT)) return invalid(`amount: must be from ${{{up}_MIN_AMOUNT}} to ${{{up}_MAX_AMOUNT}}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${{MAX_NOTE}} characters`);
      return {{ amount, note }};
    }}),
    (c) => {{
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({{ error: "zero_amount", message: "The change must not be zero." }}, 422);
      const adjusted = {s}.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    }},
  );
'''


def router(domain, eps):
    return f'''import type {{ Database }} from "bun:sqlite";
import {{ Hono }} from "hono";
import {{ validator }} from "hono/validator";
import {{ type Env, requireActor }} from "../auth";
import {{ type Adjustment, type Row, inRange, isText }} from "../validate";

const MAX_NOTE = {scale_gen.MAX_NOTE};

/** The routes under /{domain}, on the given database. */
export function {domain}(db: Database) {{
  const app = new Hono<Env>();
  app.use(requireActor);
{"".join(route(e) for e in eps)}
  return app;
}}
'''


def tests(domain, eps):
    out = ['import { expect, test } from "bun:test";\nimport { setup } from "./helpers";\n']
    for e in eps:
        row = lambda owner: f"INSERT INTO {e.table} (id, owner_id, amount, note) VALUES (1, {owner}, 100, 'x')"
        out.append(f'''
test("{e.name} adds and posts", async () => {{
  const t = setup("{row(7)}");
  const res = await t.post("{e.path}/1", 7, {{ amount: 50, note: "a" }});
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{{"id":1,"total":150,"entries":1}}');
  expect(t.value("SELECT amount FROM {e.table} WHERE id = 1")).toBe(150);
}});

test("{e.name} hides other owners", async () => {{
  const t = setup("{row(8)}");
  const res = await t.post("{e.path}/1", 7, {{ amount: 50, note: "a" }});
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({{ error: "not_found" }});
}});

test("{e.name} rejects a zero change", async () => {{
  const t = setup("{row(7)}");
  const res = await t.post("{e.path}/1", 7, {{ amount: 0, note: "a" }});
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({{ error: "zero_amount" }});
}});
''')
    return "".join(out)


def app(domains):
    imports = "".join(f'import {{ {d} }} from "./routes/{d}";\n' for d in domains)
    routes = "".join(f'  app.route("/{d}", {d}(db));\n' for d in domains)
    return f'''import type {{ Database }} from "bun:sqlite";
import {{ Hono }} from "hono";
import {{ HTTPException }} from "hono/http-exception";
{imports}
export function createApp(db: Database) {{
  const app = new Hono();
  app.get("/ping", (c) => c.json({{ ok: true }}));
{routes}  app.notFound((c) => c.json({{ error: "not_found", message: "Not found." }}, 404));
  app.onError((error, c) => {{
    // A body that is not JSON: Hono's validator throws a 400. Answer it in this API's error shape.
    if (error instanceof HTTPException && error.status === 400) return c.json({{ error: "invalid", message: error.message }}, 422);
    console.error(error);
    return c.json({{ error: "internal", message: "Something went wrong on our side." }}, 500);
  }});
  return app;
}}
'''


def generate(out, eps, per):
    domains = scale_gen.by_domain(eps)
    out.write("src/app.ts", app(domains))
    for domain, own in domains.items():
        out.write(f"src/routes/{domain}.ts", router(domain, own))
        out.write(f"test/{domain}.test.ts", tests(domain, own))
        for e in own:
            out.edit(e, f"src/routes/{domain}.ts", f"const {e.name.upper()}_MAX_AMOUNT =")
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
