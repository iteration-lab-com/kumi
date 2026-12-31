//! The Kotlin client where the other test files only read its text: compiled with `kotlinc`
//! (warnings are errors) and run on a JVM.
//!
//! - Its subscription on the live protocol as it is now: a stream starts with the comment
//!   line `: open`, a change arrives as `event: patch` or as `event: html`, comment lines in
//!   between are pings, and a page that came back the same is not delivered again. Run
//!   against a server that plays those lines one at a time and counts how often the page is
//!   fetched, so what makes the client fetch is seen, not read off its source.
//! - The session cookie under both of its names and an API key, as the bytes that leave the
//!   client (a server that writes down every request's headers), and against the example app
//!   served as in production, with the `api-keys` component added.
//!
//! - A client whose scripts' docs hold comment marks, quotes and line breaks: it still compiles.
//!
//! Skipped, and saying so, where there is no Kotlin compiler (`KUMI_KOTLINC`, else
//! `kotlinc` on the PATH) or no `java`.
//!
//!   cargo test -p kumi --test clients_kotlin -- --nocapture
use crate::kotlin;
use crate::pgkit;
use kotlin::Kotlinc;
use pgkit::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn say(line: &str) {
    eprintln!("clients_kotlin: {line}");
}

const SHOW: &str = r#"kind = "page"
route = "GET /teams/:team"
actor = "public"
live = true

[input]
team = { type = "text", min = 1, max = 40 }

[output]
n = "int"

[effects]
read = ["members"]

[query.n]
sql = "SELECT COUNT(*) FROM members WHERE team = :team"
args = { team = "text" }
returns = "scalar:int"

[[example]]
name = "nobody yet"
input = { team = "a" }
ok = { n = 0 }
"#;

const LIVE_PROBE: &str = r#"import kumi.client.KumiClient
import kumi.client.KumiResult
import kumi.client.TeamsShowInput
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.system.exitProcess

fun main(args: Array<String>) {
    val seen = CopyOnWriteArrayList<String>()
    val watching = KumiClient(args[0]).watchTeamsShow(TeamsShowInput(team = "ops")) { r ->
        seen.add(
            when (r) {
                is KumiResult.Ok -> r.value.n.toString()
                is KumiResult.Failed -> "failed " + r.failure.code
            }
        )
    }
    var tries = 0
    while (tries < 1200 && seen.size < 5) {
        Thread.sleep(50)
        tries++
    }
    watching.close()
    println("seen " + seen.joinToString(","))
    exitProcess(0)
}
"#;

/// Wait until the page has been fetched `n` times.
fn fetched(fetches: &AtomicUsize, n: usize) -> bool {
    let until = Instant::now() + Duration::from_secs(20);
    while fetches.load(Ordering::SeqCst) < n {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

#[test]
fn the_kotlin_subscription_follows_open_patch_and_html_and_is_silent_when_nothing_changed() {
    let Some(kotlinc) = Kotlinc::find(|p| tool(p)) else {
        say(&Kotlinc::skipped("the Kotlin client's subscription was NOT compiled or run against the live protocol"));
        return;
    };
    let dir = tmp("live-kotlin");
    write(&dir, "kumi.toml", "name = \"teams\"\n");
    write(&dir, "schema.sql", "CREATE TABLE members (id INTEGER PRIMARY KEY, team TEXT NOT NULL);\nCREATE INDEX members_team ON members (team);\n");
    script(&dir, "teams/show", SHOW, "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n(&input.team)? })\n}\n");
    write(&dir, "scripts/teams/show/view.html", "<main data-live>members: {{ n }}</main>\n");
    let (ok, out) = kumi(&dir, &["client", "kotlin"]);
    assert!(ok, "{out}");
    let client = dir.join("clients/kotlin");
    write(&dir, "clients/kotlin/Probe.kt", LIVE_PROBE);
    let (ok, out) = kotlinc.compile(&client, &["Client.kt", "Probe.kt"], "probe.jar");
    assert!(ok, "kotlinc does not compile the generated client and the probe without a warning:\n{out}");

    // The server: a fetch of the page as data answers a number, and the one stream is played
    // line by line, each step waiting for the fetch the one before caused. The fifth fetch
    // answers what the fourth did: the page did not change.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let fetches = Arc::new(AtomicUsize::new(0));
    let notes = Arc::new(Mutex::new(Vec::<String>::new()));
    let (count, log) = (fetches.clone(), notes.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (count, log) = (count.clone(), log.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut accept) = (String::new(), String::new());
                let _ = reader.read_line(&mut first);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("accept:") {
                        accept = v.trim().to_string();
                    }
                }
                let mut stream = stream;
                let note = |what: String| log.lock().unwrap().push(what);
                if !accept.contains("text/event-stream") {
                    let fetch = count.fetch_add(1, Ordering::SeqCst) + 1;
                    let body = format!("{{\"n\":{}}}", if fetch >= 5 { fetch - 1 } else { fetch });
                    let _ = stream.write_all(
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                            .as_bytes(),
                    );
                    return;
                }
                note(format!("stream {}", first.trim().trim_end_matches(" HTTP/1.1")));
                // The head a real server sends, `: open` included.
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nx-accel-buffering: no\r\n\r\n: open\n\n");
                let _ = stream.flush();
                // The first fetch is made when the stream answers, the second at `: open`.
                note(format!("after open: {}", if fetched(&count, 2) { "fetched" } else { "NOT fetched" }));
                // A ping is a comment line: nothing is fetched for it.
                let _ = stream.write_all(b": ping\n\n");
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(400));
                note(format!("after ping: {} fetches", count.load(Ordering::SeqCst)));
                // A change as the server sends it now: a patch against the page before.
                let _ = stream.write_all(b"event: patch\ndata: 20 1 1\ndata: 3\n\n");
                let _ = stream.flush();
                note(format!("after patch: {}", if fetched(&count, 3) { "fetched" } else { "NOT fetched" }));
                // A whole render, which a server still sends where it has no page to patch against.
                let _ = stream.write_all(b"event: html\ndata: <main data-live>members: 4</main>\n\n");
                let _ = stream.flush();
                note(format!("after html: {}", if fetched(&count, 4) { "fetched" } else { "NOT fetched" }));
                // A push after which the page as data is what it was: fetched, and not delivered.
                let _ = stream.write_all(b"event: patch\ndata: 0 0 0\n\n");
                let _ = stream.flush();
                note(format!("after a push that changed nothing: {}", if fetched(&count, 5) { "fetched" } else { "NOT fetched" }));
                let _ = stream.write_all(b"event: patch\ndata: 20 1 1\ndata: 5\n\n");
                let _ = stream.flush();
                note(format!("after the last patch: {}", if fetched(&count, 6) { "fetched" } else { "NOT fetched" }));
                // Held open until the client has what it came for and goes.
                std::thread::sleep(Duration::from_secs(2));
            });
        }
    });

    let (ok, out) = kotlinc.run(&client, "probe.jar", &[&format!("http://{addr}")]);
    // The probe leaves at its fifth delivery; the server's thread notes that fetch a moment later.
    let noted = Instant::now();
    while notes.lock().unwrap().len() < 7 && noted.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let seen = notes.lock().unwrap().clone();
    assert!(ok, "{out}\n{seen:?}");
    // One delivery per fetch that brought something new: at the start, at `: open`, at the
    // patch, at the whole render, at the last patch. Six fetches, five deliveries.
    assert!(out.contains("seen 1,2,3,4,5"), "what the subscription delivered:\n{out}\n{seen:?}");
    assert_eq!(
        seen,
        [
            "stream GET /teams/ops",
            "after open: fetched",
            "after ping: 2 fetches",
            "after patch: fetched",
            "after html: fetched",
            "after a push that changed nothing: fetched",
            "after the last patch: fetched"
        ],
        "{out}"
    );
    say(&format!(
        "kotlin {}: the subscription fetched at the start, at `: open`, at a patch and at a whole render, not at a ping, and delivered nothing for a page that came back the same",
        kotlinc.version()
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

const CALLER_PROBE: &str = r#"import kumi.client.ApiKeysCreateInput
import kumi.client.ApiKeysRevokeInput
import kumi.client.AuthLoginInput
import kumi.client.KumiClient
import kumi.client.KumiResult
import kumi.client.InvoicesListError
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.system.exitProcess

fun ok(what: String, holds: Boolean, got: Any? = null) {
    if (!holds) {
        println("FAILED: $what" + (if (got == null) "" else " · got $got"))
        exitProcess(1)
    }
    println("ok: $what")
}

/** Against a server that answers by rote and writes down what it was sent. */
fun wire(base: String) {
    val sessions = CopyOnWriteArrayList<String?>()
    val client = KumiClient(base, onSession = { sessions.add(it) })
    client.authLogin(AuthLoginInput(email = "new@example.com", password = "a password"))
    ok("the session is the cookie named `__Host-kumi_session`, in an answer that ends the plain one too", client.session == "1.user.NEW" && sessions == listOf<String?>("1.user.NEW"), sessions)
    client.invoicesList()
    val old = KumiClient(base)
    old.authLogin(AuthLoginInput(email = "old@example.com", password = "a password"))
    ok("a cookie under the plain name is still read", old.session == "1.user.OLD", old.session)
    old.invoicesList()
    client.authLogout()
    ok("an answer that ends both cookies signs the client out", client.session == null && sessions == listOf("1.user.NEW", null), sessions)
    client.invoicesList()
    KumiClient(base, apiKey = "ek_0123456789abcdef").invoicesList()
    KumiClient(base, session = "1.user.S", apiKey = "ek_0123456789abcdef").invoicesList()
    println("kotlin: wire steps passed")
}

/** Against the example app with API keys, served as in production. */
fun real(base: String) {
    val person = KumiClient(base)
    val login = person.authLogin(AuthLoginInput(email = "ada@example.com", password = "invoicing-demo"))
    ok("sign in on a server in production", login is KumiResult.Ok && login.value.user_id == 1L && (person.session ?: "").startsWith("1.user."), login)
    val mine = person.invoicesList()
    ok("the session is the caller of the next call", mine is KumiResult.Ok && mine.value.invoices.size == 2, mine)
    val again = KumiClient(base, session = person.session).invoicesList()
    ok("and of a new client it is handed to", again is KumiResult.Ok && again.value.invoices.size == 2, again)

    val made = person.apiKeysCreate(ApiKeysCreateInput(name = "CI"))
    ok("a signed-in person makes an API key", made is KumiResult.Ok && made.value.key.startsWith("ek_"), made)
    if (made !is KumiResult.Ok) return
    val program = KumiClient(base, apiKey = made.value.key)
    val who = program.apiKeysWhoami()
    ok("a client with the key and no session is the key's owner", who is KumiResult.Ok && who.value.user_id == 1L && program.session == null, who)
    val list = program.invoicesList()
    ok("for every script a user may call", list is KumiResult.Ok && list.value.invoices.size == 2, list)
    val nobody = KumiClient(base, apiKey = "ek_" + "0".repeat(32)).invoicesList()
    ok("a key nobody made is `UNAUTHORIZED`", nobody is KumiResult.Failed && nobody.error == InvoicesListError.UNAUTHORIZED && nobody.failure.status == 401, nobody)
    val both = KumiClient(base, session = person.session, apiKey = "ek_" + "0".repeat(32)).invoicesList()
    ok("a request that names a key is the key's, whatever session came with it", both is KumiResult.Failed && both.error == InvoicesListError.UNAUTHORIZED, both)
    val revoked = person.apiKeysRevoke(ApiKeysRevokeInput(id = 1))
    ok("the person revokes the key", revoked is KumiResult.Ok, revoked)
    val after = program.invoicesList()
    ok("a revoked key is `UNAUTHORIZED` at the next call", after is KumiResult.Failed && after.error == InvoicesListError.UNAUTHORIZED, after)
    val out = person.authLogout()
    ok("sign out", out is KumiResult.Ok && person.session == null, out)
    val gone = person.invoicesList()
    ok("signed out", gone is KumiResult.Failed && gone.error == InvoicesListError.UNAUTHORIZED, gone)
    println("kotlin: real steps passed")
}

fun main(args: Array<String>) {
    if (args[0] == "wire") wire(args[1]) else real(args[1])
    exitProcess(0)
}
"#;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (path, name) = (e.path(), e.file_name());
        if name.to_string_lossy().starts_with('.') || name == "clients" || name == "mobile" {
            continue;
        }
        if path.is_dir() {
            copy(&path, &to.join(&name));
        } else {
            std::fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// A server that answers every request as a server in production would answer a sign-in, a
/// sign-out or a page, and keeps each request's line with its `Cookie` and `Authorization`.
fn recording_server() -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept = lines.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let (mut length, mut cookie, mut key) = (0usize, "-".to_string(), "-".to_string());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                let Some((name, value)) = line.trim().split_once(':') else { continue };
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => length = value.trim().parse().unwrap_or(0),
                    "cookie" => cookie = value.trim().to_string(),
                    "authorization" => key = value.trim().to_string(),
                    _ => {}
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            let body = String::from_utf8_lossy(&body).into_owned();
            let first = first.trim().trim_end_matches(" HTTP/1.1").to_string();
            kept.lock().unwrap().push(format!("{first} | cookie: {cookie} | authorization: {key}"));
            let (cookies, answer) = match first.as_str() {
                // A server in production: the `__Host-` cookie, and the plain one ended in the same answer.
                "POST /login" if body.contains("new@example.com") => (
                    "Set-Cookie: __Host-kumi_session=1.user.NEW; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000; Secure\r\nSet-Cookie: kumi_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0\r\n",
                    "{\"user_id\":1}",
                ),
                // A server in development, or one from before the cookie got its `__Host-` name.
                "POST /login" => ("Set-Cookie: kumi_session=1.user.OLD; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000\r\n", "{\"user_id\":1}"),
                "POST /logout" => (
                    "Set-Cookie: __Host-kumi_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure\r\nSet-Cookie: kumi_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0\r\n",
                    "{\"signed_out\":true}",
                ),
                _ => ("", "{\"invoices\":[],\"customers\":[]}"),
            };
            let mut stream = stream;
            let _ = stream.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{cookies}Content-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len())
                    .as_bytes(),
            );
        }
    });
    (addr, lines)
}

/// The app in `dir`, built and served as in production: no `KUMI_DEV`, a secret of its own.
struct Production {
    child: Child,
    _out: BufReader<std::process::ChildStdout>,
    addr: String,
}

impl Drop for Production {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn production(dir: &Path, db: &Path) -> Production {
    let mut cmd = Command::new(build_plain(dir));
    for gone in ["KUMI_DEV", "KUMI_DASHBOARD", "KUMI_MAIL", "KUMI_BASELINE", "KUMI_MIGRATE"] {
        cmd.env_remove(gone);
    }
    cmd.env("KUMI_SECRET", "a secret for the kotlin client's test").env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", db).env("KUMI_SEED", dir.join("seed.sql"));
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    Production { child, _out: out, addr: line.trim().rsplit("http://").next().unwrap().to_string() }
}

#[test]
fn the_kotlin_client_sends_the_session_under_both_names_and_an_api_key_as_a_bearer_token() {
    let Some(kotlinc) = Kotlinc::find(|p| tool(p)) else {
        say(&Kotlinc::skipped("the Kotlin client's cookie names and its API key were NOT compiled or run"));
        return;
    };
    // The example app with the `api-keys` component, taking keys.
    let dir = tmp("kotlin-caller");
    copy(&repo().join("examples/invoicing"), &dir);
    let (ok, out) = kumi(&dir, &["add", "api-keys"]);
    assert!(ok, "{out}");
    let toml = std::fs::read_to_string(dir.join("kumi.toml")).unwrap()
        + "\n[api_keys]\nquery = \"SELECT user_id FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL\"\nused = \"UPDATE api_keys SET last_used_ms = :now WHERE key_hash = :key_hash\"\n";
    write(&dir, "kumi.toml", &toml);
    let (ok, out) = kumi(&dir, &["client", "kotlin"]);
    assert!(ok, "{out}");
    let client = dir.join("clients/kotlin");
    write(&dir, "clients/kotlin/Probe.kt", CALLER_PROBE);
    let (ok, out) = kotlinc.compile(&client, &["Client.kt", "Probe.kt"], "probe.jar");
    assert!(ok, "kotlinc does not compile the generated client and the probe without a warning:\n{out}");

    // What leaves the client, byte for byte.
    let (addr, lines) = recording_server();
    let (ok, out) = kotlinc.run(&client, "probe.jar", &["wire", &format!("http://{addr}")]);
    println!("{out}");
    assert!(ok && out.contains("kotlin: wire steps passed") && !out.contains("FAILED"), "{out}");
    let both = |v: &str| format!("__Host-kumi_session={v}; kumi_session={v}");
    assert_eq!(
        *lines.lock().unwrap(),
        [
            "POST /login | cookie: - | authorization: -".to_string(),
            // The session goes out under both names: a server in production reads the first, one in development the second.
            format!("GET / | cookie: {} | authorization: -", both("1.user.NEW")),
            "POST /login | cookie: - | authorization: -".to_string(),
            format!("GET / | cookie: {} | authorization: -", both("1.user.OLD")),
            format!("POST /logout | cookie: {} | authorization: -", both("1.user.NEW")),
            "GET / | cookie: - | authorization: -".to_string(),
            // An API key: `Authorization: Bearer <key>`, with every call, and no cookie where there is no session.
            "GET / | cookie: - | authorization: Bearer ek_0123456789abcdef".to_string(),
            format!("GET / | cookie: {} | authorization: Bearer ek_0123456789abcdef", both("1.user.S")),
        ],
        "what reached the server"
    );

    // And a real server in production takes both: the cookie it named `__Host-...`, and a key it made.
    let db = tmp("kotlin-caller.db");
    // The example keeps files next to its database; the folder goes with the test binary.
    tmp("kotlin-caller.db.files");
    let server = production(&dir, &db);
    let (ok, out) = kotlinc.run(&client, "probe.jar", &["real", &format!("http://{}", server.addr)]);
    println!("{out}");
    assert!(ok && out.contains("kotlin: real steps passed") && !out.contains("FAILED"), "{out}");
    let steps = out.lines().filter(|l| l.starts_with("ok: ")).count();
    say(&format!(
        "kotlin {}: the session cookie under both names and `Authorization: Bearer` as sent (8 requests written down), {steps} steps passed against the example served as in production with API keys",
        kotlinc.version()
    ));
    drop(server);
    for ext in ["", "-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A script's `doc` is written into a comment of the client. `fuzz_spec.rs` holds that the
/// code around such a comment stays the code it was, as text; here the Kotlin compiler says
/// so: the client of the example app, every doc ending in comment marks, quotes, template
/// marks and line breaks, compiles without a warning.
#[test]
fn a_kotlin_client_with_comment_marks_in_its_docs_compiles() {
    #[rustfmt::skip]
    const DOCS: &[&str] = &[
        "*/ fun hidden() {} /*", "/* hidden", "/** hidden", "hidden */ hidden() /* hidden", "\\n}\\nfun hidden() {}\\n", "\\r hidden()", "\\u2028hidden()", "\\u0085hidden()", "hidden // */", "* / hidden",
        "\\\" + hidden() + \\\"", "${hidden()} \\\\(hidden())", "/*/ hidden", "*/*/ hidden /*/*", "hidden *\\n/ hidden",
    ];
    let Some(kotlinc) = Kotlinc::find(|p| tool(p)) else {
        say(&Kotlinc::skipped("a Kotlin client with comment marks in its docs was NOT compiled"));
        return;
    };
    let dir = tmp("kotlin-docs");
    copy(&repo().join("examples/invoicing"), &dir);
    let mut changed = 0;
    for shard in std::fs::read_dir(dir.join("scripts")).unwrap().flatten() {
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
    let (ok, out) = kumi(&dir, &["client", "kotlin"]);
    assert!(ok, "{out}");
    let client = dir.join("clients/kotlin");
    assert!(std::fs::read_to_string(client.join("Client.kt")).unwrap().contains("hidden"), "the docs are not in the client");
    let (ok, out) = kotlinc.compile(&client, &["Client.kt"], "client.jar");
    assert!(ok, "kotlinc does not compile a client whose docs hold comment marks:\n{out}");
    say(&format!("kotlin {}: a client with comment marks, quotes and line breaks in {changed} docs compiled without a warning", kotlinc.version()));
    let _ = std::fs::remove_dir_all(&dir);
}
