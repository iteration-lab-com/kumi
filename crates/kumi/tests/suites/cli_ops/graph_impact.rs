//! `kumi graph`, `kumi impact` and `kumi test --affected`: what the app is made of, what a
//! change to one thing reaches, and that a run narrowed to what changed leaves out no script
//! whose tests that change can break. Small apps in temporary folders, each a real git
//! repository where the command asks git; and the example app.
use crate::tmpkit;
use kumi_rt::json::{self, Json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn kumi(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

/// Run a command that must succeed, and return what it printed.
fn ok(dir: &Path, args: &[&str]) -> String {
    let (code, out, err) = kumi(dir, args);
    assert_eq!(code, 0, "kumi {args:?}\n{out}{err}");
    out
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn write(dir: &Path, path: &str, text: &str) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn edit(dir: &Path, path: &str, from: &str, to: &str) {
    let text = std::fs::read_to_string(dir.join(path)).unwrap();
    assert!(text.contains(from), "{path} does not hold {from:?}");
    std::fs::write(dir.join(path), text.replacen(from, to, 1)).unwrap();
}

const TOML: &str = r#"name = "shop"
seed = "seed.sql"

[fixtures]
ada = "INSERT INTO users (id, name, role) VALUES (7, 'Ada', 'user')"

[[invariant]]
name = "an order costs something"
sql = "SELECT COUNT(*) FROM orders WHERE total < 1"
is = 0
"#;

const SCHEMA: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, role TEXT NOT NULL DEFAULT 'user');
CREATE TABLE orders (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id), total INTEGER NOT NULL, note TEXT NOT NULL DEFAULT '');
CREATE TABLE audit (id INTEGER PRIMARY KEY, what TEXT NOT NULL);
";

/// An app with one of everything the graph knows, in a git repository with one commit:
/// `orders/create` (writes, uses `pricing`, queues a job), `orders/list` (a live page with a
/// layout and a partial), `orders/quote` (uses `pricing` only), `audit/note` (a job),
/// `audit/all` (admins only) and `site/ping` (touches nothing).
fn shop(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-graph-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write(&dir, ".gitignore", ".kumi/\n");
    write(&dir, "kumi.toml", TOML);
    write(&dir, "schema.sql", SCHEMA);
    // The callers a property test makes up.
    write(&dir, "seed.sql", "INSERT INTO users (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd');\n");
    write(&dir, "types.toml", "[Line]\nsku = { type = \"text\", max = 20 }\nqty = { type = \"int\", min = 1, max = 9 }\n");
    write(&dir, "helpers/round.rs", "pub fn up(n: i64) -> i64 { n.max(1) }\n");
    write(&dir, "helpers/pricing.rs", "pub fn total(qty: i64) -> i64 { helpers::round::up(qty.saturating_mul(5)) }\n");
    write(&dir, "helpers/words.rs", "pub fn shout(s: &str) -> String { s.to_uppercase() }\n");
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    write(&dir, "partials/row.html", "<li>{{ row.total }}</li>\n");
    write(
        &dir,
        "scripts/orders/create/spec.toml",
        r#"kind = "action"
route = "POST /orders"
actor = "user"
doc = "Place an order."
[input]
line = "Line"
[output]
id = "int"
[effects]
write = ["orders"]
jobs = ["audit/note"]
[query.insert]
sql = "INSERT INTO orders (owner_id, total) VALUES (:owner_id, :total)"
args = { owner_id = "int", total = "int" }
returns = "id"
[[example]]
name = "places an order"
fixtures = ["ada"]
actor = { id = 7 }
input = { line = { sku = "a", qty = 2 } }
ok = { id = 1 }
db = [{ sql = "SELECT total FROM orders", is = 10 }]
jobs = 1
"#,
    );
    write(
        &dir,
        "scripts/orders/create/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, helpers::pricing::total(input.line.qty))?;\n    cx.jobs.audit_note(0, \"an order\");\n    Ok(Output { id })\n}\n",
    );
    write(
        &dir,
        "scripts/orders/list/spec.toml",
        r#"kind = "page"
route = "GET /orders"
actor = "user"
doc = "Your orders."
title = "Orders"
layout = "main"
watch = ["orders.owner_id = actor.id"]
[input]
[output]
orders = "rows:mine"
[effects]
read = ["orders"]
[query.mine]
sql = "SELECT id, total FROM orders WHERE owner_id = :owner_id ORDER BY id"
args = { owner_id = "int" }
returns = "many"
allow_scan = true
[[example]]
name = "shows an order"
fixtures = ["ada"]
seed = "INSERT INTO orders (id, owner_id, total) VALUES (1, 7, 5)"
actor = { id = 7 }
input = {}
ok = { orders = 1 }
html_contains = ["<li>5</li>"]
"#,
    );
    write(&dir, "scripts/orders/list/view.html", "<ul>{% for o in orders %}{% include \"row.html\" with o %}{% end %}</ul>\n");
    write(
        &dir,
        "scripts/orders/list/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { orders: cx.db.mine(cx.actor.id)? })\n}\n",
    );
    write(
        &dir,
        "scripts/orders/quote/spec.toml",
        "kind = \"action\"\nroute = \"POST /quote\"\nactor = \"public\"\ndoc = \"What an order would cost.\"\n[input]\nqty = { type = \"int\", min = 1, max = 9 }\n[output]\ntotal = \"int\"\n[[example]]\nname = \"two\"\ninput = { qty = 2 }\nok = { total = 10 }\n",
    );
    write(
        &dir,
        "scripts/orders/quote/body.rs",
        "use helpers::pricing::total;\npub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { total: total(input.qty) })\n}\n",
    );
    write(
        &dir,
        "scripts/audit/note/spec.toml",
        "kind = \"job\"\ndoc = \"Write a line of the audit log.\"\n[input]\nwhat = { type = \"text\", max = 200 }\n[output]\nid = \"int\"\n[effects]\nwrite = [\"audit\"]\n[query.insert]\nsql = \"INSERT INTO audit (what) VALUES (:what)\"\nargs = { what = \"text\" }\nreturns = \"id\"\n[[example]]\nname = \"writes it\"\ninput = { what = \"x\" }\nok = { id = 1 }\ndb = [{ sql = \"SELECT COUNT(*) FROM audit\", is = 1 }]\n",
    );
    write(
        &dir,
        "scripts/audit/note/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(&input.what)? })\n}\n",
    );
    write(
        &dir,
        "scripts/audit/all/spec.toml",
        "kind = \"page\"\nformat = \"json\"\nroute = \"GET /audit\"\nactor = \"role:admin\"\ndoc = \"How many lines the audit log has.\"\n[input]\n[output]\nlines = \"int\"\n[effects]\nread = [\"audit\"]\n[query.count]\nsql = \"SELECT COUNT(*) FROM audit\"\nreturns = \"scalar:int\"\nallow_scan = true\n[[example]]\nname = \"none yet\"\nactor = { id = 1, role = \"admin\" }\ninput = {}\nok = { lines = 0 }\n",
    );
    write(
        &dir,
        "scripts/audit/all/body.rs",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { lines: cx.db.count()? })\n}\n",
    );
    write(
        &dir,
        "scripts/site/ping/spec.toml",
        "kind = \"page\"\nformat = \"json\"\nroute = \"GET /ping\"\nactor = \"public\"\ndoc = \"Answers.\"\n[input]\n[output]\nword = \"text\"\n[[example]]\nname = \"answers\"\ninput = {}\nok = { word = \"PONG\" }\n",
    );
    write(
        &dir,
        "scripts/site/ping/body.rs",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { word: \"PONG\".into() })\n}\n",
    );
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "base"]);
    dir
}

fn parse(text: &str) -> Json {
    json::parse(text.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

fn list<'a>(j: &'a Json, key: &str) -> &'a [Json] {
    match j.get(key) {
        Some(Json::Arr(items)) => items,
        other => panic!("`{key}` is no list: {other:?} in {}", j.to_text()),
    }
}

fn word<'a>(j: &'a Json, key: &str) -> &'a str {
    j.get(key).and_then(Json::as_str).unwrap_or_else(|| panic!("no `{key}` in {}", j.to_text()))
}

fn words(j: &Json, key: &str) -> Vec<String> {
    list(j, key).iter().map(|x| x.as_str().unwrap_or_else(|| word(x, "name")).to_string()).collect()
}

/// The edges of a graph as `from kind to`.
fn edges(g: &Json) -> Vec<String> {
    list(g, "edges").iter().map(|e| format!("{} {} {}", word(e, "from"), word(e, "kind"), word(e, "to"))).collect()
}

/// A graph that holds together: every edge ends at a node, the counts are those of the lists,
/// and nothing is left over.
fn whole(g: &Json) {
    let ids: Vec<&str> = list(g, "nodes").iter().map(|n| word(n, "id")).collect();
    let mut once = ids.clone();
    once.sort_unstable();
    once.dedup();
    assert_eq!(once.len(), ids.len(), "a node is there twice: {ids:?}");
    for e in list(g, "edges") {
        assert!(ids.contains(&word(e, "from")) && ids.contains(&word(e, "to")), "an edge without its node: {}", e.to_text());
    }
    let stats = g.get("stats").expect("stats");
    let int = |k: &str| stats.get(k).and_then(Json::as_int);
    assert_eq!(int("nodes"), Some(ids.len() as i64));
    assert_eq!(int("edges"), Some(list(g, "edges").len() as i64));
    assert_eq!(int("unresolved_refs"), Some(0), "{}", stats.to_text());
    assert!(stats.to_text().contains("\"verified_pct\":100"), "{}", stats.to_text());
}

#[test]
fn the_graph_of_the_example_app_is_whole_and_the_same_every_time() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing");
    let text = ok(&dir, &["graph", "--json"]);
    assert_eq!(text, ok(&dir, &["graph", "--json"]));
    let g = parse(&text);
    whole(&g);
    // A script, a page or a job for every folder, and a table for every one of the schema.
    let mut scripts = 0;
    for shard in std::fs::read_dir(dir.join("scripts")).unwrap().flatten() {
        for script in std::fs::read_dir(shard.path()).unwrap().flatten() {
            let id = format!("{}/{}", shard.file_name().to_string_lossy(), script.file_name().to_string_lossy());
            let of = list(&g, "nodes").iter().filter(|n| ["script", "live", "job"].iter().any(|k| word(n, "id") == format!("{k}:{id}"))).count();
            assert_eq!(of, 1, "{id}");
            scripts += 1;
        }
    }
    assert!(scripts > 20);
    let schema = std::fs::read_to_string(dir.join("schema.sql")).unwrap();
    assert_eq!(list(&g, "nodes").iter().filter(|n| word(n, "kind") == "table").count(), schema.matches("CREATE TABLE").count());
    let e = edges(&g);
    for expected in [
        "script:invoices/send writes table:invoices",
        "script:invoices/send enqueues job:billing/deliver_invoice",
        "live:invoices/show watches table:payments",
        "live:invoices/show uses_layout layout:main",
        "live:admin/overview requires_role role:admin",
        "invariant:drafts_have_no_payments checks_table table:payments",
        "table:lines references table:invoices",
    ] {
        let page = expected.replacen("live:admin", "script:admin", 1);
        assert!(e.iter().any(|x| x == expected || *x == page), "{expected} is not in\n{}", e.join("\n"));
    }
    // The summary is for a person: short, and with the same counts.
    let said = ok(&dir, &["graph"]);
    let head = format!("{} nodes, {} edges · 100.0% verified", list(&g, "nodes").len(), e.len());
    assert!(said.contains(&head) && said.len() < 6_000, "{said}");
}

#[test]
fn the_graph_knows_every_kind_of_thing() {
    let dir = shop("kinds");
    let g = parse(&ok(&dir, &["graph", "--json"]));
    whole(&g);
    let e = edges(&g);
    for expected in [
        "script:orders/create writes table:orders",
        "script:orders/create uses_helper helper:pricing",
        "script:orders/create uses_type type:Line",
        "script:orders/create enqueues job:audit/note",
        "helper:pricing uses_helper helper:round",
        "live:orders/list reads table:orders",
        "live:orders/list watches table:orders",
        "live:orders/list uses_partial partial:row",
        "live:orders/list uses_layout layout:main",
        "script:audit/all requires_role role:admin",
        "invariant:an_order_costs_something checks_table table:orders",
        "table:orders references table:users",
    ] {
        assert!(e.iter().any(|x| x == expected), "{expected} is not in\n{}", e.join("\n"));
    }
    // Who may call a script, and where it is.
    let create = list(&g, "nodes").iter().find(|n| word(n, "id") == "script:orders/create").expect("the script's node");
    assert_eq!(["method", "route", "actor"].map(|k| word(create, k)), ["POST", "/orders", "user"]);
    // Kumi's own tables are in it when the app's SQL names one, wherever that is.
    assert!(list(&g, "nodes").iter().all(|n| n.get("system").is_none()), "{g:?}");
    let config = std::fs::read_to_string(dir.join("kumi.toml")).unwrap();
    write(
        &dir,
        "kumi.toml",
        &format!("{config}\n[[invariant]]\nname = \"no job is lost\"\nsql = \"SELECT COUNT(*) FROM kumi_jobs WHERE attempts > 1000\"\nis = 0\n"),
    );
    let g = parse(&ok(&dir, &["graph", "--json"]));
    whole(&g);
    assert!(edges(&g).iter().any(|x| x == "invariant:no_job_is_lost checks_table table:kumi_jobs"), "{}", edges(&g).join("\n"));
    assert!(list(&g, "nodes").iter().any(|n| word(n, "id") == "table:kumi_jobs" && n.get("system").is_some()));
    write(&dir, "kumi.toml", &config);
    // A script whose checks fail is named, and nothing of it counts as verified.
    edit(&dir, "scripts/audit/note/spec.toml", "INTO audit (what)", "INTO audits (what)");
    let (code, out, err) = kumi(&dir, &["graph"]);
    assert!(code == 0 && !out.contains("100.0% verified") && out.contains("audit/note") && out.contains("kumi check"), "{code}\n{out}{err}");
    let g = parse(&ok(&dir, &["graph", "--json"]));
    assert_eq!(words(&g, "unverified"), ["audit/note"]);
    // What stops the whole app is said as every other command says it.
    write(&dir, "schema.sql", "CREATE TABLE users (;\n");
    let (code, out, err) = kumi(&dir, &["graph", "--json"]);
    assert!(code == 1 && out.contains("schema.sql") && !out.contains("\"nodes\""), "{code}\n{out}{err}");
}

#[test]
fn impact_names_everything_a_change_reaches_in_under_two_kilobytes() {
    let dir = shop("impact");
    // The target, what the answer must hold, what it must not hold.
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "table:orders",
            &[
                "orders/list [mine]",
                "orders/create [insert]",
                "live pages (1): orders/list",
                "an order costs something",
                "schema.sql",
                "kumi test orders/create orders/list",
            ],
            &["orders/quote", "site/ping"],
        ),
        ("column:orders.total", &["orders/list", "orders/create", "an order costs something"], &["orders/quote", "site/ping"]),
        ("orders.note", &["column:orders.note"], &["read by", "set by", "site/ping"]),
        ("helper:pricing", &["orders/{create, quote}", "helpers/pricing.rs", "kumi test orders/create orders/quote"], &["orders/list", "site/ping"]),
        ("helpers/round.rs", &["helper:round", "pricing", "orders/create", "orders/quote"], &["orders/list", "site/ping"]),
        ("partial:row", &["orders/list", "partials/row.html"], &["orders/create", "site/ping"]),
        ("partials/row.html", &["partial:row", "orders/list"], &["orders/create"]),
        ("layout:main", &["orders/list", "layouts/main.html"], &["orders/create", "site/ping"]),
        ("type:Line", &["orders/create", "types.toml"], &["orders/quote", "site/ping"]),
        ("role:admin", &["audit/all", "kumi test audit/all"], &["orders/", "site/ping"]),
        ("job:audit/note", &["orders/create", "audit/note"], &["orders/quote", "site/ping"]),
        ("script:orders/create", &["POST /orders", "pricing", "audit/note", "Line", "orders"], &["site/ping"]),
        ("scripts/orders/create/body.rs", &["script:orders/create"], &["site/ping"]),
        // A bare name that fits one thing.
        ("pricing", &["helper:pricing"], &[]),
        ("ping", &["script:site/ping", "kumi test site"], &["orders"]),
        ("users", &["table:users", "referenced by (1): orders"], &["site/ping"]),
    ];
    for (target, holds, lacks) in cases {
        let said = ok(&dir, &["impact", target]);
        assert!(said.len() < 2_048, "{target}: {} bytes", said.len());
        for h in *holds {
            assert!(said.contains(h), "{target} does not say {h:?}:\n{said}");
        }
        for l in *lacks {
            assert!(!said.contains(l), "{target} says {l:?}:\n{said}");
        }
        // The same as JSON, with the names in full.
        let j = parse(&ok(&dir, &["impact", target, "--json"]));
        assert!(said.starts_with(word(&j, "target")), "{said}\n{}", j.to_text());
        for file in words(&j, "files") {
            assert!(dir.join(&file).is_file(), "{target}: {file} is not there");
        }
    }
    // A column that becomes stricter stops rows that never named it: what is tested is what a
    // changed table selects.
    let tests = |target: &str| words(&parse(&ok(&dir, &["impact", target, "--json"])), "tests");
    assert_eq!(tests("column:orders.note"), tests("table:orders"));
    // The command it ends with runs exactly the scripts it names.
    let j = parse(&ok(&dir, &["impact", "helper:round", "--json"]));
    assert_eq!(words(&j, "tests"), ["orders/create", "orders/quote"]);
    assert_eq!(word(&j, "test"), "kumi test orders/create orders/quote");

    // A name that fits several things, one that fits none, and no name.
    write(&dir, "helpers/orders.rs", "pub fn one() -> i64 { 1 }\n");
    let (code, out, err) = kumi(&dir, &["impact", "orders"]);
    assert!(code == 1 && out.is_empty() && err.contains("helper:orders") && err.contains("table:orders") && err.contains("fix:"), "{code}: {out}{err}");
    let (code, _, err) = kumi(&dir, &["impact", "table:ordres"]);
    assert!(code == 1 && err.contains("did you mean `table:orders`"), "{err}");
    let (code, _, err) = kumi(&dir, &["impact", "column:orders.totl"]);
    assert!(code == 1 && err.contains("total"), "{err}");
    let (code, _, err) = kumi(&dir, &["impact", "nothing_like_it"]);
    assert!(code == 1 && err.contains("fix:"), "{err}");
    let (code, _, err) = kumi(&dir, &["impact"]);
    assert!(code == 2 && err.contains("fix:"), "{err}");
}

#[test]
fn impact_stays_short_in_an_app_of_two_hundred_scripts() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-graph-{}-many", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"many\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\nCREATE TABLE marks (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n",
    );
    for i in 0..200 {
        // Every shard uses both tables, so that no shard can stand for its scripts.
        let table = if i % 2 == 0 { "notes" } else { "marks" };
        let id = format!("part_{}/a_rather_long_name_for_a_script_{i}", i / 10);
        write(
            &dir,
            &format!("scripts/{id}/spec.toml"),
            &format!(
                "kind = \"action\"\nroute = \"POST /n/{i}\"\nactor = \"public\"\ndoc = \"Add.\"\n[input]\nbody = {{ type = \"text\", max = 9 }}\n[output]\nid = \"int\"\n[effects]\nwrite = [\"{table}\"]\n[query.insert]\nsql = \"INSERT INTO {table} (body) VALUES (:body)\"\nargs = {{ body = \"text\" }}\nreturns = \"id\"\n[[example]]\nname = \"adds\"\ninput = {{ body = \"x\" }}\nok = {{ id = 1 }}\n"
            ),
        );
        write(
            &dir,
            &format!("scripts/{id}/body.rs"),
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(&input.body)? })\n}\n",
        );
    }
    let said = ok(&dir, &["impact", "table:notes"]);
    // Everything is counted, and what is left out is said to be.
    assert!(said.len() < 2_048 && said.contains("written by (100)") && said.contains("--json"), "{} bytes\n{said}", said.len());
    let j = parse(&ok(&dir, &["impact", "table:notes", "--json"]));
    assert_eq!((list(&j, "writes").len(), list(&j, "tests").len()), (100, 100));
    whole(&parse(&ok(&dir, &["graph", "--json"])));
}

/// What `kumi test --affected` would run, as the dry run says it, with the reasons.
fn selected(dir: &Path, base: &[&str]) -> (Vec<String>, String) {
    let said = ok(dir, &[&["check", "--affected"], base, &["--no-compile", "--json"]].concat());
    let line = said.lines().find(|l| l.contains("\"event\":\"affected\"")).unwrap_or_else(|| panic!("no selection in {said}"));
    let j = parse(line);
    let of = words(&j, "selected");
    assert_eq!(j.get("scripts").and_then(Json::as_int), Some(of.iter().filter(|s| !s.starts_with("helpers/")).count() as i64), "{line}");
    (of, line.to_string())
}

const ALL: &[&str] = &["audit/all", "audit/note", "orders/create", "orders/list", "orders/quote", "site/ping"];

#[test]
fn a_change_selects_the_scripts_it_reaches_and_no_others() {
    let dir = shop("select");
    let tables: Vec<&str> = SCHEMA.lines().collect();
    let (two, swapped) = (format!("{}\n{}", tables[1], tables[2]), format!("{}\n{}", tables[2], tables[1]));
    // The file, what is replaced in it (nothing: the text is added at the end), the scripts,
    // and a word of the reason.
    let cases: &[(&str, &str, &str, &[&str], &str)] = &[
        ("scripts/site/ping/body.rs", "", "// x\n", &["site/ping"], "scripts/site/ping"),
        ("scripts/orders/list/view.html", "<ul>", "<ul class=\"x\">", &["orders/list"], "scripts/orders/list"),
        // Whoever queues a job is written from the job's input.
        ("scripts/audit/note/spec.toml", "max = 200", "max = 100", &["audit/note", "orders/create"], "scripts/audit/note"),
        ("scripts/audit/note/body.rs", "", "// x\n", &["audit/note"], "scripts/audit/note"),
        ("helpers/pricing.rs", "(5)", "(6)", &["orders/create", "orders/quote"], "helper:pricing"),
        ("helpers/round.rs", "max(1)", "max(2)", &["orders/create", "orders/quote"], "helper:round"),
        // No script uses it: `kumi check` needs one to compile it with.
        ("helpers/words.rs", "", "// x\n", &["audit/all"], "helpers no script uses"),
        ("partials/row.html", "<li>", "<li class=\"x\">", &["orders/list"], "partial:row"),
        ("layouts/main.html", "<main>", "<main id=\"m\">", &["orders/list"], "layout:main"),
        ("types.toml", "max = 20", "max = 30", &["orders/create"], "type:Line"),
        ("schema/extra.sql", "", "CREATE INDEX by_note ON orders(note);", &["orders/create", "orders/list"], "table:orders"),
        ("schema/extra.sql", "", "-- only comments", &[], "schema/extra.sql"),
        ("schema.sql", "", "-- a comment\n", &[], "schema.sql"),
        ("schema.sql", "what TEXT NOT NULL", "what TEXT NOT NULL, at INTEGER", &["audit/all", "audit/note"], "table:audit"),
        ("schema.sql", "note TEXT NOT NULL", "remark TEXT NOT NULL", &["orders/create", "orders/list"], "table:orders"),
        ("schema.sql", "", "PRAGMA user_version = 3;\n", ALL, "schema.sql"),
        ("schema.sql", &two, &swapped, ALL, "another order"),
        ("kumi.toml", "'Ada', 'user'", "'Ada L', 'user'", &["orders/create", "orders/list"], "fixture:ada"),
        ("kumi.toml", "total < 1", "total < 2", &["orders/create", "orders/list"], "invariant"),
        ("kumi.toml", "name = \"shop\"", "name = \"store\"", ALL, "kumi.toml"),
        ("seed.sql", "", "-- a comment\n", &[], "seed.sql"),
        ("seed.sql", "'d'", "'e'", &["orders/create", "orders/list"], "seed.sql rows of table:users"),
        // Property tests draw their ids from the seed's.
        ("seed.sql", "(4, 'd')", "(4, 'd'), (5, 'e')", ALL, "seed.sql"),
        // New files count, whether git was told of them or not.
        ("README.md", "", "# Shop\n", &[], "README.md"),
        ("layouts/error.html", "", "<!doctype html><p>{{ message }}</p>\n", ALL, "layout:error"),
        ("rust-toolchain.toml", "", "[toolchain]\n", ALL, "rust-toolchain.toml"),
    ];
    assert_eq!(selected(&dir, &[]).0, [""; 0]);
    for (path, from, to, scripts, reason) in cases {
        if from.is_empty() {
            let old = std::fs::read_to_string(dir.join(path)).unwrap_or_default();
            write(&dir, path, &format!("{old}{to}"));
        } else {
            edit(&dir, path, from, to);
        }
        let (of, why) = selected(&dir, &[]);
        assert_eq!(of, *scripts, "{path}: {from:?} -> {to:?}\n{why}");
        assert!(why.contains(reason), "{path}: no {reason:?} in {why}");
        git(&dir, &["checkout", "-q", "."]);
        git(&dir, &["clean", "-fdq"]);
    }

    // A file git was told to ignore, or not to look at, is part of the app all the same.
    write(&dir, ".git/info/exclude", "helpers/words.rs\nscripts/site/extra/\n");
    write(&dir, "scripts/site/extra/spec.toml", &std::fs::read_to_string(dir.join("scripts/site/ping/spec.toml")).unwrap().replace("/ping", "/extra"));
    write(&dir, "scripts/site/extra/body.rs", &std::fs::read_to_string(dir.join("scripts/site/ping/body.rs")).unwrap());
    git(&dir, &["update-index", "--assume-unchanged", "helpers/round.rs"]);
    edit(&dir, "helpers/round.rs", "max(1)", "max(3)");
    assert_eq!(selected(&dir, &[]).0, ["orders/create", "orders/quote", "site/extra"]);
    git(&dir, &["update-index", "--no-assume-unchanged", "helpers/round.rs"]);
    git(&dir, &["checkout", "-q", "."]);
    std::fs::remove_dir_all(dir.join("scripts/site/extra")).unwrap();

    // Two changes, committed on a branch: against the last commit nothing, against `main`
    // both, and nothing of what was put on `main` since.
    git(&dir, &["checkout", "-q", "-b", "work"]);
    edit(&dir, "helpers/pricing.rs", "(5)", "(6)");
    git(&dir, &["commit", "-qam", "price"]);
    edit(&dir, "scripts/site/ping/body.rs", "pub fn", "/* x */ pub fn");
    git(&dir, &["commit", "-qam", "ping"]);
    git(&dir, &["checkout", "-q", "main"]);
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title>{{ content }}\n");
    git(&dir, &["commit", "-qam", "layout"]);
    git(&dir, &["checkout", "-q", "work"]);
    assert_eq!(selected(&dir, &[]).0, [""; 0]);
    let (of, why) = selected(&dir, &["main"]);
    assert_eq!(of, ["orders/create", "orders/quote", "site/ping"], "{why}");
    let j = parse(&why);
    let reasons: Vec<&str> = list(&j, "why").iter().map(|c| word(c, "change")).collect();
    assert_eq!((word(&j, "since"), reasons), ("main", vec!["helper:pricing", "scripts/site/ping"]));

    // What cannot be compared with is said, and nothing is called tested.
    let (code, out, err) = kumi(&dir, &["test", "--affected", "nosuch"]);
    assert!(code == 2 && err.contains("git knows no commit `nosuch`") && err.contains("fix:") && !out.contains("ok"), "{code}\n{out}{err}");
    let (code, _, err) = kumi(&dir, &["test", "--affected", "orders/create"]);
    assert!(code == 2 && err.contains("`kumi test orders/create`"), "{err}");
    let (code, _, err) = kumi(&dir, &["routes", "--affected"]);
    assert!(code == 2 && err.contains("fix:"), "{err}");

    // Without git nothing is known, so everything is selected, and the reason says so.
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    let (of, why) = selected(&dir, &[]);
    assert!(of == ALL && why.contains("not in a git work tree"), "{why}");
}

/// The scripts a failed run names: `orders/create` of `orders/create · places an order`,
/// `orders::create::tests::...` or a compiler's `scripts/orders/create/body.rs`.
fn named(said: &str) -> Vec<&'static str> {
    let of = |id: &&&str| {
        let test = id.replace('/', "::");
        said.lines().any(|l| !l.starts_with("affected:") && !l.contains(" -> ") && (l.contains(**id) || l.contains(&test)))
    };
    ALL.iter().filter(of).copied().collect()
}

/// The promise the option stands on: whatever fails in a run of everything is among what
/// `--affected` selects. Held for changes that break tests far from the file they are in.
#[test]
fn what_a_full_run_finds_an_affected_run_finds() {
    let dir = shop("promise");
    assert!(ok(&dir, &["test", "--quick"]).contains("6 scripts"));
    let cases: &[(&str, &str, &str, &str, &[&str])] = &[
        ("a helper of a helper", "helpers/round.rs", "n.max(1)", "n.max(1) + 1", &["orders/create", "orders/quote"]),
        ("a partial", "partials/row.html", "<li>", "<li class=\"x\">", &["orders/list"]),
        ("a column's rule", "schema.sql", "total INTEGER NOT NULL,", "total INTEGER NOT NULL CHECK (total > 7),", &["orders/create", "orders/list"]),
        (
            "a rule for a table two others point to",
            "schema.sql",
            "name TEXT NOT NULL,",
            "name TEXT NOT NULL CHECK (name != 'Ada'),",
            &["orders/create", "orders/list"],
        ),
        (
            "a trigger",
            "schema.sql",
            "what TEXT NOT NULL);",
            "what TEXT NOT NULL);\nCREATE TRIGGER no_orders AFTER INSERT ON orders BEGIN SELECT RAISE(ABORT, 'closed'); END;",
            &["orders/create", "orders/list"],
        ),
        ("an invariant", "kumi.toml", "total < 1", "total < 11", &["orders/create", "orders/list"]),
        ("a fixture", "kumi.toml", "(7, 'Ada'", "(8, 'Ada'", &["orders/create", "orders/list"]),
        ("a shared type", "types.toml", "min = 1, max = 9", "min = 3, max = 9", &["orders/create"]),
    ];
    for (what, path, from, to, broken) in cases {
        edit(&dir, path, from, to);
        let (code, out, err) = kumi(&dir, &["test", "--quick"]);
        let full = named(&format!("{out}{err}"));
        assert!(code == 1 && full == *broken, "{what}: a run of everything names {full:?}\n{out}{err}");
        let (of, why) = selected(&dir, &[]);
        assert!(full.iter().all(|f| of.iter().any(|o| o == f)), "{what}: {full:?} fail and {of:?} are selected\n{why}");
        let (code, out, err) = kumi(&dir, &["test", "--quick", "--affected"]);
        assert!(code == 1 && named(&format!("{out}{err}")) == *broken, "{what}: the narrowed run\n{out}{err}");
        git(&dir, &["checkout", "-q", "."]);
    }
}

#[test]
fn a_deleted_schema_fragment_still_selects_its_table() {
    let dir = shop("fragment-delete");
    write(&dir, "schema/notes.sql", "CREATE INDEX by_note ON orders(note);");
    git(&dir, &["add", "schema"]);
    git(&dir, &["commit", "-qm", "index"]);
    std::fs::remove_file(dir.join("schema/notes.sql")).unwrap();
    assert_eq!(selected(&dir, &[]).0, ["orders/create", "orders/list"]);
}

#[test]
fn an_affected_run_tests_what_it_selected_and_nothing_else() {
    let dir = shop("run");
    // Nothing changed: nothing is run, and the answer does not say that anything was.
    let said = ok(&dir, &["test", "--affected"]);
    assert!(said.starts_with("affected: 0 of 6 scripts (nothing changed since the last commit)") && said.contains("nothing to run"), "{said}");

    // One script: one shard is built, and the others are not looked at.
    edit(&dir, "scripts/site/ping/body.rs", "pub fn", "/* x */ pub fn");
    let said = ok(&dir, &["test", "--affected"]);
    assert!(said.starts_with("affected: 1 of 6 scripts (scripts/site/ping -> site/ping)"), "{said}");
    assert!(said.contains("kumi test: ok") && said.contains("1 script"), "{said}");
    git(&dir, &["checkout", "-q", "."]);

    // A helper two scripts use, wrong for both: the compiled run is red, and names them.
    edit(&dir, "helpers/pricing.rs", "(5)", "(6)");
    let (code, out, err) = kumi(&dir, &["test", "--affected"]);
    assert!(out.starts_with("affected: 2 of 6 scripts (helper:pricing -> orders/{create, quote})"), "{out}");
    assert!(code == 1 && named(&format!("{out}{err}")) == ["orders/create", "orders/quote"], "{code}\n{out}{err}");

    // Put right together with its tests, it is green, and what was red is not remembered.
    edit(&dir, "scripts/orders/create/spec.toml", "is = 10", "is = 12");
    edit(&dir, "scripts/orders/quote/spec.toml", "total = 10", "total = 12");
    let said = ok(&dir, &["test", "--affected"]);
    assert!(said.contains("3 changes since the last commit") && said.contains("kumi test: ok"), "{said}");
    // A narrowed run that passed says nothing about the rest: a full one still tests it.
    edit(&dir, "scripts/audit/all/spec.toml", "lines = 0", "lines = 1");
    git(&dir, &["commit", "-qam", "a test that is wrong"]);
    ok(&dir, &["test", "--affected"]);
    let (code, out, err) = kumi(&dir, &["test"]);
    assert!(code == 1 && named(&format!("{out}{err}")) == ["audit/all"], "{code}\n{out}{err}");
    // Against the commit before, that script is among what changed.
    let (code, out, err) = kumi(&dir, &["test", "--affected", "HEAD~1"]);
    assert!(code == 1 && out.contains("affected: 3 of 6 scripts") && named(&format!("{out}{err}")) == ["audit/all"], "{code}\n{out}{err}");

    // A helper no script uses is compiled by `kumi check` and beside `--quick`, not by `kumi
    // test`: with --affected each says what it says without.
    git(&dir, &["checkout", "-q", "."]);
    edit(&dir, "scripts/audit/all/spec.toml", "lines = 1", "lines = 0");
    git(&dir, &["commit", "-qam", "right again"]);
    edit(&dir, "helpers/words.rs", "s.to_uppercase()", "s.to_uppercase(1)");
    for args in [&["check"][..], &["check", "--affected"], &["test", "--quick"], &["test", "--quick", "--affected"]] {
        let (code, out, err) = kumi(&dir, args);
        assert!(code == 1 && format!("{out}{err}").contains("words.rs"), "{args:?}: {code}\n{out}{err}");
    }
    ok(&dir, &["test"]);
    let said = ok(&dir, &["test", "--affected"]);
    assert!(said.contains("affected: 0 of 6 scripts") && said.contains("helper:words (no script uses it; `kumi check` compiles it)"), "{said}");
}

/// One message to `kumi mcp`, one answer.
fn ask(dir: &Path, calls: &[(&str, &str)]) -> Vec<(String, bool)> {
    let mut child =
        Command::new(env!("CARGO_BIN_EXE_kumi")).args(["mcp", "--dir"]).arg(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("start kumi mcp");
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap());
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    let mut out = Vec::new();
    for (i, (tool, arguments)) in calls.iter().enumerate() {
        writeln!(to, r#"{{"jsonrpc":"2.0","id":{i},"method":"tools/call","params":{{{meta},"name":"{tool}","arguments":{{{arguments}}}}}}}"#).unwrap();
        let mut line = String::new();
        from.read_line(&mut line).unwrap();
        let answer = parse(&line);
        let result = answer.get("result").unwrap_or_else(|| panic!("{tool}: {line}"));
        out.push((word(&list(result, "content")[0], "text").to_string(), result.get("isError") == Some(&Json::Bool(true))));
    }
    drop(to);
    assert!(child.wait().unwrap().success());
    out
}

#[test]
fn an_agent_asks_the_same_over_mcp() {
    let dir = shop("mcp");
    edit(&dir, "helpers/round.rs", "max(1)", "max(2)");
    let said = ask(
        &dir,
        &[
            ("impact", r#""target":"column:orders.total""#),
            ("impact", r#""target":"nothing_like_it""#),
            ("impact", r#""target":"--json""#),
            ("impact", ""),
            ("graph", ""),
            ("graph", r#""json":true"#),
            ("test", r#""affected":true,"filter":"site""#),
            ("test", r#""base":"main""#),
            ("test", r#""affected":true,"base":"--fresh""#),
            ("test", r#""affected":true,"quick":true"#),
        ],
    );
    assert_eq!(said[0], (ok(&dir, &["impact", "column:orders.total"]), false));
    assert!(said[1].1 && said[1].0.contains("nothing in this app is called `nothing_like_it`"), "{}", said[1].0);
    assert!(said[2].1 && said[2].0.contains("`--json` is not a target"), "{}", said[2].0);
    assert!(said[3].1 && said[3].0.contains("needs `target`"), "{}", said[3].0);
    assert_eq!(said[4], (ok(&dir, &["graph"]), false));
    assert!(!said[5].1);
    whole(&parse(&said[5].0));
    assert!(said[6].1 && said[6].0.contains("not both"), "{}", said[6].0);
    assert!(said[7].1 && said[7].0.contains("`affected: true`"), "{}", said[7].0);
    assert!(said[8].1 && said[8].0.contains("is not a commit or a branch"), "{}", said[8].0);
    assert!(!said[9].1 && said[9].0.contains("helper:round") && said[9].0.contains("orders/quote"), "{}", said[9].0);
}

#[test]
fn drop_in_invariants_and_seed_fragments_work_with_graph_impact_and_affected() {
    let dir = shop("dropins");
    // 1. Add invariants/*.toml (both single-invariant and [[invariant]] array forms) and seed/*.sql.
    write(&dir, "invariants/01_orders.toml", "name = \"orders have owners\"\nsql = \"SELECT COUNT(*) FROM orders WHERE owner_id < 1\"\nis = 0\n");
    write(&dir, "invariants/02_audit.toml", "[[invariant]]\nname = \"audit has text\"\nsql = \"SELECT COUNT(*) FROM audit WHERE what = ''\"\nis = 0\n");
    // Ignored dotfiles / non-toml / nested files must not interfere.
    write(&dir, "invariants/.skip.toml", "not toml = [");
    write(&dir, "invariants/README.md", "# notes\n");
    write(&dir, "seed/01_orders.sql", "INSERT INTO orders (id, owner_id, total, note) VALUES (1, 1, 5, 'base');\n");
    write(&dir, "seed/02_audit.sql", "INSERT INTO audit (id, what) VALUES (1, 'boot');\n");
    write(&dir, "seed/.skip.sql", "NOT SQL;");
    write(&dir, "seed/README.md", "# seed notes\n");

    // Check + quick test pass with all drop-ins loaded.
    ok(&dir, &["check", "--no-compile"]);
    ok(&dir, &["test", "--quick"]);

    // Graph records exact source files for drop-in invariants.
    let g = parse(&ok(&dir, &["graph", "--json"]));
    whole(&g);
    let inv_node = list(&g, "nodes").iter().find(|n| word(n, "id") == "invariant:orders_have_owners").expect("drop-in invariant node");
    assert_eq!(word(inv_node, "file"), "invariants/01_orders.toml");
    let inv2_node = list(&g, "nodes").iter().find(|n| word(n, "id") == "invariant:audit_has_text").expect("drop-in invariant array node");
    assert_eq!(word(inv2_node, "file"), "invariants/02_audit.toml");

    // Impact resolves invariants/<file>.toml directly and lists exact drop-in files for tables & columns.
    let imp_inv = parse(&ok(&dir, &["impact", "invariants/01_orders.toml", "--json"]));
    assert_eq!(word(&imp_inv, "target"), "invariant:orders_have_owners");
    assert!(words(&imp_inv, "files").contains(&"invariants/01_orders.toml".to_string()));

    let imp_tbl = parse(&ok(&dir, &["impact", "table:orders", "--json"]));
    let tbl_files = words(&imp_tbl, "files");
    assert!(tbl_files.contains(&"invariants/01_orders.toml".to_string()), "{tbl_files:?}");
    assert!(tbl_files.contains(&"seed/01_orders.sql".to_string()), "{tbl_files:?}");
    assert!(!tbl_files.contains(&"invariants/02_audit.toml".to_string()), "{tbl_files:?}");
    assert!(!tbl_files.contains(&"seed/02_audit.sql".to_string()), "{tbl_files:?}");

    let imp_col = parse(&ok(&dir, &["impact", "column:orders.owner_id", "--json"]));
    let col_files = words(&imp_col, "files");
    assert!(col_files.contains(&"invariants/01_orders.toml".to_string()), "{col_files:?}");
    assert!(col_files.contains(&"seed/01_orders.sql".to_string()), "{col_files:?}");
    assert!(words(&imp_col, "invariants").contains(&"orders have owners".to_string()));

    // Duplicate invariant name against kumi.toml -> clear E002 diagnostic naming both files.
    write(&dir, "invariants/dup_root.toml", "name = \"an order costs something\"\nsql = \"SELECT COUNT(*) FROM orders WHERE total < 1\"\nis = 0\n");
    let (code, out, err) = kumi(&dir, &["check", "--no-compile"]);
    assert!(
        code == 1
            && format!("{out}{err}").contains("E002")
            && format!("{out}{err}").contains("kumi.toml")
            && format!("{out}{err}").contains("invariants/dup_root.toml"),
        "{out}{err}"
    );
    std::fs::remove_file(dir.join("invariants/dup_root.toml")).unwrap();

    // Duplicate invariant name across two drop-in files -> clear E002 diagnostic naming both files.
    write(&dir, "invariants/03_dup.toml", "name = \"orders have owners\"\nsql = \"SELECT COUNT(*) FROM orders WHERE owner_id < 1\"\nis = 0\n");
    let (code, out, err) = kumi(&dir, &["check", "--no-compile"]);
    assert!(
        code == 1
            && format!("{out}{err}").contains("E002")
            && format!("{out}{err}").contains("invariants/01_orders.toml")
            && format!("{out}{err}").contains("invariants/03_dup.toml"),
        "{out}{err}"
    );
    std::fs::remove_file(dir.join("invariants/03_dup.toml")).unwrap();

    // Bad statement in seed/02_audit.sql reports E111 against seed/02_audit.sql (not seed.sql).
    write(&dir, "seed/02_audit.sql", "INSERT INTO audit (id, no_such_col) VALUES (1, 'boot');\n");
    let (code, out, err) = kumi(&dir, &["check", "--no-compile"]);
    assert!(code == 1 && format!("{out}{err}").contains("E111") && format!("{out}{err}").contains("seed/02_audit.sql"), "{out}{err}");
    write(&dir, "seed/02_audit.sql", "INSERT INTO audit (id, what) VALUES (1, 'boot');\n");

    // Commit drop-ins so we can test --affected precision and zero false negatives.
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "dropins"]);

    // Comment-only edit in invariants/*.toml or seed/*.sql -> 0 affected scripts.
    write(&dir, "invariants/01_orders.toml", "# comment\nname = \"orders have owners\"\nsql = \"SELECT COUNT(*) FROM orders WHERE owner_id < 1\"\nis = 0\n");
    assert_eq!(selected(&dir, &[]).0, [""; 0]);
    git(&dir, &["checkout", "-q", "."]);

    write(&dir, "seed/01_orders.sql", "-- comment\nINSERT INTO orders (id, owner_id, total, note) VALUES (1, 1, 5, 'base');\n");
    assert_eq!(selected(&dir, &[]).0, [""; 0]);
    git(&dir, &["checkout", "-q", "."]);

    // Real edit in invariants/02_audit.toml selects audit writers (`audit/note`), not unrelated scripts.
    edit(&dir, "invariants/02_audit.toml", "what = ''", "what = 'boot'");
    let (of, why) = selected(&dir, &[]);
    assert!(of.contains(&"audit/note".to_string()) && !of.contains(&"site/ping".to_string()), "{of:?}\n{why}");
    let (code, out, err) = kumi(&dir, &["test", "--quick", "--affected"]);
    assert!(code == 1 && named(&format!("{out}{err}")).contains(&"audit/note"), "{code}\n{out}{err}");
    git(&dir, &["checkout", "-q", "."]);

    // Real edit in seed/02_audit.sql (preserving seed_ids) selects audit scripts, not site/ping.
    edit(&dir, "seed/02_audit.sql", "'boot'", "'ready'");
    let (of, why) = selected(&dir, &[]);
    assert_eq!(of, ["audit/all", "audit/note"], "{why}");
    git(&dir, &["checkout", "-q", "."]);

    // Real edit in seed/02_audit.sql that changes seed_ids selects ALL scripts.
    edit(&dir, "seed/02_audit.sql", "(1, 'boot')", "(1, 'boot'), (99, 'extra')");
    let (of, why) = selected(&dir, &[]);
    assert_eq!(of, ALL, "{why}");
    git(&dir, &["checkout", "-q", "."]);

    // Deleting seed/02_audit.sql selects affected audit scripts.
    std::fs::remove_file(dir.join("seed/02_audit.sql")).unwrap();
    let (of, why) = selected(&dir, &[]);
    assert_eq!(of, ["audit/all", "audit/note"], "{why}");
    git(&dir, &["checkout", "-q", "."]);

    // System-table invariant in invariants/*.toml selects all scripts (no false negative).
    write(&dir, "invariants/03_sys.toml", "name = \"no stuck jobs\"\nsql = \"SELECT COUNT(*) FROM kumi_jobs WHERE attempts > 100\"\nis = 0\n");
    let (of, why) = selected(&dir, &[]);
    assert_eq!(of, ALL, "{why}");
    std::fs::remove_file(dir.join("invariants/03_sys.toml")).unwrap();
}

#[test]
fn affected_has_zero_false_negatives_on_shard_queries_views_and_standalone_seed_dir() {
    let dir = shop("affected-edge");
    // Remove `seed = "seed.sql"` from kumi.toml and test standalone `seed/*.sql` without `seed.sql`!
    edit(&dir, "kumi.toml", "seed = \"seed.sql\"\n", "");
    std::fs::remove_file(dir.join("seed.sql")).unwrap();
    write(&dir, "seed/01_users.sql", "INSERT INTO users (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd');\n");
    // Add a view in schema/views.sql and shard queries.toml in scripts/orders/queries.toml.
    write(&dir, "schema/views.sql", "CREATE VIEW active_orders AS SELECT id, owner_id, total FROM orders WHERE total > 0;\n");
    write(
        &dir,
        "scripts/orders/queries.toml",
        "[query.list_orders]\nsql = \"SELECT id, total FROM orders WHERE owner_id = :owner_id ORDER BY id\"\nargs = { owner_id = \"int\" }\nreturns = \"many\"\nallow_scan = true\n\n[query.count_all]\nsql = \"SELECT COUNT(*) FROM orders\"\nreturns = \"scalar:int\"\nallow_scan = true\n",
    );
    write(
        &dir,
        "scripts/orders/list/spec.toml",
        r#"kind = "page"
route = "GET /orders"
actor = "user"
doc = "Your orders."
title = "Orders"
layout = "main"
watch = ["orders.owner_id = actor.id"]
use_queries = ["list_orders"]
[input]
[output]
orders = "rows:list_orders"
[effects]
read = ["orders"]
[[example]]
name = "shows an order"
fixtures = ["ada"]
seed = "INSERT INTO orders (id, owner_id, total) VALUES (1, 7, 5)"
actor = { id = 7 }
input = {}
ok = { orders = 1 }
html_contains = ["<li>5</li>"]
"#,
    );
    edit(&dir, "scripts/orders/list/body.rs", "cx.db.mine(", "cx.db.list_orders(");
    ok(&dir, &["test", "--quick"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "shard queries and view"]);

    // Editing an unused query in shard queries.toml selects nothing.
    edit(&dir, "scripts/orders/queries.toml", "SELECT COUNT(*) FROM orders", "SELECT COUNT(*) FROM orders WHERE total >= 0");
    assert_eq!(selected(&dir, &[]).0, [""; 0]);
    git(&dir, &["checkout", "-q", "."]);

    // Editing the used query `list_orders` in shard queries.toml selects `orders/list` (and not `orders/quote` or `site/ping`).
    edit(&dir, "scripts/orders/queries.toml", "ORDER BY id", "ORDER BY id DESC");
    assert_eq!(selected(&dir, &[]).0, ["orders/list"]);
    git(&dir, &["checkout", "-q", "."]);

    // An invariant over a VIEW (`active_orders`) must select scripts that write its base table (`orders`).
    write(&dir, "invariants/view_check.toml", "name = \"active orders are small\"\nsql = \"SELECT COUNT(*) FROM active_orders WHERE total >= 10\"\nis = 0\n");
    let (of, why) = selected(&dir, &[]);
    assert!(of.contains(&"orders/create".to_string()) && of.contains(&"orders/list".to_string()), "{of:?}\n{why}");
    let (code, out, err) = kumi(&dir, &["test", "--quick", "--affected"]);
    assert!(code == 1 && named(&format!("{out}{err}")).contains(&"orders/create"), "{code}\n{out}{err}");
    std::fs::remove_file(dir.join("invariants/view_check.toml")).unwrap();

    // Even with NO seed at all, a broken invariant on an empty table must still select at least one script so `--affected` fails.
    std::fs::remove_file(dir.join("seed/01_users.sql")).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "no seed"]);
    write(&dir, "invariants/empty_fail.toml", "name = \"must have an audit row\"\nsql = \"SELECT COUNT(*) FROM audit\"\nis = 1\n");
    let (of, why) = selected(&dir, &[]);
    assert!(!of.is_empty(), "broken invariant with no seed selected nothing: {why}");
    let (code, out, err) = kumi(&dir, &["test", "--quick", "--affected"]);
    assert_eq!(code, 1, "expected failing --affected run:\n{out}{err}");
}
