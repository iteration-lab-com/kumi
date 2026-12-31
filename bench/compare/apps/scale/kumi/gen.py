#!/usr/bin/env python3
"""Write the Kumi implementation of the scale app (../SPEC.md): one script per endpoint, one shard per domain.

    python3 gen.py <out dir> [endpoints=300] [per_domain=25]

The scripts are the ones bench/gen_scale.py writes, with the limits of SPEC.md and a health shard for `GET /ping`.
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import scale_gen  # noqa: E402

BODY = """pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.amount == 0 {
        return Err(Error::ZeroAmount);
    }
    let Some(row) = cx.db.row(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let total = row.amount.saturating_add(input.amount);
    cx.db.set_amount(total, row.id)?;
    cx.db.post(row.id, input.amount, &input.note)?;
    let entries = cx.db.entries(row.id)?;
    Ok(Output { id: row.id, total, entries })
}
"""


# What this generator writes, and what building, checking and testing leave behind: patterns relative to the app's folder.
GENERATED = ["scripts/g*", "scale.json"]
BUILD_OUTPUT = [".kumi", ".cache", "*.db*"]


def spec(e):
    t = e.table
    marker = " # bench-edit" if e.n == 0 else ""
    return f'''kind = "action"
route = "POST {e.path}/:id"
actor = "user"
doc = "Adjust a row in {t} and post the change to the ledger."

[input]
id = {{ type = "int", min = 1 }}
amount = {{ type = "int", min = {e.min}, max = {e.max} }}{marker}
note = {{ type = "text", max = {scale_gen.MAX_NOTE} }}

[output]
id = "int"
total = "int"
entries = "int"

[errors]
not_found = 404
zero_amount = 422

[effects]
write = ["{t}", "ledger"]

[query.row]
sql = "SELECT id, amount FROM {t} WHERE id = :id AND owner_id = :owner_id"
args = {{ id = "int", owner_id = "int" }}
returns = "one?"

[query.set_amount]
sql = "UPDATE {t} SET amount = :amount WHERE id = :id"
args = {{ amount = "int", id = "int" }}
returns = "exec"

[query.post]
sql = "INSERT INTO ledger (source, ref_id, amount, note) VALUES ('{t}', :ref_id, :amount, :note)"
args = {{ ref_id = "int", amount = "int", note = "text" }}
returns = "id"

[query.entries]
sql = "SELECT COUNT(*) FROM ledger WHERE source = '{t}' AND ref_id = :ref_id"
args = {{ ref_id = "int" }}
returns = "scalar:int"

[[example]]
name = "adds and posts"
seed = "INSERT INTO {t} (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')"
actor = {{ id = 7 }}
input = {{ id = 1, amount = 50, note = "a" }}
ok = {{ id = 1, total = 150, entries = 1 }}

[[example]]
name = "hides other owners"
seed = "INSERT INTO {t} (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')"
actor = {{ id = 7 }}
input = {{ id = 1, amount = 50, note = "a" }}
err = "not_found"

[[example]]
name = "rejects a zero change"
seed = "INSERT INTO {t} (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')"
actor = {{ id = 7 }}
input = {{ id = 1, amount = 0, note = "a" }}
err = "zero_amount"
'''


def generate(out, eps, per):
    for e in eps:
        folder = f"scripts/{e.domain}/{e.name}"
        out.write(f"{folder}/spec.toml", spec(e))
        out.write(f"{folder}/body.rs", BODY)
        out.edit(e, f"{folder}/spec.toml", 'amount = { type = "int"')
    out.manifest(eps, per, tests_per_endpoint=4)


if __name__ == "__main__":
    scale_gen.main(generate, HERE, GENERATED, BUILD_OUTPUT)
