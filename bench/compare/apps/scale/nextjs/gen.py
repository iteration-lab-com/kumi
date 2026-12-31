#!/usr/bin/env python3
"""Write the Next.js implementation of the scale app (../SPEC.md): a Route Handler file per endpoint
(the folders of app/ are the router) and a test file per domain.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["app/g*", "test/g*.test.ts", "scale.json"]
BUILD_OUTPUT = ["node_modules", ".next", "next-env.d.ts", "tsconfig.tsbuildinfo", "*.db*"]


def route_file(e):
    return f"app/{e.domain}/{e.name}/[id]/route.ts"


def route(e):
    t, s = e.table, e.name
    marker = " // bench-edit" if e.n == 0 else ""
    return f'''import type {{ NextRequest }} from "next/server";
import {{ invalid, notFound, unauthorized, zeroAmount }} from "@/lib/answers";
import {{ actorOf }} from "@/lib/auth";
import {{ prepared }} from "@/lib/db";
import {{ type Adjustment, type Row, MAX_NOTE, fields, inRange, isText, rowId }} from "@/lib/validate";

const MIN_AMOUNT = {e.min};
const MAX_AMOUNT = {e.max};{marker}

const {s} = prepared((db) => {{
  const row = db.prepare<[number, number], Row>("SELECT id, amount FROM {t} WHERE id = ? AND owner_id = ?");
  const setAmount = db.prepare<[number, number]>("UPDATE {t} SET amount = ? WHERE id = ?");
  const post = db.prepare<[number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('{t}', ?, ?, ?)");
  const entries = db.prepare<[number], number>("SELECT COUNT(*) FROM ledger WHERE source = '{t}' AND ref_id = ?").pluck();
  return db.transaction((id: number, owner: number, input: Adjustment) => {{
    const found = row.get(id, owner);
    if (!found) return null;
    const total = found.amount + input.amount;
    setAmount.run(total, found.id);
    post.run(found.id, input.amount, input.note);
    return {{ id: found.id, total, entries: entries.get(found.id)! }};
  }});
}});

/** POST {e.path}/:id: adjust a row in {t} and post the change to the ledger. */
export async function POST(request: NextRequest, ctx: RouteContext<"{e.path}/[id]">) {{
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const id = rowId((await ctx.params).id);
  if (id === null) return notFound();
  const {{ amount, note }} = await fields(request);
  if (!inRange(amount, MIN_AMOUNT, MAX_AMOUNT)) return invalid(`amount: must be from ${{MIN_AMOUNT}} to ${{MAX_AMOUNT}}`);
  if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${{MAX_NOTE}} characters`);
  if (amount === 0) return zeroAmount();
  const adjusted = {s}().immediate(id, actor, {{ amount, note }});
  return adjusted ? Response.json(adjusted) : notFound();
}}
'''


def tests(domain, eps):
    imports = "".join(f'import {{ POST as {e.name} }} from "@/app/{e.domain}/{e.name}/[id]/route";\n' for e in eps)
    out = [f'import {{ expect, test }} from "vitest";\n{imports}import {{ setup }} from "./helpers";\n']
    for e in eps:
        row = lambda owner: f"INSERT INTO {e.table} (id, owner_id, amount, note) VALUES (1, {owner}, 100, 'x')"
        out.append(f'''
test("{e.name} adds and posts", async () => {{
  const t = setup("{row(7)}");
  const res = await t.post({e.name}, "{e.path}/1", 7, {{ amount: 50, note: "a" }});
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{{"id":1,"total":150,"entries":1}}');
  expect(t.value("SELECT amount FROM {e.table} WHERE id = 1")).toBe(150);
}});

test("{e.name} hides other owners", async () => {{
  const t = setup("{row(8)}");
  const res = await t.post({e.name}, "{e.path}/1", 7, {{ amount: 50, note: "a" }});
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({{ error: "not_found" }});
}});

test("{e.name} rejects a zero change", async () => {{
  const t = setup("{row(7)}");
  const res = await t.post({e.name}, "{e.path}/1", 7, {{ amount: 0, note: "a" }});
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({{ error: "zero_amount" }});
}});
''')
    return "".join(out)


def generate(out, eps, per):
    for domain, own in scale_gen.by_domain(eps).items():
        out.write(f"test/{domain}.test.ts", tests(domain, own))
        for e in own:
            out.write(route_file(e), route(e))
            out.edit(e, route_file(e), "const MAX_AMOUNT =")
    out.manifest(eps, per, tests_per_endpoint=3)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
