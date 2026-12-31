//! A call is decided by its input, its clock and its seed: the same script, given the same
//! input, answers the same in every process. A body that walks a `HashMap` or a `HashSet`
//! used to answer in another order in each process, because the standard hasher draws its
//! keys per process. And what else differs from run to run (where a value lies in memory) is
//! refused by `kumi check`.
//!
//!   cargo test -p kumi --test determinism -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const SPEC: &str = r#"kind = "action"
route = "POST /order"
actor = "public"

[input]
text = { type = "text", max = 400 }

[output]
seen = "text"
counts = "text"
by_length = "text"

[effects]

[[example]]
name = "one word"
input = { text = "one" }
ok = { seen = "one", counts = "one=1", by_length = "3:[\"one\"]" }
"#;

/// Everything a body does with the two collections that shows their order: walking a set, a
/// map, its keys, its values, draining one, printing one, and a map made by `collect`.
const BODY: &str = r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut seen = HashSet::new();
    let mut counts: HashMap<String, i64> = HashMap::with_capacity(8);
    for word in input.text.split_whitespace() {
        seen.insert(word.to_string());
        *counts.entry(word.to_string()).or_insert(0) += 1;
    }
    let mut by_length: HashMap<usize, Vec<String>> = seen.iter().map(|w| (w.len(), Vec::new())).collect();
    for word in &seen {
        if let Some(list) = by_length.get_mut(&word.len()) {
            list.push(word.clone());
        }
    }
    let lengths: HashSet<usize> = by_length.keys().copied().collect();
    let by_length: Vec<String> = lengths.iter().map(|n| format!("{n}:{:?}", by_length[n])).collect();
    let counts: Vec<String> = counts.drain().map(|(word, n)| format!("{word}={n}")).collect();
    Ok(Output { seen: seen.into_iter().collect::<Vec<String>>().join(","), counts: counts.join(","), by_length: by_length.join(" ") })
}
"#;

fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"sameorder\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    script(&dir, "words/order", SPEC, BODY);
    dir
}

/// Start the built app as a process of its own, post `text` to the script, and return the answer.
fn ask(binary: &str, dir: &Path, n: usize, text: &str) -> String {
    let db = dir.join(format!("run-{n}.db"));
    let mut child = Command::new(binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    let addr = line.trim().rsplit("http://").next().unwrap().to_string();
    let body = format!("{{\"text\":\"{text}\"}}");
    let mut c = TcpStream::connect(&addr).unwrap();
    let request =
        format!("POST /order HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
    c.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    c.read_to_string(&mut answer).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    answer.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default()
}

#[test]
fn a_body_that_walks_a_hash_map_answers_the_same_in_every_process() {
    let dir = app("sameorder");
    // The example and the property test run the body, which uses `HashMap::new()`-style
    // constructors, `collect`, `entry`, `drain`, indexing and both ways of walking.
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let (ok, out) = kumi(&dir, &["build"]);
    assert!(ok, "{out}");
    let binary = out.lines().last().unwrap().to_string();
    // Sixteen words of several lengths: 16! orders for the set alone.
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi alpha pi";
    let answers: Vec<String> = (0..4).map(|n| ask(&binary, &dir, n, text)).collect();
    assert!(answers[0].contains("omicron") && answers[0].contains("alpha=2") && answers[0].contains("pi=2"), "{}", answers[0]);
    for (n, a) in answers.iter().enumerate() {
        assert_eq!(a, &answers[0], "process {n} answered in another order than the first");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_differs_from_run_to_run_is_refused_with_what_to_write_instead() {
    let dir = app("sameorder-refused");
    let run = "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n";
    let end = "    Ok(Output { seen: input.text.clone(), counts: at, by_length: input.text })\n}\n";
    for (line, says, fix) in [
        (
            "    let m: HashMap<i64, i64> = HashMap::from([(1, 2)]);\n    let at = format!(\"{}\", m.len());\n",
            "`HashMap::from(..)` is not available in a script body",
            "into_iter().collect()",
        ),
        (
            "    let s = HashSet::<i64>::from([1, 2]);\n    let at = format!(\"{}\", s.len());\n",
            "`HashSet::from(..)` is not available in a script body",
            "into_iter().collect()",
        ),
        ("    let at = format!(\"{:p}\", &input);\n", "`{:p}` in `format!` is not allowed in a script body", "print the value"),
        ("    let at = format!(\"{}\", &input as *const Input as usize);\n", "a raw pointer is not allowed in a script body", "different in every run"),
        ("    let at = format!(\"{:?}\", input.text.as_ptr());\n", "`as_ptr` is not allowed in a script body", "different in every run"),
        ("    let at = format!(\"{}\", run as usize);\n", "a function cast to a number", "different in every run"),
    ] {
        write(&dir, "scripts/words/order/body.rs", &format!("{run}{line}{end}"));
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok && out.contains("E010") && out.contains("scripts/words/order/body.rs:2") && out.contains(says) && out.contains(fix), "{line}\n{out}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
