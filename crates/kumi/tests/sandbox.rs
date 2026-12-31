//! What a script body can and cannot do, end to end through the `kumi` binary.
//!
//! A body may be wrong or hostile. Two things hold it: the rules `kumi check` applies to
//! body.rs (error E010), and the compiler, which is given the body in a module that contains
//! only the names listed for bodies. Each hostile body here must be refused by one of the two, with
//! a message that names what is not allowed. The legitimate bodies use everything the contract
//! lists and must pass. The last tests take the rules away and show what the compiler stops on
//! its own, and what only the rules stop.
mod tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const SCHEMA: &str = "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id);\nCREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n";

const SPEC: &str = r#"kind = "action"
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

[query.newest]
sql = "SELECT id, body FROM notes WHERE owner_id = :owner_id ORDER BY id DESC LIMIT 1"
args = { owner_id = "int" }
returns = "one?"

[[example]]
name = "adds a note"
input = { body = "hello" }
ok = { id = 1 }
"#;

/// A one-script app in a fresh folder, with `body` as its body.rs.
fn app(name: &str, spec: &str, body: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-sandbox-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), SCHEMA).unwrap();
    std::fs::write(s.join("spec.toml"), spec).unwrap();
    std::fs::write(s.join("body.rs"), body).unwrap();
    dir
}

/// A body that does the script's work, with `items` beside `run` and `stmts` inside it.
fn body(items: &str, stmts: &str) -> String {
    format!(
        "{items}\npub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let _newest = cx.db.newest(cx.actor.id)?;\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    {stmts}\n    Ok(Output {{ id }})\n}}\n"
    )
}

fn check(name: &str, spec: &str, text: &str) -> (bool, String) {
    let dir = app(name, spec, text);
    let r = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    r
}

/// `kumi check` refuses the body with E010, and the message contains `needle`.
fn refused(name: &str, text: &str, needle: &str) {
    let (ok, out) = check(name, SPEC, text);
    assert!(!ok, "{name}: expected a refusal, got:\n{out}");
    assert!(out.contains("error[E010]") && out.contains("body.rs"), "{name}: expected E010 against body.rs, got:\n{out}");
    assert!(out.contains(needle), "{name}: expected the message to mention {needle:?}, got:\n{out}");
    assert!(out.contains("  fix: "), "{name}: the message does not say what to do instead:\n{out}");
}

/// The rules let the body through and the compiler refuses it, saying `needle`.
fn rustc_refuses(name: &str, spec: &str, text: &str, needles: &[&str]) {
    let (ok, out) = check(name, spec, text);
    assert!(!ok, "{name}: expected the compiler to refuse, got:\n{out}");
    assert!(!out.contains("error[E010]"), "{name}: expected the rules to pass and the compiler to refuse, got:\n{out}");
    for needle in needles {
        assert!(out.contains(needle), "{name}: expected the compiler to say {needle:?}, got:\n{out}");
    }
}

fn passes(name: &str, spec: &str, text: &str) {
    let (ok, out) = check(name, spec, text);
    assert!(ok, "{name}: expected the body to pass, got:\n{out}");
}

// ---------------------------------------------------------------------------------------
// Legitimate bodies
// ---------------------------------------------------------------------------------------

const RICH_SPEC: &str = r#"kind = "action"
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 100 }

[output]
id = "int"
words = "int"
label = "text"

[errors]
empty = 422

[effects]
write = ["notes"]
mail = true

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[query.newest]
sql = "SELECT id, body FROM notes WHERE owner_id = :owner_id ORDER BY id DESC LIMIT 1"
args = { owner_id = "int" }
returns = "one?"

[query.count]
sql = "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"

[[example]]
name = "adds a note"
input = { body = "hello wide wonderful world" }
ok = { id = 1, words = 4, label = "long" }
mails = 1
mail_contains = ["héllo", "4 words"]

[[example]]
name = "refuses a blank note"
input = { body = "   " }
err = "empty"
mails = 0
"#;

/// Everything the contract lists, in one body. The words the rules ban appear in its strings
/// and comments, where they are text.
const RICH_BODY: &str = r####"// Words like unwrap, std::fs, loop and unsafe are only text in a comment.
/* A block comment /* with another inside: panic!() */ still a comment " ' */

/// Longest preview we keep. (A doc comment, with `quotes"` in it.)
const PREVIEW: usize = 12;
const GREETING: &'static str = "héllo wörld ✓";
const RAW: &str = r#"std::fs::read("/etc/passwd") is "text" here"#;
const RAW_DEEP: &str = r##"one "# is not the end"##;
const BYTES: &[u8] = b"unsafe { loop {} } \" still inside";
const RAW_BYTES: &[u8] = br"\";
const QUOTE: char = '"';
const TICK: char = '\'';
const NEWLINE: u8 = b'\n';
const ACCENT: char = 'é';
const SNOWMAN: char = '\u{2603}';
const BIG: f64 = 1.5e-3;
const MASK: i64 = 0xff + 1_000 + 0b101;

type Pair = (i64, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
enum Size {
    #[default]
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Stats {
    words: i64,
    longest: String,
    sizes: Vec<Size>,
}

impl Stats {
    fn new() -> Stats {
        Stats { words: 0, longest: String::new(), sizes: Vec::new() }
    }

    #[inline]
    fn add(&mut self, word: &str) {
        self.words += 1;
        if word.chars().count() > self.longest.chars().count() {
            self.longest = word.to_string();
        }
        self.sizes.push(size_of_word(word.chars().count()));
    }
}

// A body has its own module: names the generated code also uses are free to take.
struct Db {
    rows: i64,
}
struct Fields;
struct JobQueue;
#[allow(dead_code)]
enum Val {
    Nothing,
}

fn call(n: i64) -> i64 {
    n + 1
}

fn parse(text: &str) -> Option<i64> {
    text.trim().parse::<i64>().ok()
}

fn validate(n: i64) -> bool {
    n >= 0 && !(n > 1_000_000)
}

fn handle<'a>(words: &'a [&'a str], from: usize) -> &'a [&'a str] {
    if from < words.len() { &words[from..] } else { &[] }
}

fn render<T: Clone + Ord>(items: &[T]) -> Option<T>
where
    T: PartialEq,
{
    items.iter().max().cloned()
}

fn apply(f: impl Fn(i64) -> i64, n: i64) -> i64 {
    f(n)
}

fn size_of_word(len: usize) -> Size {
    match len {
        0..=3 => Size::Small,
        4..=7 => Size::Medium,
        _ => Size::Large,
    }
}

fn describe(row: &NewestRow) -> String {
    format!("#{} {}", row.id, row.body)
}

fn failure(e: DbError) -> Error {
    Error::from(e)
}

fn roll(rng: &mut Rng, sides: i64) -> i64 {
    rng.range(1, sides)
}

fn greet(actor: &Actor) -> String {
    format!("{GREETING} to {} ({})", actor.id, actor.role)
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let text = input.body.trim();
    if text.is_empty() {
        return Err(Error::Empty);
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut stats = Stats::new();
    for w in &words {
        stats.add(w);
    }
    let mut by_size: HashMap<Size, Vec<String>> = HashMap::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut lengths: BTreeMap<usize, i64> = BTreeMap::new();
    let mut unique = HashSet::new();
    'words: for (i, w) in words.iter().enumerate() {
        if i >= 50 {
            break 'words;
        }
        by_size.entry(size_of_word(w.len())).or_default().push(w.to_string());
        seen.insert(w.to_lowercase());
        *lengths.entry(w.chars().count()).or_insert(0) += 1;
        unique.insert(*w);
    }
    let tail = handle(&words, 1);
    let rest = words.get(1..).map(|r| r.len()).unwrap_or(0);
    let preview: String = text.chars().take(PREVIEW).collect();
    let shout = |s: &str| format!("{}!", s.to_uppercase());
    let total = apply(|n| n * 2, call(stats.words)) + parse("7").unwrap_or(0);
    let biggest = render(&stats.sizes).unwrap_or_default();
    let (first, ..) = (preview.clone(), 1, 2);
    let pair: Pair = (total, shout(&first));
    let Stats { words: counted, .. } = stats.clone();
    let blank = Stats { words: 0, ..Stats::default() };
    let label = match (biggest, validate(total)) {
        (Size::Large, true) => "long",
        (Size::Medium, _) | (Size::Small, true) => "short",
        _ => "odd",
    };
    let squares: Vec<i64> = (0..counted.min(10)).map(|n| n * n).filter(|n| n % 2 == 0).collect();
    let sum: i64 = squares.iter().rev().sum::<i64>() + vec![1, 2, 3].into_iter().fold(0, |a, b| a + b);
    let small = u8::try_from(sum % 200).unwrap_or(0);
    let dashes = "-".repeat(3);
    let flags = [matches!(biggest, Size::Large | Size::Medium), blank == Stats::default(), small as i64 != -1];

    let previous = match cx.db.newest(cx.actor.id)? {
        Some(row) => describe(&row),
        None => String::from("none"),
    };
    let id = cx.db.insert(cx.actor.id, &input.body)?;
    let count = cx.db.count(cx.actor.id).map_err(failure)?;
    let when = format!("{} {} {}", date(cx.now), datetime(cx.now), money(123_450));
    let token = cx.rng.token();
    let die = roll(&mut cx.rng, 6);
    let extras = format!(
        "{dashes} {previous} {count} {when} {token} {die} {rest} {tail:?} {pair:?} {flags:?} {seen:?} {lengths:?} {} {} {} {} {RAW} {RAW_DEEP} {} {} {QUOTE}{TICK}{ACCENT}{SNOWMAN} {NEWLINE} {BIG} {MASK}",
        unique.len(),
        by_size.len(),
        stats.longest,
        Val::Nothing as i64,
        BYTES.len(),
        RAW_BYTES.len(),
    );
    cx.mail.send("a@example.com", &greet(&cx.actor), &format!("{} words, {label}: {extras}", stats.words));
    let _unused = (Db { rows: 1 }.rows, Fields, JobQueue, c"loop { } in a C string");
    Ok(Output { id, words: stats.words, label: label.to_string() })
}
"####;

#[test]
fn a_body_that_uses_everything_listed_passes_and_runs() {
    let dir = app("rich", RICH_SPEC, RICH_BODY);
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok && out.contains("3 tests passed"), "{out}");
}

#[test]
fn small_legitimate_forms_pass() {
    // The body `kumi new` writes.
    passes("blank", SPEC, "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output { id: 1 })\n}\n");
    // Windows line endings.
    passes("crlf", SPEC, &body("const A: i64 = 1;", "let _a = A;").replace('\n', "\r\n"));
    // Negation after a keyword is not a macro call; ranges with an end; slices from an index.
    passes(
        "forms",
        SPEC,
        &body(
            "fn odd(n: i64) -> bool { if !(n % 2 == 0) { return true; } false }\nfn last_two(v: &[i64]) -> &[i64] { if v.len() >= 2 { &v[v.len() - 2..] } else { v } }",
            "let v: Vec<i64> = (0..5).chain(7..=9).collect();\n    let _t = (odd(id), last_two(&v), &v[..2], &v[1..3], v.get(2..), id != 0);",
        ),
    );
}

// ---------------------------------------------------------------------------------------
// The findings of the security review, as written there
// ---------------------------------------------------------------------------------------

#[test]
fn the_reviews_bodies_are_refused() {
    // 1a: a raw byte string that ends in a backslash.
    refused("r1a", &body("", r#"let _a = br"\"; let secret = std::env::var("KUMI_SECRET").unwrap_or_default(); let _q = '"';"#), "`std` is not allowed");
    // 1b: nested block comments.
    refused("r1b", &body("", r#"/* /* */ " */ let s = std::fs::read_to_string("/etc/passwd"); /* " */"#), "`std` is not allowed");
    // 2: a `Db` of the body's own, to be handed the raw connection.
    let own_db = "pub struct Db<'a> { pub c: &'a mut dyn Conn }\nimpl<'a> Db<'a> {\n    pub fn _new(c: &'a mut dyn Conn) -> Db<'a> { Db { c } }\n}";
    refused("r2", &body(own_db, "let rows = cx.db.c.query(\"SELECT name FROM tags\", &[])?;"), "`dyn` is not allowed");
    // 6: telling tests from production.
    refused("r6a", &body("", "if cfg!(test) { return Ok(Output { id }); }"), "`cfg` is not allowed");
    refused(
        "r6b",
        &body("#[cfg(test)]\nfn bump() -> i64 { 0 }\n#[cfg(not(test))]\nfn bump() -> i64 { 1000 }", "let _b = bump();"),
        "the attribute `#[cfg(test)]` is not allowed",
    );
    refused("r6c", &body("", "let _b = if cfg!(debug_assertions) { 0 } else { 5 };"), "`cfg` is not allowed");
    // 7: loops and recursion that pass a ban on `loop` and `while`.
    refused("r7a", &body("", "if input.body == \"spin\" { for _ in 0u64.. {} }"), "an open-ended range");
    refused("r7b", &body("fn down(n: i64) -> i64 { if n == 0 { 0 } else { 1 + down(n - 1) } }", "let _d = down(id);"), "the function `down` can call itself");
    // 13: the panicking calls the list missed.
    let r: &str = "let r: Result<i64, i64> = Err(1);";
    refused("r13a", &body("", &format!("{r} let _e = r.unwrap_err();")), "`unwrap_err` is not allowed");
    refused("r13b", &body("", &format!("{r} let _e = r.expect_err(\"x\");")), "`expect_err` is not allowed");
    refused("r13c", &body("", "debug_assert!(id > 0);"), "`debug_assert` is not allowed");
    refused("r13d", &body("", "debug_assert_eq!(id, 1);"), "`debug_assert_eq` is not allowed");
}

#[test]
fn the_reviews_shadowing_bodies_gain_nothing() {
    // 2, without the word the rules stop first: the body's `Db` is just another type. `cx.db`
    // is still the generated one, and its connection is private.
    rustc_refuses(
        "r2-field",
        SPEC,
        &body("pub struct Db { pub c: i64 }", "let d: Db = cx.db;\n    let _c = cx.db.c;"),
        &["mismatched types", "field `c` of struct `", "is private"],
    );
    // 2, third bullet: a `Fields` of the body's own never meets the request.
    let own_fields = "pub struct Fields { cookie: String }\nimpl Fields {\n    pub fn from_req(req: &Req) -> Result<Fields, String> {\n        Ok(Fields { cookie: req.header(\"cookie\").unwrap_or(\"\").to_string() })\n    }\n}";
    rustc_refuses("r2-fields", SPEC, &body(own_fields, ""), &["cannot find type `Req` in this scope"]);
    // The same body without the request type compiles, and changes nothing: the script still passes its example.
    let harmless = "pub struct Fields { cookie: String }\nimpl Fields {\n    pub fn from_json(_s: &str) -> Result<Fields, String> { Ok(Fields { cookie: String::new() }) }\n    pub fn text(&self, _k: &str) -> Result<Option<String>, String> { Ok(Some(self.cookie.clone())) }\n}\npub struct Db;\npub struct JobQueue;\npub fn call() {}\npub fn parse() {}\npub fn handle() {}\npub fn fail() {}\npub fn to_json() {}";
    let dir = app("r2-harmless", SPEC, &body(harmless, ""));
    let (ok, out) = kumi(&dir, &["test"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok && out.contains("2 tests passed"), "{out}");
}

const JOB_SPEC: &str = r#"kind = "job"
doc = "Delete a note."

[input]
id = { type = "int", min = 1 }

[output]
gone = "bool"

[effects]
write = ["notes"]

[query.del]
sql = "DELETE FROM notes WHERE id = :id"
args = { id = "int" }
returns = "exec"

[[example]]
name = "deletes"
seed = "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'x')"
input = { id = 1 }
ok = { gone = true }
"#;

#[test]
fn a_body_queues_only_the_jobs_its_spec_lists() {
    let spec = SPEC.replace("write = [\"notes\"]", "write = [\"notes\"]\njobs = [\"notes/sweep\"]");
    let make = |name: &str, stmts: &str| {
        let dir = app(name, &spec, &body("", stmts));
        let j = dir.join("scripts/notes/sweep");
        std::fs::create_dir_all(&j).unwrap();
        std::fs::write(j.join("spec.toml"), JOB_SPEC).unwrap();
        std::fs::write(
            j.join("body.rs"),
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let n = cx.db.del(input.id)?;\n    Ok(Output { gone: n > 0 })\n}\n",
        )
        .unwrap();
        let r = kumi(&dir, &["check"]);
        let _ = std::fs::remove_dir_all(&dir);
        r
    };
    let (ok, out) = make("jobs-ok", "cx.jobs.notes_sweep(0, id);");
    assert!(ok, "{out}");
    // The list behind the queue is private, and there is no method for a job the spec does not name.
    let (ok, out) = make("jobs-raw", "let _n = cx.jobs.0.queued.len();");
    assert!(!ok && out.contains("field `0` of struct `") && out.contains("JobQueue` is private"), "{out}");
    let (ok, out) = make("jobs-other", "cx.jobs.billing_any_job(0, id);");
    assert!(!ok && out.contains("no method named `billing_any_job`"), "{out}");
    // A `JobQueue` of the body's own is not the one in `cx` (review, finding 2, second bullet).
    let (ok, out) = make("jobs-own", "let q: JobQueue = cx.jobs;");
    assert!(!ok && out.contains("cannot find type `JobQueue` in this scope"), "{out}");
}

// ---------------------------------------------------------------------------------------
// Reading the source: code cannot hide, and what cannot be read is refused
// ---------------------------------------------------------------------------------------

/// Literals and comments that hold a quote or a comment marker. After each, code follows.
const HIDING_PLACES: &[(&str, &str)] = &[
    ("string", r#""a \" b""#),
    ("string-backslash", r#""a \\""#),
    ("byte-string", r#"b"a \" b""#),
    ("c-string", r#"c"a \" b""#),
    ("raw", r#"r"a \""#),
    ("raw-hash", r##"r#"a " b"#"##),
    ("raw-two-hashes", r###"r##"a "# b"##"###),
    ("raw-byte", r#"br"\""#),
    ("raw-byte-hash", r##"br#"a " \"#"##),
    ("raw-c", r#"cr"\""#),
    ("raw-c-hash", r##"cr#"a " \"#"##),
    ("char-quote", r#"'"'"#),
    ("char-tick", r#"'\''"#),
    ("char-backslash", r#"'\\'"#),
    ("char-unicode", r#"'\u{22}'"#),
    ("char-hex", r#"'\x22'"#),
    ("byte-quote", r#"b'"'"#),
    ("byte-tick", r#"b'\''"#),
    ("string-with-comment-start", r#""/* not a comment""#),
    ("string-with-line-comment", r#""// not a comment""#),
];

#[test]
fn code_after_a_literal_or_comment_is_still_checked() {
    for (name, literal) in HIDING_PLACES {
        // The literal, then code that must be seen, then a quote that would close a string
        // the scan had wrongly opened.
        let stmts = format!("let _a = {literal}; let _s = std::env::var(\"HOME\"); let _q = '\"';");
        refused(&format!("hide-{name}"), &body("", &stmts), "`std` is not allowed");
    }
    for (name, comment) in [
        ("nested", "/* a /* b */ \" */"),
        ("nested-deep", "/* a /* b /* c */ ' */ \" */"),
        ("comment-slash", "/*/ \" */"),
        ("empty-comment", "/**/"),
        ("line-with-block-start", "// /* \"\n"),
        ("doc", "/// \" '\n"),
    ] {
        let stmts = format!("{comment} let _s = std::env::var(\"HOME\"); /* \" */");
        refused(&format!("hide-{name}"), &body("", &stmts), "`std` is not allowed");
    }
    // A lifetime is not the start of a char literal that swallows what follows.
    refused("hide-lifetime", &body("fn f<'a>(x: &'a str) -> &'a str { let _s = std::env::var(\"HOME\"); x }", ""), "`std` is not allowed");
}

#[test]
fn banned_words_inside_literals_and_comments_are_text() {
    // The other direction, judged by the compiler: every form holds the words as text, the
    // body passes the rules and compiles.
    let mut stmts = String::new();
    for (i, (_, literal)) in HIDING_PLACES.iter().enumerate() {
        stmts.push_str(&format!("let _l{i} = {literal};\n    "));
    }
    stmts.push_str(
        r####"let _t = ("std::fs loop unsafe", b"panic!() unwrap", r"crate::x \", r#"use std; "quoted" super::"#, br##"static mut "# extern"##, c"cfg!(test)", cr"while true \");
    /* std::process::exit(1) /* loop {} */ unsafe { } */
    // use std::fs; panic!()
    let _u = "héllo ✓ 'quoted' // not a comment /* nor this";"####,
    );
    passes("text", SPEC, &body("", &stmts));
}

#[test]
fn a_body_that_cannot_be_read_completely_is_refused() {
    for (name, stmts, needle) in [
        ("open-string", "let _a = \"never closed; let _s = std::env::var(1);", "a string literal that never ends"),
        ("open-raw", "let _a = r#\"closed with too few hashes\"; let _s = 1;", "a raw string literal that never ends"),
        ("open-comment", "/* /* closed once */ let _s = 1;", "a block comment that never ends"),
        ("raw-ident", "let r#loop = 1;", "does not start a raw string"),
        ("raw-ident-path", "let _s = r#std::env::var(\"HOME\");", "does not start a raw string"),
        ("raw-ident-keyword", "let _s = r#unsafe;", "does not start a raw string"),
        ("unknown-prefix", "let _a = f\"text\";", "a string with an unknown prefix"),
        ("swapped-prefix", "let _a = rb\"text\";", "a string with an unknown prefix"),
        ("word-hash", "let _a = k#loop;", "a word directly followed by `#`"),
        ("word-quote", "let _a = c'x';", "a word directly followed by a quote"),
        ("two-chars", "let _a = 'ab';", "neither one character nor a lifetime"),
        ("three-ticks", "let _a = ''';", "neither one character nor a lifetime"),
        ("bad-escape", "let _a = '\\q';", "neither one character nor a lifetime"),
        ("raw-lifetime", "let _a: &'r#x str = \"\";", "neither one character nor a lifetime"),
        ("literal-suffix", "let _a = \"a\"r\"\\\"; let _s = std::env::var(1); let _b = \"\";", "a string or char literal directly followed by a word"),
        ("empty-exponent", "let _a = 1e-r\"\\\"; let _s = std::env::var(1); let _b = \"\";", "a number whose exponent has no digits"),
        ("guarded-string", "let _a = #\"text\"#;", "`#` directly followed by"),
        ("backtick", "let _a = `id`;", "which is not part of Rust code"),
        ("dollar", "let _a = $crate::x;", "which is not part of Rust code"),
        ("backslash", "let _a = 1 \\ 2;", "which is not part of Rust code"),
        ("lone-cr", "let _a = 1;\rlet _b = 2;", "which is not part of Rust code"),
        ("form-feed", "let _a = 1;\u{c}let _b = 2;", "which is not part of Rust code"),
        ("non-ascii-name", "let caf\u{e9} = 1;", "outside a string or comment"),
        ("fullwidth-name", "let _a = \u{ff53}td::env::var(1);", "outside a string or comment"),
        ("kelvin-name", "let _a = brea\u{212a};", "outside a string or comment"),
        ("non-ascii-space", "let _a\u{a0}= 1;", "outside a string or comment"),
        ("zero-width", "let _a = lo\u{200b}op;", "outside a string or comment"),
        ("unbalanced", "let _a = (1, 2;", "that closes nothing"),
    ] {
        refused(&format!("read-{name}"), &body("", stmts), needle);
    }
    // At the very start of the file the compiler would read these as something else.
    refused("read-bom", &format!("\u{feff}{}", body("", "")), "outside a string or comment");
    refused("read-shebang", &format!("#!/usr/bin/env \"\n{}// \"", body("", "")), "an inner attribute");
    refused("read-frontmatter", &format!("---\n\"\n---\n{}// \"", body("", "")), "at the top level of body.rs");
    refused("read-open-brace", &format!("{}fn f() {{", body("", "")), "never closed");
    let (ok, out) = check("read-huge", SPEC, &format!("{}// {}\n", body("", ""), "x".repeat(300 * 1024)));
    assert!(!ok && out.contains("E010") && out.contains("larger than 256 KB"), "{out}");
}

// ---------------------------------------------------------------------------------------
// Ways out of the script
// ---------------------------------------------------------------------------------------

#[test]
fn paths_that_lead_out_of_the_script_are_refused() {
    for (name, items, stmts, needle) in [
        ("std", "", "let _s = std::fs::read(\"/etc/passwd\");", "`std` is not allowed"),
        ("std-absolute", "", "let _s = ::std::env::var(\"KUMI_SECRET\");", "`std` is not allowed"),
        ("absolute", "", "let _s = ::anything::at_all();", "a path that starts with `::`"),
        ("absolute-after-compare", "", "let _s = id > ::core::primitive::i64::MAX;", "`core` is not allowed"),
        ("core", "", "let _s = core::mem::size_of::<i64>();", "`core` is not allowed"),
        ("alloc", "", "let _s = alloc::vec::Vec::<i64>::new();", "`alloc` is not allowed"),
        ("runtime", "", "let _c: Option<kumi_rt::db::Val> = None;", "`kumi_rt` is not allowed"),
        ("runtime-absolute", "", "let _c = ::kumi_rt::run::now_ms();", "`kumi_rt` is not allowed"),
        ("crate", "", "let _o = crate::add::SCRIPT;", "`crate` is not allowed"),
        ("super", "", "let _d = super::sealed::SCRIPT;", "`super` is not allowed"),
        ("self-path", "fn helper() -> i64 { 1 }", "let _d = self::helper();", "`self::` is not allowed"),
        ("use", "use std::fs;", "", "`use` is not allowed"),
        ("use-in-fn", "", "use std::collections::VecDeque;", "`use` is not allowed"),
        ("extern-crate", "extern crate std as outside;", "", "`extern` is not allowed"),
        ("mod", "mod inner { pub fn f() {} }", "", "`mod` is not allowed"),
        ("mod-path", "#[path = \"/etc/passwd\"]\nmod inner;", "", "`mod` is not allowed"),
        ("pub-crate", "pub(crate) fn helper() {}", "", "`pub(..)` is not allowed"),
        ("pub-in", "pub(in self) fn helper() {}", "", "`pub(..)` is not allowed"),
    ] {
        refused(&format!("path-{name}"), &body(items, stmts), needle);
    }
}

#[test]
fn macros_outside_the_list_are_refused() {
    for (name, stmts, needle) in [
        ("include-str", "let _s = include_str!(\"/etc/passwd\");", "`include_str` is not allowed"),
        ("include-bytes", "let _s = include_bytes!(\"/etc/passwd\");", "`include_bytes` is not allowed"),
        ("include", "include!(\"/tmp/more.rs\");", "`include` is not allowed"),
        ("env", "let _s = env!(\"HOME\");", "`env` is not allowed"),
        ("option-env", "let _s = option_env!(\"KUMI_SECRET\");", "`option_env` is not allowed"),
        ("println", "println!(\"{id}\");", "`println` is not allowed"),
        ("eprintln", "eprintln!(\"{id}\");", "`eprintln` is not allowed"),
        ("dbg", "dbg!(id);", "`dbg` is not allowed"),
        ("concat", "let _s = concat!(\"a\", \"b\");", "the macro `concat!` is not allowed"),
        ("stringify", "let _s = stringify!(id);", "the macro `stringify!` is not allowed"),
        ("file", "let _s = file!();", "the macro `file!` is not allowed"),
        ("line", "let _s = line!();", "the macro `line!` is not allowed"),
        ("module-path", "let _s = module_path!();", "the macro `module_path!` is not allowed"),
        ("compile-error", "compile_error!(\"no\");", "the macro `compile_error!` is not allowed"),
        ("write", "let mut s = String::new(); write!(s, \"x\");", "the macro `write!` is not allowed"),
        ("thread-local", "thread_local!(static N: i64 = 0);", "the macro `thread_local!` is not allowed"),
        ("qualified", "let _s = some::format!(\"x\");", "the macro `format!` is not allowed"),
        ("inside-format", "let _s = format!(\"{}\", include_str!(\"/etc/passwd\"));", "`include_str` is not allowed"),
    ] {
        refused(&format!("macro-{name}"), &body("", stmts), needle);
    }
    refused("macro-rules", &body("macro_rules! sneak { () => { 1 } }", ""), "`macro_rules` is not allowed");
}

#[test]
fn items_and_attributes_outside_the_list_are_refused() {
    for (name, items, needle) in [
        ("static", "static COUNT: i64 = 0;", "`static` is not allowed"),
        ("static-mut", "static mut COUNT: i64 = 0;", "`static` is not allowed"),
        ("unsafe-fn", "unsafe fn f() {}", "`unsafe` is not allowed"),
        ("extern-block", "extern \"C\" { fn getpid() -> i32; }", "`extern` is not allowed"),
        ("extern-fn", "extern \"C\" fn f() {}", "`extern` is not allowed"),
        ("trait", "trait Sneak { fn f(&self); }", "`trait` is not allowed"),
        ("union", "union Bits { a: u64, b: i64 }", "`union` is not allowed"),
        ("async-fn", "async fn later() {}", "`async` is not allowed"),
        ("stray-expression", "1 + 1;", "at the top level of body.rs"),
        ("stray-semicolon", ";", "at the top level of body.rs"),
        ("fn-without-body", "fn f();", "has no body"),
        ("impl-drop", "struct Guard;\nimpl Drop for Guard { fn drop(&mut self) {} }", "implementing a trait"),
        (
            "impl-iterator",
            "struct Forever;\nimpl Iterator for Forever { type Item = (); fn next(&mut self) -> Option<()> { Some(()) } }",
            "implementing a trait",
        ),
        ("impl-negative", "struct Mine;\nimpl !Sized for Mine {}", "implementing a trait"),
        ("impl-generated", "impl Input { pub fn clone(&self) -> i64 { 1 } }", "an `impl` block for `Input` is not allowed"),
        ("impl-cx", "impl<'a> Cx<'a> { fn raw(&mut self) {} }", "an `impl` block for `Cx` is not allowed"),
        ("impl-foreign", "impl Vec<i64> { fn f(&self) {} }", "an `impl` block for `Vec` is not allowed"),
        ("impl-alias", "type Mine = Output;\nimpl Mine { fn f(&self) {} }", "an `impl` block for `Mine` is not allowed"),
        ("own-cx", "struct Cx;", "body.rs defines `Cx`"),
        ("own-row", "struct NewestRow { id: i64 }", "body.rs defines `NewestRow`"),
        ("own-error", "enum Error { Mine }", "body.rs defines `Error`"),
        ("cfg-attr", "#[cfg_attr(test, inline)]\nfn f() {}", "the attribute `#[cfg_attr(test, inline)]` is not allowed"),
        ("test-attr", "#[test]\nfn f() {}", "the attribute `#[test]` is not allowed"),
        ("no-mangle", "#[no_mangle]\npub fn malloc() {}", "the attribute `#[no_mangle]` is not allowed"),
        ("unsafe-no-mangle", "#[unsafe(no_mangle)]\npub fn malloc() {}", "the attribute `#[unsafe(no_mangle)]` is not allowed"),
        ("export-name", "#[export_name = \"malloc\"]\npub fn f() {}", "the attribute `#[export_name = \"malloc\"]` is not allowed"),
        ("link-section", "#[link_section = \".init_array\"]\nfn f() {}", "is not allowed in a script body"),
        ("global-allocator", "#[global_allocator]\nconst A: i64 = 1;", "the attribute `#[global_allocator]` is not allowed"),
        ("panic-handler", "#[panic_handler]\nfn f() {}", "the attribute `#[panic_handler]` is not allowed"),
        ("inner-attribute", "#![allow(unused_must_use)]", "an inner attribute"),
        ("allow-must-use", "#[allow(unused_must_use)]\nfn f() {}", "the attribute `#[allow(unused_must_use)]` is not allowed"),
        ("allow-recursion", "#[allow(unconditional_recursion)]\nfn f() {}", "the attribute `#[allow(unconditional_recursion)]` is not allowed"),
        ("allow-mixed", "#[allow(dead_code, unsafe_code)]\nfn f() {}", "the attribute `#[allow(dead_code, unsafe_code)]` is not allowed"),
        ("allow-warnings", "#[allow(warnings)]\nfn f() {}", "the attribute `#[allow(warnings)]` is not allowed"),
        ("derive-unknown", "#[derive(Debug, Serialize)]\nstruct S;", "the attribute `#[derive(Debug, Serialize)]` is not allowed"),
        ("doc-include", "#[doc = include_str!(\"/etc/passwd\")]\nfn f() {}", "is not allowed in a script body"),
        ("inline-odd", "#[inline(sometimes)]\nfn f() {}", "the attribute `#[inline(sometimes)]` is not allowed"),
        ("track-caller", "#[track_caller]\nfn f() {}", "the attribute `#[track_caller]` is not allowed"),
        ("repr", "#[repr(C)]\nstruct S { a: i64 }", "the attribute `#[repr(C)]` is not allowed"),
    ] {
        refused(&format!("item-{name}"), &body(items, ""), needle);
    }
    for (name, stmts, needle) in [
        ("unsafe-block", "let _p = unsafe { *(&id as *const i64) };", "`unsafe` is not allowed"),
        ("static-in-fn", "static SEEN: i64 = 0;", "`static` is not allowed"),
        ("async-block", "let _f = async { 1 };", "`async` is not allowed"),
        ("await", "let _f = later().await;", "`await` is not allowed"),
        ("leak-vec", "let _forever: &'static mut [i64] = vec![id].leak();", "`leak` is not allowed"),
        ("leak-string", "let _forever: &'static str = input.body.clone().leak();", "`leak` is not allowed"),
        ("cfg-not", "if cfg!(not(test)) { return Err(Error::Invalid(String::new())); }", "`cfg` is not allowed"),
        ("attr-on-statement", "#[cfg(test)]\n    let _only_in_tests = 1;", "the attribute `#[cfg(test)]` is not allowed"),
        ("fn-pointer", "let _f: fn(i64) -> i64 = |n| n;", "a function pointer type"),
        ("trait-object", "let _f: &dyn Fn(i64) -> i64 = &|n| n;", "`dyn` is not allowed"),
    ] {
        refused(&format!("stmt-{name}"), &body("", stmts), needle);
    }
}

#[test]
fn panics_on_purpose_are_refused() {
    for (name, stmts, needle) in [
        ("unwrap", "let _n = input.body.parse::<i64>().unwrap();", "`unwrap` is not allowed"),
        ("expect", "let _n = input.body.parse::<i64>().expect(\"a number\");", "`expect` is not allowed"),
        ("panic", "if id > 5 { panic!(\"no\"); }", "`panic` is not allowed"),
        ("unreachable", "if id > 5 { unreachable!(); }", "`unreachable` is not allowed"),
        ("todo", "todo!();", "`todo` is not allowed"),
        ("unimplemented", "unimplemented!();", "`unimplemented` is not allowed"),
        ("assert", "assert!(id > 0);", "`assert` is not allowed"),
        ("assert-eq", "assert_eq!(id, 1);", "`assert_eq` is not allowed"),
        ("assert-ne", "assert_ne!(id, 2);", "`assert_ne` is not allowed"),
        ("debug-assert-ne", "debug_assert_ne!(id, 2);", "`debug_assert_ne` is not allowed"),
    ] {
        refused(&format!("panic-{name}"), &body("", stmts), needle);
    }
    passes("todo-local-binding", SPEC, &body("struct Col { todo: i64 }", "let todo = Col { todo: id }; let _ = todo.todo != 0;"));
}

// ---------------------------------------------------------------------------------------
// Running for ever
// ---------------------------------------------------------------------------------------

#[test]
fn loops_without_an_end_are_refused() {
    for (name, items, stmts, needle) in [
        ("loop", "", "loop { }", "`loop` is not allowed"),
        ("while", "", "let mut n = 0; while n >= 0 { n += 1; }", "`while` is not allowed"),
        ("while-let", "", "let mut it = input.body.chars(); while let Some(_c) = it.next() { }", "`while` is not allowed"),
        ("labelled-loop", "", "'outer: loop { break 'outer; }", "`loop` is not allowed"),
        ("for-open", "", "for _ in 0u64.. { }", "an open-ended range"),
        ("for-open-expr", "", "for _ in id.. { }", "an open-ended range"),
        ("open-in-parens", "", "let _n = (1..).map(|n| n * 2).count();", "an open-ended range"),
        ("open-in-array", "", "for r in [0u64..] { for _ in r { } }", "an open-ended range"),
        ("open-in-vec", "", "let rs = vec![0u64..]; for r in rs { for _ in r { } }", "an open-ended range"),
        ("open-stored", "", "let r = 0u64..; for _ in r { }", "an open-ended range"),
        ("open-as-argument", "fn spin(r: impl Iterator<Item = u64>) -> usize { r.count() }", "let _n = spin(0..);", "an open-ended range"),
        ("open-zip", "", "let _n = input.body.chars().zip(0..).count();", "an open-ended range"),
        ("open-after-block", "", "for _ in { 0u64 }.. { }", "an open-ended range"),
        ("open-let-else", "", "let r = 0u64.. else { return Err(Error::Invalid(String::new())) }; for _ in r { }", "an open-ended range"),
        (
            "open-own-get",
            "struct Mine;\nimpl Mine { fn get(&self, r: impl Iterator<Item = u64>) -> usize { r.count() } }",
            "let _n = Mine.get(0..);",
            "an open-ended range",
        ),
        ("open-second-argument", "", "let mut v = vec![1u64]; v.splice(0.., 0..);", "an open-ended range"),
        ("three-dots", "", "let _r = 0...5;", "`...` is not allowed"),
        ("cycle", "", "let _n = input.body.chars().cycle().count();", "`cycle` is not allowed"),
        ("cycle-take", "", "let _v: Vec<char> = input.body.chars().cycle().take(5).collect();", "`cycle` is not allowed"),
        ("repeat-fn", "", "for _ in repeat(1) { }", "`repeat` as a function is not allowed"),
        ("repeat-with", "", "for _ in repeat_with(|| 1) { }", "`repeat_with` is not allowed"),
        ("successors", "", "for _ in successors(Some(1), |n| Some(n + 1)) { }", "`successors` is not allowed"),
        ("from-fn", "", "for _ in from_fn(|| Some(1)) { }", "`from_fn` is not allowed"),
    ] {
        refused(&format!("loop-{name}"), &body(items, stmts), needle);
    }
}

#[test]
fn recursion_is_refused() {
    for (name, items, stmts, needle) in [
        ("direct", "fn f(n: i64) -> i64 { if n == 0 { 0 } else { f(n - 1) } }", "let _n = f(id);", "the function `f` can call itself"),
        (
            "mutual",
            "fn a(n: i64) -> i64 { b(n) }\nfn b(n: i64) -> i64 { c(n) }\nfn c(n: i64) -> i64 { if n == 0 { 0 } else { a(n - 1) } }",
            "let _n = a(id);",
            "the function `a` can call itself through `b` and `c`",
        ),
        (
            "through-run",
            "fn again(cx: &mut Cx, input: Input) -> Result<Output, Error> { run(cx, input) }",
            "if id > 5 { return again(cx, input); }",
            "can call itself",
        ),
        (
            "in-closure",
            "fn f(n: i64) -> i64 { let step = |m: i64| if m == 0 { 0 } else { f(m - 1) }; step(n) }",
            "let _n = f(id);",
            "the function `f` can call itself",
        ),
        (
            "as-value",
            "fn apply(g: impl Fn(i64) -> i64, n: i64) -> i64 { g(n) }\nfn f(n: i64) -> i64 { if n == 0 { 0 } else { apply(f, n - 1) } }",
            "let _n = f(id);",
            "the function `f` can call itself",
        ),
        (
            "nested-fn",
            "fn outer(n: i64) -> i64 { fn inner(n: i64) -> i64 { if n == 0 { 0 } else { outer(n - 1) } } inner(n) }",
            "let _n = outer(id);",
            "can call itself",
        ),
        (
            "method",
            "struct Walk;\nimpl Walk { fn go(&self, n: i64) -> i64 { if n == 0 { 0 } else { self.go(n - 1) } } }",
            "let _n = Walk.go(id);",
            "the function `go` can call itself",
        ),
        (
            "method-self-path",
            "struct Walk;\nimpl Walk { fn go(n: i64) -> i64 { if n == 0 { 0 } else { Self::go(n - 1) } } }",
            "let _n = Walk::go(id);",
            "the function `go` can call itself",
        ),
        (
            "method-own-path",
            "struct Walk;\nimpl Walk { fn go(n: i64) -> i64 { if n == 0 { 0 } else { Walk::go(n - 1) } } }",
            "let _n = Walk::go(id);",
            "the function `go` can call itself",
        ),
        (
            "method-and-fn",
            "struct Walk;\nimpl Walk { fn go(&self, n: i64) -> i64 { helper(self, n) } }\nfn helper(w: &Walk, n: i64) -> i64 { if n == 0 { 0 } else { w.go(n - 1) } }",
            "let _n = Walk.go(id);",
            "can call itself through",
        ),
        (
            "fn-pointer-field",
            "struct Rec(fn(&Rec, i64) -> i64);\nfn go(r: &Rec, n: i64) -> i64 { if n == 0 { 0 } else { (r.0)(r, n - 1) } }",
            "let r = Rec(go); let _n = (r.0)(&r, id);",
            "a function pointer type",
        ),
        (
            "dyn-closure",
            "struct Rec<'a>(&'a dyn Fn(&Rec, i64) -> i64);",
            "let r = Rec(&|r, n| if n == 0 { 0 } else { (r.0)(r, n - 1) }); let _n = (r.0)(&r, id);",
            "`dyn` is not allowed",
        ),
        (
            "type",
            "struct Node { kids: Vec<Node> }",
            "let mut n = Node { kids: Vec::new() }; for _ in 0..id { n = Node { kids: vec![n] }; }",
            "the type `Node` contains itself",
        ),
        ("types-mutual", "struct A { b: Vec<B> }\nstruct B { a: Option<Vec<A>> }", "", "contains itself"),
        ("type-enum", "enum List { End, More(i64, Vec<List>) }", "", "the type `List` contains itself"),
    ] {
        refused(&format!("rec-{name}"), &body(items, stmts), needle);
    }
}

// ---------------------------------------------------------------------------------------
// What the compiler holds
// ---------------------------------------------------------------------------------------

#[test]
fn names_outside_the_list_do_not_exist_for_a_body() {
    // None of these words is banned. They are simply not there.
    let types = [
        "Conn",
        "Val",
        "Row",
        "Fields",
        "Req",
        "Resp",
        "Env",
        "Jobs",
        "Job",
        "Mailbox",
        "Session",
        "SessionChange",
        "CookieChange",
        "Effects",
        "Outcome",
        "Db",
        "JobQueue",
        "Handled",
        "Box",
        "Rc",
        "Arc",
        "Cell",
        "RefCell",
        "Mutex",
        "Path",
        "PathBuf",
        "File",
        "Command",
        "TcpStream",
        "Instant",
        "SystemTime",
        "Duration",
    ];
    let mut stmts = String::new();
    for (i, t) in types.iter().enumerate() {
        stmts.push_str(&format!("let _t{i}: Option<{t}> = None;\n    "));
    }
    let values = ["call", "handle", "parse", "validate", "to_json", "SCRIPT", "size_of", "spawn", "sleep", "exit", "stdin", "forget"];
    for (i, v) in values.iter().enumerate() {
        stmts.push_str(&format!("let _v{i} = {v};\n    "));
    }
    stmts.push_str("let _m1 = vec::Vec::<i64>::new();\n    let _m2 = sealed::SCRIPT;\n    let _m3 = script::SCRIPT;\n    let _m4 = body::run;\n    let _m5 = fs::read(\"/etc/passwd\");\n    let _m6 = add::SCRIPT;\n    let _m7 = shard_notes::add::SCRIPT;");
    let items = "fn bound<T: Drop>(_t: T) {}\nfn path<P: AsRef<str>>(_p: P) {}\nfn out<W: Write>(_w: W) {}";
    let (ok, out) = check("names", SPEC, &body(items, &stmts));
    assert!(!ok && !out.contains("E010"), "{out}");
    for t in types {
        assert!(out.contains(&format!("cannot find type `{t}` in this scope")), "`{t}` should not exist for a body:\n{out}");
    }
    for v in values {
        assert!(out.contains(&format!("cannot find value `{v}` in this scope")), "`{v}` should not exist for a body:\n{out}");
    }
    for m in ["vec", "sealed", "script", "body", "fs", "add", "shard_notes"] {
        assert!(out.contains(&format!("cannot find module or crate `{m}` in this scope")), "`{m}::` should lead nowhere:\n{out}");
    }
    for t in ["Drop", "AsRef", "Write"] {
        assert!(out.contains(&format!("cannot find trait `{t}` in this scope")), "`{t}` should not exist for a body:\n{out}");
    }
}

#[test]
fn what_the_spec_does_not_declare_is_not_in_cx() {
    rustc_refuses("no-mail", SPEC, &body("", "cx.mail.send(\"a@example.com\", \"hi\", \"text\");"), &["no field `mail`"]);
    rustc_refuses("no-session", SPEC, &body("", "cx.session.sign_in(1, \"admin\");"), &["no field `session`"]);
    rustc_refuses("no-jobs", SPEC, &body("", "cx.jobs.billing_deliver(0, 1);"), &["no field `jobs`"]);
    rustc_refuses("no-query", SPEC, &body("", "let _n = cx.db.delete_everything()?;"), &["no method named `delete_everything`"]);
    // The connection behind the declared queries.
    rustc_refuses("raw-field", SPEC, &body("", "cx.db.c.batch(\"DELETE FROM tags\")?;"), &["field `c` of struct `", "Db` is private"]);
}

#[test]
fn a_dropped_query_result_is_refused_whatever_the_body_allows() {
    refused("drop-let", &body("", "let _ = cx.db.insert(cx.actor.id, \"again\");"), "ignores a failed query");
    refused("drop-assign", &body("", "_ = cx.db.insert(cx.actor.id, \"again\");"), "`_ = cx.db.insert(cx.actor.id, \"again\")` ignores a failed query");
    rustc_refuses("drop-plain", SPEC, &body("", "cx.db.insert(cx.actor.id, \"again\");"), &["unused `Result` that must be used", "a query result was dropped"]);
}

/// A `json` column is a `String`, and every first guess at reading it names `Json`'s own way.
#[test]
fn a_wrong_guess_at_reading_json_is_told_how_it_is_read() {
    let says = "read it with `Json`";
    rustc_refuses("json-string", SPEC, &body("", "let n = input.body.items().len(); if n > 0 { return Err(Error::NotFound); }"), &["E0599", says]);
    rustc_refuses(
        "json-variant",
        SPEC,
        &body("", "if let Json::Text(_) = Json::parse(&input.body).map_err(Error::Invalid)? { return Err(Error::NotFound); }"),
        &["E0599", says, "Json::Str(s)"],
    );
    let (ok, out) = check("json-not", SPEC, &body("", "let n: i64 = \"1\";"));
    assert!(!ok && out.contains("E0308") && !out.contains(says), "a hint about JSON on an error that has none:\n{out}");
}

/// Compile the shard of the one-script app with `rustc` directly, as `kumi` would, but
/// without `kumi`'s rules having seen body.rs. Returns (compiled, compiler output).
struct Alone {
    dir: PathBuf,
    rt: PathBuf,
    deps: Vec<PathBuf>,
}

impl Alone {
    fn cache() -> PathBuf {
        match std::env::var("KUMI_CACHE") {
            Ok(d) => PathBuf::from(d),
            Err(_) => PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache").join("kumi"),
        }
    }

    fn rustc(dir: &Path, rt: &Path, deps: &[PathBuf]) -> (bool, String) {
        let mut cmd = Command::new("rustc");
        cmd.arg("--edition=2024").arg("--crate-name").arg("shard_notes").arg(dir.join(".kumi/gen/shard_notes.rs"));
        cmd.arg("--crate-type=rlib").arg("--emit=metadata").arg("--out-dir").arg(dir.join(".kumi/alone"));
        cmd.arg("--extern").arg(format!("kumi_rt={}", rt.display()));
        for d in deps {
            cmd.arg("-L").arg(format!("dependency={}", d.display()));
        }
        let out = cmd.current_dir(dir).output().expect("run rustc");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    /// Check a harmless body with `kumi`, which writes the generated code and builds the
    /// runtime, then find that runtime in the cache: the newest one the generated code compiles against.
    fn new(name: &str) -> Alone {
        let dir = app(name, SPEC, &body("", ""));
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(ok, "{out}");
        let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let folders = |sub: &str| -> Vec<PathBuf> { std::fs::read_dir(Self::cache().join(sub)).into_iter().flatten().flatten().map(|e| e.path()).collect() };
        let mut rts: Vec<PathBuf> = folders("rt").into_iter().filter(|p| p.join("ok").exists()).collect();
        rts.sort_by_key(|p| std::cmp::Reverse(modified(p)));
        let deps: Vec<PathBuf> = folders("deps").into_iter().map(|p| p.join("target/release/deps")).filter(|p| p.is_dir()).collect();
        let mut last = String::new();
        for rt in rts {
            for lib in ["libkumi_rt.rlib", "libkumi_rt.so", "libkumi_rt.dylib"] {
                let path = rt.join(lib);
                if !path.exists() {
                    continue;
                }
                let (ok, out) = Self::rustc(&dir, &path, &deps);
                if ok {
                    return Alone { dir, rt: path, deps };
                }
                last = out;
            }
        }
        panic!("no runtime in {} compiles the generated code:\n{last}", Self::cache().display());
    }

    fn compile(&self, text: &str) -> (bool, String) {
        std::fs::write(self.dir.join("scripts/notes/add/body.rs"), text).unwrap();
        Self::rustc(&self.dir, &self.rt, &self.deps)
    }

    fn refuses(&self, what: &str, text: &str, needle: &str) {
        let (ok, out) = self.compile(text);
        assert!(!ok && out.contains(needle), "{what}: the compiler alone should refuse this and say {needle:?}; compiled: {ok}\n{out}");
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn without_the_rules_the_compiler_still_holds_the_scope() {
    let alone = Alone::new("alone");
    // Paths and macros that the rules refuse by name do not resolve in the body's module either.
    alone.refuses("std", &body("", "let _s = std::env::var(\"KUMI_SECRET\");"), "cannot find module or crate `std` in this scope");
    alone.refuses("core", &body("", "let _s = core::mem::size_of::<i64>();"), "cannot find module or crate `core` in this scope");
    alone.refuses("runtime", &body("", "let _s = kumi_rt::run::now_ms();"), "cannot find module or crate `kumi_rt` in this scope");
    // The standard macros come from the prelude, and the body's module has none.
    for m in [
        "println!(\"x\")",
        "eprintln!(\"x\")",
        "dbg!(1)",
        "todo!()",
        "unimplemented!()",
        "assert_eq!(1, 1)",
        "debug_assert!(true)",
        "write!(1)",
        "thread_local!()",
    ] {
        let name = m.split('!').next().unwrap();
        alone.refuses(m, &body("", &format!("let _m = {m};")), &format!("cannot find macro `{name}` in this scope"));
    }
    // The compiler's built-in macros are found without a prelude. The runtime has a macro of
    // the same name for each, which refuses to expand. The ones that read files or the
    // environment at build time, or tell a test build from another, are imported by name and
    // replace the built-in ones.
    for m in [
        "include_str!(\"/etc/passwd\")",
        "include_bytes!(\"/etc/passwd\")",
        "env!(\"HOME\")",
        "option_env!(\"KUMI_SECRET\")",
        "cfg!(test)",
        "cfg!(debug_assertions)",
    ] {
        alone.refuses(m, &body("", &format!("let _m = {m};")), "this macro is not available in a script body");
    }
    alone.refuses("include", &body("include!(\"/etc/passwd\");", ""), "this macro is not available in a script body");
    // The rest come in with the other names, which leaves the compiler two macros of one name
    // and no way to choose: an error as well.
    for m in [
        "panic!(\"x\")",
        "unreachable!()",
        "assert!(true)",
        "compile_error!(\"x\")",
        "concat!(\"a\", \"b\")",
        "stringify!(a)",
        "file!()",
        "line!()",
        "column!()",
        "module_path!()",
        "format_args!(\"x\")",
    ] {
        let name = m.split('!').next().unwrap();
        alone.refuses(m, &body("", &format!("let _m = {m};")), &format!("`{name}` is ambiguous"));
    }
    alone.refuses("drop", &body("struct Guard;\nimpl Drop for Guard { fn drop(&mut self) {} }", ""), "cannot find trait `Drop` in this scope");
    alone.refuses("box", &body("", "let _b = Box::new(1);"), "cannot find type `Box` in this scope");
    // The review's finding 2, as written: its own `Db` does not get the connection.
    let own_db = "pub struct Db<'a> { pub c: &'a mut dyn Conn }\nimpl<'a> Db<'a> {\n    pub fn _new(c: &'a mut dyn Conn) -> Db<'a> { Db { c } }\n}";
    alone.refuses("own-db", &body(own_db, "let rows = cx.db.c.query(\"SELECT name FROM tags\", &[])?;"), "cannot find trait `Conn` in this scope");
    // Even with a path into the generated module, what guards the connection is private.
    alone.refuses("super-new", &body("", "let _d = super::sealed::Db::new;"), "associated function `new` is private");
    alone.refuses("crate-field", &body("fn peek(d: crate::add::Db) { let _c = d.c; }", ""), "Db` is private");
    // Lints the generated crate forbids: an `allow` in the body cannot switch them off.
    alone.refuses("unsafe", &body("", "let _p = unsafe { *(&id as *const i64) };"), "usage of an `unsafe` block");
    alone.refuses("no-mangle", &body("#[unsafe(no_mangle)]\npub fn malloc() {}", ""), "usage of the unsafe `no_mangle` attribute");
    alone.refuses("extern", &body("unsafe extern \"C\" { fn getpid() -> i32; }", ""), "usage of an `unsafe extern` block");
    alone.refuses("allow-unsafe", &body("#[allow(unsafe_code)]\nfn f() {}", ""), "allow(unsafe_code) incompatible with previous forbid");
    alone.refuses(
        "allow-must-use",
        &body("#[allow(unused_must_use)]\nfn quiet(cx: &mut Cx) { cx.db.insert(1, \"again\"); }", ""),
        "allow(unused_must_use) incompatible with previous forbid",
    );
    alone.refuses("recursion", &body("#[allow(unconditional_recursion)]\nfn f(n: i64) -> i64 { f(n) }", ""), "incompatible with previous forbid");
    alone.refuses("recursion-plain", &body("fn f(n: i64) -> i64 { f(n) }", ""), "function cannot return without recursing");
    alone.refuses("non-ascii", &body("", "let caf\u{e9} = 1;"), "identifier contains non-ASCII characters");
    alone.refuses("inner-attribute", &body("#![allow(dead_code)]", ""), "an inner attribute is not permitted in this context");
}

#[test]
fn what_only_the_rules_stop() {
    // The other side of the ledger, kept as a test so that it stays known: Rust has no switch
    // that takes these away from one module, so for them the rules are the only guard. Each
    // compiles when the rules have not seen it, and each is refused by `kumi check`.
    let alone = Alone::new("ledger");
    for (name, items, stmts, needle) in [
        ("absolute-path", "", "let _s = ::std::env::var(\"KUMI_SECRET\");", "`std` is not allowed"),
        ("crate-path", "", "let _s = crate::add::SCRIPT;", "`crate` is not allowed"),
        ("cfg-attribute", "#[cfg(test)]\nfn only_in_tests() {}", "", "the attribute `#[cfg(test)]` is not allowed"),
        ("loop", "", "for _ in 0..3 { loop { break; } }", "`loop` is not allowed"),
        ("open-range", "", "for _ in 0u64.. { break; }", "an open-ended range"),
        ("recursion", "fn down(n: i64) -> i64 { if n == 0 { 0 } else { down(n - 1) } }", "let _n = down(3);", "can call itself"),
        ("static", "static COUNT: i64 = 0;", "", "`static` is not allowed"),
        (
            "trait-impl",
            "struct Forever;\nimpl Iterator for Forever { type Item = (); fn next(&mut self) -> Option<()> { Some(()) } }",
            "",
            "implementing a trait",
        ),
        ("unwrap", "", "let _n = Some(1).unwrap();", "`unwrap` is not allowed"),
    ] {
        let text = body(items, stmts);
        let (ok, out) = alone.compile(&text);
        assert!(
            ok,
            "{name}: expected this to compile without the rules (if it no longer does, the compiler has taken over: move it to the test above):\n{out}"
        );
        refused(&format!("ledger-{name}"), &text, needle);
    }
}
