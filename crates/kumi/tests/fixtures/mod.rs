//! The probe app: one script per kind of Rust a body may contain, all with the same spec, so
//! that the interpreter and the compiled code can be compared on each (`probe/bodies`), and
//! bodies the compiler rejects, each a mistake that is easy to make (`probe/illtyped`,
//! with the reason for each in `why.json`).
//!
//! A construct or method the interpreter learns gets a body here in the same change.
#![allow(dead_code)]
use std::path::{Path, PathBuf};

const SPEC: &str = r#"kind = "action"
route = "POST /p/NAME"
actor = "user"
doc = "Probe: NAME."

[input]
a = "int"
b = { type = "int", min = -5, max = 70 }
s = { type = "text", max = 24 }
t = { type = "text", max = 12, optional = true }

[output]
out = "text"
n = "int"

[errors]
bad = 400

[effects]
write = ["items", "log", "tags"]

[query.items]
sql = "SELECT id, name, qty, note FROM items WHERE owner_id = :owner_id ORDER BY id"
args = { owner_id = "int" }
returns = "many"

[query.count_items]
sql = "SELECT COUNT(*) FROM items WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"

[query.sum_qty]
sql = "SELECT COALESCE(SUM(qty), 0) FROM items WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"

[query.add_item]
sql = "INSERT INTO items (owner_id, name, qty, note) VALUES (:owner_id, :name, :qty, :note)"
args = { owner_id = "int", name = "text", qty = "int", note = "text?" }
returns = "id"

[query.set_qty]
sql = "UPDATE items SET qty = :qty WHERE id = :id"
args = { qty = "int", id = "int" }
returns = "exec"

[query.add_log]
sql = "INSERT INTO log (msg, n) VALUES (:msg, :n)"
args = { msg = "text", n = "int" }
returns = "id"

[query.add_tag]
sql = "INSERT INTO tags (name) VALUES (:name)"
args = { name = "text" }
returns = "id"

[[example]]
name = "runs"
seed = "INSERT INTO users (id, name) VALUES (1, 'u'); INSERT INTO items (owner_id, name, qty, note) VALUES (1, 'widget', 4, NULL), (1, 'bolt', 9, 'steel'), (1, 'washer', 4, 'zinc')"
input = { a = 3, b = 4, s = "ab.cd ab", t = "xy" }
ok = {}

[[example]]
name = "the declared error"
input = { a = 3, b = 4, s = "bad" }
err = "bad"
"#;

const SCHEMA: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE items (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users(id), name TEXT NOT NULL, qty INTEGER NOT NULL CHECK (qty >= 0), note TEXT);
CREATE INDEX items_owner ON items (owner_id);
CREATE TABLE log (id INTEGER PRIMARY KEY, msg TEXT NOT NULL, n INTEGER NOT NULL);
CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
";

const SEED: &str = "INSERT INTO users (id, name) VALUES (1, 'ada'), (2, 'bo'), (3, 'cy');
INSERT INTO items (owner_id, name, qty, note) VALUES (1, 'widget', 4, NULL), (1, 'bolt', 9, 'steel'), (1, 'washer', 4, 'zinc'), (2, 'wire', 30, NULL), (2, 'nut', 2, 'brass'), (3, 'gear', 12, NULL);
";

const TOML: &str = "name = \"probe\"\nschema = \"schema.sql\"\nseed = \"seed.sql\"\n\n[[invariant]]\nname = \"no negative quantities\"\nsql = \"SELECT COUNT(*) FROM items WHERE qty < 0\"\nis = 0\n";

const RUN: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n";
/// Added at the top of every `run`: the declared error needs a way to happen.
const GUARD: &str = "    if input.s == \"bad\" {\n        return Err(Error::Bad);\n    }\n";

/// The bodies the interpreter is expected to refuse ("not run"), by the reason it gives.
/// Every other body must run in both engines with the same results.
pub const REFUSED: &[(&str, &str)] = &[
    // Numbers whose type nothing in the body decides: arithmetic past the range on which every
    // integer type agrees, and anything else whose result depends on the type.
    ("infer_i32", "arithmetic between numbers written without a type"),
    ("untyped_shift", "arithmetic between numbers written without a type"),
    ("vec_untyped", "arithmetic between numbers written without a type"),
    ("untyped_hex", "`!` on a number written without a type"),
    // What a type parameter stands for is not known where a value is made from it alone.
    ("generic_default", "the default of `V`"),
    // A `&mut` that is kept or handed on: the interpreter would change a copy.
    ("mut_kept", "`&mut` to a Vec"),
    ("mut_handed_out", "a function that returns a `&mut`"),
    ("struct_field_mut", "a function that returns a `&mut`"),
    ("by_ref", "`by_ref()` on an iterator in a variable"),
    // A closure that outlives the block it was written in and is not a `move` closure.
    ("closure_escape_plain", "a closure called after the block it was made in has ended"),
    // An order the compiled code does not fix.
    ("hash_order", "iterating a HashMap or HashSet"),
    ("unstable", "the method `sort_unstable_by_key`"),
    // How often the compiled code runs a closure is not fixed either.
    ("sort_cmp_effect", "`sort_by` with a comparator that changes a variable"),
    ("sort_key_effect", "`sort_by_key` with a key that changes a variable"),
    // Outside the list of what it runs.
    ("pretty", "pretty debug `{:#?}`"),
];

fn put(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Write the probe app into `dir` and return its scripts' names. `kind` is `"bodies"`
/// (bodies the compiler accepts, all in the shard `p`: `p/<name>`) or `"illtyped"` (bodies
/// it rejects, each in a shard of its own so that each is rejected alone: `<name>/x`).
pub fn probe_app(dir: &Path, kind: &str) -> Vec<String> {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/probe").join(kind);
    put(dir.join("kumi.toml"), TOML);
    put(dir.join("schema.sql"), SCHEMA);
    put(dir.join("seed.sql"), SEED);
    let mut names: Vec<String> =
        std::fs::read_dir(&from).unwrap().flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".rs").map(str::to_string)).collect();
    names.sort();
    for name in &names {
        let body = std::fs::read_to_string(from.join(format!("{name}.rs"))).unwrap();
        assert_eq!(body.matches(RUN).count(), 1, "{name}: one `run` with the usual signature");
        let script = if kind == "bodies" { dir.join("scripts/p").join(name) } else { dir.join("scripts").join(name).join("x") };
        put(script.join("spec.toml"), &SPEC.replace("NAME", name));
        put(script.join("body.rs"), &body.replace(RUN, &format!("{RUN}{GUARD}")));
    }
    names
}
