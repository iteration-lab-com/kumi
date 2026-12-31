//! The catalogue page for people, `components/README.md`: one row per first-party component
//! with what it adds, the tables it brings, what it reaches and what it expects of an app.
//! The table is made from the components' own files (the manifest, the schema, each spec's
//! `[effects]`), so it cannot say something the component does not: this test makes it again
//! and fails when the page holds another. To write it after a change:
//!
//!   KUMI_WRITE_CATALOGUE=1 cargo test -p kumi --test components_catalogue
use crate::pgkit;
use pgkit::repo;
use std::collections::BTreeSet;
use std::path::Path;

const BEGIN: &str = "<!-- catalogue: made by crates/kumi/tests/components_catalogue.rs from the components' own files; do not edit by hand -->";
const END: &str = "<!-- /catalogue -->";

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The quoted words of a TOML list written on one line: `read = ["a", "b"]`.
fn words(line: &str) -> Vec<String> {
    line.split_once('[').map_or("", |(_, rest)| rest).split('"').skip(1).step_by(2).map(str::to_string).collect()
}

/// A parameter of a templated component, as a reader of the page should see it.
fn shown(table: &str) -> String {
    match table.strip_prefix("__").and_then(|t| t.strip_suffix("__")) {
        Some(parameter) => format!("the {parameter} you name"),
        None => format!("`{table}`"),
    }
}

fn list(items: &BTreeSet<String>) -> String {
    items.iter().cloned().collect::<Vec<_>>().join(", ")
}

/// One row of the table, from one component's folder.
fn row(dir: &Path, name: &str) -> String {
    let manifest: toml::Table = read(&dir.join("component.toml")).parse().unwrap_or_else(|e| panic!("{name}: {e}"));
    let text = |key: &str| manifest.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string();
    let version = manifest.get("version").and_then(|v| v.as_integer()).unwrap_or(0);

    // The tables it brings: what its schema file creates.
    let schema = std::fs::read_to_string(dir.join("schema.sql")).unwrap_or_default();
    let own: BTreeSet<String> = schema
        .lines()
        .filter_map(|l| l.strip_prefix("CREATE TABLE ").or_else(|| l.strip_prefix("CREATE VIRTUAL TABLE ")))
        .filter_map(|rest| rest.split([' ', '(']).next())
        .map(str::to_string)
        .collect();

    // What its scripts declare, read from each spec's `[effects]` (and `[webhook]`).
    let (mut scripts, mut reads, mut writes, mut servers, mut does) = (0, BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut shards: Vec<_> = std::fs::read_dir(dir.join("scripts")).unwrap().flatten().map(|e| e.path()).collect();
    shards.sort();
    for shard in shards {
        let mut folders: Vec<_> = std::fs::read_dir(&shard).unwrap().flatten().map(|e| e.path()).collect();
        folders.sort();
        for script in folders {
            scripts += 1;
            let mut section = String::new();
            for line in read(&script.join("spec.toml")).lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    section = line.to_string();
                    if section == "[webhook]" {
                        does.insert("takes signed webhooks".to_string());
                    }
                    continue;
                }
                if section != "[effects]" {
                    continue;
                }
                let Some((key, value)) = line.split_once(" = ") else { continue };
                match (key, value) {
                    ("read", _) => reads.extend(words(line)),
                    ("write", _) => writes.extend(words(line)),
                    ("mail", "true") => drop(does.insert("sends mail".to_string())),
                    ("session", "true") => drop(does.insert("signs callers in and out".to_string())),
                    ("password", "true") => drop(does.insert("hashes passwords".to_string())),
                    ("files", "true") => drop(does.insert("keeps files".to_string())),
                    ("flags", _) => drop(does.insert("asks feature flags".to_string())),
                    ("jobs", _) => drop(does.insert("queues jobs".to_string())),
                    ("http", _) => {
                        for entry in value.split("host = \"").skip(1) {
                            let host = entry.split('"').next().unwrap_or_default();
                            let secret = entry.split('}').next().and_then(|e| e.split("secret = \"").nth(1)).and_then(|s| s.split('"').next());
                            servers.insert(match (host, secret) {
                                ("*", _) => "any address a user registered (never this machine or a private network)".to_string(),
                                (host, Some(secret)) => format!("`{host}` with `{secret}`"),
                                (host, None) => format!("`{host}`"),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let of_the_app = |tables: &BTreeSet<String>| {
        tables.iter().filter(|t| !own.contains(*t) && !own.contains(&t.replace("__table__", "x"))).map(|t| shown(t)).collect::<BTreeSet<_>>()
    };
    // A templated component's own table is named after the parameter (`__table___search`).
    let own_shown: BTreeSet<String> = own.iter().map(|t| format!("`{}`", t.replace("__table__", "<table>"))).collect();
    let (reads, writes) = (
        of_the_app(&reads.iter().filter(|t| !own.iter().any(|o| o == *t)).cloned().collect()),
        of_the_app(&writes.iter().filter(|t| !own.iter().any(|o| o == *t)).cloned().collect()),
    );
    let mut reach = Vec::new();
    if !reads.is_empty() {
        reach.push(format!("reads {}", list(&reads)));
    }
    if !writes.is_empty() {
        reach.push(format!("writes {}", list(&writes)));
    }
    if !servers.is_empty() {
        reach.push(format!("sends requests to {}", list(&servers)));
    }
    reach.extend(does);
    let reach = if reach.is_empty() { "its own tables only".to_string() } else { reach.join("; ") };

    // What it expects of the app: tables with columns, and what it must be told.
    let mut expects = Vec::new();
    if let Some(tables) = manifest.get("expects").and_then(|v| v.as_table()) {
        for (table, columns) in tables {
            let columns: Vec<&str> = columns.as_table().map(|c| c.keys().map(String::as_str).collect()).unwrap_or_default();
            expects.push(format!("a table `{table}` with {}", columns.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")));
        }
    }
    if let Some(parameters) = manifest.get("parameters").and_then(|v| v.as_table()) {
        expects.push(format!("to be told {}", parameters.keys().map(|p| format!("`--set {p}=`")).collect::<Vec<_>>().join(", ")));
    }
    if let Some(layout) = manifest.get("layout").and_then(|v| v.as_str()) {
        expects.push(format!("a layout `{layout}` (or `--layout`)"));
    }
    let expects = if expects.is_empty() { "nothing".to_string() } else { expects.join("; ") };
    let tables = if own_shown.is_empty() { "none".to_string() } else { list(&own_shown) };
    let cell = |s: String| s.replace('|', "\\|");
    format!(
        "| [`{name}`]({name}/README.md) {version} | {} ({scripts} script{}) | {} | {} | {} |\n",
        cell(text("summary")),
        if scripts == 1 { "" } else { "s" },
        cell(tables),
        cell(reach),
        cell(expects)
    )
}

fn catalogue() -> String {
    let dir = repo().join("components");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("component.toml").exists())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let mut out =
        String::from("| Component, version | What it adds | Tables it brings | What its scripts reach | What it expects of the app |\n|---|---|---|---|---|\n");
    for name in &names {
        out.push_str(&row(&dir.join(name), name));
    }
    out
}

#[test]
fn the_catalogue_page_is_what_the_components_files_say() {
    let path = repo().join("components/README.md");
    let page = read(&path);
    let (before, rest) = page.split_once(BEGIN).unwrap_or_else(|| panic!("components/README.md has no line `{BEGIN}`"));
    let (held, after) = rest.split_once(END).unwrap_or_else(|| panic!("components/README.md has no line `{END}`"));
    let made = format!("\n{}", catalogue());
    if held == made {
        return;
    }
    if std::env::var("KUMI_WRITE_CATALOGUE").is_ok_and(|v| v == "1") {
        std::fs::write(&path, format!("{before}{BEGIN}{made}{END}{after}")).unwrap();
        println!("components/README.md was written again");
        return;
    }
    let differs = held
        .lines()
        .zip(made.lines())
        .find(|(a, b)| a != b)
        .map_or("a row was added or removed".to_string(), |(a, b)| format!("the page has\n  {a}\nand the components say\n  {b}"));
    panic!(
        "components/README.md is not what the components' files say: {differs}\n  fix: KUMI_WRITE_CATALOGUE=1 cargo test -p kumi --test components_catalogue, and commit the page"
    );
}

/// The page lists every component the command carries, once each, and nothing else.
#[test]
fn every_component_is_on_the_page_once() {
    let table = catalogue();
    let (ok, listed) = pgkit::kumi(Path::new("."), &["components", "--json"]);
    assert!(ok, "{listed}");
    let carried: Vec<&str> = listed.split("\"name\":\"").skip(1).filter_map(|rest| rest.split('"').next()).collect();
    assert!(carried.len() >= 17, "{listed}");
    for name in &carried {
        assert_eq!(table.matches(&format!("| [`{name}`]({name}/README.md) ")).count(), 1, "`{name}` is not on the page once");
    }
    assert_eq!(table.lines().count(), carried.len() + 2, "the page has a row for something the command does not carry");
}

/// A component whose script declares nested input (`[types.<Name>]`): `kumi add` shows its
/// reach and adds it, `kumi component status` and an update follow it, and the catalogue's
/// row is right. The type's fields are named after effects on purpose (`mail`, `write`): a
/// field of a type is no effect, for the reach screen and for the generator.
#[test]
fn a_component_that_declares_nested_types_is_added_followed_and_listed() {
    use pgkit::{script, tmp, write};
    let spec = |extra_field: &str| {
        format!(
            r#"kind = "action"
route = "POST /orders"
actor = "user"
doc = "Take an order: its lines and where it goes."

[types.Line]
sku = {{ type = "text", min = 1, max = 20 }}
quantity = {{ type = "int", min = 1, max = 100 }}
mail = "bool"
write = {{ type = "text?", max = 10 }}
{extra_field}
[types.Address]
street = {{ type = "text", min = 1, max = 80 }}
zip = {{ type = "text", min = 1, max = 12 }}

[input]
lines = {{ type = "list:Line", min_items = 1, max_items = 5 }}
ship_to = "Address"

[output]
pieces = "int"

[effects]
write = ["orders"]

[query.insert]
sql = "INSERT INTO orders (user_id, pieces, zip) VALUES (:user_id, :pieces, :zip)"
args = {{ user_id = "int", pieces = "int", zip = "text" }}
returns = "exec"

[[example]]
name = "counts the pieces of every line"
input = {{ lines = [{{ sku = "P-1", quantity = 2, mail = false }}, {{ sku = "P-2", quantity = 3, mail = true, write = "gift" }}], ship_to = {{ street = "Main St 1", zip = "8000" }} }}
ok = {{ pieces = 5 }}
db = [{{ sql = "SELECT pieces || ' ' || zip FROM orders WHERE user_id = 1", is = "5 8000" }}]

[[example]]
name = "a line that breaks a rule is refused with its place"
input = {{ lines = [{{ sku = "P-1", quantity = 0, mail = false }}], ship_to = {{ street = "Main St 1", zip = "8000" }} }}
err = "invalid"
"#
        )
    };
    let body = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let pieces: i64 = input.lines.iter().map(|l| l.quantity).sum();\n    cx.db.insert(cx.actor.id, pieces, &input.ship_to.zip)?;\n    Ok(Output { pieces })\n}\n";
    let component = |name: &str, version: u32, extra_field: &str| {
        let dir = tmp(name).join("orders");
        write(
            &dir,
            "component.toml",
            &format!("name = \"orders\"\nversion = {version}\nsummary = \"Orders with lines.\"\nformat = 1\ndatabases = [\"sqlite\"]\n"),
        );
        write(&dir, "README.md", "# orders\n");
        write(&dir, "schema.sql", "CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, pieces INTEGER NOT NULL, zip TEXT NOT NULL);\n");
        script(&dir, "orders/take", &spec(extra_field), body);
        dir
    };
    let app = tmp("catalogue-nested-app");
    write(&app, "kumi.toml", "name = \"shop\"\n");
    write(&app, "schema.sql", "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);\n");
    write(&app, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    script(
        &app,
        "users/add",
        "kind = \"action\"\nroute = \"POST /users\"\nactor = \"user\"\ndoc = \"Add a user.\"\n\n[input]\nemail = { type = \"text\", min = 1, max = 200 }\n\n[output]\nadded = \"bool\"\n\n[effects]\nwrite = [\"users\"]\n\n[query.insert]\nsql = \"INSERT INTO users (email) VALUES (:email)\"\nargs = { email = \"text\" }\nreturns = \"exec\"\n\n[[example]]\nname = \"adds a user\"\ninput = { email = \"a@example.com\" }\nok = { added = true }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.insert(&input.email)?;\n    Ok(Output { added: true })\n}\n",
    );
    let v1 = component("catalogue-nested-v1", 1, "");

    // The screen: the script, the table it brings, and no reach a type's field names would suggest.
    let (ok, dry) = pgkit::kumi(&app, &["add", "orders", "--from", v1.to_str().unwrap(), "--dry-run"]);
    assert!(ok, "{dry}");
    for said in [
        "orders/take  POST /orders (user)",
        "writes orders",
        "tables it brings: orders",
        "tables of the app it reads: none · writes: none",
        "mail: no · sessions: no",
    ] {
        assert!(dry.contains(said), "missing `{said}` in:\n{dry}");
    }
    // Added: checked and tested with the app in a copy, the nested examples among them.
    let (ok, out) = pgkit::kumi(&app, &["add", "orders", "--from", v1.to_str().unwrap()]);
    assert!(ok && out.contains("kumi add: ok"), "{out}");
    let copied = read(&app.join("scripts/orders/take/spec.toml"));
    assert!(copied.contains("[types.Line]") && copied.contains("ship_to = \"Address\""), "{copied}");
    let (ok, status) = pgkit::kumi(&app, &["component", "status"]);
    assert!(ok && status.contains("files: 2 as copied · 0 changed in the app · 0 removed"), "{status}");
    // A newer version gives the type a field: the update takes it, and the app still passes.
    let v2 = component("catalogue-nested-v2", 2, "colour = { type = \"text?\", max = 20 }\n");
    let (ok, out) = pgkit::kumi(&app, &["component", "update", "orders", "--from", v2.to_str().unwrap()]);
    assert!(ok && out.contains("update: ok"), "{out}");
    assert!(read(&app.join("scripts/orders/take/spec.toml")).contains("colour = { type = \"text?\", max = 20 }"));
    let (ok, out) = pgkit::kumi(&app, &["test"]);
    assert!(ok, "{out}");

    // The catalogue's row for it: one script, its table, nothing reached, nothing a field's name suggests.
    let made = row(&v2, "orders");
    assert_eq!(made, "| [`orders`](orders/README.md) 2 | Orders with lines. (1 script) | `orders` | its own tables only | nothing |\n");
}
