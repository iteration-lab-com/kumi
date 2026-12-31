//! Fuzz target: `spec.toml`, `kumi.toml`, `view.html` and page titles, through the `kumi`
//! binary (`src/spec.rs`, `src/tmpl.rs`, and what `codegen.rs` does with their text).
//!
//! The example app is copied, and hundreds of scripts are added to the copy, each a copy of
//! one of its scripts with the spec, the view or the title changed the way a careless or
//! hostile author would change it: lines dropped and doubled, values of the wrong kind,
//! unknown keys, tags left open, bytes changed. One `kumi check --json` then reads them all.
//!
//! What must hold:
//!
//! 1. The check ends by itself with its answer: no panic, no crash, exit code 1.
//! 2. Every problem names a file of the app that exists.
//! 3. A problem says how to fix it: every one has a fix line (`WITHOUT_FIX` below is empty).
//! 4. Text from a spec never becomes code: an app whose free text (docs, messages, names,
//!    titles, SQL comments) is full of quotes, line breaks and comment marks still builds and
//!    passes its tests, and the statement hidden in that text never runs.
//!
//! The named tests at the end are the inputs that once broke a property.
#[path = "../../kumi-rt/tests/fuzzkit/mod.rs"]
mod fuzzkit;
mod tmpkit;

use fuzzkit::{below, mutate, one_in, pick};
use kumi_rt::json::{self, Json};
use kumi_rt::run::Rng;
use std::path::{Path, PathBuf};
use std::process::Command;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        if name == ".kumi" {
            continue;
        }
        if path.is_dir() {
            copy_dir(&path, &to.join(&name));
        } else {
            std::fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// A copy of the example app in a folder of its own.
fn app(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-fuzz-spec-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&example(), &dir);
    dir
}

struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

fn kumi(dir: &Path, args: &[&str]) -> Ran {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    Ran { code: out.status.code(), out: String::from_utf8_lossy(&out.stdout).into_owned(), err: String::from_utf8_lossy(&out.stderr).into_owned() }
}

/// The codes of diagnostics that say what is wrong and not how to fix it: none. Every problem
/// the spec checks print comes with a fix line that says what to write, and a new check comes
/// with one too, so this list stays empty.
const WITHOUT_FIX: &[&str] = &[];

/// What `kumi check --json` said, checked: it ended by itself, and every problem names a
/// file that exists. Returns `(code, file, has a fix)` per problem.
fn problems(dir: &Path) -> Vec<(String, String, bool)> {
    let ran = kumi(dir, &["check", "--json"]);
    assert!(!ran.err.contains("panicked") && !ran.err.contains("overflowed its stack"), "the check crashed:\n{}", &ran.err[..ran.err.len().min(3000)]);
    assert_eq!(ran.code, Some(1), "the check did not end with exit code 1:\n{}", &ran.err[..ran.err.len().min(3000)]);
    let mut list = Vec::new();
    for line in ran.out.lines().filter(|l| l.starts_with('{')) {
        let j = json::parse(line).unwrap_or_else(|e| panic!("a diagnostic that is not JSON ({e}): {line}"));
        let (Some(code), Some(file), Some(message)) =
            (j.get("code").and_then(Json::as_str), j.get("file").and_then(Json::as_str), j.get("message").and_then(Json::as_str))
        else {
            panic!("a diagnostic without code, file or message: {line}")
        };
        assert!(code.len() == 4 && code.starts_with('E') && code[1..].bytes().all(|b| b.is_ascii_digit()), "an odd code: {line}");
        assert!(!message.trim().is_empty(), "an empty message: {line}");
        // `file` or `file:line`.
        let path = file.rsplit_once(':').filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit())).map_or(file, |(p, _)| p);
        assert!(!path.is_empty() && dir.join(path).exists(), "a problem that names no file of the app: {line}");
        let fix = j.get("fix").and_then(Json::as_str).is_some_and(|f| !f.trim().is_empty());
        assert!(fix || WITHOUT_FIX.contains(&code), "a problem with no fix line, under a code that always had one: {line}");
        list.push((code.to_string(), file.to_string(), fix));
    }
    assert!(!list.is_empty(), "exit code 1 and no problem printed:\n{}", ran.err);
    list
}

// ---------------------------------------------------------------- changing a spec

#[rustfmt::skip]
const VALUES: &[&str] = &[
    "5", "-1", "true", "\"\"", "[]", "{}", "[[1]]", "\"x\"", "99999999999999999999", "1e9", "nan", "inf", "1979-05-27", "\"a\\nb\"", "\"\\u0000\"", "{ type = \"text\" }", "{ type = \"blob\", max = -1 }",
    "{ type = \"int\", min = 9, max = 1 }", "{ status = 200 }", "{ status = \"x\", message = 5 }", "\"role:\"", "\"role:a,b\"", "[\"role:a\"]", "\"GET\"", "\"GET /a b\"", "\"POST /_kumi/x\"", "\"DELETE /:id/:id\"",
    "\"../../etc/passwd\"", "\"/static/../x\"", "\"every 0s\"", "\"daily 25:61\"", "\"* * * * *\"", "\"0 0 31 2 *\"", "\"row:nothing\"", "\"rows:\"", "\"scalar:blob\"", "\"one??\"", "\"int??\"", "'''\nmulti\n'''",
    "\"{{ nope }}\"", "\"{% if %}\"", "\"{{\"", "\"SELECT 1; DROP TABLE users\"", "\"PRAGMA foreign_keys = off\"", "\"ATTACH DATABASE '/tmp/x' AS x\"", "\"SELECT :a :a :b\"", "[\"users.id = input.nope\"]",
    "\"key\"", "\"list:int?\"", "\"list:text?\"", "\"list:float?\"", "\"list:bool?\"", "\"list:uuid?\"", "{ type = \"list:int?\", max_items = 5 }", "{ type = \"list:text?\", max = 20, max_items = -1 }",
    "[\"by_id\", \"missing\"]", "[\"by_id\", \"by_id\"]", "[\"env:WEBHOOK_HOSTS\"]", "[\"env:\"]", "[\"env:KUMI_HTTP\"]", "[\"env:lower\"]", "{ host = \"a.example\", follow_redirects = true }",
    "\"SELECT id FROM invoices WHERE id = ANY(:ids)\"", "\"SELECT id FROM invoices WHERE id = aNy ( :ids )\"", "\"choose\"",
];
#[rustfmt::skip]
const LINES: &[&str] = &[
    "[input]", "[output]", "[errors]", "[effects]", "[[example]]", "[[invariant]]", "[query.\"x y\"]", "[query.select]", "[query.fn]", "[effects.read]", "[a.b.c]", "[input.name]", "kind = \"job\"", "kind = \"page\"",
    "live = true", "watch = [\"nope\"]", "schedule = \"every 5m\"", "layout = \"nope\"", "title = \"{{ nope }}\"", "redirect = \"/x/{nope}\"", "mail = true", "jobs = [\"no/such\"]", "session = \"yes\"", "anonymous = true",
    "ok = { nope = 1 }", "err = \"nope\"", "fixtures = [\"nope\"]", "allow_scan = \"yes\"", "cols = { n = \"blob\" }", "returns = \"exec\"", "unknown_key = 1", "\"\" = 1", "a.b = 1", "name = 1", "= 1", "x", "[", "]]",
    "use_queries = [\"by_id\"]", "use_queries = [\"missing\"]", "use_queries = 1", "sandbox = true", "sandbox = \"yes\"", "actor = \"key\"", "limit = \"5/minute per key\"", "limit = \"5/minute per input.email\"",
    "http = [\"env:ALLOWED_HOSTS\"]", "http = [\"env:KUMI_DB\"]", "crypto = true", "files = true", "ids = { type = \"list:int?\", max_items = 10 }", "tags = { type = \"list:text?\", max = 40, max_items = 10 }",
];

fn change_spec(rng: &mut Rng, spec: &str) -> String {
    let mut lines: Vec<String> = spec.lines().map(str::to_string).collect();
    for _ in 0..1 + below(rng, 3) {
        let at = below(rng, lines.len());
        match below(rng, 9) {
            0 => {
                lines.remove(at);
            }
            1 => {
                let line = lines[at].clone();
                lines.insert(below(rng, lines.len()), line);
            }
            2 => {
                let to = below(rng, lines.len());
                lines.swap(at, to);
            }
            // Another value for a key.
            3 | 4 => {
                if let Some((key, _)) = lines[at].clone().split_once('=') {
                    lines[at] = format!("{key}= {}", pick(rng, VALUES));
                }
            }
            5 | 6 => lines.insert(at, pick(rng, LINES).to_string()),
            7 => {
                let mut bytes = std::mem::take(&mut lines[at]).into_bytes();
                mutate(rng, &mut bytes);
                lines[at] = String::from_utf8_lossy(&bytes).into_owned();
            }
            _ => lines.truncate(at),
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
    }
    lines.join("\n")
}

#[rustfmt::skip]
const TAGS: &[&str] = &[
    "{{", "}}", "{%", "%}", "{{ invoice.id }}", "{{ invoice }}", "{{ lines }}", "{{ nope }}", "{{ invoice.nope }}", "{{ invoice.id.id }}", "{{ invoice.id | money }}", "{{ invoice.status | money }}", "{{ paid | nope }}",
    "{{ paid | }}", "{{ | money }}", "{{ a b }}", "{{ invoice..id }}", "{{ Invoice.id }}", "{{ self }}", "{{ fn }}", "{% for line in lines %}", "{% for line in invoice %}", "{% for fn in lines %}", "{% for line in %}",
    "{% for line lines %}", "{% if paid %}", "{% if not lines %}", "{% if invoice %}", "{% if not %}", "{% if a b c %}", "{% else %}", "{% end %}", "{% end %}", "{% endif %}", "{% include x %}", "{%%}", "{{}}", "{ {",
    "<script>", "\"", "\\", "\n", "\u{e9}", "\0", "{{ line.id }}", "{{ line.description }}", "x",
    // Comparisons in a condition, read and refused.
    "{% if paid == 0 %}", "{% if paid != \"0\" %}", "{% if invoice.status == \"a %}\" %}", "{% if 1 == paid %}", "{% if \"a\" == \"a\" %}", "{% if paid = 1 %}", "{% if paid == %}",
    "{% if paid == 1.5.5 %}", "{% if paid == -99999999999999999999 %}", "{% if line.id != paid %}", "{% if paid == true and x %}", "{% if not paid == 1 %}",
    "{% include \"partials/frame.html\" %}", "{% include \"missing.html\" %}", "{% include \"../spec.toml\" %}", "{% include \"\" %}",
];

fn change_view(rng: &mut Rng, view: &str) -> String {
    let mut text = view.to_string();
    for _ in 0..1 + below(rng, 4) {
        let mut at = below(rng, text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        match below(rng, 5) {
            0 | 1 => text.insert_str(at, pick(rng, TAGS)),
            // Drop a tag, or half of one.
            2 => {
                if let Some(found) = text[at..].find(['{', '}', '%']) {
                    text.remove(at + found);
                }
            }
            3 => text.truncate(at),
            _ => {
                let mut bytes = text.into_bytes();
                mutate(rng, &mut bytes);
                text = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
    }
    text
}

/// Copy one script of the example into a shard of its own kind, with a route nobody else has.
fn add_script(dir: &Path, from: &str, shard: &str, n: usize, mut edit: impl FnMut(&str, &str) -> String) {
    let (src, to) = (dir.join("scripts").join(from), dir.join("scripts").join(shard).join(format!("s{n}")));
    std::fs::create_dir_all(&to).unwrap();
    for file in ["spec.toml", "body.rs", "view.html"] {
        if let Ok(text) = std::fs::read_to_string(src.join(file)) {
            let text = if file == "spec.toml" { text.replacen(" /", &format!(" /{shard}{n}/"), 1) } else { text };
            std::fs::write(to.join(file), edit(file, &text)).unwrap();
        }
    }
}

#[test]
fn fuzz_specs_views_and_titles() {
    let dir = app("many");
    let seed = fuzzkit::seed();
    let n = fuzzkit::cases(900);
    let rng = std::cell::RefCell::new(Rng::new(seed));
    eprintln!("fuzz_specs_views_and_titles: seed {seed}, {n} scripts in {} (kept when the test fails)", dir.display());
    for i in 0..n {
        let rng = &mut *rng.borrow_mut();
        match i % 3 {
            // A spec changed.
            0 => {
                let from = *pick(rng, &[&"customers/create", &"invoices/send", &"invoices/show", &"billing/remind_overdue", &"auth/login"]);
                add_script(&dir, from, "fs", i, |file, text| if file == "spec.toml" { change_spec(rng, text) } else { text.to_string() });
            }
            // A view changed.
            1 => add_script(&dir, "invoices/show", "fv", i, |file, text| if file == "view.html" { change_view(rng, text) } else { text.to_string() }),
            // A title changed.
            _ => add_script(&dir, "invoices/show", "ft", i, |file, text| {
                if file != "spec.toml" {
                    return text.to_string();
                }
                let parts: Vec<String> = (0..1 + below(rng, 5)).map(|_| pick(rng, TAGS).replace(['"', '\\', '\n', '\0'], "'")).collect();
                let title = parts.join(if one_in(rng, 2) { " " } else { "" });
                text.lines().map(|l| if l.starts_with("title = ") { format!("title = \"{title}\"") } else { l.to_string() }).collect::<Vec<_>>().join("\n")
            }),
        }
    }
    let list = problems(&dir);
    // The changed scripts were reached: most of them have a problem, in their own files.
    let named = |shard: &str| {
        list.iter()
            .filter(|(_, file, _)| file.starts_with(&format!("scripts/{shard}/")))
            .map(|(_, file, _)| file.split('/').nth(2).unwrap_or("").to_string())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    assert!(
        named("fs") * 2 >= n / 3 && named("fv") * 2 >= n / 3,
        "few changed scripts were found wrong: {} specs, {} views, {} titles of {n}",
        named("fs"),
        named("fv"),
        named("ft")
    );
    // The example's own scripts have none: a problem stays with the script that has it.
    for (code, file, _) in &list {
        assert!(["scripts/fs/", "scripts/fv/", "scripts/ft/"].iter().any(|p| file.starts_with(p)), "{code} names {file}, a file nobody changed");
    }
    let without: std::collections::BTreeSet<&str> = list.iter().filter(|(_, _, fix)| !fix).map(|(code, _, _)| code.as_str()).collect();
    eprintln!("fuzz_specs_views_and_titles: {} problems; codes seen without a fix line: {without:?}", list.len());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- text never becomes code

/// A statement that would end the test binary with a status nothing else uses, wrapped in
/// every way out of a string, a comment or a format string that we know of.
#[rustfmt::skip]
const BREAKOUTS: &[&str] = &[
    "\\\"; ::std::process::exit(86); let _x = \\\"",
    "\\\\\\\"; ::std::process::exit(86); //",
    "\\n::std::process::exit(86);\\n",
    "*/ ::std::process::exit(86); /*",
    "{} {0} {x} {{ }} {:?} %s {",
    "\\r\\n\\t\\u0000\\u2028 ' ` $ # r#\\\"#",
    "\\\")]\\nfn hidden() { ::std::process::exit(86) }\\n#[doc = \\\"",
];

/// The example app with a breakout appended to every piece of free text in every spec.
fn with_breakouts(dir: &Path) -> usize {
    let mut changed = 0;
    let mut files = vec![dir.join("kumi.toml")];
    for shard in std::fs::read_dir(dir.join("scripts")).unwrap().flatten() {
        for script in std::fs::read_dir(shard.path()).unwrap().flatten() {
            files.push(script.path().join("spec.toml"));
        }
    }
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut out = String::new();
        // The app's own name, at the top of kumi.toml, is an identifier: left alone.
        let mut in_table = false;
        for line in text.lines() {
            let breakout = BREAKOUTS[changed % BREAKOUTS.len()];
            let trimmed = line.trim_start();
            in_table |= trimmed.starts_with('[');
            // Free text ends up in generated code; names and types are checked identifiers.
            let free = (trimmed.starts_with("doc = \"") || (in_table && trimmed.starts_with("name = \""))) && line.ends_with('"');
            let message = trimmed.contains("message = \"") && line.ends_with("\" }");
            let title = trimmed.starts_with("title = \"") && line.ends_with('"') && !line.contains("{{");
            let free = free || title;
            // A title is a template: `{{ }}` in it is a tag (an empty one is E020), not text.
            let breakout = if title && breakout.contains("{{") { BREAKOUTS[(changed + 1) % BREAKOUTS.len()] } else { breakout };
            let one_string = |key: &str| trimmed.starts_with(key) && !trimmed.starts_with(&format!("{key}\"\"")) && line.ends_with('"') && !line.contains("--");
            // `seed` at the top of kumi.toml names a file; in an example it is SQL.
            let sql = one_string("sql = \"") || (in_table && one_string("seed = \""));
            if free {
                out.push_str(&format!("{}{breakout}\"", &line[..line.len() - 1]));
            } else if message {
                out.push_str(&format!("{}{breakout}\" }}", &line[..line.len() - 3]));
            } else if sql {
                // In SQL the text goes into a comment at the end of the statement.
                out.push_str(&format!("{} -- {}\"", &line[..line.len() - 1], breakout.replace("\\n", " ").replace("\\r", " ")));
            } else {
                out.push_str(line);
                out.push('\n');
                continue;
            }
            changed += 1;
            out.push('\n');
        }
        std::fs::write(&file, out).unwrap();
    }
    changed
}

#[test]
fn text_in_a_spec_never_becomes_code() {
    let plain = kumi(&example(), &["test", "--fresh"]);
    assert_eq!(plain.code, Some(0), "the example app does not pass as it is:\n{}{}", plain.out, plain.err);
    let dir = app("breakout");
    let changed = with_breakouts(&dir);
    assert!(changed > 100, "only {changed} pieces of text were changed");
    let ran = kumi(&dir, &["test", "--fresh"]);
    let said = format!("{}{}", ran.out, ran.err);
    assert!(!said.contains("exit(86)") || ran.code == Some(0), "text from a spec reached the compiler as code:\n{}", &said[..said.len().min(6000)]);
    assert_eq!(ran.code, Some(0), "the app no longer passes with odd text in its specs:\n{}", &said[..said.len().min(6000)]);
    // As many tests as before: none was lost, renamed away or cut short.
    let count = |text: &str| {
        text.lines().rev().find_map(|l| {
            l.split(" tests passed")
                .next()
                .filter(|_| l.contains(" tests passed"))
                .and_then(|p| p.split_whitespace().last().and_then(|n| n.parse::<usize>().ok()))
        })
    };
    assert!(count(&plain.out).is_some(), "no test count in:\n{}", plain.out);
    assert_eq!(count(&said), count(&plain.out), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- what once broke a property

/// An example's name was written into a `///` comment of the generated tests as it stood. A
/// line break in it ended the comment, and the rest of the name was compiled: a test of the
/// author's own that ran with `kumi test`, outside everything that holds a script body.
/// Closing the test module in the same way put code into the built app.
#[test]
fn an_example_name_with_a_line_break_is_not_code() {
    let dir = app("name");
    let marker = dir.join("spec-text-ran-as-code");
    let spec = dir.join("scripts/customers/create/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    for line_break in ["\\n", "\\r\\n", "\\r", "\\u2028", "\\u0085", "\\u000b", "\\f"] {
        // The path goes into a Rust string inside a TOML string: its quotes are `\"` there.
        let path = marker.to_string_lossy().replace('\\', "/");
        let injected = format!("#[test] fn injected() {{ ::std::fs::write(\\\"{path}\\\", \\\"x\\\").unwrap(); }}");
        let name = format!("name = \"adds a customer{line_break}{injected}{line_break}/// owned by the caller\"");
        let changed = text.replacen("name = \"adds a customer owned by the caller\"", &name, 1);
        assert_ne!(changed, text);
        std::fs::write(&spec, changed).unwrap();
        let ran = kumi(&dir, &["test", "customers", "--fresh"]);
        assert_eq!(ran.code, Some(0), "{line_break}: {}{}", ran.out, ran.err);
        assert!(!marker.exists(), "{line_break}: text from an example's name ran as code");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Generated source with its comments taken out. `nest`: block comments nest (Swift, Kotlin).
fn without_comments(src: &str, nest: bool, quotes: &[u8]) -> String {
    let b = src.as_bytes();
    let (mut out, mut i, mut depth) = (Vec::new(), 0, 0usize);
    while i < b.len() {
        let two = &b[i..(i + 2).min(b.len())];
        if depth > 0 {
            if two == b"*/" {
                depth -= 1;
                i += 2;
            } else if nest && two == b"/*" {
                depth += 1;
                i += 2;
            } else {
                i += 1;
            }
        } else if two == b"/*" {
            depth = 1;
            i += 2;
        } else if two == b"//" {
            while i < b.len() && !matches!(b[i], b'\n' | b'\r') {
                i += 1;
            }
        } else if quotes.contains(&b[i]) {
            // A string: kept, to its closing quote.
            let quote = b[i];
            out.push(b[i]);
            i += 1;
            while i < b.len() && b[i] != quote && b[i] != b'\n' {
                if b[i] == b'\\' {
                    out.push(b[i]);
                    i += 1;
                }
                if i < b.len() {
                    out.push(b[i]);
                    i += 1;
                }
            }
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    assert_eq!(depth, 0, "a comment that never ends");
    String::from_utf8_lossy(&out).into_owned()
}

/// A script's `doc` is written into a comment of each generated client. A comment mark in it
/// was taken out where it would end the comment (`*/`), but not where it would open one
/// inside it: in Kotlin, whose block comments nest, a doc that said `/*` left the comment
/// open and took the rest of the file with it.
#[test]
fn a_doc_in_a_generated_client_stays_a_comment() {
    #[rustfmt::skip]
    const DOCS: &[&str] = &[
        "*/ fun hidden() {} /*", "/* hidden", "/** hidden", "hidden */ hidden() /* hidden", "\\n}\\nfun hidden() {}\\n", "\\r hidden()", "\\u2028hidden()", "\\u0085hidden()", "hidden // */", "* / hidden",
        "\\\" + hidden() + \\\"", "${hidden()} \\\\(hidden())", "/*/ hidden", "*/*/ hidden /*/*", "hidden *\\n/ hidden",
    ];
    let generate = |dir: &Path, lang: &str| {
        let out = dir.join("out").join(lang);
        let ran = Command::new(env!("CARGO_BIN_EXE_kumi")).args(["client", lang, "--dir"]).arg(dir).arg("--out").arg(&out).output().expect("run kumi");
        assert!(ran.status.success(), "{lang}: {}", String::from_utf8_lossy(&ran.stderr));
        let file = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.path()).find(|p| p.is_file()).expect("a generated file");
        std::fs::read_to_string(file).unwrap()
    };
    let (plain, hostile) = (app("docs-plain"), app("docs-hostile"));
    let mut changed = 0;
    for shard in std::fs::read_dir(hostile.join("scripts")).unwrap().flatten() {
        for script in std::fs::read_dir(shard.path()).unwrap().flatten() {
            let file = script.path().join("spec.toml");
            let text = std::fs::read_to_string(&file).unwrap();
            let lines: Vec<String> = text
                .lines()
                .map(|l| match l.strip_prefix("doc = \"").and_then(|rest| rest.strip_suffix('"')) {
                    Some(doc) => {
                        changed += 1;
                        format!("doc = \"{doc} {}\"", DOCS[changed % DOCS.len()])
                    }
                    None => l.to_string(),
                })
                .collect();
            std::fs::write(&file, lines.join("\n")).unwrap();
        }
    }
    assert!(changed >= DOCS.len(), "only {changed} docs were changed");
    for (lang, nest, quotes) in [("ts", false, &b"\"'`"[..]), ("swift", true, &b"\""[..]), ("kotlin", true, &b"\"'"[..])] {
        let (was, is) = (generate(&plain, lang), generate(&hostile, lang));
        assert!(is.contains("hidden"), "{lang}: the docs are not in the client");
        // Whatever a doc says, the code of the client is the code it was.
        assert_eq!(without_comments(&is, nest, quotes), without_comments(&was, nest, quotes), "{lang}: a doc changed the client's code");
    }
    for dir in [plain, hostile] {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Blocks in a view are walked by recursion. Forty thousand of them, one inside the other,
/// ended `kumi check` with a stack overflow: no diagnostics for anyone, for one script's file.
#[test]
fn a_view_or_title_nested_very_deep_is_one_scripts_problem() {
    let dir = app("deep");
    add_script(&dir, "invoices/show", "deep", 1, |file, text| {
        if file == "view.html" { format!("{}x{}", "{% if paid %}".repeat(40_000), "{% end %}".repeat(40_000)) } else { text.to_string() }
    });
    add_script(
        &dir,
        "invoices/show",
        "deep",
        2,
        |file, text| if file == "view.html" { format!("{}x", "{% for line in lines %}".repeat(40_000)) } else { text.to_string() },
    );
    add_script(&dir, "invoices/show", "deep", 3, |file, text| {
        if file != "spec.toml" {
            return text.to_string();
        }
        let title = format!("{}x{}", "{% if paid %}".repeat(5_000), "{% end %}".repeat(5_000));
        text.lines().map(|l| if l.starts_with("title = ") { format!("title = \"{title}\"") } else { l.to_string() }).collect::<Vec<_>>().join("\n")
    });
    let list = problems(&dir);
    for script in ["s1/view.html", "s2/view.html", "s3/spec.toml"] {
        assert!(list.iter().any(|(code, file, _)| code == "E020" && file == &format!("scripts/deep/{script}")), "no E020 for {script}: {list:?}");
    }
    // As deep as a page needs is fine.
    let dir = app("nested");
    add_script(&dir, "invoices/show", "deep", 1, |file, text| {
        if file == "view.html" { format!("{}x{}", "{% if paid %}".repeat(60), "{% end %}".repeat(60)) } else { text.to_string() }
    });
    let ran = kumi(&dir, &["check"]);
    assert_eq!(ran.code, Some(0), "{}", ran.err);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Text that TOML itself refuses, or that is no text at all, is a problem of that file.
#[test]
fn a_spec_that_is_not_toml_or_not_text_is_one_scripts_problem() {
    let dir = app("nottoml");
    let files: &[(&str, Vec<u8>)] = &[
        ("empty", Vec::new()),
        ("binary", vec![0xff, 0xfe, 0x00, 0x01]),
        ("zero", b"kind = \"action\"\n\0".to_vec()),
        ("deep", format!("x = {}{}", "[".repeat(30_000), "]".repeat(30_000)).into_bytes()),
        ("tables", format!("x = {}1{}", "{a=".repeat(30_000), "}".repeat(30_000)).into_bytes()),
        ("long", format!("kind = \"{}\"", "a".repeat(2_000_000)).into_bytes()),
        ("keys", (0..20_000).map(|i| format!("k{i} = {i}\n")).collect::<String>().into_bytes()),
        ("bom", b"\xef\xbb\xbfkind = \"action\"\n".to_vec()),
    ];
    for (name, bytes) in files {
        let to = dir.join("scripts/odd").join(name);
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("spec.toml"), bytes).unwrap();
        std::fs::write(to.join("body.rs"), "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output {}) }\n").unwrap();
    }
    let list = problems(&dir);
    for (name, _) in files {
        assert!(list.iter().any(|(_, file, _)| file.starts_with(&format!("scripts/odd/{name}/"))), "no problem for {name}: {:?}", &list[..list.len().min(12)]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Deterministic fuzzer covering v0.1.36/v0.1.37 syntax surfaces: `use_queries`, `sandbox`,
/// `[desktop]`/`[mobile]` `mode = "choose"`, `actor = "key"`, optional lists (`list:*?`),
/// `ANY(:ids)`, nested partials, and `http = ["env:..."]`.
#[test]
fn fuzz_v0137_syntax_surfaces() {
    let started = std::time::Instant::now();
    let dir = app("v0137");
    let seed = fuzzkit::seed() ^ 0x0001_3737;
    let mut rng = Rng::new(seed);

    // Shared shard queries (`use_queries` + `ANY(:ids)` + `IN (:ids)`).
    std::fs::create_dir_all(dir.join("scripts/v37")).unwrap();
    std::fs::write(
        dir.join("scripts/v37/queries.toml"),
        r#"[query.by_ids]
sql = "SELECT id, status FROM invoices WHERE id IN (:ids)"
args = { ids = "list:int" }
returns = "many"
allow_scan = true

[query.by_ids_any]
sql = "SELECT id, status FROM invoices WHERE id = ANY(:ids)"
args = { ids = "list:int" }
returns = "many"
allow_scan = true
"#,
    )
    .unwrap();

    // Nested partials (valid chain + direct/indirect cycle + missing target).
    std::fs::create_dir_all(dir.join("partials")).unwrap();
    std::fs::write(dir.join("partials/leaf.html"), "<span class=\"ok\">{{ invoice.status }}</span>\n").unwrap();
    std::fs::write(dir.join("partials/mid.html"), "<div>{% include \"partials/leaf.html\" %}</div>\n").unwrap();
    std::fs::write(dir.join("partials/cyc_a.html"), "{% include \"partials/cyc_b.html\" %}\n").unwrap();
    std::fs::write(dir.join("partials/cyc_b.html"), "{% include \"partials/cyc_a.html\" %}\n").unwrap();

    let v37_specs: &[&str] = &[
        // use_queries variations
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"key\"\nuse_queries = [\"by_ids\"]\n[input]\nids = { type = \"list:int?\", max_items = 10 }\n[output]\nn = \"int\"\n[effects]\nread = [\"invoices\"]\n",
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"key\"\nuse_queries = [\"by_ids_any\"]\n[input]\nids = { type = \"list:int?\", max_items = 10 }\n[output]\nn = \"int\"\n[effects]\nread = [\"invoices\"]\n",
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"key\"\nuse_queries = [\"by_ids\", \"by_ids\"]\n[output]\nn = \"int\"\n",
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"key\"\nuse_queries = [\"no_such_query\"]\n[output]\nn = \"int\"\n",
        // sandbox variations
        "kind = \"page\"\nroute = \"GET /v37/ROUTE\"\nactor = \"public\"\nsandbox = true\ntitle = \"Preview\"\n[output]\nbody = \"text\"\n",
        "kind = \"page\"\nroute = \"GET /v37/ROUTE\"\nactor = \"public\"\nsandbox = true\nlive = true\nwatch = [\"invoices\"]\ntitle = \"BadLive\"\n[output]\nbody = \"text\"\n",
        "kind = \"page\"\nroute = \"GET /v37/ROUTE\"\nactor = \"public\"\nsandbox = true\ntitle = \"BadCsp\"\n[headers]\nContent-Security-Policy = \"sandbox allow-scripts allow-same-origin\"\n[output]\nbody = \"text\"\n",
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"public\"\nsandbox = true\n[output]\nok = \"bool\"\n",
        // optional lists + actor = "key" + rate limit per key
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"key\"\nlimit = \"20/minute per key\"\n[input]\nids = { type = \"list:int?\", max_items = 20 }\ntags = { type = \"list:text?\", max = 32, max_items = 10 }\nflags = { type = \"list:bool?\", max_items = 5 }\nscores = { type = \"list:float?\", max_items = 5 }\nuuids = { type = \"list:uuid?\", max_items = 5 }\n[output]\nok = \"bool\"\n",
        // http = ["env:..."] variations
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"public\"\n[output]\nstatus = \"int\"\n[effects]\nhttp = [\"env:WEBHOOK_HOSTS\", { host = \"hook.example.org\", follow_redirects = true }]\n",
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"public\"\n[output]\nstatus = \"int\"\n[effects]\nhttp = [\"env:KUMI_DB\"]\n",
        "kind = \"action\"\nroute = \"POST /v37/ROUTE\"\nactor = \"public\"\n[output]\nstatus = \"int\"\n[effects]\nhttp = [\"env:bad_lower\", \"env:\"]\n",
    ];
    let v37_views: &[&str] = &[
        "{% include \"partials/mid.html\" %}",
        "{% include \"partials/cyc_a.html\" %}",
        "{% include \"partials/does_not_exist.html\" %}",
        "{% include \"../spec.toml\" %}",
        "<p>{{ body }}</p>",
    ];

    let n = fuzzkit::cases(150).min(300);
    for i in 0..n {
        let base = pick(&mut rng, v37_specs).replace("ROUTE", &format!("r{i}"));
        let mutated = if i < v37_specs.len() { base } else { change_spec(&mut rng, &base) };
        let to = dir.join("scripts/v37").join(format!("s{i}"));
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("spec.toml"), &mutated).unwrap();
        std::fs::write(to.join("body.rs"), "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n").unwrap();
        if mutated.contains("kind = \"page\"") || one_in(&mut rng, 4) {
            let base_view = pick(&mut rng, v37_views);
            let v = if one_in(&mut rng, 2) { base_view.to_string() } else { change_view(&mut rng, base_view) };
            std::fs::write(to.join("view.html"), v).unwrap();
        }
    }

    let list = problems(&dir);
    assert!(list.iter().any(|(_, f, _)| f.starts_with("scripts/v37/")), "expected diagnostics under scripts/v37/: {list:?}");

    // Fuzz `[desktop]` and `[mobile]` `mode = "choose"` configurations in `kumi.toml`.
    let base_toml = std::fs::read_to_string(dir.join("kumi.toml")).unwrap();
    let mode_cases = [
        "[desktop]\nmode = \"choose\"\nscheme = \"my-app\"\n",
        "[desktop]\nmode = \"choose\"\nurl = \"https://app.example.com\"\n",
        "[desktop]\nmode = \"invalid_mode\"\n",
        "[mobile]\nmode = \"choose\"\nscheme = \"BAD SCHEME!\"\n",
        "[mobile]\nmode = \"choose\"\nurl = \"http://insecure.example.com\"\n",
        "[desktop]\nmode = 123\n[mobile]\nmode = true\n",
    ];
    for (idx, extra) in mode_cases.iter().enumerate() {
        let mdir = app(&format!("v37-mode-{idx}"));
        std::fs::write(mdir.join("kumi.toml"), format!("{base_toml}\n{extra}")).unwrap();
        let ran = kumi(&mdir, &["check", "--no-compile", "--json"]);
        assert!(!ran.err.contains("panicked") && !ran.err.contains("overflowed its stack"), "kumi check panicked on mode case {idx}:\n{}", ran.err);
        assert!(matches!(ran.code, Some(0) | Some(1)), "unexpected exit code {:?} on mode case {idx}:\n{}", ran.code, ran.err);
        if ran.code == Some(1) {
            for line in ran.out.lines().filter(|l| l.starts_with('{')) {
                let j = json::parse(line).unwrap_or_else(|e| panic!("non-JSON diag ({e}): {line}"));
                assert!(j.get("fix").and_then(Json::as_str).is_some_and(|f| !f.trim().is_empty()), "missing fix line: {line}");
            }
        }
        let _ = std::fs::remove_dir_all(&mdir);
    }

    assert!(started.elapsed().as_secs() < 15, "fuzz_v0137_syntax_surfaces took {:?}", started.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}
