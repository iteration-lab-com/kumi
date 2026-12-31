//! `kumi mcp` driven the way a client drives it: a child process, one JSON message per line
//! on its standard input, one answer per line on its standard output. A whole session against
//! an app in a temporary folder, in the current protocol and in the handshake of the earlier
//! ones, with a failing check and requests that cannot be read on the way.
use crate::tmpkit;
use kumi_rt::json::{self, Json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"test-client","version":"1"}}"#;

struct Client {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    next_id: i64,
    /// Whether requests carry their version (the current protocol) or follow a handshake.
    modern: bool,
}

impl Client {
    fn start(dir: &Path, modern: bool) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kumi"))
            .args(["mcp", "--dir"])
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start kumi mcp");
        let (to, from) = (child.stdin.take(), BufReader::new(child.stdout.take().unwrap()));
        Client { child, to, from, next_id: 0, modern }
    }

    fn send(&mut self, line: &str) {
        let to = self.to.as_mut().expect("the input is open");
        writeln!(to, "{line}").and_then(|()| to.flush()).expect("write to kumi mcp");
    }

    /// The next line the server wrote. Every line must be one JSON-RPC message.
    fn read(&mut self) -> Json {
        let mut line = String::new();
        let n = self.from.read_line(&mut line).expect("read from kumi mcp");
        assert!(n > 0, "kumi mcp closed its output");
        let msg = json::parse(line.trim_end()).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"));
        assert_eq!(msg.get("jsonrpc").and_then(Json::as_str), Some("2.0"), "{line}");
        msg
    }

    /// Send a request and return its answer, which must carry the request's id.
    fn request(&mut self, method: &str, params: &str) -> Json {
        self.next_id += 1;
        let id = self.next_id;
        let params = match (self.modern, params.is_empty()) {
            (true, true) => format!("{{{META}}}"),
            (true, false) => format!("{{{META},{params}}}"),
            (false, _) => format!("{{{params}}}"),
        };
        self.send(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#));
        let answer = self.read();
        assert_eq!(answer.get("id"), Some(&Json::Int(id)), "{}", answer.to_text());
        answer
    }

    /// Call a tool and return its result: the text, whether it failed, and the structured part.
    fn call(&mut self, tool: &str, arguments: &str) -> (String, bool, Option<Json>) {
        let answer = self.request("tools/call", &format!(r#""name":"{tool}","arguments":{{{arguments}}}"#));
        let result = answer.get("result").unwrap_or_else(|| panic!("`{tool}` got no result: {}", answer.to_text()));
        if self.modern {
            assert_eq!(result.get("resultType").and_then(Json::as_str), Some("complete"), "{}", result.to_text());
        }
        let Some(Json::Arr(content)) = result.get("content") else { panic!("no content: {}", result.to_text()) };
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].get("type").and_then(Json::as_str), Some("text"));
        let text = content[0].get("text").and_then(Json::as_str).expect("text").to_string();
        let failed = result.get("isError") == Some(&Json::Bool(true));
        (text, failed, result.get("structuredContent").cloned())
    }

    /// Close the input, which is how a client ends a session, and expect a clean exit with
    /// nothing more written.
    fn finish(mut self) {
        drop(self.to.take());
        let mut rest = String::new();
        self.from.read_line(&mut rest).unwrap();
        assert!(rest.is_empty(), "written after the last answer: {rest}");
        let status = self.child.wait().unwrap();
        assert!(status.success(), "kumi mcp exited with {status}");
    }
}

fn error_code(answer: &Json) -> Option<i64> {
    answer.get("error").and_then(|e| e.get("code")).and_then(Json::as_int)
}

/// An app with a table and no scripts.
fn empty_app(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-mcp-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n").unwrap();
    dir
}

const SPEC: &str = r#"kind = "action"
route = "POST /notes"
actor = "user"
doc = "Add a note."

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
input = { body = "hello" }
ok = { id = 1 }
"#;

const BODY: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { id })\n}\n";

#[test]
fn a_whole_session_in_the_current_protocol() {
    let dir = empty_app("modern");
    let mut c = Client::start(&dir, true);

    // What the server is, without any handshake.
    let d = c.request("server/discover", "");
    let result = d.get("result").expect("a result");
    assert_eq!(result.get("resultType").and_then(Json::as_str), Some("complete"));
    let Some(Json::Arr(versions)) = result.get("supportedVersions") else { panic!("no versions: {}", d.to_text()) };
    assert_eq!(versions[0], Json::Str("2026-07-28".into()));
    assert!(result.get("capabilities").and_then(|c| c.get("tools")).is_some());
    assert!(result.get("instructions").and_then(Json::as_str).is_some_and(|i| i.contains("spec.toml")));

    // The tools, each with a schema for its arguments.
    let l = c.request("tools/list", "");
    let Some(Json::Arr(tools)) = l.get("result").and_then(|r| r.get("tools")) else { panic!("no tools: {}", l.to_text()) };
    let names: Vec<&str> = tools.iter().filter_map(|t| t.get("name").and_then(Json::as_str)).collect();
    assert_eq!(
        names,
        ["docs", "routes", "show", "impact", "graph", "check", "test", "verify", "new", "replay", "migrate_status", "components", "add", "component_status"]
    );
    for t in tools {
        assert_eq!(t.get("inputSchema").and_then(|s| s.get("type")).and_then(Json::as_str), Some("object"), "{}", t.to_text());
        assert!(t.get("description").and_then(Json::as_str).is_some_and(|d| d.len() > 20));
    }

    // With nothing asked for: the index of topics. Then one topic, one diagnostic, and the
    // complete guide whole and by section for whoever asks for that.
    let (index, failed, structured) = c.call("docs", "");
    assert!(!failed && structured.is_none() && index.starts_with("# Kumi docs") && index.contains("  schema ") && index.len() < 2500, "{index}");
    let (topic, failed, _) = c.call("docs", r#""section":"schema""#);
    assert!(!failed && topic.starts_with("## schema: change the schema") && topic.len() < 3200, "{topic}");
    let (code, failed, _) = c.call("docs", r#""section":"E106""#);
    assert!(!failed && code.starts_with("## E106") && code.len() < 700, "{code}");
    let (guide, failed, _) = c.call("docs", r#""section":"guide""#);
    assert!(!failed && guide.starts_with("# Writing Kumi scripts") && guide.contains("## Changing the schema"));
    let (section, failed, _) = c.call("docs", r#""section":"guide Reading diagnostics""#);
    assert!(!failed && section.starts_with("## Reading diagnostics") && section.len() < guide.len() / 4, "{section}");
    let (unknown, failed, _) = c.call("docs", r#""section":"Reading diagnostics""#);
    assert!(failed && unknown.contains("there is no topic") && unknown.len() < 3000, "{unknown}");

    // A script from a template passes as it is.
    let (said, failed, structured) = c.call("new", r#""script":"notes/add""#);
    assert!(!failed, "{said}");
    assert!(said.contains("created scripts/notes/add/ (spec.toml, body.rs)"), "{said}");
    assert_eq!(structured.as_ref().and_then(|s| s.get("ok")), Some(&Json::Bool(true)));
    assert!(dir.join("scripts/notes/add/body.rs").exists());
    // It is never written over.
    let (said, failed, structured) = c.call("new", r#""script":"notes/add","kind":"page""#);
    assert!(failed && said.contains("already exists"), "{said}");
    assert_eq!(structured.as_ref().and_then(|s| s.get("exit_code")), Some(&Json::Int(1)));

    // The agent edits the files with its own tools; here the test does.
    std::fs::write(dir.join("scripts/notes/add/spec.toml"), SPEC).unwrap();
    std::fs::write(dir.join("scripts/notes/add/body.rs"), BODY).unwrap();
    let (iface, failed, _) = c.call("show", r#""script":"notes/add""#);
    assert!(!failed, "{iface}");
    assert!(iface.contains("cx.db.insert(owner_id: i64, body: &str) -> Result<i64, DbError>") && iface.contains("struct Input { body: String }"), "{iface}");
    let (said, failed, _) = c.call("show", r#""script":"notes/gone""#);
    assert!(failed && said.contains("no script `notes/gone`"), "{said}");

    let (said, failed, structured) = c.call("check", "");
    assert!(!failed, "{said}");
    assert!(said.contains("kumi check: ok · 1 scripts in 1 shards"), "{said}");
    let structured = structured.expect("structured content");
    assert_eq!(structured.get("ok"), Some(&Json::Bool(true)));
    assert_eq!(structured.get("exit_code"), Some(&Json::Int(0)));
    assert_eq!(structured.get("diagnostics"), Some(&Json::Arr(Vec::new())));
    assert!(structured.get("output").and_then(Json::as_str).is_some_and(|o| o.contains("kumi check: ok")));

    // Tests, all and by filter; a filter that matches nothing fails.
    let (said, failed, _) = c.call("verify", r#""runs":2,"steps":3,"seed":7"#);
    assert!(!failed && said.contains(r#""calls":6"#) && said.contains(r#""seed":7"#), "{said}");
    let (said, failed, _) = c.call("test", "");
    assert!(!failed && said.contains("kumi test: ok") && said.contains("2 tests passed"), "{said}");
    let (said, failed, _) = c.call("test", r#""filter":"notes/add","fresh":true"#);
    assert!(!failed && said.contains("2 tests passed (1 shards run, 0 unchanged)"), "{said}");
    let (said, failed, _) = c.call("test", r#""filter":"adds_a_note""#);
    assert!(!failed && said.contains("1 tests passed"), "{said}");
    let (said, failed, _) = c.call("test", r#""filter":"no_such_test""#);
    assert!(failed && said.contains("no test matches `no_such_test`"), "{said}");
    // The quick loop: the interpreter and the type check, each said as what it is, and as fields.
    let (said, failed, _) = c.call("test", r#""quick":true"#);
    assert!(!failed, "{said}");
    assert!(
        said.contains(r#""engine":"interpreter","proves":"behaviour","is_verdict":false"#) && said.contains(r#""engine":"compiler","proves":"validity""#),
        "{said}"
    );
    assert!(said.contains(r#""command":"test --quick","ok":true,"behaved":true,"valid":true,"compiled_tests":"not run","is_verdict":false"#), "{said}");

    let (said, failed, _) = c.call("routes", "");
    assert!(!failed && said.contains("POST") && said.contains("/notes") && said.contains("notes/add") && said.contains("Add a note."), "{said}");
    let (said, failed, _) = c.call("migrate_status", "");
    assert!(!failed, "{said}");
    assert!(said.contains("migrations"), "{said}");

    // Components: what there is, a dry run by default with the reach said first, and the status.
    let (said, failed, _) = c.call("components", "");
    assert!(!failed && said.contains("audit-log") && said.contains("stripe-billing"), "{said}");
    // This app has no layout called `main`: the refusal says so, after saying what the component reaches.
    let (said, failed, _) = c.call("add", r#""component":"stripe-billing""#);
    assert!(failed && said.contains("error[E054] layouts") && said.contains("other servers: api.stripe.com (sent STRIPE_KEY with every request"), "{said}");
    std::fs::create_dir_all(dir.join("layouts")).unwrap();
    std::fs::write(dir.join("layouts/main.html"), "<title>{{ title }}</title>{{ content }}").unwrap();
    let (said, failed, _) = c.call("add", r#""component":"stripe-billing""#);
    assert!(!failed, "{said}");
    assert!(
        said.contains("incoming webhook: stripe/webhook takes requests signed with STRIPE_WEBHOOK_SECRET") && said.contains("dry run · nothing was written"),
        "{said}"
    );
    assert!(!dir.join("components").exists() && !dir.join("scripts/stripe").exists(), "a dry run wrote something");
    let (said, failed, _) = c.call("add", r#""component":"admin","set":"table=nowhere,search=name""#);
    assert!(failed && said.contains("error[E058]") && said.contains("has no table `nowhere`"), "{said}");
    let (said, failed, _) = c.call("add", r#""component":"--from""#);
    assert!(failed && said.contains("is not a name for `component`"), "{said}");
    let (said, failed, _) = c.call("add", r#""component":"audit-log","set":"table=x --from /etc""#);
    assert!(failed && said.contains("is not a name=value pair"), "{said}");
    let (said, failed, _) = c.call("component_status", "");
    assert!(!failed && said.contains("this app has no components"), "{said}");

    // A failing check: the query writes a table its effects no longer declare. The problem
    // comes back as text and as data, with its code, its file and its fix.
    std::fs::write(dir.join("scripts/notes/add/spec.toml"), SPEC.replace("write = [\"notes\"]\n", "")).unwrap();
    let (said, failed, structured) = c.call("check", "");
    assert!(failed, "{said}");
    assert!(said.contains("error[E104] scripts/notes/add/spec.toml: [query.insert] writes table `notes`, which effects.write does not declare"), "{said}");
    assert!(said.contains("  fix: add \"notes\" to effects.write"), "{said}");
    let structured = structured.expect("structured content");
    assert_eq!(structured.get("ok"), Some(&Json::Bool(false)));
    assert_eq!(structured.get("exit_code"), Some(&Json::Int(1)));
    let Some(Json::Arr(diags)) = structured.get("diagnostics") else { panic!("no diagnostics: {}", structured.to_text()) };
    assert_eq!(diags.len(), 1, "{}", structured.to_text());
    assert_eq!(diags[0].get("code").and_then(Json::as_str), Some("E104"));
    assert_eq!(diags[0].get("file").and_then(Json::as_str), Some("scripts/notes/add/spec.toml"));
    assert_eq!(diags[0].get("fix").and_then(Json::as_str), Some("add \"notes\" to effects.write"));
    // The test tool fails on it the same way, and the routes need every shard.
    let (said, failed, _) = c.call("test", "");
    assert!(failed && said.contains("error[E104]"), "{said}");
    let (said, failed, _) = c.call("routes", "");
    assert!(failed && said.contains("error[E104]"), "{said}");

    // What cannot be read is answered and does not end the session: a line that is not
    // JSON, one that is not a request, a method and a tool that do not exist, a wrong argument.
    c.send("{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"tools/call\",");
    let e = c.read();
    assert_eq!(error_code(&e), Some(-32700), "{}", e.to_text());
    assert!(e.get("id").is_none(), "{}", e.to_text());
    c.send("[1, 2]");
    assert_eq!(error_code(&c.read()), Some(-32600));
    c.send("");
    c.send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#);
    assert_eq!(error_code(&c.request("resources/list", "")), Some(-32601));
    assert_eq!(error_code(&c.request("tools/call", r#""name":"deploy","arguments":{}"#)), Some(-32602));
    c.send(r#"{"jsonrpc":"2.0","id":"no-version","method":"tools/list"}"#);
    let e = c.read();
    assert_eq!((error_code(&e), e.get("id")), (Some(-32602), Some(&Json::Str("no-version".into()))), "{}", e.to_text());
    c.send(r#"{"jsonrpc":"2.0","id":"old","method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2030-01-01","io.modelcontextprotocol/clientCapabilities":{}}}}"#);
    let e = c.read();
    assert_eq!(error_code(&e), Some(-32022), "{}", e.to_text());
    assert!(e.get("error").and_then(|x| x.get("data")).and_then(|d| d.get("supported")).is_some_and(|s| s.to_text().contains("2026-07-28")));
    let (said, failed, _) = c.call("show", r#""script":"../../etc""#);
    assert!(failed && said.contains("is not a script"), "{said}");

    // The session is still whole: the fix is seen by the next call.
    std::fs::write(dir.join("scripts/notes/add/spec.toml"), SPEC).unwrap();
    let (said, failed, _) = c.call("check", "");
    assert!(!failed && said.contains("kumi check: ok"), "{said}");
    c.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_session_that_opens_with_a_handshake() {
    let dir = empty_app("handshake");
    let mut c = Client::start(&dir, false);
    let i = c.request("initialize", r#""protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test-client","version":"1"}"#);
    let result = i.get("result").expect("a result");
    assert_eq!(result.get("protocolVersion").and_then(Json::as_str), Some("2025-11-25"));
    assert_eq!(result.get("serverInfo").and_then(|s| s.get("name")).and_then(Json::as_str), Some("kumi"));
    assert!(result.get("capabilities").and_then(|c| c.get("tools")).is_some());
    c.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert_eq!(c.request("ping", "").get("result"), Some(&Json::Obj(Vec::new())));

    let l = c.request("tools/list", "");
    let Some(Json::Arr(tools)) = l.get("result").and_then(|r| r.get("tools")) else { panic!("no tools: {}", l.to_text()) };
    assert_eq!(tools.len(), 14);

    let (said, failed, _) = c.call("new", r#""script":"notes/list","kind":"page""#);
    assert!(!failed && said.contains("view.html"), "{said}");
    let (said, failed, structured) = c.call("test", r#""filter":"notes""#);
    assert!(!failed && said.contains("kumi test: ok"), "{said}");
    assert_eq!(structured.as_ref().and_then(|s| s.get("ok")), Some(&Json::Bool(true)));

    // A failing check here too: a spec that is not TOML.
    std::fs::write(dir.join("scripts/notes/list/spec.toml"), "kind = \n").unwrap();
    let (said, failed, structured) = c.call("check", "");
    assert!(failed && said.contains("error[E001] scripts/notes/list/spec.toml"), "{said}");
    let Some(Json::Arr(diags)) = structured.as_ref().and_then(|s| s.get("diagnostics")) else { panic!("no diagnostics") };
    assert_eq!(diags[0].get("code").and_then(Json::as_str), Some("E001"));
    c.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn outside_an_app_a_tool_says_where_it_looked() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-mcp-{}-nowhere", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = Client::start(&dir, true);
    let (said, failed, structured) = c.call("check", "");
    assert!(failed && said.contains("no kumi.toml in"), "{said}");
    assert_eq!(structured.as_ref().and_then(|s| s.get("exit_code")), Some(&Json::Int(2)));
    // The guide needs no app.
    assert!(!c.call("docs", r#""section":"contents""#).1);
    c.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docs_prints_one_section_on_the_command_line_too() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().expect("run kumi");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, index, _) = run(&["docs"]);
    assert!(ok && index.starts_with("# Kumi docs") && index.contains("kumi docs E106"), "{index}");
    let (ok, whole, _) = run(&["docs", "guide"]);
    assert!(ok && whole.starts_with("# Writing Kumi scripts"));
    let (ok, section, _) = run(&["docs", "guide", "the", "loop"]);
    assert!(ok && section.starts_with("## The loop\n") && !section.contains("## spec.toml"), "{section}");
    let (ok, topic, _) = run(&["docs", "loop"]);
    assert!(ok && topic.starts_with("## loop: ") && topic.len() < 3200, "{topic}");
    let (ok, contents, _) = run(&["docs", "contents"]);
    assert!(ok && contents.contains("  Changing the schema\n"), "{contents}");
    let (ok, out, err) = run(&["docs", "nothing like it"]);
    assert!(!ok && out.is_empty() && err.contains("there is no topic"), "{err}");
}
