//! Lists, dates and whole numbers beyond 2^53 through the generated clients: the TypeScript
//! one type-checked with `tsc` and run with Bun, the Swift one compiled with `swiftc` and run,
//! the Kotlin one compiled with `kotlinc` and run on a JVM, each against a served app. A
//! language whose tools are missing is skipped and says so; the Kotlin client's form is
//! checked either way.
use crate::form;
use crate::kotlin;
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};

fn say(line: &str) {
    eprintln!("clients_wide: {line}");
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Option<(bool, String)> {
    match tool(program).args(args).current_dir(dir).output() {
        Ok(out) => Some((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("cannot run {program}: {e}"),
    }
}

fn has(program: &str, arg: &str) -> bool {
    run(&std::env::temp_dir(), program, &[arg]).is_some_and(|(ok, _)| ok)
}

fn scenario(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clients_wide").join(file)
}

fn app(dir: &Path) {
    write(dir, "kumi.toml", "name = \"things\"\nseed = \"seed.sql\"\n");
    write(dir, "schema.sql", "CREATE TABLE things (id INTEGER PRIMARY KEY, name TEXT NOT NULL, day DATE NOT NULL, at DATETIME, big INTEGER NOT NULL);\n");
    // One row whose number no JavaScript number holds: 2^53 + 1.
    write(dir, "seed.sql", "INSERT INTO things (id, name, day, big) VALUES (1000, 'huge', '2026-01-01', 9007199254740993);\n");
    script(
        dir,
        "things/add",
        r#"kind = "action"
route = "POST /things"
actor = "public"

[input]
name = { type = "text", min = 1, max = 40 }
day = "date"
at = "datetime?"
tags = { type = "list:text", max_items = 5, max = 20 }
big = "int"

[output]
id = "int"
tags = "list:text"
day = "date"
at = "datetime?"
big = "int"

[effects]
write = ["things"]

[query.count]
sql = "SELECT COUNT(*) FROM things WHERE id < 1000"
returns = "scalar:int"

[query.add]
sql = "INSERT INTO things (id, name, day, at, big) VALUES (:id, :name, :day, :at, :big)"
args = { id = "int", name = "text", day = "date", at = "datetime?", big = "int" }
returns = "exec"

[[example]]
name = "adds"
input = { name = "a", day = "2027-01-02", tags = ["x"], big = 1 }
ok = { id = 1, tags = ["x"], day = "2027-01-02" }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.count()? + 1;\n    cx.db.add(id, &input.name, input.day, input.at, input.big)?;\n    Ok(Output { id, tags: input.tags, day: input.day, at: input.at, big: input.big })\n}\n",
    );
    script(
        dir,
        "things/list",
        r#"kind = "page"
route = "GET /things"
actor = "public"

[input]
ids = { type = "list:int", max_items = 10 }
since = "date?"

[output]
things = "rows:pick"
ids = "list:int"

[effects]
read = ["things"]

[query.pick]
sql = "SELECT id, name, day, at, big FROM things WHERE id IN (:ids) AND day >= :since ORDER BY id"
args = { ids = "list:int", since = "date" }
returns = "many"

[[example]]
name = "nothing asked for"
input = { }
ok = { things = 0, ids = [] }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(first) = Date::new(1, 1, 1) else { return Err(Error::Invalid(\"since: no such day\".to_string())) };\n    let things = cx.db.pick(&input.ids, input.since.unwrap_or(first))?;\n    let ids = things.iter().map(|t| t.id).collect();\n    Ok(Output { things, ids })\n}\n",
    );
    write(dir, "scripts/things/list/view.html", "{% for t in things %}{{ t.name }} {{ t.day }} {% end %}");
}

/// The app, built and serving its seed on a database of its own.
fn serve(dir: &Path, tag: &str) -> (Server, PathBuf) {
    let db = tmp(&format!("{tag}.db"));
    let server = Server::start(&build_plain(dir), db.to_str().unwrap(), tag, &[("KUMI_SEED", dir.join("seed.sql").to_str().unwrap())]).unwrap();
    (server, db)
}

fn generate(dir: &Path, lang: &str, out: &Path) -> String {
    let (ok, said) = kumi(dir, &["client", lang, "--out", out.to_str().unwrap()]);
    assert!(ok && said.contains("kumi client: wrote"), "{said}");
    let file = std::fs::read_dir(out).unwrap().flatten().map(|e| e.path()).find(|p| p.is_file()).expect("a generated file");
    std::fs::read_to_string(file).unwrap()
}

fn passed(lang: &str, ok: bool, out: &str) -> usize {
    println!("{out}");
    assert!(ok && out.contains(&format!("{lang} client: all steps passed")) && !out.contains("FAILED"), "the {lang} scenario failed:\n{out}");
    out.lines().filter(|l| l.starts_with("ok: ")).count()
}

#[test]
fn typescript_carries_lists_and_dates_and_checks_its_numbers() {
    let dir = tmp("wide-ts-app");
    app(&dir);
    let out = tmp("wide-ts");
    std::fs::create_dir_all(&out).unwrap();
    let client = generate(&dir, "ts", &out);
    assert!(
        client.contains("  tags: string[];") && client.contains("  ids: number[];") && client.contains("  day: string;") && client.contains("  at?: string;"),
        "{client}"
    );
    std::fs::copy(scenario("scenario.ts"), out.join("scenario.ts")).unwrap();
    std::fs::write(
        out.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "lib": ["es2022", "dom"], "noUncheckedIndexedAccess": true, "exactOptionalPropertyTypes": true }, "files": ["client.ts", "scenario.ts"] }"#,
    )
    .unwrap();
    let bun = has("bun", "--version");
    let tsc: Option<(&str, Vec<&str>)> = if has("tsc", "--version") {
        Some(("tsc", vec!["-p", "."]))
    } else if bun && run(&out, "bun", &["x", "--package", "typescript", "tsc", "--version"]).is_some_and(|(ok, _)| ok) {
        Some(("bun", vec!["x", "--package", "typescript", "tsc", "-p", "."]))
    } else {
        None
    };
    let checked = match &tsc {
        Some((program, args)) => {
            let (ok, said) = run(&out, program, args).unwrap();
            assert!(ok, "tsc does not accept the generated client and its scenario:\n{said}");
            "type-checked with tsc"
        }
        None => {
            say("skipped: tsc not found (the TypeScript client was not type-checked)");
            "not type-checked"
        }
    };
    if !bun {
        say("skipped: bun not found (the TypeScript client was not run)");
        return;
    }
    let (server, db) = serve(&dir, "wide-ts");
    let (ok, said) = run(&out, "bun", &["scenario.ts", &format!("http://{}", server.addr)]).unwrap();
    let steps = passed("typescript", ok, &said);
    say(&format!("typescript: {checked}, {steps} steps passed against the served app"));
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn swift_carries_lists_and_dates() {
    if !cfg!(target_os = "macos") || !has("swiftc", "--version") {
        say("skipped: Apple swiftc (macOS) not available (the Swift client was not compiled or run)");
        return;
    }
    let dir = tmp("wide-swift-app");
    app(&dir);
    let out = tmp("wide-swift");
    std::fs::create_dir_all(&out).unwrap();
    let client = generate(&dir, "swift", &out);
    assert!(client.contains("public var tags: [String]") && client.contains("public var ids: [Int]"), "{client}");
    std::fs::copy(scenario("scenario.swift"), out.join("scenario.swift")).unwrap();
    let (ok, said) = run(&out, "swiftc", &["-parse-as-library", "Client.swift", "scenario.swift", "-o", "scenario"]).unwrap();
    assert!(ok, "swiftc does not compile the generated client and its scenario:\n{said}");
    let (server, db) = serve(&dir, "wide-swift");
    let (ok, said) = run(&out, out.join("scenario").to_str().unwrap(), &[&format!("http://{}", server.addr)]).unwrap();
    let steps = passed("swift", ok, &said);
    say(&format!("swift: compiled with swiftc, {steps} steps passed against the served app"));
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_file(&db);
}

/// The Kotlin client: its form (checked on every machine), then compiled and run where there
/// is a Kotlin compiler.
#[test]
fn kotlin_carries_lists_and_dates() {
    let dir = tmp("wide-kotlin-app");
    app(&dir);
    let out = tmp("wide-kotlin");
    std::fs::create_dir_all(&out).unwrap();
    let client = generate(&dir, "kotlin", &out);
    if let Err(e) = form::balanced(&client) {
        panic!("the generated Client.kt is malformed: {e}");
    }
    for holds in [
        "    val tags: List<String> = emptyList(),",
        "    val ids: List<Long> = emptyList(),",
        "    val day: String,",
        "    val at: String? = null,",
        "            tags = j.texts(\"tags\"),",
        "            ids = j.longs(\"ids\"),",
        "listOf<Pair<String, String?>>(\"since\" to input.since) + input.ids.map { \"ids\" to it.toString() }",
        "fun longs(name: String): List<Long>",
        "if (value is List<*>) {",
    ] {
        assert!(client.contains(holds), "Client.kt does not hold `{holds}`:\n{client}");
    }
    let Some(kotlinc) = kotlin::Kotlinc::find(|p| tool(p)) else {
        say(&kotlin::Kotlinc::skipped(
            "the Kotlin client was generated and checked for form: brackets, strings, the list readers and writers; it was NOT compiled or run",
        ));
        return;
    };
    std::fs::copy(scenario("Scenario.kt"), out.join("Scenario.kt")).unwrap();
    let (ok, said) = kotlinc.compile(&out, &["Client.kt", "Scenario.kt"], "scenario.jar");
    assert!(ok, "kotlinc does not compile the generated client and its scenario without a warning:\n{said}");
    let (server, db) = serve(&dir, "wide-kotlin");
    let (ok, said) = kotlinc.run(&out, "scenario.jar", &[&format!("http://{}", server.addr)]);
    let steps = passed("kotlin", ok, &said);
    say(&format!("kotlin: compiled with kotlinc {} (warnings are errors), {steps} steps passed against the served app", kotlinc.version()));
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn typescript_client_allows_floats_and_json_while_guarding_ints() {
    let dir = tmp("wide-float-app");
    write(&dir, "kumi.toml", "name = \"coords\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE cursors (id INTEGER PRIMARY KEY, label TEXT NOT NULL, x REAL NOT NULL, y REAL NOT NULL, seq INTEGER NOT NULL);\n");
    write(&dir, "seed.sql", "INSERT INTO cursors (id, label, x, y, seq) VALUES (99, 'huge', 1.25, -2.5, 9007199254740993);\n");
    script(
        &dir,
        "boards/set_cursor",
        r#"kind = "action"
route = "POST /boards/cursor"
actor = "public"

[input]
label = { type = "text", min = 1, max = 40 }
x = "float"
y = "float"
seq = "int"
meta = "json?"

[output]
ok = "bool"
x = "float"
y = "float"
meta = "json?"

[effects]
write = ["cursors"]

[query.add]
sql = "INSERT INTO cursors (label, x, y, seq) VALUES (:label, :x, :y, :seq)"
args = { label = "text", x = "float", y = "float", seq = "int" }
returns = "exec"

[[example]]
name = "sets fractional cursor"
input = { label = "alice", x = 120.5, y = -42.25, seq = 1 }
ok = { ok = true, x = 120.5, y = -42.25 }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.add(&input.label, input.x, input.y, input.seq)?;\n    Ok(Output { ok: true, x: input.x, y: input.y, meta: input.meta })\n}\n",
    );
    script(
        &dir,
        "boards/cursors",
        r#"kind = "page"
route = "GET /boards/cursors"
format = "json"
actor = "public"

[input]
min_x = "float?"
include_huge = "bool?"

[output]
cursors = "rows:list"

[effects]
read = ["cursors"]

[query.list]
sql = "SELECT id, label, x, y, seq FROM cursors WHERE x >= :min_x AND (:include_huge = 1 OR id <> 99) ORDER BY id"
args = { min_x = "float", include_huge = "bool" }
returns = "many"
allow_scan = true

[[example]]
name = "empty"
input = {}
ok = { cursors = 0 }
"#,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let cursors = cx.db.list(input.min_x.unwrap_or(-1000000.0), input.include_huge.unwrap_or(false))?;\n    Ok(Output { cursors })\n}\n",
    );

    let out = tmp("wide-float-ts");
    std::fs::create_dir_all(&out).unwrap();
    let client = generate(&dir, "ts", &out);
    assert!(client.contains(r#"{ f: ["x", "y"], j: ["meta"] }"#), "expected float+json input num spec:\n{client}");
    assert!(client.contains(r#"{ f: ["cursors[].x", "cursors[].y"] }"#), "expected float output num spec:\n{client}");

    std::fs::write(
        out.join("scenario.ts"),
        r#"import { KumiClient } from "./client";
declare const process: { argv: string[]; exit(code: number): never };

function check(what: string, ok: boolean, got?: unknown): void {
  if (!ok) {
    console.log("FAILED: " + what + (got === undefined ? "" : " · got " + JSON.stringify(got)));
    process.exit(1);
  }
  console.log("ok: " + what);
}

async function main(): Promise<void> {
  const client = new KumiClient({ baseUrl: process.argv[2] ?? "" });
  const set = await client.boardsSetCursor({ label: "alice", x: 120.5, y: -42.25, seq: 1, meta: { zoom: 1.5, stops: [0.25, 0.75] } });
  check("fractional floats and json numbers send and decode", set.ok && set.value.x === 120.5 && set.value.y === -42.25, set);

  const nan = await client.boardsSetCursor({ label: "bad", x: Number.NaN, y: 0, seq: 1 });
  check("NaN float rejected locally", !nan.ok && nan.error === "invalid" && nan.status === 0 && (nan.detail ?? "") === "x: must be a finite number", nan);

  const inf = await client.boardsSetCursor({ label: "bad", x: 0, y: Number.POSITIVE_INFINITY, seq: 1 });
  check("Infinity float rejected locally", !inf.ok && inf.error === "invalid" && inf.status === 0 && (inf.detail ?? "") === "y: must be a finite number", inf);

  const fracInt = await client.boardsSetCursor({ label: "bad", x: 1.5, y: 2.5, seq: 1.5 });
  check("fractional int still rejected locally", !fracInt.ok && fracInt.error === "invalid" && fracInt.status === 0 && (fracInt.detail ?? "").startsWith("seq: must be a whole number"), fracInt);

  const list = await client.boardsCursors({ min_x: 100.25 });
  check("fractional float query param and float row columns decode", list.ok && list.value.cursors.length === 1 && list.value.cursors[0]?.x === 120.5 && list.value.cursors[0]?.y === -42.25, list);

  const huge = await client.boardsCursors({ include_huge: true });
  check("unsafe int column in response still fails decode-error", !huge.ok && huge.error === "unexpected" && huge.code === "decode-error" && huge.message.includes("cursors[0].seq"), huge);
  console.log("typescript-floats client: all steps passed");
}

main().catch((e) => {
  console.log("FAILED: " + String(e));
  process.exit(1);
});
"#,
    )
    .unwrap();
    std::fs::write(
        out.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noUnusedLocals": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "lib": ["es2022", "dom"], "noUncheckedIndexedAccess": true, "exactOptionalPropertyTypes": true }, "files": ["client.ts", "scenario.ts"] }"#,
    )
    .unwrap();

    let bun = has("bun", "--version");
    let tsc: Option<(&str, Vec<&str>)> = if has("tsc", "--version") {
        Some(("tsc", vec!["-p", "."]))
    } else if bun && run(&out, "bun", &["x", "--package", "typescript", "tsc", "--version"]).is_some_and(|(ok, _)| ok) {
        Some(("bun", vec!["x", "--package", "typescript", "tsc", "-p", "."]))
    } else {
        None
    };
    if let Some((program, args)) = &tsc {
        let (ok, said) = run(&out, program, args).unwrap();
        assert!(ok, "tsc does not accept the float/json client:\n{said}");
    }
    if bun {
        let (server, db) = serve(&dir, "wide-float");
        let (ok, said) = run(&out, "bun", &["scenario.ts", &format!("http://{}", server.addr)]).unwrap();
        let steps = passed("typescript-floats", ok, &said);
        assert_eq!(steps, 6, "{said}");
        drop(server);
        let _ = std::fs::remove_file(&db);
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&out);
}
