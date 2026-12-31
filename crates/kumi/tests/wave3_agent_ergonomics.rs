//! Wave 3 verification: fast interpreter reach & parity (`entry().or_insert()` live mutation,
//! `Vec::sort_by`, `last_mut`/`get_mut`, char slice & `char::is_*` patterns, helper type aliases,
//! `effects.crypto`), `kumi docs` aliases & fuzzy suggestions, size-aware `kumi show all`, and
//! sharper diagnostics (synonym hints + sibling SQL errors not hidden by one broken spec).
mod pgkit;
mod tmpkit;
use pgkit::*;

#[test]
fn fast_interpreter_parity_for_entry_alias_sort_by_mut_opt_patterns_type_alias_and_crypto() {
    let dir = tmp("wave3-interp");
    write(&dir, "kumi.toml", "name = \"w3interp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, tag TEXT NOT NULL, score INTEGER NOT NULL);\n");
    write(
        &dir,
        "helpers/fmt.rs",
        r#"pub type ScorePair = (i64, i64);

pub fn clean_tag(raw: &str) -> String {
    let trimmed = raw.trim_matches(char::is_whitespace);
    trimmed.trim_matches(&['[', ']'][..]).to_string()
}

pub fn default_pair() -> ScorePair {
    Default::default()
}
"#,
    );
    script(
        &dir,
        "items/analyze",
        r#"kind = "action"
route = "POST /analyze"
actor = "public"

[input]
secret_note = { type = "text", max = 100 }

[output]
top_tag = "text"
top_total = "int"
sealed_roundtrip = "text"
last_boosted = "int"

[effects]
read = ["items"]
crypto = true

[query.all]
sql = "SELECT id, tag, score FROM items ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "aggregates via entry alias, sorts via sort_by, mutates via last_mut/get_mut, seals via crypto"
seed = """
INSERT INTO items (id, tag, score) VALUES
  (1, '  [alpha]  ', 10),
  (2, '[beta]', 30),
  (3, '[alpha]', 25);
"""
input = { secret_note = "hello-wave3" }
ok = { top_tag = "alpha", top_total = 35, sealed_roundtrip = "hello-wave3", last_boosted = 40 }
"#,
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut totals: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for r in cx.db.all()? {
        let key = helpers::fmt::clean_tag(&r.tag);
        let slot = totals.entry(key).or_insert(helpers::fmt::default_pair());
        slot.0 += 1;
        slot.1 += r.score;
    }
    let mut ranked: Vec<(String, i64)> = totals.into_iter().map(|(k, (_, sum))| (k, sum)).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if let Some(last) = ranked.last_mut() {
        last.1 += 10;
    }
    if let Some(first) = ranked.get_mut(0) {
        first.1 += 0;
    }
    let top = ranked.first().cloned().unwrap_or(("".to_string(), 0));
    let last_boosted = ranked.last().map(|x| x.1).unwrap_or(0);
    let tok = cx.crypto.seal(&input.secret_note);
    let opened = cx.crypto.open(&tok).unwrap_or_default();
    Ok(Output { top_tag: top.0, top_total: top.1, sealed_roundtrip: opened, last_boosted })
}
"#,
    );

    let (ok, out) = kumi(&dir, &["engines"]);
    assert!(ok, "kumi engines failed:\n{out}");
    assert!(out.contains("1 identical") && out.contains("0 different") && out.contains("0 not run"), "unexpected engines output:\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docs_aliases_fuzzy_suggestions_compact_show_all_and_sibling_diagnostics() {
    let dir = tmp("wave3-docs");
    write(&dir, "kumi.toml", "name = \"w3docs\"\n");
    // Build a >12 KB schema so `kumi show all` triggers compact summary mode by default.
    let mut big_schema = String::from("CREATE TABLE notes (id INTEGER PRIMARY KEY, title TEXT NOT NULL);\n");
    for i in 0..160 {
        big_schema.push_str(&format!("CREATE TABLE extra_{i} (id INTEGER PRIMARY KEY, label TEXT NOT NULL, amount INTEGER NOT NULL);\n"));
    }
    write(&dir, "schema.sql", &big_schema);
    // One script with a spec error (synonym type + bare actor role) and a sibling in the SAME
    // shard with a SQL error (E107 scalar returning 2 columns) — both must be reported in one check!
    script(
        &dir,
        "notes/broken_spec",
        r#"kind = "action"
route = "POST /broken"
actor = "admin"

[input]
title = { type = "string", max = 100 }

[output]
ok = "bool"

[effects]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    script(
        &dir,
        "notes/broken_sql",
        r#"kind = "page"
route = "GET /notes"
actor = "public"

[input]

[output]
n = "int"

[effects]
read = ["notes"]

[query.bad_scalar]
sql = "SELECT id, title FROM notes LIMIT 1"
returns = "scalar:int"
allow_scan = true
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.bad_scalar()? }) }\n",
    );
    write(&dir, "scripts/notes/broken_sql/view.html", "<p>{{ n }}</p>\n");

    // 1. `kumi docs` aliases (`jwt`, `cors`, `sse`, `steps`) resolve directly, and a miss suggests closest topics.
    for topic in ["jwt", "cors", "sse", "steps"] {
        let (ok, out) = kumi(&dir, &["docs", topic]);
        assert!(ok, "kumi docs {topic} failed:\n{out}");
    }
    let (ok, out) = kumi(&dir, &["docs", "jwks_auth"]);
    assert!(!ok && out.contains("closest topics:"), "expected fuzzy topic suggestions:\n{out}");

    // 2. `kumi check --no-compile` reports BOTH the spec synonym/actor hints AND the sibling's SQL E107 fix.
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok, "expected check to fail:\n{out}");
    assert!(out.contains("role:admin"), "expected bare role hint:\n{out}");
    assert!(out.contains("use `text` instead"), "expected string->text hint:\n{out}");
    assert!(out.contains("E107") && out.contains("select one column"), "expected sibling E107 with fix:\n{out}");

    // 3. Fix both scripts so `kumi show all` runs and verify compact vs `--full`.
    script(
        &dir,
        "notes/broken_spec",
        "kind = \"action\"\nroute = \"POST /ok\"\nactor = \"role:admin\"\n\n[input]\ntitle = { type = \"text\", max = 100 }\n\n[output]\nok = \"bool\"\n\n[effects]\n\n[[example]]\nname = \"ok\"\ninput = { title = \"hi\" }\nok = { ok = true }\n",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    script(
        &dir,
        "notes/broken_sql",
        "kind = \"page\"\nroute = \"GET /notes\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\nread = [\"notes\"]\n\n[query.bad_scalar]\nsql = \"SELECT COUNT(*) FROM notes\"\nreturns = \"scalar:int\"\nallow_scan = true\n\n[[example]]\nname = \"zero\"\ninput = {}\nok = { n = 0 }\n",
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: cx.db.bad_scalar()? }) }\n",
    );
    let (ok, compact_out) = kumi(&dir, &["show", "all"]);
    assert!(ok, "show all compact failed:\n{compact_out}");
    assert!(compact_out.contains("=== schema.sql (summary,") && compact_out.contains("kumi show all --full"), "{compact_out}");
    let (ok, full_out) = kumi(&dir, &["show", "all", "--full"]);
    assert!(ok, "show all --full failed:\n{full_out}");
    assert!(full_out.len() > compact_out.len() && full_out.contains("CREATE TABLE extra_159"), "expected full schema in --full");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn interpreter_handles_generic_enum_hashmap_get_mut_effects_files_and_client_file_url() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-wave4-dx-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let sc = dir.join("scripts/files/plan");
    std::fs::create_dir_all(&sc).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"files_dx\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE docs (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n").unwrap();
    std::fs::write(
        sc.join("spec.toml"),
        r#"kind = "action"
route = "POST /files/plan"
actor = "public"

[input]
name = { type = "text", max = 64 }

[output]
count = "int"
kept_id = "int"
presign_key = "text"
signed_url = "text"
confirmed_id = "int"

[effects]
files = true

[[example]]
name = "runs generic enum, hashmap get_mut, and cx.files in fast interpreter"
anonymous = true
input = { name = "report.txt" }
ok = { count = 3 }
"#,
    )
    .unwrap();
    std::fs::write(
        sc.join("body.rs"),
        r#"enum PlanOutcome<T> {
    Ready(T),
    Empty,
}

fn decide(n: i64) -> PlanOutcome<i64> {
    if n > 0 { PlanOutcome::Ready(n) } else { PlanOutcome::Empty }
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    counts.insert(input.name.clone(), 1);
    if let Some(c) = counts.get_mut(&input.name) {
        *c += 2;
    }
    let has = counts.get_mut(&input.name).is_some();
    let count = match decide(if has { counts.get_mut(&input.name).copied().unwrap_or(0) } else { 0 }) {
        PlanOutcome::Ready(v) => v,
        PlanOutcome::Empty => 0,
    };
    let kept_id = cx.files.keep_text(&input.name, "text/plain", "hello".to_string())?;
    let signed_url = cx.files.url(kept_id);
    let pre = cx.files.presign_upload("text/plain", 4096, 300)?;
    let confirmed_id = cx.files.confirm_upload(&pre.key, &input.name, "text/plain", 4096)?;
    cx.files.forget(kept_id);
    Ok(Output { count, kept_id, presign_key: pre.key, signed_url, confirmed_id })
}
"#,
    )
    .unwrap();

    // Must run inside the fast interpreter (not skipped!) AND pass compiled tests.
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "quick test failed:\n{quick}");
    assert!(!quick.contains("skipped"), "expected interpreter to run files/plan, got:\n{quick}");
    let (ok, full) = kumi(&dir, &["test"]);
    assert!(ok, "compiled test failed:\n{full}");

    // Generated TS, Swift, and Kotlin clients all expose `fileUrl` / `fileURL`.
    let out_dir = dir.join("gen");
    let read_ext = |d: &std::path::Path, ext: &str| {
        std::fs::read_dir(d)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(ext))
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let ts_dir = out_dir.join("ts");
    let (ok, ts_out) = kumi(&dir, &["client", "ts", "--out", ts_dir.to_str().unwrap()]);
    assert!(ok, "ts client failed:\n{ts_out}");
    let ts = read_ext(&ts_dir, "ts");
    assert!(ts.contains("fileUrl(path: string): string"), "missing fileUrl in TS client");

    let swift_dir = out_dir.join("swift");
    let (ok, swift_out) = kumi(&dir, &["client", "swift", "--out", swift_dir.to_str().unwrap()]);
    assert!(ok, "swift client failed:\n{swift_out}");
    let swift = read_ext(&swift_dir, "swift");
    assert!(swift.contains("public func fileURL(_ path: String) -> String"), "missing fileURL in Swift client");

    let kt_dir = out_dir.join("kotlin");
    let (ok, kt_out) = kumi(&dir, &["client", "kotlin", "--out", kt_dir.to_str().unwrap()]);
    assert!(ok, "kotlin client failed:\n{kt_out}");
    let kt = read_ext(&kt_dir, "kt");
    assert!(kt.contains("fun fileUrl(path: String): String"), "missing fileUrl in Kotlin client");

    let _ = std::fs::remove_dir_all(&dir);
}
