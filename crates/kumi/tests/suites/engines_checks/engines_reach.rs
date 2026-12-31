//! What the interpreter was taught last, each through both engines (`kumi engines`): a file as
//! an answer, its page kept in memory, fields left out of an answer, mail put together in
//! steps, feature flags, rows of two queries with the same columns, and patterns against the
//! types of a helper. Nothing here may be left out by the interpreter, and nothing may differ.
//!
//!   cargo test -p kumi --test engines_reach
use crate::capkit;
use crate::tmpkit;
use capkit::kumi;
use std::path::{Path, PathBuf};

const SCHEMA: &str = "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, title TEXT NOT NULL, body TEXT, done INTEGER NOT NULL DEFAULT 0);
CREATE TABLE flags (id INTEGER PRIMARY KEY, name TEXT NOT NULL, scope TEXT NOT NULL, subject_id INTEGER NOT NULL, enabled INTEGER NOT NULL);
";

fn app(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let mut all = vec![("schema.sql", SCHEMA)];
    all.extend_from_slice(files);
    tmpkit::own(capkit::app(&format!("reach-{name}"), &all))
}

/// Every script of the app does the same in both engines, and its tests pass in each.
fn same_in_both(dir: &Path, scripts: usize) {
    let (ok, out) = kumi(dir, &["test", "--quick", "--json"]);
    assert!(ok && out.contains(&format!("\"scripts_run\":{scripts}")) && out.contains("\"not_run\":[]"), "{out}");
    let (ok, out) = kumi(dir, &["engines", "--json"]);
    assert!(ok && out.contains(&format!("\"scripts_identical\":{scripts}")) && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
    let (ok, out) = kumi(dir, &["test"]);
    assert!(ok && !out.contains("E901"), "{out}");
}

#[test]
fn a_file_as_an_answer_built_kept_in_memory_and_refused() {
    // The page is cached: its example asks for the second answer to come from memory, which the
    // generated test holds against the types the spec declares.
    let feed = r#"kind = "page"
route = "GET /feed.csv"
actor = "public"
cache = true

[output]
file = { types = ["text/csv"], max_bytes = 5000 }

[effects]
read = ["notes"]

[query.all]
sql = "SELECT id, title, body FROM notes ORDER BY id"
args = {}
returns = "many"
allow_scan = true

[[example]]
name = "every note, and the second time from memory"
anonymous = true
seed = "INSERT INTO notes (id, owner_id, title, body, done) VALUES (1, 1, 'plain', NULL, 0), (2, 1, 'a, b', 'text', 1), (3, 2, '=1+1', 'more', 0)"
ok = {}
cache_hit = true
file_name = "notes.csv"
file_type = "text/csv"
file_text_contains = ["1,plain,\r\n", "2,\"a, b\",text\r\n"]
headers_contain = ["x-rows: 3"]
"#;
    let feed_body = r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let mut csv = Csv::new();
    csv.row(&["id", "title", "body"]);
    let notes = cx.db.all()?;
    for note in &notes {
        csv.row(&[&note.id.to_string(), &note.title, note.body.as_deref().unwrap_or("")]);
    }
    let file = FileAnswer::csv("notes.csv", csv).header("x-rows", &notes.len().to_string());
    Ok(Output { file })
}
"#;
    // An action that answers a picture, a text or an error: every constructor, and none of them right by luck.
    let card = r#"kind = "action"
route = "POST /card"
actor = "user"

[input]
kind = { type = "text", one_of = ["text", "bytes", "inline", "none"] }
size = { type = "int", min = 0, max = 40 }

[output]
file = { types = ["text/plain", "image/png"], max_bytes = 100 }

[errors]
nothing = 404

[effects]

[[example]]
name = "a text"
input = { kind = "text", size = 3 }
ok = {}
file_bytes = 3

[[example]]
name = "nothing to send"
input = { kind = "none", size = 0 }
err = "nothing"
"#;
    let card_body = r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let file = match input.kind.as_str() {
        "text" => FileAnswer::text("a.txt", "text/plain", "x".repeat(input.size as usize)),
        "inline" => FileAnswer::inline_text("b.txt", "text/plain", format!("{:>1$}", "x", input.size as usize)),
        "bytes" => {
            let mut png: Vec<u8> = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13];
            png.resize(12 + input.size as usize, 0);
            FileAnswer::bytes("dot.png", "image/png", png)
        }
        _ => return Err(Error::Nothing),
    };
    Ok(Output { file })
}
"#;
    let dir = app(
        "files",
        &[
            ("scripts/notes/feed/spec.toml", feed),
            ("scripts/notes/feed/body.rs", feed_body),
            ("scripts/notes/card/spec.toml", card),
            ("scripts/notes/card/body.rs", card_body),
        ],
    );
    same_in_both(&dir, 2);
    // What a file may be is the runtime's to say, and both engines say it in its words.
    let spec = dir.join("scripts/notes/card/spec.toml");
    std::fs::write(&spec, card.replace("max_bytes = 100", "max_bytes = 20")).unwrap();
    let said =
        |out: &str| out.lines().find(|l| l.contains("the script answered a file")).map(|l| l[l.find("the script answered a file").unwrap()..].to_string());
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(!ok, "{quick}");
    let (ok, full) = kumi(&dir, &["test"]);
    assert!(!ok && !full.contains("E901"), "{full}");
    assert!(said(&quick).is_some() && said(&quick) == said(&full), "{quick}\n{full}");
}

#[test]
fn fields_left_out_mail_in_steps_flags_and_rows_with_two_names() {
    let list = r#"kind = "page"
route = "GET /notes"
actor = "user"
format = "json"
omit_none = true

[output]
open = "rows:open"
closed = "rows:closed"
shown = "text"
note = "text?"
new = "bool"
team = "bool"

[effects]
read = ["notes"]
flags = "flags"

[query.open]
sql = "SELECT id, title, body FROM notes WHERE owner_id = :owner AND done = 0 ORDER BY id"
args = { owner = "int" }
returns = "many"
allow_scan = true

[query.closed]
sql = "SELECT id, title, body FROM notes WHERE owner_id = :owner AND done = 1 ORDER BY id"
args = { owner = "int" }
returns = "many"
allow_scan = true

[[example]]
name = "nothing to say is left out, and a row says null for an empty column"
actor = { id = 1 }
seed = "INSERT INTO notes (id, owner_id, title, body, done) VALUES (1, 1, 'plain', NULL, 0), (2, 1, 'a, b', 'text', 1), (3, 2, '=1+1', 'more', 0); INSERT INTO flags (id, name, scope, subject_id, enabled) VALUES (1, 'new', 'all', 0, 1), (2, 'new', 'user', 2, 0), (3, 'team', 'team', 7, 1)"
ok = { new = true, team = true }
json_lacks = ["\"note\""]
json_contains = ["\"body\":null"]
"#;
    // `ClosedRow` is another name for `OpenRow`: the two queries select the same columns.
    let list_body = r#"pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    let open = cx.db.open(cx.actor.id)?;
    let mut closed = cx.db.closed(cx.actor.id)?;
    let made = ClosedRow { id: 9, title: "made".to_string(), body: None };
    let same = open.first().is_some_and(|o| *o == made);
    let ClosedRow { title, .. } = &made;
    let shown = format!("{made:?} {same} {title}");
    closed.push(made);
    let (new, team) = (cx.flags.on_for_user("new", cx.actor.id), cx.flags.on_for_team("team", 7) && !cx.flags.on("nobody made this"));
    let note = closed.iter().find(|c| c.id == 77).map(|c| c.title.clone());
    Ok(Output { open, closed, shown, note, new, team })
}
"#;
    let send = r#"kind = "action"
route = "POST /send"
actor = "user"

[input]
to = { type = "text", min = 3, max = 60 }
quiet = "bool"

[output]
sent = "bool"

[effects]
mail = true

[[example]]
name = "says it with a tag"
input = { to = "ada@example.com", quiet = false }
ok = { sent = true }
mails = 1
mail_contains = ["Hello"]
"#;
    let send_body = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut mail = Mail::new(&input.to, "Hello", "A text.").html("<p>A text.</p>").tag("kind", "hello").reply_to("help@example.com");
    if input.quiet {
        mail = mail.list_unsubscribe("https://example.com/stop");
    }
    let sent = mail.contains("Hello");
    cx.mail.send_mail(mail);
    Ok(Output { sent })
}
"#;
    let dir = app(
        "rest",
        &[
            ("scripts/notes/list/spec.toml", list),
            ("scripts/notes/list/body.rs", list_body),
            ("scripts/notes/send/spec.toml", send),
            ("scripts/notes/send/body.rs", send_body),
        ],
    );
    same_in_both(&dir, 2);
}

/// A type of a helper is itself in a pattern, by whatever name the pattern has for it: a `_`
/// arm behind it is for the values the pattern leaves, not for all of them.
#[test]
fn patterns_against_the_types_of_a_helper() {
    let helper = r#"#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub from: i64,
    pub to: i64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Tag(pub String, pub i64);
#[derive(Debug, Clone, PartialEq)]
pub enum Due {
    Never,
    On { day: i64 },
    Between(Span),
}
pub fn kind(s: &Span) -> &'static str {
    match s {
        Span { from: 0, .. } => "from the start",
        Span { from, to } if from == to => "one day",
        _ => "some days",
    }
}
pub fn called(t: &Tag) -> String {
    match t {
        Tag(name, 0) => name.clone(),
        Tag(name, n) if *n < 0 => format!("-{name}"),
        _ => "other".to_string(),
    }
}
pub fn due(n: i64) -> Due {
    match n.rem_euclid(3) {
        0 => Due::Never,
        1 => Due::On { day: n },
        _ => Due::Between(Span { from: 0, to: n }),
    }
}
pub fn shift(s: &mut Span, by: i64) {
    let Span { from, to } = s;
    *from += by;
    *to += by;
}
pub fn said(d: &Due) -> String {
    match d {
        Due::On { day: 1 } => "first".to_string(),
        Due::On { .. } => "on a day".to_string(),
        Due::Between { .. } => "between".to_string(),
        Due::Never => "never".to_string(),
    }
}
pub fn hex(c: char) -> bool {
    ('0'..='9').contains(&c) || ('a'..'g').contains(&c)
}
pub fn letters() -> String {
    ('a'..='e').chain('x'..'z').collect()
}
"#;
    let spec = r#"kind = "action"
route = "POST /spans"
actor = "public"

[input]
a = { type = "int", min = -5, max = 5 }
b = { type = "int", min = -5, max = 5 }
word = { type = "text", max = 12 }

[output]
said = "text"

[effects]

[[example]]
name = "from the start"
anonymous = true
input = { a = 0, b = 4, word = "beef" }
ok = {}
"#;
    let body = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut span = helpers::spans::Span { from: input.a, to: input.b };
    let first = helpers::spans::kind(&span);
    helpers::spans::shift(&mut span, 1);
    let tag = helpers::spans::Tag(input.word.clone(), input.b);
    let due = helpers::spans::due(input.a);
    let here = match (&span, &tag) {
        (helpers::spans::Span { from: 1, to }, _) => *to,
        (_, helpers::spans::Tag(_, 2)) => 2,
        _ => -1,
    };
    let day = if let helpers::spans::Due::On { day } = &due { *day } else { 0 };
    let hex = input.word.chars().filter(|c| helpers::spans::hex(*c)).count();
    let early = ("a".to_string().."c".to_string()).contains(&input.word) || ("x".to_string()..).contains(&input.word);
    let above = [(1..).contains(&input.a), !(input.a..).contains(&input.b), (..=2).contains(&input.b), ('b'..).contains(&input.word.chars().next().unwrap_or('a'))];
    Ok(Output {
        said: format!(
            "{first} {} {span:?} {} {} {here} {day} {hex} {early} {above:?} {}",
            helpers::spans::kind(&span),
            helpers::spans::called(&tag),
            helpers::spans::said(&due),
            helpers::spans::letters()
        ),
    })
}
"#;
    let dir = app("patterns", &[("helpers/spans.rs", helper), ("scripts/spans/say/spec.toml", spec), ("scripts/spans/say/body.rs", body)]);
    same_in_both(&dir, 1);
}

/// Requests to other servers: what is said of the next one, every way to send, answers read
/// field by field, a stream given to a closure, a request for later, and the transaction that
/// opens only at the first query after them.
#[test]
fn requests_to_other_servers() {
    let charge = r#"kind = "action"
route = "POST /notes/:id/charge"
actor = "user"

[input]
id = { type = "int", min = 1 }
amount = { type = "int", min = 1, max = 100000 }

[output]
intent = "text"
total = "int"
paid = "bool"
note = "text?"

[errors]
not_found = 404
declined = 402
down = 502

[effects]
write = ["notes"]
http = [{ host = "api.example.com", secret = "PAY_KEY", headers = ["x-from"] }, "hooks.example.org"]

[query.title]
sql = "SELECT title FROM notes WHERE id = :id AND owner_id = :owner"
args = { id = "int", owner = "int" }
returns = "one?"

[query.keep]
sql = "UPDATE notes SET body = :body, done = 1 WHERE id = :id AND owner_id = :owner"
args = { body = "text", id = "int", owner = "int" }
returns = "exec"

[examples]
seed = "INSERT INTO notes (id, owner_id, title, body, done) VALUES (1, 1, 'first & \"last\"', NULL, 0), (2, 2, 'not mine', NULL, 0)"

[[example]]
name = "asked, kept, and told later"
input = { id = 1, amount = 1250 }
http = [{ status = 200, body = '{"id":"pi_1","amount":1250,"paid":true,"lines":[{"sku":"a","n":2},{"sku":"b","n":3}],"meta":{"note":"r\u00e9sum\u00e9"}}' }]
ok = { intent = "pi_1", total = 5, paid = true, note = "résumé" }
http_sent = 2
http_contains = ["amount=1250", "title=first%20%26%20%22last%22", "<PAY_KEY>", "charge-1-1250", "{\"intent\":\"pi_1\",\"title\":\"first & \\\"last\\\"\"}"]
db = [{ sql = "SELECT body FROM notes WHERE id = 1", is = "pi_1/a2b3" }]

[[example]]
name = "refused by the other server"
input = { id = 1, amount = 5 }
http = [{ status = 402, body = '{"error":"card_declined"}' }]
err = "declined"
db = [{ sql = "SELECT COUNT(*) FROM notes WHERE done = 1", is = 0 }]

[[example]]
name = "no answer"
input = { id = 1, amount = 5 }
http = [{ status = 0, error = "timeout" }]
err = "down"

[[example]]
name = "another user's"
input = { id = 2, amount = 5 }
err = "not_found"
"#;
    let charge_body = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(note) = cx.db.title(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let answer = cx.http.key(&format!("charge-{}-{}", input.id, input.amount)).retries(2).header("x-from", "notes").post_form(
        "https://api.example.com/v1/intents",
        &[("amount", &input.amount.to_string()), ("title", &note.title)],
    );
    if answer.status == 0 || !answer.error.is_empty() {
        return Err(Error::Down);
    }
    let Some(intent) = answer.text("id").filter(|_| answer.ok()) else { return Err(Error::Declined) };
    let mut total = 0;
    let mut kept = format!("{intent}/");
    for line in answer.items("lines") {
        let n = line.int("n").unwrap_or(0);
        total += n;
        kept.push_str(&line.text("sku").unwrap_or_default());
        kept += &n.to_string();
    }
    cx.db.keep(&kept, input.id, cx.actor.id)?;
    cx.http.post_json_later("https://hooks.example.org/paid", &format!("{{\"intent\":{},\"title\":{}}}", json_text(&intent), json_text(&note.title)));
    Ok(Output { intent, total, paid: answer.flag("paid").unwrap_or(false), note: answer.text("meta.note") })
}
"#;
    // Every other way to send, one after the other, without a query: no transaction opens.
    let every = r#"kind = "action"
route = "POST /every"
actor = "user"

[input]
text = { type = "text", min = 1, max = 40 }

[output]
statuses = "list:int"
kind = "text?"

[effects]
http = [{ host = "api.example.com", headers = ["x-one"] }]

[[example]]
name = "in order"
input = { text = "a \"b\"" }
http = [{ status = 200, body = "{}", headers = { "x-kind" = "first" } }, { status = 201 }, { status = 202 }, { status = 203 }, { status = 204 }, { status = 205 }, { status = 404, body = "gone" }]
ok = { statuses = [200, 201, 202, 203, 204, 205, 404], kind = "first" }
http_sent = 7
http_contains = ["PUT", "PATCH", "DELETE", "text/csv", "a;b"]
http_lacks = ["password"]
"#;
    let every_body = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let url = |path: &str| format!("https://api.example.com/{path}");
    let body = format!("{{\"text\":{}}}", json_text(&input.text));
    let first = cx.http.header("x-one", "1").get(&url("a"));
    let kind = first.header("x-kind").map(|k| k.to_string());
    let mut statuses = vec![first.status as i64];
    statuses.push(cx.http.post_json(&url("b"), &body).status as i64);
    statuses.push(cx.http.put_json(&url("c"), &body).status as i64);
    statuses.push(cx.http.patch_json(&url("d"), &body).status as i64);
    statuses.push(cx.http.post_text(&url("e"), "text/csv", "a;b\r\n").status as i64);
    statuses.push(cx.http.delete_json(&url("f"), &body).status as i64);
    statuses.push(cx.http.delete(&url("g")).status as i64);
    Ok(Output { statuses, kind })
}
"#;
    // A stream: each event is given to a closure that changes what stands outside it.
    let ask = r#"kind = "action"
route = "POST /ask"
actor = "user"

[input]
question = { type = "text", min = 1, max = 200 }

[output]
said = "text"
events = "int"
lines = "int"

[errors]
down = 502

[effects]
http = ["llm.example.com"]

[[example]]
name = "put together from its pieces"
input = { question = "hi" }
http = [{ status = 200, body = "event: delta\ndata: {\"text\":\"Hel\"}\n\nevent: delta\ndata: {\"text\":\"lo\"}\n\nevent: done\ndata: {}\n\n" }, { status = 200, body = "one\ntwo\nthree" }]
ok = { said = "Hello", events = 3, lines = 3 }

[[example]]
name = "not there"
input = { question = "hi" }
http = [{ status = 503 }]
err = "down"
"#;
    let ask_body = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut said = String::new();
    let mut events = 0;
    let body = format!("{{\"q\":{}}}", json_text(&input.question));
    let answer = cx.http.stream_post_json_sse("https://llm.example.com/v1", &body, |event, data| {
        events += 1;
        if event == "delta" && let Some(text) = Json::parse(data).ok().and_then(|j| j.text("text").map(|t| t.to_string())) {
            said.push_str(&text);
        }
        true
    });
    if !answer.ok() {
        return Err(Error::Down);
    }
    let mut lines = 0i64;
    cx.http.stream_post_json("https://llm.example.com/v2", &body, |line| {
        lines += if line.is_empty() { 0 } else { 1 };
        true
    });
    Ok(Output { said, events, lines })
}
"#;
    let dir = app(
        "http",
        &[
            ("kumi.toml", "name = \"notes\"\n"),
            ("scripts/pay/charge/spec.toml", charge),
            ("scripts/pay/charge/body.rs", charge_body),
            ("scripts/pay/every/spec.toml", every),
            ("scripts/pay/every/body.rs", every_body),
            ("scripts/pay/ask/spec.toml", ask),
            ("scripts/pay/ask/body.rs", ask_body),
        ],
    );
    same_in_both(&dir, 3);
}

/// A recorded call, run again in the interpreter: the status is the one the server answered
/// with, for a status of the spec's own and for one the body set.
#[test]
fn a_replay_in_the_interpreter_says_the_servers_status() {
    let spec = |route: &str, more: &str, ok: &str| {
        format!(
            "kind = \"action\"\nroute = \"POST {route}\"\nactor = \"user\"\n{more}\n[input]\ntitle = {{ type = \"text\", min = 1, max = 40 }}\n\n[output]\nid = \"int\"\n\n[effects]\nwrite = [\"notes\"]\n\n[query.add]\nsql = \"INSERT INTO notes (owner_id, title) VALUES (:owner, :title)\"\nargs = {{ owner = \"int\", title = \"text\" }}\nreturns = \"id\"\n\n[[example]]\nname = \"adds it\"\ninput = {{ title = \"a\" }}\nok = {{ id = 1 }}\n{ok}"
        )
    };
    let body =
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.add(cx.actor.id, &input.title)?;\n    Ok(Output { id })\n}\n";
    let dir = app(
        "replay",
        &[
            ("kumi.toml", "name = \"notes\"\n"),
            ("scripts/notes/plain/spec.toml", &spec("/plain", "", "")),
            ("scripts/notes/plain/body.rs", body),
            ("scripts/notes/made/spec.toml", &spec("/made", "status = 201\n", "")),
            ("scripts/notes/made/body.rs", body),
            ("scripts/notes/moved/spec.toml", &spec("/moved", "redirect = \"/notes/{id}\"\n", "")),
            ("scripts/notes/moved/body.rs", body),
        ],
    );
    let server = capkit::serve(&dir, "reach-replay", &[("KUMI_RECORD", "all")]);
    let form = ("content-type", "application/x-www-form-urlencoded");
    for (path, accept, status) in [("/plain", "*/*", 200), ("/made", "*/*", 201), ("/moved", "text/html", 303), ("/moved", "application/json", 200)] {
        assert_eq!(server.request("POST", path, &[capkit::ADA, form, ("accept", accept)], "title=x").status, status, "{path} {accept}");
    }
    // The log is written a moment after the answer.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while server.sql_int("SELECT COUNT(*) FROM kumi_calls") < 4 {
        assert!(std::time::Instant::now() < until, "the calls are not in the log");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let calls = server.sql_text("SELECT group_concat(id || ':' || status, ' ') FROM (SELECT id, status FROM kumi_calls ORDER BY id)");
    let db = server.db.to_string_lossy().to_string();
    for call in calls.split(' ') {
        let (id, status) = call.split_once(':').unwrap();
        let (ok, said) = kumi(&dir, &["replay", id, "--db", &db, "--quick"]);
        assert!(ok && said.contains(&format!("the same outcome as recorded ({status})")), "{call}: {said}");
    }
}

#[test]
fn key_metadata_is_scoped_to_one_example_and_property_calls_follow_the_plan() {
    let dir = app(
        "key-scope",
        &[
            (
                "kumi.toml",
                r#"name = "notes"
[api_keys]
query = "SELECT owner_id, title, id FROM notes WHERE body = :key_hash"
"#,
            ),
            (
                "scripts/notes/who/spec.toml",
                r#"kind = "action"
route = "POST /who"
actor = "key"

[input]

[output]
id = "int"
scope = "text"
key = "text?"

[effects]
read = []

[[example]]
name = "explicit metadata"
api_key = { id = 91, scope = "read" }
input = {}
ok = { id = 91, scope = "read", key = "91" }

[[example]]
name = "actor alone"
actor = { id = 7, key_id = 42 }
input = {}
ok = { id = 42, scope = "", key = "42" }

[[example]]
name = "no key"
actor = { id = 7 }
input = {}
err = "forbidden"
"#,
            ),
            (
                "scripts/notes/who/body.rs",
                r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let (id, scope) = match &cx.api_key {
        Some(k) => (k.id, k.scope.clone()),
        None => (0, String::new()),
    };
    Ok(Output { id, scope, key: cx.actor.key_id.clone() })
}
"#,
            ),
        ],
    );
    same_in_both(&dir, 1);
}

#[test]
fn optional_lists_result_branches_and_slice_boundaries() {
    let dir = app(
        "slice-results",
        &[
            (
                "scripts/notes/read/spec.toml",
                r#"kind = "action"
route = "POST /read"
actor = "public"

[input]
ids = { type = "list:int?", max_items = 10 }
raw = { type = "text?", max = 40 }

[output]
text = "text"

[effects]
read = []

[[example]]
name = "odd length"
input = { ids = [2, 4, 6], raw = "17" }
ok = {}

[[example]]
name = "bad number"
input = { ids = [], raw = "abc" }
ok = {}

[[example]]
name = "missing"
input = {}
ok = {}
"#,
            ),
            (
                "scripts/notes/read/body.rs",
                r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let ids = input.ids.unwrap_or_default();
    let mut seen = 0i64;
    let parsed = input.raw.as_deref().inspect(|_| seen += 1).map(|s| s.parse::<i64>()).transpose()
        .inspect(|_| seen += 10).inspect_err(|_| seen += 100);
    let value = parsed.transpose().map(|r| r.map_or_else(|_| -1, |n| n));
    let one = value.as_slice().len();
    let num = value.ok_or("no").and(Ok(5i64)).or(Err("bad")).map_or_else(|_| -2, |n| n);
    let word = input.raw.ok_or("absent");
    let len = word.as_deref().map_or(0, |s| s.len());
    let by_ref = ids.first().ok_or("empty");
    let first = by_ref.copied();
    let again = by_ref.cloned();
    let half = ids.split_at(ids.len() / 2);
    let pair = ids.split_at_checked(2);
    let front = ids.chunks_exact(2).map(|v| v[0]).reduce(|a, b| a.max(b));
    let tail = ids.rchunks(2).map(|v| v[0]).collect::<Vec<i64>>();
    let back = ids.rchunks_exact(2).map(|v| v[0]).collect::<Vec<i64>>();
    let s = "é a\u{a0}b";
    let parts = s.split_ascii_whitespace().collect::<Vec<_>>();
    let good = s.split_at(2);
    let border = s.split_at_checked(one);
    Ok(Output { text: format!("{seen}:{value:?}:{one}:{num}:{len}:{first:?}:{again:?}:{half:?}:{pair:?}:{front:?}:{tail:?}:{back:?}:{parts:?}:{good:?}:{border:?}") })
}
"#,
            ),
        ],
    );
    same_in_both(&dir, 1);
}

#[test]
fn reverse_iteration_pulls_only_the_items_needed_from_each_end() {
    let dir = app(
        "rev",
        &[
            (
                "scripts/notes/find/spec.toml",
                r#"kind = "action"
route = "POST /find"
actor = "public"

[input]
n = { type = "int", min = 0, max = 9 }

[output]
text = "text"

[effects]
read = []

[[example]]
name = "mixed directions"
input = { n = 6 }
ok = { text = "Some(4) Some(0) Some(2) None 540321" }
"#,
            ),
            (
                "scripts/notes/find/body.rs",
                r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut seen = String::new();
    let mut it = (0i64..input.n).chain(0i64..0i64)
        .inspect(|i| seen.push_str(&i.to_string()))
        .map(|i| i).filter(|i| *i % 2 == 0).filter_map(|i| Some(i)).rev();
    let high = it.next();
    let low = it.next_back();
    let middle = it.next();
    let rest = it.rfind(|i| *i > 3);
    Ok(Output { text: format!("{high:?} {low:?} {middle:?} {rest:?} {seen}") })
}
"#,
            ),
        ],
    );
    same_in_both(&dir, 1);
}

#[test]
fn table_counts_must_be_confirmed_before_reporting_parity() {
    let spec = r#"kind = "action"
route = "POST /count"
actor = "public"

[input]

[output]

[effects]
read = []

[[example]]
name = "one note"
seed = "INSERT INTO notes VALUES (1, 1, 'title', NULL, 0)"
input = {}
ok = {}
db = { notes = { count = 1 }, flags = { count = 0 } }
"#;
    let path = "scripts/notes/count/spec.toml";
    let dir =
        app("count", &[(path, spec), ("scripts/notes/count/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n")]);
    same_in_both(&dir, 1);
    std::fs::write(dir.join(path), spec.replace("count = 1", "count = 2")).unwrap();
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(!ok && out.contains("expected 2 rows in `notes`, got 1") && out.contains("for a compiled check"), "{out}");
    std::fs::write(dir.join(path), spec.replace("count = 1", "count = 1, unknown = 2")).unwrap();
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(!ok && out.contains("example.db.notes") && out.contains("not been taught"), "{out}");
}
