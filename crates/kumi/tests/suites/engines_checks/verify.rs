//! Stateful checks through the public CLI, including replay of reduced failures.
use crate::pgkit;
use kumi_rt::json::Json;
use pgkit::tmpkit;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn verify(dir: &Path, args: &[&str], code: i32) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("verify").arg("--dir").arg(dir).args(args).output().unwrap();
    let out = String::from_utf8(o.stdout).unwrap();
    assert_eq!(o.status.code(), Some(code), "{out}\n{}", String::from_utf8_lossy(&o.stderr));
    out
}

fn report(dir: &Path, args: &[&str], code: i32) -> Json {
    let mut args = args.to_vec();
    args.push("--json");
    let out = verify(dir, &args, code);
    Json::parse(out.lines().last().unwrap()).unwrap_or_else(|e| panic!("{out}: {e}"))
}

#[test]
fn invoicing() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing");
    let r = report(&app, &[], 0);
    assert_eq!(r.flag("ok"), Some(true));
    assert_eq!(r.int("calls"), Some(384));
    assert!(r.int("successes").unwrap() > 0);
    assert!(r.int("invariants").unwrap() >= 10);
    assert!(r.path_items("skipped").iter().any(|s| s.as_str().unwrap().contains("invoices/attach")));
}

fn app(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-verify-{}-{name}", std::process::id())));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("kumi.toml"),
        r#"name = "switches"
seed = "seed.sql"

[[invariant]]
name = "valid ids"
sql = "SELECT COUNT(*) FROM switches WHERE id < 0"
is = 0

[[invariant]]
name = "never tripped"
sql = "SELECT COUNT(*) FROM switches WHERE state = 2"
is = 0
"#,
    )
    .unwrap();
    fs::write(dir.join("schema.sql"), "CREATE TABLE switches (id INTEGER PRIMARY KEY, state INTEGER NOT NULL);").unwrap();
    fs::write(dir.join("seed.sql"), "INSERT INTO switches VALUES (812345, 0);").unwrap();
    dir
}

fn script(dir: &Path, name: &str, input: &str, example: &str, sql: &str, body: &str) {
    let path = dir.join("scripts/switches").join(name);
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("spec.toml"),
        format!(
            r#"kind = "action"
route = "POST /switches/{name}"
actor = "role:operator"
doc = "Operate the switch."

[input]
{input}

[output]
ticket = "int"

[effects]
write = ["switches"]

[query.change]
sql = "{sql}"
args = {{ id = "int" }}
returns = "exec"

[[example]]
name = "one call"
actor = {{ id = 1, role = "operator" }}
input = {{ {example} }}
ok = {{ ticket = 998877 }}
"#
        ),
    )
    .unwrap();
    fs::write(
        path.join("body.rs"),
        format!("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    {body}\n    Ok(Output {{ ticket: 998877 }})\n}}\n"),
    )
    .unwrap();
}

fn mixed(name: &str) -> PathBuf {
    let dir = app(name);
    script(&dir, "arm", "id = { type = \"int\", min = 100 }", "id = 812345", "UPDATE switches SET state = 1 WHERE id = :id", "cx.db.change(input.id)?;");
    // No single script, even repeated, can trip the switch. The second needs an
    // output value that is neither in the seed nor near the generator's edges.
    script(
        &dir,
        "trip",
        "ticket = { type = \"int\", min = 100 }",
        "ticket = 998877",
        "UPDATE switches SET state = 2 WHERE id = :id AND state = 1",
        "cx.db.change(input.ticket - 186532)?;",
    );
    dir
}

#[test]
fn postgres_replays_a_failure_with_seeded_ids_in_a_fragment() {
    let Some(pg) = pgkit::Pg::start("verify") else { return };
    let dir = mixed("pg");
    let config = fs::read_to_string(dir.join("kumi.toml")).unwrap();
    fs::write(dir.join("kumi.toml"), format!("database = \"postgres\"\n{config}")).unwrap();
    fs::create_dir(dir.join("schema")).unwrap();
    fs::rename(dir.join("schema.sql"), dir.join("schema/switches.sql")).unwrap();
    fs::write(dir.join("schema.sql"), "").unwrap();
    let run = || {
        let (ok, out) = pg.kumi(&dir, &["verify", "--runs", "32", "--steps", "12", "--seed", "7", "--json"]);
        assert!(!ok, "{out}");
        let report = out.lines().filter_map(|s| Json::parse(s).ok()).find(|r| r.text("invariant").is_some()).unwrap_or_else(|| panic!("{out}"));
        assert_eq!(report.text("invariant"), Some("never tripped"), "{out}");
        let steps = report.path_items("sequence");
        assert_eq!(steps.len(), 2, "{out}");
        assert_eq!(steps[0].int("input.id"), Some(812345));
        report
    };
    assert_eq!(run(), run());
}

#[test]
fn seeded_ids_outputs_roles_fresh_runs_shrinking_and_replay() {
    let dir = mixed("mixed");
    assert_eq!(report(&dir, &["--runs", "100", "--steps", "1"], 0).int("calls"), Some(100));
    let args = ["--runs", "32", "--steps", "12", "--seed", "7"];
    let r = report(&dir, &args, 1);
    assert_eq!(r, report(&dir, &args, 1));
    assert_eq!(r.text("invariant"), Some("never tripped"));
    assert!(r.text("sql").unwrap().contains("state = 2"));
    assert!(r.text("detail").unwrap().contains("id = 812345"));
    let steps = r.path_items("sequence");
    assert_eq!(steps.len(), 2, "{r:?}");
    assert!(r.int("original_steps").unwrap() > 2, "{r:?}");
    assert_eq!(steps[0].text("script"), Some("switches/arm"));
    assert_eq!(steps[0].int("input.id"), Some(812345));
    assert_eq!(steps[1].text("script"), Some("switches/trip"));
    assert_eq!(steps[1].int("input.ticket"), Some(998877));
    for step in steps {
        assert_eq!(step.text("actor.role"), Some("operator"));
        assert_eq!(step.int("status"), Some(200));
    }
    let text = verify(&dir, &args, 1);
    assert!(text.contains("shrunk to 2") && text.contains("Replay: kumi verify --seed 7"), "{text}");
}

#[test]
fn valid_inputs_trigger_a_panic_or_database_error() {
    for (name, sql, body, kind) in [
        ("panic", "UPDATE switches SET state = 1 WHERE id = :id", "cx.db.change(1 / input.n)?;", "panic"),
        ("db", "INSERT INTO switches VALUES (812345, :id)", "cx.db.change(input.n)?;", "server error"),
    ] {
        let dir = app(name);
        script(&dir, "run_it", "n = { type = \"int\", min = 0, max = 1 }", "n = 1", sql, body);
        let r = report(&dir, &[], 1);
        assert_eq!(r.text("failure"), Some(kind), "{r:?}");
        let steps = r.path_items("sequence");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].int("status"), Some(500));
        if name == "panic" {
            assert_eq!(steps[0].int("input.n"), Some(0));
        }
    }
}

#[test]
fn broken_seed_and_bad_arguments() {
    let dir = app("seed");
    script(&dir, "reset", "id = \"int\"", "id = 1", "UPDATE switches SET state = 0 WHERE id = :id", "cx.db.change(input.id)?;");
    fs::write(dir.join("seed.sql"), "INSERT INTO switches VALUES (812345, 2);").unwrap();
    let r = report(&dir, &[], 1);
    assert_eq!(r.int("calls"), Some(0));
    assert_eq!(r.text("invariant"), Some("never tripped"));
    for args in [["--runs", "0"], ["--steps", "-1"], ["--seed", "bad"]] {
        verify(&dir, &args, 2);
    }
}

#[test]
fn preparation_failure_skips_only_that_script() {
    let dir = app("partial");
    for (name, body) in
        [("reset", "cx.db.change(input.id)?;"), ("nested", "{ struct Named; let _ = Named; } { struct Named; let _ = Named; } cx.db.change(input.id)?;")]
    {
        script(&dir, name, "id = \"int\"", "id = 1", "UPDATE switches SET state = 0 WHERE id = :id", body);
    }
    let r = report(&dir, &["--runs", "1", "--steps", "2"], 0);
    assert_eq!(r.int("calls"), Some(2), "{r:?}");
    let skipped = r.path_items("skipped");
    assert_eq!(skipped.len(), 1, "{r:?}");
    assert!(skipped[0].as_str().unwrap().contains("switches/nested: body.rs"), "{r:?}");
}

#[test]
fn a_seeded_user_keeps_the_key_that_authorizes_the_failing_call() {
    let dir = app("key");
    let append = |name: &str, extra: &str| {
        let path = dir.join(name);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{text}\n{extra}\n")).unwrap();
    };
    append("kumi.toml", "[api_keys]\nquery = \"SELECT id, role, id FROM users WHERE token = :key_hash\"");
    append("schema.sql", "CREATE TABLE users (id INTEGER PRIMARY KEY, role TEXT NOT NULL, token TEXT NOT NULL);");
    append("seed.sql", "INSERT INTO users VALUES (9101, 'bot', 'fixture');");
    script(
        &dir,
        "trip",
        "id = \"int\"",
        "id = 812345",
        "UPDATE switches SET state = 2 WHERE id = :id",
        r#"if let Some(key) = &cx.api_key {
            if cx.actor.by_key && cx.actor.id == 9101 && cx.actor.key_id == Some(key.id.to_string()) {
                cx.db.change(input.id)?;
            }
        }"#,
    );
    let path = dir.join("scripts/switches/trip/spec.toml");
    let spec = fs::read_to_string(&path).unwrap().replace("role:operator", "key").replace("id = 1, role = \"operator\"", "id = 9101, key_id = 1");
    fs::write(path, spec).unwrap();
    let args = ["--seed", "0"];
    let r = report(&dir, &args, 1);
    assert_eq!(r, report(&dir, &args, 1));
    assert_eq!(r.text("invariant"), Some("never tripped"), "{r:?}");
    let steps = r.path_items("sequence");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].int("actor.id"), Some(9101));
    assert_eq!(steps[0].text("actor.role"), Some("bot"));
    assert!(steps[0].text("actor.key_id").is_some());
    assert_eq!(steps[0].int("status"), Some(200));
}

#[test]
fn an_empty_database_and_a_bulk_call_replay_with_the_created_id() {
    let dir = app("empty");
    fs::write(dir.join("seed.sql"), "-- initially empty\n").unwrap();
    script(
        &dir,
        "arm",
        "id = { type = \"int\", min = 998877, max = 998877 }",
        "id = 998877",
        "INSERT INTO switches (id, state) VALUES (:id, 1) ON CONFLICT DO NOTHING",
        "cx.db.change(input.id)?;",
    );
    // The second call needs a value returned by the first, as a present list.
    script(
        &dir,
        "trip",
        "ticket_ids = { type = \"list:int?\", max_items = 10 }",
        "ticket_ids = [998877]",
        "UPDATE switches SET state = 2 WHERE id = :id AND state = 1",
        "if let Some(ids) = input.ticket_ids { for id in ids { cx.db.change(id)?; } }",
    );
    for name in ["arm", "trip"] {
        let base = dir.join("scripts/switches").join(name);
        for file in ["spec.toml", "body.rs"] {
            let path = base.join(file);
            let text = fs::read_to_string(&path).unwrap().replace("ticket =", "ticket_id =").replace("ticket:", "ticket_id:");
            fs::write(path, text).unwrap();
        }
    }
    let args = ["--seed", "7", "--steps", "12"];
    let r = report(&dir, &args, 1);
    assert_eq!(r, report(&dir, &args, 1));
    assert_eq!(r.text("invariant"), Some("never tripped"), "{r:?}");
    let steps = r.path_items("sequence");
    assert_eq!(steps.len(), 2, "{r:?}");
    assert_eq!(steps[0].text("script"), Some("switches/arm"));
    assert_eq!(steps[1].text("script"), Some("switches/trip"));
    assert_eq!(steps[1].path_items("input.ticket_ids"), vec![Json::Int(998877)]);
}

#[test]
fn shrinking_does_not_substitute_a_different_panic_in_the_same_script() {
    let dir = app("panic-identity");
    script(&dir, "arm", "n = \"int\"", "n = 1", "UPDATE switches SET state = :id WHERE id = 812345", "let _ = input; cx.db.change(1)?;");
    script(
        &dir,
        "trip",
        "n = \"int\"",
        "n = 1",
        "UPDATE switches SET state = :id WHERE id = 812345 AND state = 0",
        "let rows = cx.db.change(0)?; let _ = if rows == 0 { input.n / rows } else { input.n % (rows - 1) };",
    );
    // Without arm the very same call would panic on remainder instead of division.
    let r = report(&dir, &["--seed", "7"], 1);
    assert_eq!(r.text("failure"), Some("panic"), "{r:?}");
    assert!(r.text("detail").unwrap().contains("divide by zero"), "{r:?}");
    let steps = r.path_items("sequence");
    assert_eq!(steps.len(), 2, "{r:?}");
    assert_eq!(steps[0].text("script"), Some("switches/arm"));
    assert_eq!(steps[1].text("script"), Some("switches/trip"));
}
