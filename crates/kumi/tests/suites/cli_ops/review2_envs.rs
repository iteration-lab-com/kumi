//! Named environments, as a review found them wanting: each test is the reproduction of a
//! finding that is fixed, kept so it stays fixed.
use crate::pgkit;
use pgkit::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const COUNT: &str = r#"kind = "action"
route = "POST /count"
actor = "user"

[input]

[output]
notes = "int"

[effects]
read = ["notes"]

[query.notes]
sql = "SELECT COUNT(*) FROM notes"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "counts"
input = {}
ok = { notes = 0 }
"#;
const COUNT_BODY: &str = "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { notes: cx.db.notes()? })\n}\n";

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).env_remove("KUMI_ADDR").output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// Steps: `KUMI_ADDR=127.0.0.1:0 kumi serve --env <name>` (the address is chosen the way
/// the docs and `serve`'s own error message say: `KUMI_ADDR=127.0.0.1:<port> kumi serve
/// --env <name>`). While it serves, `kumi env remove <name>` answers "removed" and deletes
/// the database the server has open; `kumi env copy default <name>` would replace it the
/// same way. `Env::running` only tries the address the name or `.env.<name>` gives, not the
/// one the environment is in fact served on.
#[test]
fn an_environment_served_on_another_address_is_not_removed() {
    let dir = tmp("review2-env-remove");
    write(&dir, "kumi.toml", "name = \"envs\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n");
    script(&dir, "notes/count", COUNT, COUNT_BODY);
    let name = format!("rev{}", std::process::id());
    let out_file = tmp("review2-env-remove.out");
    let file = std::fs::File::create(&out_file).unwrap();
    let mut child = Command::new(kumi_bin())
        .args(["serve", "--env", &name, "--dir"])
        .arg(&dir)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .stdin(Stdio::null())
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .expect("start kumi serve");
    let until = Instant::now() + Duration::from_secs(180);
    while !std::fs::read_to_string(&out_file).unwrap_or_default().contains("listening on http://") {
        assert!(
            child.try_wait().unwrap().is_none() && Instant::now() < until,
            "kumi serve did not listen:\n{}",
            std::fs::read_to_string(&out_file).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let db = dir.join(".kumi/env").join(&name).join("dev.db");
    assert!(db.exists(), "the environment's database is {}", db.display());
    let (removed, out) = run(&dir, &["env", "remove", &name]);
    let still_there = db.exists();
    let (copied, out_copy) = run(&dir, &["env", "copy", "default", &name]);
    let (_, listed) = run(&dir, &["env", "list"]);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&out_file);
    assert!(!removed && still_there, "`kumi env remove` of an environment that is serving: ok={removed}, database still there={still_there}\n{out}");
    assert!(out.contains("is being served"), "{out}");
    assert!(!copied && out_copy.contains("is being served"), "`kumi env copy` over an environment that is serving: {out_copy}");
    assert!(listed.lines().any(|l| l.starts_with(&name) && l.contains("running")), "{listed}");
    // The server is gone (killed, so it tidied nothing up): the system let go of its lock,
    // and the environment is removed like any that is stopped.
    let (_, listed) = run(&dir, &["env", "list"]);
    assert!(listed.lines().any(|l| l.starts_with(&name) && l.contains("stopped")), "{listed}");
    let (removed, out) = run(&dir, &["env", "remove", &name]);
    assert!(removed && !db.exists(), "{out}");
}

/// The other way round: something else answers at the address an environment's name gives (the
/// same name served from another checkout has the same port by design). The environment here
/// is not being served, and used to count as if it were: it could not be removed.
#[test]
fn another_program_at_the_address_is_not_this_environment_serving() {
    let dir = tmp("review2-env-other");
    write(&dir, "kumi.toml", "name = \"envs\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n");
    script(&dir, "notes/count", COUNT, COUNT_BODY);
    let name = format!("oth{}", std::process::id());
    let (ok, out) = run(&dir, &["env", "new", &name]);
    assert!(ok, "{out}");
    // The address the name gives, as `kumi env list` shows it.
    let (_, listed) = run(&dir, &["env", "list"]);
    let line = listed.lines().find(|l| l.starts_with(&name)).unwrap_or_else(|| panic!("{listed}"));
    let addr = line.split("http://").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or_else(|| panic!("{line}")).to_string();
    let Ok(_other) = std::net::TcpListener::bind(&addr) else {
        eprintln!("skipped: {addr} is taken on this machine");
        return;
    };
    let (_, listed) = run(&dir, &["env", "list"]);
    assert!(listed.lines().any(|l| l.starts_with(&name) && l.contains("stopped")), "{listed}");
    let (removed, out) = run(&dir, &["env", "remove", &name]);
    assert!(removed, "{out}");
}
