#!/usr/bin/env python3
"""Write the Express implementation of the scale app (../SPEC.md): a router file and a test file per domain.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["src/app.js", "src/routes", "test/g*.test.js", "scale.json"]
BUILD_OUTPUT = ["node_modules", "*.db*"]


def route(e):
    t, s = e.table, e.name
    up = s.upper()
    marker = " // bench-edit" if e.n == 0 else ""
    return f'''
  // POST /{e.domain}/{s}/:id: adjust a row in {t} and post the change to the ledger.
  const {up}_MIN_AMOUNT = {e.min};
  const {up}_MAX_AMOUNT = {e.max};{marker}
  const {s}Row = db.prepare("SELECT id, amount FROM {t} WHERE id = ? AND owner_id = ?");
  const {s}SetAmount = db.prepare("UPDATE {t} SET amount = ? WHERE id = ?");
  const {s}Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('{t}', ?, ?, ?)");
  const {s}Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = '{t}' AND ref_id = ?").pluck();
  const {s} = db.transaction((id, owner, input) => {{
    const row = {s}Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    {s}SetAmount.run(total, row.id);
    {s}Post.run(row.id, input.amount, input.note);
    return {{ id: row.id, total, entries: {s}Entries.get(row.id) }};
  }});
  router.post("/{s}/:id", express.json(), (req, res) => {{
    if (!/^\\d+$/.test(req.params.id)) return notFound(res);
    const {{ amount, note }} = req.body ?? {{}};
    if (!inRange(amount, {up}_MIN_AMOUNT, {up}_MAX_AMOUNT)) return invalid(res, `amount: must be from ${{{up}_MIN_AMOUNT}} to ${{{up}_MAX_AMOUNT}}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${{MAX_NOTE}} characters`);
    if (amount === 0) return res.status(422).json({{ error: "zero_amount", message: "The change must not be zero." }});
    const adjusted = {s}.immediate(Number(req.params.id), req.actor, {{ amount, note }});
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  }});
'''


def router(domain, eps):
    return f'''const express = require("express");
const {{ requireActor }} = require("../auth");
const {{ inRange, isText, invalid, notFound }} = require("../validate");

const MAX_NOTE = {scale_gen.MAX_NOTE};

/** The routes under /{domain}, on the given database. */
function {domain}(db) {{
  const router = express.Router();
  router.use(requireActor);
{"".join(route(e) for e in eps)}
  return router;
}}

module.exports = {domain};
'''


def tests(domain, eps):
    out = ['const assert = require("node:assert/strict");\nconst { test } = require("node:test");\nconst { setup } = require("../support/setup");\n']
    for e in eps:
        row = lambda owner: f"INSERT INTO {e.table} (id, owner_id, amount, note) VALUES (1, {owner}, 100, 'x')"
        out.append(f'''
test("{e.name} adds and posts", async () => {{
  const t = setup("{row(7)}");
  const res = await t.post("{e.path}/1", 7, {{ amount: 50, note: "a" }});
  assert.equal(res.status, 200);
  assert.equal(res.text, '{{"id":1,"total":150,"entries":1}}');
  assert.equal(t.value("SELECT amount FROM {e.table} WHERE id = 1"), 150);
}});

test("{e.name} hides other owners", async () => {{
  const t = setup("{row(8)}");
  const res = await t.post("{e.path}/1", 7, {{ amount: 50, note: "a" }});
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
}});

test("{e.name} rejects a zero change", async () => {{
  const t = setup("{row(7)}");
  const res = await t.post("{e.path}/1", 7, {{ amount: 0, note: "a" }});
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
}});
''')
    return "".join(out)


def app(domains):
    imports = "".join(f'const {d} = require("./routes/{d}");\n' for d in domains)
    routes = "".join(f'  app.use("/{d}", {d}(db));\n' for d in domains)
    return f'''const express = require("express");
{imports}
function createApp(db) {{
  const app = express();
  app.disable("x-powered-by");

  app.get("/ping", (req, res) => res.json({{ ok: true }}));
{routes}
  app.use((req, res) => res.status(404).json({{ error: "not_found", message: "Not found." }}));
  // eslint-disable-next-line no-unused-vars -- Express knows an error handler by its four arguments
  app.use((err, req, res, next) => {{
    // A body that express.json() could not parse.
    if (err.type === "entity.parse.failed") return res.status(422).json({{ error: "invalid", message: "the body must be JSON" }});
    console.error(err);
    res.status(500).json({{ error: "internal", message: "Something went wrong on our side." }});
  }});
  return app;
}}

module.exports = {{ createApp }};
'''


def generate(out, eps, per):
    domains = scale_gen.by_domain(eps)
    out.write("src/app.js", app(domains))
    for domain, own in domains.items():
        out.write(f"src/routes/{domain}.js", router(domain, own))
        out.write(f"test/{domain}.test.js", tests(domain, own))
        for e in own:
            out.edit(e, f"src/routes/{domain}.js", f"const {e.name.upper()}_MAX_AMOUNT =")
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
