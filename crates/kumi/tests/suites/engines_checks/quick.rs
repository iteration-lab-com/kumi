//! `kumi test --quick` and what `kumi test` says of the interpreter: what each command
//! proves, in which words, and that the interpreter is never taken for the judge.
//!
//! - Every body of `fixtures/probe/illtyped` is rejected by the compiler's half of
//!   `--quick`, whatever the interpreter made of it.
//! - A failure the interpreter finds is reported in the words of the compiled test, and
//!   the two engines fail the same tests for the same reasons.
//! - A script the interpreter does not run gets its shard's compiled tests.
//! - What the interpreter found is kept per script, under everything its tests read, and is
//!   never a test result.
//! - A difference between the engines' verdicts is E901, and the compiled result stands.
//!
//!   cargo test -p kumi --test quick -- --nocapture
use crate::fixtures;
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String, String) {
    let mut cmd = Command::new(kumi_bin());
    cmd.args(args).arg("--dir").arg(dir);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run kumi");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Whether it succeeded, and everything it printed.
fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let (ok, out, err) = kumi_env(dir, args, &[]);
    (ok, format!("{out}{err}"))
}

/// The JSON line of one event, from `--json` output.
fn event<'a>(out: &'a str, name: &str) -> &'a str {
    out.lines().find(|l| l.starts_with(&format!("{{\"event\":\"{name}\""))).unwrap_or_else(|| panic!("no `{name}` line:\n{out}"))
}

/// The strings of the JSON array after `"key":` in `line`.
fn list(line: &str, key: &str) -> Vec<String> {
    let at = line.find(&format!("\"{key}\":[")).unwrap_or_else(|| panic!("no list `{key}` in {line}")) + key.len() + 4;
    let end = line[at..].find(']').unwrap() + at;
    line[at..end].split(',').filter(|s| !s.is_empty()).map(|s| s.trim_matches('"').to_string()).collect()
}

const TOML: &str = "name = \"desk\"\nseed = \"seed.sql\"\n\n[[invariant]]\nname = \"no subject starts or ends with a space\"\nsql = \"SELECT COUNT(*) FROM tickets WHERE subject != TRIM(subject)\"\nis = 0\n";
const SCHEMA: &str =
    "CREATE TABLE tickets (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, subject TEXT NOT NULL);\nCREATE INDEX tickets_owner ON tickets (owner_id);\n";
const SEED: &str = "INSERT INTO tickets (id, owner_id, subject) VALUES (1, 1, 'Printer'), (2, 2, 'Login');\n";
const OPEN: &str = r#"kind = "action"
route = "POST /tickets"
actor = "user"

[input]
subject = { type = "text", max = 40 }

[output]
id = "int"
mine = "int"

[errors]
blank = 400

[effects]
write = ["tickets"]

[query.add]
sql = "INSERT INTO tickets (owner_id, subject) VALUES (:owner_id, :subject)"
args = { owner_id = "int", subject = "text" }
returns = "id"

[query.mine]
sql = "SELECT COUNT(*) FROM tickets WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"

[[example]]
name = "opens a ticket"
input = { subject = "Screen" }
ok = { id = 1, mine = 1 }
db = [{ sql = "SELECT subject FROM tickets WHERE id = 1", is = "Screen" }]

[[example]]
name = "refuses a blank subject"
input = { subject = "   " }
err = "blank"
"#;
/// Right: a subject of spaces is refused.
const RIGHT: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let subject = input.subject.trim();\n    if subject.is_empty() {\n        return Err(Error::Blank);\n    }\n    let id = cx.db.add(cx.actor.id, subject)?;\n    Ok(Output { id, mine: cx.db.mine(cx.actor.id)? })\n}\n";
/// Wrong in behaviour only: valid Rust that stores the subject as it came, spaces and all.
const UNTRIMMED: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let subject = input.subject.as_str();\n    if subject.is_empty() {\n        return Err(Error::Blank);\n    }\n    let id = cx.db.add(cx.actor.id, subject)?;\n    Ok(Output { id, mine: cx.db.mine(cx.actor.id)? })\n}\n";
/// Right, written with a `HashSet` it walks through: outside what the interpreter runs.
const WALKS_A_SET: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let subject = input.subject.trim();\n    if subject.is_empty() {\n        return Err(Error::Blank);\n    }\n    let mut seen: HashSet<char> = HashSet::new();\n    for c in subject.chars() {\n        seen.insert(c);\n    }\n    let mut letters = 0i64;\n    for _ in seen.iter() {\n        letters += 1;\n    }\n    let _ = letters;\n    let id = cx.db.add(cx.actor.id, subject)?;\n    Ok(Output { id, mine: cx.db.mine(cx.actor.id)? })\n}\n";
/// Behaves on every path the tests take, and is not valid Rust: `subject` is moved, then used.
const MOVED: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let subject = input.subject.trim().to_string();\n    if subject.is_empty() {\n        return Err(Error::Blank);\n    }\n    let kept = subject;\n    let id = cx.db.add(cx.actor.id, &subject)?;\n    let _ = kept;\n    Ok(Output { id, mine: cx.db.mine(cx.actor.id)? })\n}\n";

fn desk(name: &str, body: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", TOML);
    write(&dir, "schema.sql", SCHEMA);
    write(&dir, "seed.sql", SEED);
    script(&dir, "tickets/open", OPEN, body);
    dir
}

/// A cache of this test's own (the slow part, SQLite, borrowed from the one the tests otherwise use).
fn private_cache(name: &str) -> PathBuf {
    let dir = tmp(name);
    std::fs::create_dir_all(&dir).unwrap();
    let ambient =
        std::env::var_os("KUMI_CACHE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache/kumi"));
    if ambient.join("deps").is_dir() {
        std::os::unix::fs::symlink(ambient.join("deps").canonicalize().unwrap(), dir.join("deps")).unwrap();
    }
    dir
}

#[test]
fn quick_says_what_each_engine_proves_and_never_that_tests_passed() {
    let dir = desk("quick-words", RIGHT);
    let (ok, out, err) = kumi_env(&dir, &["test", "--quick"], &[]);
    assert!(ok, "{out}{err}");
    // The interpreter: how the script behaved. The compiler: whether the code is valid.
    assert!(err.contains("kumi test --quick: 3 examples and property tests of 1 script behaved as the spec says in kumi's interpreter"), "{err}");
    assert!(err.contains("kumi test --quick: the code is valid per the compiler: its check (`kumi check`) accepts 1 shard"), "{err}");
    // The last line: what was shown by whom, and that it is not the verdict.
    let last = out.lines().last().unwrap_or_default();
    assert!(last.starts_with("kumi test --quick: ok · behaviour of 1 script by kumi's interpreter · validity by the compiler · the interpreter's part is not a test result: run `kumi test` for the verdict"), "{out}");
    // Nowhere the words of a test result.
    for word in ["passed", "tests ok", "tested"] {
        assert!(!format!("{out}{err}").contains(word), "`--quick` printed `{word}`:\n{out}{err}");
    }

    // The same distinctions as fields.
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(ok, "{out}");
    let interpreter = event(&out, "interpreter");
    assert!(interpreter.contains("\"engine\":\"interpreter\",\"proves\":\"behaviour\",\"is_verdict\":false,\"preliminary\":false,\"ok\":true,\"scripts_run\":1,\"scripts_remembered\":1,\"behaved\":3,\"failed\":[],\"not_run\":[]"), "{out}");
    assert!(
        event(&out, "compiler").contains("\"engine\":\"compiler\",\"proves\":\"validity\",\"is_verdict\":false,\"ok\":true,\"shards\":1,\"rejected\":[]"),
        "{out}"
    );
    assert!(
        event(&out, "summary").contains("\"command\":\"test --quick\",\"ok\":true,\"behaved\":true,\"valid\":true,\"compiled_tests\":\"not run\",\"is_verdict\":false,\"scripts_in_interpreter\":1,\"scripts_in_compiled_tests\":0,\"scripts_not_tested\":0,\"disagreements\":0"),
        "{out}"
    );

    // `kumi test` is the verdict, in its own words, with the interpreter's result first and labelled.
    let (ok, out, err) = kumi_env(&dir, &["test", "--fresh"], &[]);
    assert!(ok, "{out}{err}");
    assert!(err.contains("kumi test: preliminary: 3 examples and property tests of 1 script behaved as the spec says in kumi's interpreter"), "{err}");
    assert!(err.contains("the compiled tests decide"), "{err}");
    assert!(out.contains("kumi test: ok") && out.contains("3 tests passed (1 shards run, 0 unchanged)"), "{out}");
    // With nothing changed, nothing is run again in either engine.
    let (ok, out, err) = kumi_env(&dir, &["test"], &[]);
    assert!(ok && out.contains("3 tests passed (0 shards run, 1 unchanged)") && !err.contains("preliminary"), "{out}{err}");
    // As a field: the interpreter's line says it is preliminary and not the verdict.
    let (ok, out) = kumi(&dir, &["test", "--fresh", "--json"]);
    assert!(ok && event(&out, "interpreter").contains("\"is_verdict\":false,\"preliminary\":true,\"ok\":true"), "{out}");

    // `--quick` on any other command is refused, not ignored: a build is always compiled.
    for command in ["build", "check", "serve"] {
        let (ok, out) = kumi(&dir, &[command, "--quick"]);
        assert!(!ok && out.contains("kumi: --quick goes with `kumi test` and `kumi replay` only"), "{command}: {out}");
    }
    // A filter means in `--quick` what it means in `kumi test`.
    let (ok, out) = kumi(&dir, &["test", "--quick", "tickets/open"]);
    assert!(ok && out.contains("3 examples and property tests of 1 script behaved"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick", "example_2"]);
    assert!(ok && out.contains("1 example or property test of 1 script behaved"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick", "no_such_test"]);
    assert!(!ok && out.contains("nothing was run: no test matches `no_such_test`"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_failure_is_reported_alike_by_both_engines_and_quick_fails_on_it() {
    let dir = desk("quick-fails", UNTRIMMED);
    // The compiled tests: the verdict.
    let (ok, compiled) = kumi(&dir, &["test"]);
    assert!(!ok, "{compiled}");
    let example = "scripts/tickets/open/spec.toml, example `refuses a blank subject`: the example expects error `blank`, but the script succeeded with Output { id: 1, mine: 1 } (called as actor id 1 with role `user`)";
    assert!(compiled.contains(example), "{compiled}");
    // Before them, the interpreter's result, as preliminary: the same two tests, the same reports.
    assert!(
        compiled.contains("kumi test: preliminary: 2 of 3 examples and property tests did not behave as the spec says in kumi's interpreter (above)"),
        "{compiled}"
    );
    assert!(
        compiled.contains(
            "kumi test: preliminary: `tickets/open::tests::example_2_refuses_a_blank_subject` did not behave as the spec says, in kumi's interpreter:"
        ),
        "{compiled}"
    );
    assert!(compiled.contains("kumi test: preliminary: `tickets/open::tests::property_random_inputs` did not behave"), "{compiled}");
    // Once in full, and once more in the last lines of the compiled run ("in short"). The
    // compiled tests' own report is left out only where it is the interpreter's word for word
    // (`quick::said_once`), so its absence is the two engines saying the same.
    assert_eq!(compiled.matches(example).count(), 2, "reported once, and once in short:\n{compiled}");
    assert!(!compiled.contains(" stdout ----"), "the two engines report a failure differently:\n{compiled}");
    // The property test's report: which sequence, which call, the inputs. Word for word the same from both.
    let from = compiled.find("property test, sequence").unwrap();
    let report: String = compiled[from..].lines().take(4).collect::<Vec<_>>().join("\n");
    assert!(report.contains("invariant broken: no subject starts or ends with a space") && report.contains("expected 0, got 1"), "{report}");
    assert_eq!(compiled.matches("property test, sequence").count(), 2, "{compiled}");
    // The whole report, to the line that ends it.
    assert_eq!(compiled.matches("The test makes the same calls on every run.").count(), 1, "{compiled}");
    // They agree, so nothing is said about a disagreement.
    assert!(!compiled.contains("E901"), "{compiled}");

    // `--quick`: the code is valid, the behaviour is not, and the command fails.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok, "{out}");
    assert!(out.contains(example), "{out}");
    assert!(out.contains("kumi test --quick: 2 of 3 examples and property tests did not behave as the spec says in kumi's interpreter (above)"), "{out}");
    assert!(out.contains("kumi test --quick: the code is valid per the compiler"), "{out}");
    assert!(out.contains("kumi test --quick: failed · behaviour of 1 script by kumi's interpreter"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(!ok && event(&out, "summary").contains("\"ok\":false,\"behaved\":false,\"valid\":true"), "{out}");
    assert!(
        event(&out, "interpreter").contains("\"ok\":false")
            && event(&out, "interpreter").contains("{\"test\":\"tickets/open::tests::example_2_refuses_a_blank_subject\",\"message\":"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn code_the_compiler_rejects_fails_quick_however_it_behaves() {
    // It behaves as the spec says on every path the tests take: the interpreter has no complaint.
    let dir = desk("quick-moved", MOVED);
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok, "`--quick` accepted code that does not compile:\n{out}");
    assert!(out.contains("3 examples and property tests of 1 script behaved as the spec says in kumi's interpreter"), "{out}");
    assert!(out.contains("borrow of moved value: `subject`"), "{out}");
    assert!(out.contains("kumi test --quick: the code is not valid: the compiler's check rejects 1 shard (tickets) (messages above)"), "{out}");
    assert!(out.contains("kumi test --quick: failed"), "{out}");
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(!ok && event(&out, "summary").contains("\"ok\":false,\"behaved\":true,\"valid\":false"), "{out}");
    // `kumi test` fails too, and its preliminary line is all the interpreter gets to say.
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok && out.contains("kumi test: preliminary:") && out.contains("kumi: failed") && !out.contains("tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The 24 bodies of `fixtures/probe/illtyped`: mistakes that are easy to make and that the
/// compiler rejects. The interpreter runs two thirds of them without a complaint, which is
/// why it is never the judge: `--quick` fails on every one, through the compiler's half.
#[test]
fn quick_fails_on_every_body_the_compiler_rejects() {
    let dir = tmp("quick-illtyped");
    let names = fixtures::probe_app(&dir, "illtyped");
    assert_eq!(names.len(), 24);
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(!ok, "{out}");
    // Each body is a shard of its own, and the compiler's half names every one of them.
    let compiler = event(&out, "compiler");
    assert!(compiler.contains("\"proves\":\"validity\",\"is_verdict\":false,\"ok\":false"), "{compiler}");
    assert_eq!(list(compiler, "rejected"), names, "not every ill-typed body was rejected by the compiler's half:\n{compiler}");
    assert_eq!(list(compiler, "skipped"), Vec::<String>::new(), "{compiler}");
    // What the interpreter made of them: most ran, and every test of those behaved.
    let interpreter = event(&out, "interpreter");
    let behaved = names.iter().filter(|n| !interpreter.contains(&format!("{{\"script\":\"{n}/x\",\"reason\":"))).count();
    assert!(interpreter.contains("\"failed\":[]"), "{interpreter}");
    assert_eq!(behaved, 16, "docs/how-it-works.md says the interpreter runs 16 of the 24 to the end:\n{interpreter}");
    assert!(interpreter.contains(&format!("\"scripts_run\":{behaved},\"scripts_remembered\":0,\"behaved\":{}", behaved * 3)), "{interpreter}");
    // The summary: not ok, not valid, and the scripts neither engine tested are counted as such.
    let summary = event(&out, "summary");
    assert!(summary.contains("\"ok\":false,\"behaved\":true,\"valid\":false,\"compiled_tests\":\"not run\",\"is_verdict\":false"), "{summary}");
    assert!(
        summary.contains(&format!("\"scripts_in_interpreter\":{behaved},\"scripts_in_compiled_tests\":0,\"scripts_not_tested\":{}", 24 - behaved)),
        "{summary}"
    );

    // One alone, in words: behaved, not valid, failed.
    let one = tmp("quick-illtyped-one");
    write(&one, "kumi.toml", &std::fs::read_to_string(dir.join("kumi.toml")).unwrap());
    write(&one, "schema.sql", &std::fs::read_to_string(dir.join("schema.sql")).unwrap());
    write(&one, "seed.sql", &std::fs::read_to_string(dir.join("seed.sql")).unwrap());
    let from = dir.join("scripts/missing_mut/x");
    script(&one, "missing_mut/x", &std::fs::read_to_string(from.join("spec.toml")).unwrap(), &std::fs::read_to_string(from.join("body.rs")).unwrap());
    let (ok, out) = kumi(&one, &["test", "--quick"]);
    assert!(!ok, "{out}");
    assert!(out.contains("3 examples and property tests of 1 script behaved as the spec says in kumi's interpreter"), "{out}");
    assert!(out.contains("the code is not valid: the compiler's check rejects 1 shard (missing_mut)"), "{out}");
    for d in [dir, one] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_script_the_interpreter_does_not_run_gets_its_shards_compiled_tests() {
    let dir = desk("quick-fallback", WALKS_A_SET);
    // A second shard the interpreter runs.
    script(&dir, "other/open", &OPEN.replace("POST /tickets", "POST /other"), RIGHT);
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "{out}");
    assert!(out.contains("kumi test --quick: `tickets/open` was not run by kumi's interpreter: iterating a HashMap or HashSet"), "{out}");
    assert!(out.contains("3 examples and property tests of 1 script behaved as the spec says in kumi's interpreter · 1 script not run by it"), "{out}");
    // The slow way for that shard, and only for it, said as what it is.
    assert!(out.contains("kumi test --quick: compiled tests instead, for 1 shard (tickets): 3 tests passed"), "{out}");
    assert!(
        out.contains(
            "kumi test --quick: ok · behaviour of 1 script by kumi's interpreter, 1 script tested by compiled tests instead · validity by the compiler"
        ),
        "{out}"
    );
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(ok, "{out}");
    assert!(
        event(&out, "interpreter")
            .contains("\"scripts_run\":1,\"scripts_remembered\":2,\"behaved\":3,\"failed\":[],\"not_run\":[{\"script\":\"tickets/open\",\"reason\":\"iterating a HashMap or HashSet"),
        "{out}"
    );
    assert!(event(&out, "compiled_tests").contains("\"engine\":\"compiled\",\"proves\":\"tests\",\"is_verdict\":true,\"why\":\"scripts the interpreter does not run\",\"shards\":[\"tickets\"],\"ok\":true,\"passed\":3"), "{out}");
    assert!(event(&out, "summary").contains("\"ok\":true,\"behaved\":true,\"valid\":true,\"compiled_tests\":\"passed\",\"is_verdict\":false,\"scripts_in_interpreter\":1,\"scripts_in_compiled_tests\":1"), "{out}");

    // When the compiled tests of that shard fail, `--quick` fails.
    write(&dir, "scripts/tickets/open/body.rs", &WALKS_A_SET.replace("let subject = input.subject.trim();", "let subject = input.subject.as_str();"));
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok, "{out}");
    assert!(out.contains("kumi test --quick: compiled tests instead, for 1 shard (tickets): failed (above)"), "{out}");
    assert!(out.contains("the example expects error `blank`, but the script succeeded"), "{out}");

    // In `kumi test` the script is simply tested: the interpreter's line says what it left out.
    write(&dir, "scripts/tickets/open/body.rs", WALKS_A_SET);
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("6 tests passed"), "{out}");
    assert!(out.contains("kumi test: preliminary: `tickets/open` was not run by kumi's interpreter"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What the interpreter found for a script is kept in the checkout, under a key of everything
/// its tests read, so that the next run interprets the edited scripts only. It is not a test
/// result and is never taken for one.
#[test]
fn what_the_interpreter_found_is_kept_per_script_and_never_as_a_test_result() {
    let dir = desk("quick-memory", RIGHT);
    script(&dir, "other/open", &OPEN.replace("POST /tickets", "POST /other"), RIGHT);
    let cache = private_cache("quick-memory-cache");
    let cache_s = cache.to_string_lossy().into_owned();
    let env = [("KUMI_CACHE", cache_s.as_str())];
    let passes = |cache: &Path| -> usize {
        let has_pass =
            |e: &std::fs::DirEntry| std::fs::read_dir(e.path()).into_iter().flatten().flatten().any(|f| f.file_name().to_string_lossy().starts_with("pass"));
        std::fs::read_dir(cache.join("art")).into_iter().flatten().flatten().filter(has_pass).count()
    };
    let quick = |args: &[&str]| -> String {
        let (ok, out, err) = kumi_env(&dir, args, &env);
        assert!(ok, "{out}{err}");
        assert!(err.contains("6 examples and property tests of 2 scripts behaved as the spec says in kumi's interpreter"), "{err}");
        err
    };
    const BEFORE: &str = "as found before";
    // The first run interprets both scripts; the second neither, and says so.
    assert!(!quick(&["test", "--quick"]).contains(BEFORE));
    assert!(quick(&["test", "--quick"]).contains("2 scripts as found before (nothing they read has changed)"));
    // `--fresh` believes nothing.
    assert!(!quick(&["test", "--quick", "--fresh"]).contains(BEFORE));
    // An edit to one script: that one is interpreted, the other is not.
    write(&dir, "scripts/tickets/open/body.rs", &format!("// a comment\n{RIGHT}"));
    assert!(quick(&["test", "--quick"]).contains("1 script as found before (nothing it reads has changed)"));
    write(&dir, "scripts/other/open/spec.toml", &OPEN.replace("POST /tickets", "POST /other").replace("max = 40", "max = 41"));
    assert!(quick(&["test", "--quick"]).contains("1 script as found before"));
    // What every script's tests read: the schema, the seed, an invariant of the app.
    for (file, text) in [
        ("schema.sql", format!("{SCHEMA}CREATE TABLE more (id INTEGER PRIMARY KEY);\n")),
        ("seed.sql", format!("{SEED}INSERT INTO tickets (id, owner_id, subject) VALUES (3, 3, 'Fan');\n")),
        ("kumi.toml", TOML.replace("no subject starts", "no subject begins")),
    ] {
        write(&dir, file, &text);
        assert!(!quick(&["test", "--quick"]).contains(BEFORE), "a change to {file} left the interpreter's results standing");
        assert!(quick(&["test", "--quick"]).contains("2 scripts as found before"));
    }

    // None of it is a test result: the cache of passed tests holds nothing, and the compiled
    // tests have everything still to do. They are what is remembered as passed.
    assert_eq!(passes(&cache), 0, "`--quick` left a test result in the cache");
    let (ok, out, err) = kumi_env(&dir, &["test"], &env);
    assert!(ok && out.contains("6 tests passed (2 shards run, 0 unchanged)"), "{out}{err}");
    assert!(err.contains("kumi test: preliminary: 6 examples and property tests of 2 scripts behaved") && err.contains("2 scripts as found before"), "{err}");
    assert_eq!(passes(&cache), 2);
    // A build runs on compiled code whatever `--quick` said before it.
    write(&dir, "scripts/tickets/open/body.rs", MOVED);
    let (ok, _, _) = kumi_env(&dir, &["test", "--quick", "example_1"], &env);
    assert!(!ok);
    let (ok, out, err) = kumi_env(&dir, &["build"], &env);
    assert!(!ok && err.contains("borrow of moved value"), "{out}{err}");
    for d in [dir, cache] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The two engines' verdicts are compared whenever `kumi test` has both. A difference is
/// error E901, which blames kumi and not the script, and the compiled result stands: the
/// command exits by it. The difference is planted here by changing what the interpreter is
/// remembered to have found, since no script is known on which the engines differ.
#[test]
fn a_difference_between_the_engines_is_reported_and_the_compiled_result_stands() {
    let planted = |dir: &Path, change: &dyn Fn(&str) -> String| {
        let file = dir.join(".kumi/interp/tickets.open");
        let kept = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let changed = change(&kept);
        assert_ne!(kept, changed, "nothing was planted in:\n{kept}");
        std::fs::write(&file, changed).unwrap();
    };
    // A cache of this test's own: with a pass of these shards remembered from another run,
    // no compiled test would run and there would be nothing to compare.
    let cache = private_cache("quick-differ-cache");
    let cache_s = cache.to_string_lossy().into_owned();
    let run = |dir: &Path, args: &[&str]| kumi_env(dir, args, &[("KUMI_CACHE", cache_s.as_str())]);
    // The compiled tests pass; the interpreter is made to say that the first example failed.
    let dir = desk("quick-differ-pass", RIGHT);
    let (ok, out, err) = run(&dir, &["test", "--quick"]);
    assert!(ok, "{out}{err}");
    planted(&dir, &|kept| {
        kept.replace("behaved\topen::tests::example_1_opens_a_ticket\t", "failed\topen::tests::example_1_opens_a_ticket\tplanted by the test")
    });
    let (ok, out, err) = run(&dir, &["test"]);
    assert!(ok, "`kumi test` did not exit by the compiled result:\n{out}{err}");
    assert!(out.contains("kumi test: ok") && out.contains("3 tests passed (1 shards run, 0 unchanged)"), "{out}");
    assert!(
        err.contains("error[E901] scripts/tickets/open/spec.toml: kumi's two engines disagree on `tickets/open::tests::example_1_opens_a_ticket`: the compiled test passed, and in the interpreter it failed (planted by the test). The compiled result stands"),
        "{err}"
    );
    assert!(err.contains("fix: nothing in the script: this is a fault in kumi's interpreter. Please report it with the script's spec.toml and body.rs; `kumi engines tickets/open` prints the first call where the two differ."), "{err}");
    assert_eq!(err.matches("error[E901]").count(), 1, "{err}");
    let _ = std::fs::remove_dir_all(dir);

    // The compiled tests fail; the interpreter is made to say that everything behaved.
    let dir = desk("quick-differ-fail", UNTRIMMED);
    let (ok, out, err) = run(&dir, &["test", "--quick"]);
    assert!(!ok, "{out}{err}");
    planted(&dir, &|kept| {
        kept.lines()
            .map(|l| if l.starts_with("failed\t") { format!("behaved\t{}\t", l.split('\t').nth(1).unwrap()) } else { l.to_string() })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    });
    let (ok, out, err) = run(&dir, &["test", "--json"]);
    let out = format!("{out}{err}");
    assert!(!ok, "`kumi test` did not exit by the compiled result:\n{out}");
    assert!(event(&out, "interpreter").contains("\"preliminary\":true,\"ok\":true"), "{out}");
    let differ: Vec<&str> = out.lines().filter(|l| l.starts_with("{\"code\":\"E901\"")).collect();
    assert_eq!(differ.len(), 2, "{out}");
    assert!(differ[0].contains("tickets/open::tests::example_2_refuses_a_blank_subject`: the compiled test failed, and in the interpreter it behaved as the spec says. The compiled result stands"), "{out}");
    assert!(
        differ[1].contains("tickets/open::tests::property_random_inputs`: the compiled test failed, and in the interpreter it behaved as the spec says"),
        "{out}"
    );
    for d in [dir, cache] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// `kumi test` is the verdict and does not wait for a preliminary one: an interpreter that
/// is still running well after the compiled tests are in is stopped, says nothing, and
/// nothing of the stopped run is kept.
#[test]
fn kumi_test_does_not_wait_for_a_slow_interpreter() {
    // Valid, and slow to interpret: about four million steps per call, and a property test makes 64.
    let slow = RIGHT.replace(
        "    let id = cx.db.add",
        "    let mut busy = 0i64;\n    for i in 0..600_000i64 {\n        busy += i % 7;\n    }\n    let _ = busy;\n    let id = cx.db.add",
    );
    assert_ne!(slow, RIGHT);
    let dir = desk("quick-slow", &slow);
    let started = std::time::Instant::now();
    // `--fresh`: the compiled tests run now, whatever another run of this test left remembered.
    let (ok, out, err) = kumi_env(&dir, &["test", "--fresh"], &[]);
    let took = started.elapsed();
    assert!(ok && out.contains("3 tests passed (1 shards run, 0 unchanged)"), "{out}{err}");
    assert!(!err.contains("preliminary") && !err.contains("interpreter"), "after {took:?}:\n{err}");
    assert!(!dir.join(".kumi/interp/tickets.open").exists(), "a stopped run was kept");
    // Asked for by itself, the interpreter does run it: one example is one call.
    let (ok, out) = kumi(&dir, &["test", "--quick", "example_1"]);
    assert!(ok && out.contains("1 example or property test of 1 script behaved"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The spec format grows: an example gets a key for something new to expect, an input a new
/// type, the app a new setting. The interpreter runs only specs made of keys and types it has
/// been taught (`interp/known.rs`); with anything else written there it does not run the
/// script, says which key, and the compiled tests run instead. Never skipped, never guessed.
/// `KUMI_INTERP_UNTAUGHT` takes an entry off its list, which is how a key it "has never
/// heard of" is made here: the unit tests of `known.rs` hold the same for keys that do not
/// exist yet.
#[test]
fn a_spec_key_or_type_the_interpreter_was_not_taught_is_not_run_and_never_guessed() {
    let dir = desk("quick-untaught", RIGHT);
    script(
        &dir,
        "other/open",
        &OPEN.replace("POST /tickets", "POST /other").replace("db = [{ sql = \"SELECT subject FROM tickets WHERE id = 1\", is = \"Screen\" }]\n", ""),
        RIGHT,
    );
    let run = |args: &[&str], untaught: &str| {
        let (ok, out, err) = kumi_env(&dir, args, &[("KUMI_INTERP_UNTAUGHT", untaught)]);
        (ok, format!("{out}{err}"))
    };
    // Taught everything: both scripts run, and what was found is kept.
    let (ok, out) = run(&["test", "--quick"], "");
    assert!(ok && out.contains("6 examples and property tests of 2 scripts behaved"), "{out}");

    // An example key: only `tickets/open` has a `db` check. It is not run, whatever was kept
    // for it a moment ago, and its shard's compiled tests run; the other script is untouched.
    let (ok, out) = run(&["test", "--quick"], "example.db:array");
    assert!(ok, "{out}");
    assert!(
        out.contains("kumi test --quick: `tickets/open` was not run by kumi's interpreter: spec.toml: `example.db` (an array), which kumi's interpreter has not been taught: it runs only what it knows the meaning of. The compiled tests know it"),
        "{out}"
    );
    assert!(out.contains("3 examples and property tests of 1 script behaved as the spec says in kumi's interpreter · 1 script not run by it"), "{out}");
    assert!(out.contains("kumi test --quick: compiled tests instead, for 1 shard (tickets): 3 tests passed"), "{out}");
    assert!(out.contains("behaviour of 1 script by kumi's interpreter, 1 script tested by compiled tests instead"), "{out}");
    let (ok, out) = run(&["test", "--quick", "--json"], "example.db:array");
    assert!(
        ok && event(&out, "interpreter").contains(
            "\"not_run\":[{\"script\":\"tickets/open\",\"reason\":\"spec.toml: `example.db` (an array), which kumi's interpreter has not been taught"
        ),
        "{out}"
    );
    assert!(event(&out, "summary").contains("\"scripts_in_interpreter\":1,\"scripts_in_compiled_tests\":1"), "{out}");

    // A type: both scripts take a text. Neither is run; nothing is said to have behaved.
    let (ok, out) = run(&["test", "--quick"], "input.*.type=text");
    assert!(ok, "{out}");
    assert!(
        out.contains("`other/open` was not run by kumi's interpreter: spec.toml: `input.*.type` is `text`, which kumi's interpreter has not been taught"),
        "{out}"
    );
    assert!(out.contains("kumi's interpreter ran no example or property test · 2 scripts not run by it"), "{out}");
    assert!(
        out.contains("compiled tests instead, for 2 shards (other, tickets): 6 tests passed")
            && out.contains("kumi test --quick: ok · 2 scripts tested by compiled tests"),
        "{out}"
    );
    assert!(!out.contains("behaved as the spec says") && !out.contains("behaviour of"), "{out}");

    // A setting of the app: then no script of it is run.
    let (ok, out) = run(&["test", "--quick"], "seed:string");
    assert!(ok, "{out}");
    assert_eq!(
        out.matches("was not run by kumi's interpreter: kumi.toml: `seed` (a string), which kumi's interpreter has not been taught").count(),
        2,
        "{out}"
    );
    assert!(out.contains("kumi test --quick: ok · 2 scripts tested by compiled tests"), "{out}");

    // When the compiled tests of such a script fail, `--quick` fails: not being run is not a pass.
    write(&dir, "scripts/tickets/open/body.rs", UNTRIMMED);
    let (ok, out) = run(&["test", "--quick"], "example.db:array");
    assert!(!ok && out.contains("compiled tests instead, for 1 shard (tickets): failed (above)"), "{out}");
    // And in `kumi test` the interpreter's line says what it left out; the verdict is the compiled one.
    write(&dir, "scripts/tickets/open/body.rs", RIGHT);
    let (ok, out) = run(&["test", "--fresh"], "example.db:array");
    assert!(
        ok && out.contains("kumi test: preliminary: `tickets/open` was not run by kumi's interpreter: spec.toml: `example.db` (an array)")
            && out.contains("6 tests passed"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The interpreter reads and runs a body by recursion. A body nested deeper than it follows
/// is "not run" like anything else it does not know: it must never run out of stack, which
/// would end the whole command, `kumi test` and its verdict included.
#[test]
fn a_body_nested_too_deep_is_not_run_and_the_command_lives() {
    let body = |value: &str| {
        format!(
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let subject = input.subject.trim();\n    if subject.is_empty() {{\n        return Err(Error::Blank);\n    }}\n    let one: i64 = {value};\n    let id = cx.db.add(cx.actor.id, subject)? + one - 1;\n    Ok(Output {{ id, mine: cx.db.mine(cx.actor.id)? }})\n}}\n"
        )
    };
    let dir = desk("quick-deep", RIGHT);
    // Deeper than the interpreter follows, and nothing to the compiler: the compiled tests run.
    for (value, why) in [
        (format!("{}1{}", "(".repeat(400), ")".repeat(400)), "code nested more than 300 deep"),
        (format!("1{}", " + 0".repeat(250)), "more than 200 operators in a row"),
        (format!("1i64{}", ".min(9)".repeat(250)), "more than 200 calls, fields or `?` in a row"),
        // Within both limits of the parser, and a tree of some 1,800 levels to evaluate.
        ((0..12).fold("1i64".to_string(), |e, _| format!("({e}{} + 0)", ".min(9)".repeat(150))), "expressions nested more than 1500 deep"),
    ] {
        write(&dir, "scripts/tickets/open/body.rs", &body(&value));
        let (ok, out) = kumi(&dir, &["test", "--quick"]);
        assert!(ok, "{why}:\n{out}");
        assert!(out.contains("`tickets/open` was not run by kumi's interpreter") && out.contains(why), "{why}:\n{out}");
        assert!(out.contains("compiled tests instead, for 1 shard (tickets): 3 tests passed"), "{why}:\n{out}");
    }
    // Just inside: it runs, on a stack that holds.
    write(&dir, "scripts/tickets/open/body.rs", &body(&(0..9).fold("1i64".to_string(), |e, _| format!("({e}{} + 0)", ".min(9)".repeat(150)))));
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok && out.contains("3 examples and property tests of 1 script behaved"), "{out}");
    // Far beyond anything: sixty thousand levels. The compiler may give up on it in its own
    // way; kumi reads it, says what the interpreter did not run, and ends with its summary.
    for value in [
        format!("{}1{}", "(".repeat(60_000), ")".repeat(60_000)),
        format!("{}1", "-".repeat(60_000)),
        format!("{}1{}", "{ ".repeat(40_000), " }".repeat(40_000)),
    ] {
        write(&dir, "scripts/tickets/open/body.rs", &body(&value));
        for args in [&["test", "--quick"][..], &["test"][..]] {
            let (_, out) = kumi(&dir, args);
            assert!(
                out.contains("`tickets/open` was not run by kumi's interpreter") && out.contains("code nested more than 300 deep"),
                "{args:?}:\n{}",
                &out[..out.len().min(3000)]
            );
            assert!(
                out.contains("kumi test --quick: ") && args.len() == 2 || out.contains("kumi test: ok") || out.contains("kumi: failed"),
                "{args:?}: kumi did not reach its last line:\n{}",
                &out[out.len().saturating_sub(1500)..]
            );
            assert!(!out.contains("fatal runtime error") || out.contains("rustc"), "{args:?}:\n{}", &out[out.len().saturating_sub(1500)..]);
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A compiled test that builds text until memory runs out takes its own process down, and
/// `kumi test` reports that. The interpreter runs inside the command, so it counts the
/// large values a call produces and stops following a call that produces too much: the
/// script is then "not run", and its compiled tests decide.
#[test]
fn a_call_that_builds_too_much_is_not_run_and_the_command_lives() {
    // A text of 1.2 MB, copied `COPIES` times, for one subject only (the first example's).
    // Nothing of it is kept, so the compiled code does it in a moment.
    let heavy = |copies: usize| {
        RIGHT.replace(
            "    let id = cx.db.add",
            &format!("    let mut seen = 0usize;\n    if subject == \"Screen\" {{\n        let big = \"x\".repeat(1_200_000);\n        for _ in 0..{copies} {{\n            seen += big.clone().len();\n        }}\n    }}\n    let _ = seen;\n    let id = cx.db.add"),
        )
    };
    assert_ne!(heavy(1), RIGHT);
    // A hundred copies: well inside what the interpreter follows.
    let dir = desk("quick-memory-guard", &heavy(100));
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok && out.contains("3 examples and property tests of 1 script behaved"), "{out}");
    // Five thousand: more than it follows. It says so, and the compiled tests run and pass.
    write(&dir, "scripts/tickets/open/body.rs", &heavy(5000));
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "{out}");
    assert!(out.contains("`tickets/open` was not run by kumi's interpreter: a call that builds more than 4 GB of large texts and lists"), "{out}");
    assert!(out.contains("compiled tests instead, for 1 shard (tickets): 3 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Every kind of thing an example can expect, each expectation wrong once: the interpreter
/// carries out the plan the generated tests are written from, so both engines must fail the
/// same examples, and `kumi test` (which compares their verdicts) must find no difference.
#[test]
fn every_kind_of_expectation_fails_alike_in_both_engines() {
    let dir = tmp("quick-expect");
    write(&dir, "kumi.toml", "name = \"expect\"\n\n[fixtures]\nbob = \"INSERT INTO people (id, name, admin) VALUES (2, 'Bob', 1)\"\n");
    write(&dir, "schema.sql", "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT NOT NULL, admin INTEGER NOT NULL);\n");
    write(&dir, "layouts/main.html", "<html><body>{{ content }}</body></html>\n");
    let act = r#"kind = "action"
route = "POST /act"
actor = "public"

[input]
name = { type = "text", max = 20 }
shout = { type = "bool", optional = true }

[output]
id = "int"
name = "text"
admin = "bool"
note = "text?"
half = "int?"

[errors]
taken = 409
empty = 400

[effects]
write = ["people"]
mail = true
session = true
jobs = ["act/later"]

[query.find]
sql = "SELECT id FROM people WHERE name = :name"
args = { name = "text" }
returns = "scalar:int?"
allow_scan = true

[query.add]
sql = "INSERT INTO people (name, admin) VALUES (:name, 0)"
args = { name = "text" }
returns = "id"

[[example]]
name = "all as expected"
fixtures = ["bob"]
input = { name = "Ann", shout = true }
ok = { id = 3, name = "ANN", admin = false, note = "new", half = 1 }
mails = 1
mail_contains = ["ann@example.com", "Welcome"]
jobs = 1
session = "signed_in"
db = [{ sql = "SELECT COUNT(*) FROM people", is = 2 }, { sql = "SELECT name FROM people WHERE id = 3", is = "Ann" }, { sql = "SELECT admin FROM people WHERE id = 2", is = true }]

[[example]]
name = "wrong int"
input = { name = "Ann" }
ok = { id = 7 }

[[example]]
name = "wrong text"
input = { name = "Ann" }
ok = { name = "Bob" }

[[example]]
name = "wrong bool"
input = { name = "Ann" }
ok = { admin = true }

[[example]]
name = "wrong optional text"
input = { name = "Ann" }
ok = { note = "old" }

[[example]]
name = "wrong optional int"
input = { name = "Ann" }
ok = { half = 9 }

[[example]]
name = "expects an error that does not come"
input = { name = "Ann" }
err = "taken"

[[example]]
name = "expects success and gets an error"
fixtures = ["bob"]
input = { name = "Bob" }
ok = {}

[[example]]
name = "expects another error"
fixtures = ["bob"]
input = { name = "Bob" }
err = "empty"

[[example]]
name = "wrong number of mails"
input = { name = "Ann" }
ok = {}
mails = 2

[[example]]
name = "mail without the text"
input = { name = "Ann" }
ok = {}
mail_contains = ["Goodbye"]

[[example]]
name = "wrong number of jobs"
input = { name = "Ann" }
ok = {}
jobs = 0

[[example]]
name = "wrong session change"
input = { name = "Ann" }
ok = {}
session = "signed_out"

[[example]]
name = "session expected unchanged"
input = { name = "Ann" }
ok = {}
session = "unchanged"

[[example]]
name = "wrong count in the database"
input = { name = "Ann" }
ok = {}
db = [{ sql = "SELECT COUNT(*) FROM people", is = 5 }]

[[example]]
name = "wrong text in the database"
input = { name = "Ann" }
ok = {}
db = [{ sql = "SELECT name FROM people WHERE id = 1", is = "Zed" }]

[[example]]
name = "wrong flag in the database"
input = { name = "Ann" }
ok = {}
db = [{ sql = "SELECT admin FROM people WHERE id = 1", is = true }]

[[example]]
name = "rows that do not load"
seed = "INSERT INTO nowhere (id) VALUES (1)"
input = { name = "Ann" }
ok = {}
"#;
    let act_body = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    if input.name.is_empty() {\n        return Err(Error::Empty);\n    }\n    if cx.db.find(&input.name)?.is_some() {\n        return Err(Error::Taken);\n    }\n    let id = cx.db.add(&input.name)?;\n    cx.mail.send(&format!(\"{}@example.com\", input.name.to_lowercase()), \"Welcome\", \"Hello\");\n    cx.jobs.act_later(0, id);\n    cx.session.sign_in(id, \"user\");\n    let name = if input.shout == Some(true) { input.name.to_uppercase() } else { input.name.clone() };\n    Ok(Output { id, name, admin: false, note: Some(\"new\".to_string()), half: Some(1) })\n}\n";
    script(&dir, "act/add", act, act_body);
    script(
        &dir,
        "act/later",
        "kind = \"job\"\n\n[input]\nid = \"int\"\n\n[output]\n\n[effects]\n\n[[example]]\nname = \"works\"\ninput = { id = 1 }\nok = {}\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n",
    );
    let page = r#"kind = "page"
route = "GET /people"
actor = "public"
title = "People"
layout = "main"

[input]

[output]
people = "rows:people"
first = "row?:first"

[effects]
read = ["people"]

[query.people]
sql = "SELECT id, name FROM people ORDER BY id"
returns = "many"
allow_scan = true

[query.first]
sql = "SELECT id, name FROM people ORDER BY id LIMIT 1"
returns = "one?"
allow_scan = true

[[example]]
name = "all as expected"
fixtures = ["bob"]
input = {}
ok = { people = 1, first = true }
html_contains = ["<li>Bob</li>"]

[[example]]
name = "wrong number of rows"
fixtures = ["bob"]
input = {}
ok = { people = 4 }

[[example]]
name = "row expected and absent"
input = {}
ok = { first = true }

[[example]]
name = "page without the text"
fixtures = ["bob"]
input = {}
ok = {}
html_contains = ["<li>Ann</li>"]
"#;
    script(
        &dir,
        "act/people",
        page,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { people: cx.db.people()?, first: cx.db.first()? })\n}\n",
    );
    write(&dir, "scripts/act/people/view.html", "<ul>{% for p in people %}<li>{{ p.name }}</li>{% end %}</ul>\n");

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(!ok, "{out}");
    // The compiled tests: per-script test binaries run independently (2 passed; 17 failed + 2 passed; 3 failed, plus passing `log` = 6 passed; 20 failed).
    let combined = out.contains("test result: FAILED. 6 passed; 20 failed");
    let split = out.contains("test result: FAILED. 2 passed; 17 failed") && out.contains("test result: FAILED. 2 passed; 3 failed");
    assert!(combined || split, "{out}");
    // The interpreter, before them: the same 20.
    assert!(
        out.contains("kumi test: preliminary: 20 of 26 examples and property tests did not behave as the spec says in kumi's interpreter (above)"),
        "{out}"
    );
    assert!(!out.contains("E901"), "the engines disagree on an expectation:\n{out}");
    // Each failing example is reported by both engines in the same words: once in full, since a
    // compiled report that differs from the interpreter's would be printed whole as well.
    assert!(!out.contains(" stdout ----"), "the two engines report a failure differently:\n{out}");
    for report in [
        "example `wrong int`: output `id`: the script gave 1, the example expects 7",
        "example `wrong text`: output `name`: the script gave \"Ann\", the example expects \"Bob\"",
        "example `wrong bool`: output `admin`: the script gave false, the example expects true",
        "example `wrong optional text`: output `note`: the script gave Some(\"new\"), the example expects Some(\"old\")",
        "example `wrong optional int`: output `half`: the script gave Some(1), the example expects Some(9)",
        "example `expects an error that does not come`: the example expects error `taken`, but the script succeeded with Output { id: 1, name: \"Ann\", admin: false, note: Some(\"new\"), half: Some(1) } (called as nobody signed in)",
        "example `expects success and gets an error`: the example expects success, but the script returned error `taken`: Taken (called as nobody signed in)",
        "example `expects another error`: the error: the script gave \"taken\", the example expects \"empty\"",
        "example `wrong number of mails`: number of mails queued: the script gave 1, the example expects 2",
        "example `mail without the text`: no queued mail contains \"Goodbye\"; queued: [Mail {",
        "example `wrong number of jobs`: number of jobs queued: the script gave 1, the example expects 0",
        "example `wrong session change`: the session change: the script gave false, the example expects true",
        "example `session expected unchanged`: the session change: the script gave false, the example expects true",
        "example `wrong count in the database`: db check `SELECT COUNT(*) FROM people`: the script gave 1, the example expects 5",
        "example `wrong text in the database`: db check `SELECT name FROM people WHERE id = 1`: the script gave \"Ann\", the example expects \"Zed\"",
        "example `wrong flag in the database`: db check `SELECT admin FROM people WHERE id = 1`: the script gave false, the example expects true",
        "example `rows that do not load`: its seed does not load into the schema: no such table: nowhere",
        "example `wrong number of rows`: number of rows in `people`: the script gave 1, the example expects 4",
        "example `row expected and absent`: whether `first` is present: the script gave false, the example expects true",
        "example `page without the text`: the page does not contain \"<li>Ann</li>\":",
    ] {
        // And once more in the last lines of the compiled run.
        assert_eq!(out.matches(report).count(), 2, "not reported alike by both engines: {report}\n{out}");
    }
    // And `--quick` fails on them from the interpreter alone.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok && out.contains("20 of 26 examples and property tests did not behave as the spec says in kumi's interpreter"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn interpreter_handles_byte_strings_utf16_and_math_consts() {
    let dir = tmp("interp_bytes_utf16_math");
    write(&dir, "kumi.toml", "name = \"mathbytes\"\n");
    write(&dir, "schema.sql", "");
    script(
        &dir,
        "calc/check",
        r#"kind = "page"
route = "GET /check"
actor = "public"
format = "json"

[input]
text = { type = "text", max = 40 }

[output]
byte_sum = "int"
raw_len = "int"
utf16_len = "int"
circle_deg = "int"
decoded = "text"

[[example]]
name = "ascii and emoji with math consts"
input = { text = "a😀" }
ok = { byte_sum = 258, raw_len = 3, utf16_len = 3, circle_deg = 360, decoded = "AB:bad\uFFFD" }
"#,
        r##"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let bytes = b"AB\x7f\n";
    let raw = br#"a"b"#;
    let byte_sum: i64 = bytes.iter().map(|b| *b as i64).sum::<i64>() - 10;
    let utf16_len = input.text.encode_utf16().count() as i64;
    let circle_deg = ((TAU / PI) * (FRAC_PI_2 / FRAC_PI_4) * 90.0).round() as i64;
    let ok_str = String::from_utf8(vec![b'A', b'B']).unwrap_or_default();
    let lossy = String::from_utf8_lossy(b"bad\xff").into_owned();
    let _ = (E, SQRT_2, LN_2, LN_10);
    Ok(Output { byte_sum, raw_len: raw.len() as i64, utf16_len, circle_deg, decoded: format!("{ok_str}:{lossy}") })
}
"##,
    );
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(ok, "quick failed:\n{out}");
    assert!(
        out.contains(r#""scripts_in_interpreter":1"#) && out.contains(r#""scripts_in_compiled_tests":0"#),
        "script should run in interpreter without fallback:\n{out}"
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && !out.contains("E901"), "compiled test failed or disagreed with interpreter:\n{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn named_helper_imports_run_in_both_engines() {
    let dir = desk(
        "quick-import",
        r#"use helpers::labels::{trimmed as clean, rank as money};
use helpers::labels::is_blank;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let subject = clean(&input.subject);
    if is_blank(subject) {
        return Err(Error::Blank);
    }
    let mut keys = vec![3i64, 1, 2];
    keys.sort_by(|x, y| money(*x).cmp(&money(*y)));
    let id = cx.db.add(cx.actor.id, subject)?;
    Ok(Output { id: id + keys[0] - 3, mine: cx.db.mine(cx.actor.id)? })
}
"#,
    );
    write(
        &dir,
        "helpers/labels.rs",
        r#"pub fn trimmed(s: &str) -> &str { s.trim() }
pub fn is_blank(s: &str) -> bool { s.is_empty() }
pub fn rank(n: i64) -> i64 {
    let cfg = Some(n);
    let Some(alloc) = cfg else { return 0 };
    -alloc
}
"#,
    );
    let (ok, out) = kumi(&dir, &["test", "--quick", "--json"]);
    assert!(ok && event(&out, "interpreter").contains("\"scripts_run\":1") && event(&out, "interpreter").contains("\"not_run\":[]"), "{out}");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && event(&out, "engines").contains("\"scripts_identical\":1"), "{out}");
}
