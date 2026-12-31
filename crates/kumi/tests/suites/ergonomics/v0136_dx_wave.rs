use crate::pgkit;
use kumi_rt::json::Json;
use pgkit::*;
use std::path::Path;

const SPEC: &str = r#"kind = "action"
route = "POST /directory"
actor = "public"
doc = "Read the directory."

[input]
labels = {type="list:text?",max_items=8,max=32,trim=true}
ids = {type="list:int?",max_items=8}
flags = {type="list:bool?",max_items=8}
prices = {type="list:float?",max_items=8}

[types.Directory]
users = "list:int"

[output]
directory = "Directory"
count = "int"

[effects]
read = ["people"]

[query.find]
sql = "SELECT COALESCE(label, '') AS label, COALESCE(active, false) AS active FROM people WHERE (:param IS NULL OR label = :param)"
args = {param="text?"}
returns = "many"
row_type = "NamedRow"
allow_scan = true

[query.all]
sql = "SELECT COALESCE(p.label, '') AS label, COALESCE(p.active, false) AS active FROM people p"
returns = "many"
row_type = "NamedRow"
allow_scan = true

[[example]]
name="omitted"
seed="INSERT INTO people(id) VALUES(1),(2);"
input={}
ok={directory={users=2},count=-4}

[[example]]
name="clear"
input={labels=[],ids=[],flags=[],prices=[]}
ok={count=0}

[[example]]
name="values"
input={labels=[" a "," "],ids=[2],flags=[true,false],prices=[1.5]}
ok={count=5}
"#;
const BODY: &str = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let run: Vec<NamedRow> = cx.db.find(None)?;
    let rows: Vec<NamedRow> = if run.is_empty() { cx.db.all()? } else { run };
    let count = input.labels.map_or(-1, |v| v.len() as i64) + input.ids.map_or(-1, |v| v.len() as i64)
        + input.flags.map_or(-1, |v| v.len() as i64) + input.prices.map_or(-1, |v| v.len() as i64);
    Ok(Output { directory: Directory { users: rows.iter().map(|r| r.label.len() as i64 + r.active as i64).collect() }, count })
}
"#;
fn app(dir: &Path, pg: bool) {
    write(dir, "kumi.toml", &format!("name = \"directory\"\nseed = \"seed.sql\"\ndatabase = \"{}\"\n", if pg { "postgres" } else { "sqlite" }));
    write(dir, "schema.sql", "CREATE TABLE people (id INTEGER PRIMARY KEY) -- root");
    write(dir, "schema/b.sql", "ALTER TABLE people ADD COLUMN active BOOLEAN; CREATE INDEX by_label ON people(label);");
    write(dir, "schema/a.sql", "ALTER TABLE people ADD COLUMN label TEXT; -- fragment");
    for path in ["schema/.skip.sql", "schema/nested/bad.sql", "schema/notes.txt"] {
        write(dir, path, "not SQL");
    }
    write(dir, "schema/unrelated.sql", "CREATE TABLE unrelated(id INTEGER PRIMARY KEY);");
    write(dir, "seed.sql", "INSERT INTO people(id) VALUES(1),(2);");
    script(dir, "people/list", SPEC, BODY);
}
fn exercise(pg: Option<&Pg>) {
    let dir = tmp(if pg.is_some() { "dx-pg" } else { "dx-sqlite" });
    app(&dir, pg.is_some());
    let run = |args: &[&str]| pg.map_or_else(|| kumi(&dir, args), |db| db.kumi(&dir, args));
    for args in [&["check"][..], &["test", "--quick"], &["test", "people/list"], &["engines", "--json"], &["graph"], &["impact", "table:people"]] {
        let (ok, out) = run(args);
        assert!(ok, "{args:?}: {out}");
        if args[0] == "impact" {
            assert!(out.contains("schema/a.sql") && out.contains("schema/b.sql") && !out.contains("schema/unrelated.sql"), "{out}");
        }
        if args[0] == "engines" {
            assert!(out.contains("\"scripts_identical\":1"), "{out}");
        }
    }
    let (binary, db) = match pg {
        Some(pg) => {
            pg.schema("directory");
            (build(pg, &dir), pg.db("directory"))
        }
        None => (build_plain(&dir), dir.join("directory.db").display().to_string()),
    };
    let server = Server::start(&binary, &db, if pg.is_some() { "dx-pg" } else { "dx-sqlite" }, &[]).unwrap();
    let post = |body| request(&server.addr, "POST", "/directory", &[("content-type", "application/json")], body);
    for (input, count) in
        [("{}", -4), (r#"{"labels":[],"ids":[],"flags":[],"prices":[]}"#, 0), (r#"{"labels":[" a "," "],"ids":[2],"flags":[true,false],"prices":[1.5]}"#, 5)]
    {
        let (status, _, body) = post(input);
        assert_eq!(status, 200, "{body}");
        assert_eq!(Json::parse(&body).unwrap().get("count").and_then(Json::as_int), Some(count));
    }
    assert_eq!(post(r#"{"flags":[2]}"#).0, 422);
    drop(server);
    let (ok, out) = run(&["verify", "--runs", "2", "--steps", "2", "--json"]);
    assert!(ok && out.contains("\"calls\":4"), "{out}");
    let (ok, out) = run(&["show", "people/list"]);
    assert!(ok && out.matches("struct NamedRow").count() == 1, "{out}");
    script(&dir, "people/list", &SPEC.replace("p.active, false) AS active", "p.active, false) AS enabled"), BODY);
    let (ok, out) = run(&["check", "--no-compile"]);
    assert!(!ok && out.contains("E103") && out.contains("NamedRow"), "{out}");
}
#[test]
fn sqlite() {
    exercise(None)
}
#[test]
fn postgres() {
    if let Some(pg) = Pg::start("dx") {
        exercise(Some(&pg))
    }
}
#[test]
fn list_readers() {
    use kumi_rt::http::Fields;
    let f = Fields::from_json(r#"{"ids":[],"flags":[true,false],"prices":[2,1.5]}"#).unwrap();
    assert!(f.has_list("ids") && !f.has_list("absent"));
    assert_eq!(f.bools("flags").unwrap(), [true, false]);
    assert_eq!(f.floats("prices").unwrap(), [2.0, 1.5]);
    assert!(f.floats("flags").is_err());
    assert_eq!(Json::from(2i64).as_f64(), Some(2.0));
    assert_eq!(Json::from(1.5).as_f64(), Some(1.5));
    assert_eq!(Json::from(true).as_f64(), None);
    assert_eq!(Json::from("a"), Json::from("a".to_string()));
}
#[test]
fn clients() {
    let dir = tmp("dx-client");
    app(&dir, false);
    for (lang, file, expected) in
        [("ts", "client.ts", "labels?: string[]"), ("swift", "Client.swift", "labels: [String]?"), ("kotlin", "Client.kt", "labels: List<String>? = null")]
    {
        let (ok, out) = kumi(&dir, &["client", lang, "--out", dir.to_str().unwrap()]);
        assert!(ok, "{out}");
        let client = std::fs::read_to_string(dir.join(file)).unwrap();
        assert!(client.contains(expected), "{expected}");
    }
}

#[test]
fn repeated_view_scan_is_reported_once() {
    let dir = tmp("dx-view");
    app(&dir, false);
    write(&dir, "schema/view.sql", "CREATE VIEW directory AS SELECT * FROM people;");
    let spec = SPEC
        .replace("read = [\"people\"]", "read = [\"people\",\"directory\"]")
        .replace(
            "SELECT COALESCE(p.label, '') AS label, COALESCE(p.active, false) AS active FROM people p",
            "SELECT label, active FROM directory UNION ALL SELECT label, active FROM directory",
        )
        .replace("row_type = \"NamedRow\"", "")
        .replace("allow_scan = true", "allow_scan = false");
    script(&dir, "people/list", &spec, BODY);
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.matches("[query.all]: reads every row of `people`").count() == 1, "{out}");
}
