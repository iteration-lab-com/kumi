#!/usr/bin/env python3
"""Generate a synthetic Kumi app for timing the toolchain: SHARDS x PER scripts, each a small
transaction script with four queries, three examples and the generated property test.

usage: gen_scale.py <out dir> [shards=12] [per_shard=25]
"""
import os, sys

out = sys.argv[1]
shards = int(sys.argv[2]) if len(sys.argv) > 2 else 12
per = int(sys.argv[3]) if len(sys.argv) > 3 else 25
TABLES = ["invoices", "contracts", "customers", "products", "orders", "payments", "refunds", "subscriptions", "plans", "credits"]

def w(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)

schema = "".join(
    f"CREATE TABLE {t} (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL);\n" for t in TABLES
) + "CREATE TABLE ledger (id INTEGER PRIMARY KEY, source TEXT NOT NULL, ref_id INTEGER NOT NULL, amount INTEGER NOT NULL, note TEXT NOT NULL);\nCREATE INDEX ledger_ref ON ledger (source, ref_id);\n"
seed = "".join(f"INSERT INTO {t} (id, owner_id, amount, note) VALUES (1, 1, 100, 'x'), (2, 2, 100, 'y'), (3, 3, 100, 'z');\n" for t in TABLES)
w(f"{out}/schema.sql", schema)
w(f"{out}/seed.sql", seed)
w(f"{out}/kumi.toml", 'name = "scale"\nschema = "schema.sql"\nseed = "seed.sql"\n\n[[invariant]]\nname = "ledger entries are never zero"\nsql = "SELECT COUNT(*) FROM ledger WHERE amount = 0"\nis = 0\n')

n = 0
for s in range(shards):
    for k in range(per):
        t = TABLES[n % len(TABLES)]
        d = f"{out}/scripts/g{s:02d}/s{n:03d}"
        w(f"{d}/spec.toml", f'''kind = "action"
route = "POST /g{s:02d}/s{n:03d}/:id"
actor = "user"
doc = "Adjust a row in {t} and post the change to the ledger."

[input]
id = {{ type = "int", min = 1 }}
amount = {{ type = "int", min = -{1000 + n}, max = {100000 + n} }}
note = {{ type = "text", max = 200 }}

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
ok = {{ total = 150, entries = 1 }}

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
''')
        w(f"{d}/body.rs", '''pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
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
''')
        n += 1
print(f"{n} scripts in {shards} shards")
