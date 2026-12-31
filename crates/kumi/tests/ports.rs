//! No test names the port it listens on.
//!
//! Two runs of this suite on one machine must not fail each other, so nothing a test starts
//! gets a port written down in the test: a listener of the test's own binds port 0; an app
//! is given `KUMI_ADDR=127.0.0.1:0` and says where it listens (`listening on http://…`,
//! which `kumi serve` passes on); `kumi`'s own PostgreSQL server picks a free port and
//! keeps it in a file; and a server that has to be told its port (PostgreSQL started by a
//! test, a settings file that holds an address) gets one that was free a moment ago, with
//! another try when somebody else took it first.
//!
//! This test reads the sources of both crates' tests and the scripts they run, and fails for
//! a port that is written down. What it takes for one:
//!
//! - a number from 1024 up after a local host name (`127.0.0.1:`, `localhost:`, `0.0.0.0:`,
//!   `[::1]:`, the Android emulator's `10.0.2.2:`). Lower ports cannot be listened on without
//!   privileges, so `127.0.0.1:9` and `127.0.0.1:1` stay what they are in these tests: an
//!   address where nobody answers;
//! - a number from 1024 to 65535 on a line that speaks of a port or an address (`port`,
//!   `KUMI_ADDR`, `KUMI_PG_PORT`, `bind`);
//! - any number in the two ranges this suite's fixed ports used to come from.
//!
//! What is left is listed in `ALLOWED`, each with its reason. An entry that no longer
//! matches anything fails the test too, so the list does not outlive what it excuses.
use std::path::{Path, PathBuf};

/// (the end of the file's path, text on the line, why it is not a port a test listens on).
const ALLOWED: &[(&str, &str, &str)] = &[
    ("tests/ports.rs", "", "this file states the rule and names the hosts and ranges it looks for"),
    ("tests/mobile.rs", "server http://127.0.0.1:8080", "what `kumi mobile` prints: the default address of an app's server, written into the project"),
    ("tests/mobile.rs", "http://10.0.2.2:8080", "the same default as the Android emulator reaches it; nothing listens in the test"),
    (
        "tests/suites/cli_ops/envs.rs",
        "(8100..9000).contains(&port)",
        "the range `kumi serve --env` derives a port from an environment's name in, asserted and not chosen",
    ),
    ("tests/engines.rs", "max = 65535", "the bounds of an input field called `port` in a spec the test writes"),
    ("tests/suites/runtime_net/outbound.rs", "max = 65535", "the bounds of an input field called `port` in a spec the test writes"),
    ("tests/suites/ergonomics/saas_extras.rs", "max = 65535", "the bounds of an input field called `port` in a spec the test writes"),
    ("tests/suites/ergonomics/prod_readiness.rs", "127.0.0.1:18080", "a mocked SIDECAR_HOST value in spec examples; nothing listens on it"),
    ("tests/suites/ergonomics/prod_readiness.rs", "localhost:5173", "an EXTRA_CORS_ORIGINS header value tested against CORS matching; nothing listens on it"),
    ("tests/suites/ergonomics/rest_api_ergonomics.rs", "127.0.0.1:8108", "a fallback SEARCH_HOST string in a mocked http example; nothing listens on it"),
    ("scripts/dev-postgres.sh", "54329", "the script's default for a cluster a developer starts by hand; every test passes it a port that was free"),
];

const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost", "0.0.0.0", "[::1]", "10.0.2.2"];
const PORT_WORDS: &[&str] = &["port", "KUMI_ADDR", "KUMI_PG_PORT", "bind"];

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The numbers written in `line`, each with where it starts. A number is a run of digits
/// that is not part of a name, of a longer literal (`1_000`, `0x1f`, `3.14`) or of a typed
/// literal's suffix.
fn numbers(line: &str) -> Vec<(usize, u64)> {
    let b = line.as_bytes();
    let (mut found, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let before = start.checked_sub(1).map(|at| b[at]);
        let after = b.get(i).copied();
        let part_of_more = |c: Option<u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_');
        if part_of_more(before) || part_of_more(after) {
            continue;
        }
        if let Ok(n) = line[start..i].parse() {
            found.push((start, n));
        }
    }
    found
}

/// True when `word` stands in `line` by itself: `port`, `free_port`, `PORT:`, but not
/// `report` or `transport`.
fn has_word(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(at, _)| {
        let letter = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphabetic());
        !letter(line[..at].chars().next_back()) && !letter(line[at + word.len()..].chars().next())
    })
}

/// Why `line` looks as if it names a port to listen on, or `None`.
fn names_a_port(line: &str) -> Option<String> {
    for (at, n) in numbers(line) {
        if !(1024..=65535).contains(&n) {
            continue;
        }
        let before = &line[..at];
        if let Some(host) = LOCAL_HOSTS.iter().find(|h| before.ends_with(&format!("{h}:"))) {
            return Some(format!("{host}:{n}"));
        }
        // A fraction, or a part of a version or an address, is not a port by itself. (The
        // ends of a range, `8000..8010`, are numbers of their own.)
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let after = line[at..].trim_start_matches(|c: char| c.is_ascii_digit());
        let fraction_before = before.ends_with('.') && digit(before.chars().rev().nth(1));
        let fraction_after = after.starts_with('.') && digit(after.chars().nth(1));
        if fraction_before || fraction_after {
            continue;
        }
        if (18000..=18999).contains(&n) || (54000..=55999).contains(&n) {
            return Some(format!("{n}, in the ranges this suite's ports used to be taken from"));
        }
        if let Some(word) = PORT_WORDS.iter().find(|w| has_word(line, w)) {
            return Some(format!("{n} on a line that speaks of `{word}`"));
        }
    }
    None
}

#[test]
fn no_test_names_the_port_it_listens_on() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let mut all = Vec::new();
    for dir in ["crates/kumi/tests", "crates/kumi-rt/tests", "scripts"] {
        files(&repo.join(dir), &mut all);
    }
    assert!(all.len() > 100, "the test sources were not found under {}", repo.display());
    let mut used = vec![false; ALLOWED.len()];
    let mut found = Vec::new();
    for file in &all {
        // Not text: nothing to read a port out of.
        let Ok(text) = std::fs::read_to_string(file) else { continue };
        let name = file.strip_prefix(&repo).unwrap().to_string_lossy().replace('\\', "/");
        for (n, line) in text.lines().enumerate() {
            let allowed = ALLOWED.iter().position(|(end, needle, _)| name.ends_with(end) && line.contains(needle));
            let Some(why) = names_a_port(line) else { continue };
            match allowed {
                Some(at) => used[at] = true,
                None => found.push(format!("{name}:{}: {why}\n    {}", n + 1, line.trim())),
            }
        }
    }
    assert!(
        found.is_empty(),
        "a test names a port. Two runs of the suite on one machine would fail each other there: bind port 0, or give the app \
         KUMI_ADDR=127.0.0.1:0 and read the address it prints (CONTRIBUTING.md, \"Ports in tests\"). If it is not a port a test listens on, add \
         it to ALLOWED in crates/kumi/tests/ports.rs with the reason.\n\n{}",
        found.join("\n")
    );
    let stale: Vec<String> = ALLOWED.iter().zip(&used).filter(|(_, used)| !**used).map(|((end, needle, _), _)| format!("{end}: {needle:?}")).collect();
    assert!(stale.is_empty(), "entries of ALLOWED in crates/kumi/tests/ports.rs that excuse nothing any more; remove them:\n{}", stale.join("\n"));
}

#[test]
fn the_rule_sees_what_it_is_for() {
    for line in [
        r#"let s = start("auth", 18670, &[]);"#,
        r#".env("KUMI_ADDR", "127.0.0.1:8123")"#,
        r#"let port = free_port(54420..54440);"#,
        r#"TcpListener::bind(("127.0.0.1", 4000))"#,
        r#"const HTTP: &str = "localhost:3000";"#,
        "port=${2:-5433}",
    ] {
        assert!(names_a_port(line).is_some(), "{line}");
    }
    for line in [
        r#".env("KUMI_ADDR", "127.0.0.1:0")"#,
        r#"TcpListener::bind("127.0.0.1:0")"#,
        r#"KumiClient("http://127.0.0.1:9")"#,
        r#"let mut buf = [0u8; 16384];"#,
        r#"std::thread::sleep(Duration::from_millis(2600));"#,
        r#"let port = listener.local_addr().unwrap().port();"#,
        r#"assert_eq!(n, 20_000); let big = 1_048_576usize;"#,
        r#"format!("127.0.0.1:{port}")"#,
        r#"("http = [\"api.example.com:8443\"]", "is not a host name"),"#,
    ] {
        assert_eq!(names_a_port(line), None, "{line}");
    }
}
