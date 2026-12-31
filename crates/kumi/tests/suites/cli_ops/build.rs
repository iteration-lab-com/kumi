//! `kumi build` when several builds of one checkout finish at the same moment: agents that
//! share a checkout, or two tests that build the same example.
use crate::tmpkit;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A one-script app in a fresh folder.
fn app(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-build-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"together\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n").unwrap();
    std::fs::write(
        s.join("spec.toml"),
        r#"kind = "action"
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[[example]]
name = "adds a note"
input = { body = "built together" }
ok = { id = 1 }
"#,
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n",
    )
    .unwrap();
    dir
}

fn build(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kumi"));
    c.arg("build").arg("--dir").arg(dir).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

#[test]
fn builds_of_one_checkout_at_once_leave_a_whole_binary() {
    let dir = app("together");
    let first = build(&dir).output().expect("run kumi build");
    assert!(first.status.success(), "{}{}", String::from_utf8_lossy(&first.stdout), String::from_utf8_lossy(&first.stderr));
    let binary = PathBuf::from(String::from_utf8_lossy(&first.stdout).lines().last().unwrap());
    let size = std::fs::metadata(&binary).unwrap().len();
    assert!(size > 100_000, "{} is {size} bytes", binary.display());
    // From here on every build finds its work in the cache, so all of them reach the last
    // step, putting the binary into the checkout, at nearly the same time.
    for round in 0..6 {
        let running: Vec<_> = (0..8).map(|_| build(&dir).spawn().expect("run kumi build")).collect();
        for child in running {
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "round {round}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert_eq!(PathBuf::from(String::from_utf8_lossy(&out.stdout).lines().last().unwrap()), binary);
        }
        assert_eq!(std::fs::metadata(&binary).unwrap().len(), size, "round {round}: the binary was damaged");
    }
    // Nothing but the binary is left next to it.
    let left: Vec<String> = std::fs::read_dir(binary.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left, vec!["together".to_string()]);
    // A build that finds everything cached hands out the same whole file, and it starts.
    let again = build(&dir).output().unwrap();
    assert!(again.status.success());
    let mut child = Command::new(&binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", dir.join("together.db"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the app");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(line.contains("listening on"), "unexpected first line: {line:?}");
}
