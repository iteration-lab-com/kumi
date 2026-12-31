//! Nobody reads what is printed any more. A server says on standard output where it listens,
//! and whoever started it may read that one line and close the pipe: the server is not to stop
//! over it. A command piped into `head` is to stop, and quietly.
//!
//!   cargo test -p kumi --test closed_stdout
use crate::pgkit;
use pgkit::{build_plain, eventually, kumi, tmp, write};
use std::process::{Command, Stdio};

#[test]
fn a_server_goes_on_when_nobody_reads_what_it_prints() {
    let dir = tmp("closed-stdout");
    write(&dir, "kumi.toml", "name = \"quiet\"\nformat = 1\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY);\n");
    write(
        &dir,
        "scripts/notes/hello/spec.toml",
        "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\n[output]\nn = \"int\"\n[[example]]\nname = \"hello\"\nanonymous = true\nok = { n = 1 }\n",
    );
    write(&dir, "scripts/notes/hello/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n");
    write(&dir, "scripts/notes/hello/view.html", "<p>{{ n }}</p>\n");
    // An app whose one route is `/` names no part of a path in the code made for it.
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok && !out.contains("warning"), "{out}");
    let binary = build_plain(&dir);
    let log = dir.join("log.txt");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut server = Command::new(&binary)
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", dir.join("quiet.db"))
        .env("KUMI_SECRET", "s".repeat(32))
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let said = || std::fs::read_to_string(&log).unwrap_or_default();
    // The line after the two on standard output, or the end of the process.
    let mut ended = None;
    eventually(
        "the server has started",
        20,
        || {
            ended = server.try_wait().unwrap();
            ended.is_some() || said().contains("recording:")
        },
        said,
    );
    std::thread::sleep(std::time::Duration::from_millis(300));
    ended = ended.or(server.try_wait().unwrap());
    let _ = server.kill();
    let _ = server.wait();
    assert!(ended.is_none(), "the server ended ({ended:?}):\n{}", said());
}

#[test]
fn a_command_whose_reader_has_enough_ends_without_a_word() {
    for args in [&["docs", "guide"][..], &["help"], &["docs", "short"]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(pgkit::kumi_bin()).args(args).stdout(writer).output().unwrap();
        assert_eq!((out.status.code(), String::from_utf8_lossy(&out.stderr).as_ref()), (Some(141), ""), "{args:?}");
    }
}
