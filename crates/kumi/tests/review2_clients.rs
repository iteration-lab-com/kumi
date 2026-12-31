//! The typed clients, as a review found them wanting: each test is the reproduction of a
//! finding that is fixed, kept so it stays fixed.
use crate::pgkit;
use pgkit::*;
use std::path::Path;
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn spec(route: &str, doc: &str) -> String {
    format!(
        r#"kind = "action"
route = "{route}"
actor = "user"
doc = "{doc}"

[input]
team = {{ type = "text", min = 1, max = 40 }}
id = {{ type = "int", min = 1 }}

[output]
gone = "int"

[effects]
write = ["members"]

[query.remove]
sql = "DELETE FROM members WHERE team = :team AND id = :id"
args = {{ team = "text", id = "int" }}
returns = "exec"

[[example]]
name = "removes nobody from an empty team"
input = {{ team = "a", id = 1 }}
ok = {{ gone = 0 }}
"#
    )
}

const BODY: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { gone: cx.db.remove(&input.team, input.id)? as i64 })\n}\n";

fn app(name: &str, doc: &str) -> std::path::PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"teams\"\n");
    write(&dir, "schema.sql", "CREATE TABLE members (id INTEGER PRIMARY KEY, team TEXT NOT NULL);\nCREATE INDEX members_team ON members (team);\n");
    script(&dir, "teams/remove_member", &spec("POST /teams/:team/members/:id/remove", doc), BODY);
    script(&dir, "teams/show", SHOW, SHOW_BODY);
    write(&dir, "scripts/teams/show/view.html", "<main data-live>members: {{ n }}</main>\n");
    dir
}

/// A live page whose path holds text a user chose.
const SHOW: &str = r#"kind = "page"
route = "GET /teams/:team"
actor = "user"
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

const SHOW_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n(&input.team)? })\n}\n";

/// Steps: a script at `POST /teams/:team/members/:id/remove` whose `team` is text. The
/// generated TypeScript client builds the path with `encodeURIComponent`, which leaves `.`
/// alone, and `fetch` then resolves dot segments like any URL: for `team: ".."` the request
/// that leaves is `POST /members/7/remove`, another route of the app (or of whatever else
/// answers on that host), sent with the caller's session. A value a user typed can so steer a
/// typed call to a route its author never named. `%2e%2e` cannot be used to keep it either:
/// URL parsers read that as `..` too, so the client answers `.`, `..` and an empty segment
/// itself, as `invalid`, and sends nothing.
#[test]
fn a_path_parameter_of_two_dots_does_not_reach_another_route() {
    if tool("bun").arg("--version").output().is_err() {
        eprintln!("skipped: bun not found");
        return;
    }
    let dir = app("review2-ts-dots", "Remove a member.");
    let (ok, out) = kumi(&dir, &["client", "ts"]);
    assert!(ok, "{out}");
    write(
        &dir,
        "clients/ts/probe.ts",
        r#"import { KumiClient } from "./client";
const sent: string[] = [];
const client = new KumiClient({
  baseUrl: "http://app.test",
  // What `fetch` puts on the wire for this address.
  fetch: async (input, init) => { sent.push((init?.method ?? "GET") + " " + new URL(new Request(input as string).url).pathname); return new Response("{\"gone\":0}", { status: 200 }); },
});
const errors: string[] = [];
for (const team of ["..", ".", "", "a..b", "ops"]) {
  const r = await client.teamsRemoveMember({ team, id: 7 });
  errors.push(r.ok ? "ok" : r.error);
}
console.log(JSON.stringify({ sent, errors }));
"#,
    );
    let ran = tool("bun").arg("run").arg(dir.join("clients/ts/probe.ts")).output().expect("run bun");
    let said = String::from_utf8_lossy(&ran.stdout).trim().to_string();
    assert!(ran.status.success(), "{}{}", said, String::from_utf8_lossy(&ran.stderr));
    // The three that would stray are answered without a request; the other two go where the route says.
    assert_eq!(
        said, r#"{"sent":["POST /teams/a..b/members/7/remove","POST /teams/ops/members/7/remove"],"errors":["invalid","invalid","invalid","ok","ok"]}"#,
        "what left for /teams/:team/members/:id/remove, and what each call answered"
    );
}

/// Steps: a spec's `doc` holds `/*` (a glob, a route pattern). The Kotlin client writes the doc
/// into a block comment, `/** ... */`, and `doc_line` only takes care of `*/`. Kotlin's block
/// comments nest, so the `/*` opens a second comment that nothing closes: the rest of
/// `Client.kt` is a comment and the file does not compile ("Unclosed comment"). (Swift uses
/// `///` lines and TypeScript's comments do not nest; only Kotlin is affected.) Checked here
/// on the generated text, so it needs no Kotlin compiler.
#[test]
fn a_doc_with_a_comment_opener_does_not_break_the_kotlin_client() {
    let dir = app("review2-kotlin-doc", "Remove a member. Paths look like /teams/*/members/*/remove.");
    let (ok, out) = kumi(&dir, &["client", "kotlin"]);
    assert!(ok, "{out}");
    let kt = std::fs::read_to_string(dir.join("clients/kotlin/Client.kt")).unwrap();
    // Kotlin's rule: every `/*` opens a level, every `*/` closes one.
    let line = kt.lines().find(|l| l.contains("Remove a member.")).expect("the doc is in the client");
    let (mut depth, mut i, b) = (0i32, 0, line.as_bytes());
    while i + 1 < b.len() {
        match (b[i], b[i + 1]) {
            (b'/', b'*') => (depth, i) = (depth + 1, i + 2),
            (b'*', b'/') => (depth, i) = (depth - 1, i + 2),
            _ => i += 1,
        }
    }
    assert_eq!(depth, 0, "this line of Client.kt leaves {depth} comment(s) open in Kotlin:\n{line}");
}

/// The same for the Kotlin client, compiled with a Kotlin compiler (`KUMI_KOTLINC`, else
/// `kotlinc` on the PATH) and run against a server that writes down every request line.
/// Whether `/teams/../members/7/remove` leaves as written depends on the HTTP stack under
/// `HttpURLConnection`, which differs between a plain JVM and Android, so the client does not
/// leave it to that. The client answers `.`, `..` and an empty segment itself, as `invalid`, for
/// a call and for a subscription, and sends nothing.
#[test]
fn the_kotlin_client_does_not_send_a_path_parameter_of_dots() {
    let kotlinc = std::env::var("KUMI_KOTLINC").ok().filter(|k| !k.is_empty()).unwrap_or_else(|| "kotlinc".to_string());
    let has = |program: &str, arg: &str| tool(program).arg(arg).output().is_ok_and(|o| o.status.success());
    let dir = app("review2-kotlin-dots", "Remove a member.");
    let (ok, out) = kumi(&dir, &["client", "kotlin"]);
    assert!(ok, "{out}");
    let kt = std::fs::read_to_string(dir.join("clients/kotlin/Client.kt")).unwrap();
    assert!(
        kt.contains("fun strays(target: String): Boolean") && kt.matches("if (strays(target))").count() == 3,
        "the check is in `call`, in `file` and in `watch`"
    );
    if !has(&kotlinc, "-version") || !has("java", "-version") {
        eprintln!(
            "skipped: kotlinc not found (the Kotlin client was generated and holds the check, but was NOT compiled or run; KUMI_KOTLINC=<path of a kotlinc> names one that is not on the PATH)"
        );
        return;
    }
    write(
        &dir,
        "clients/kotlin/Probe.kt",
        r#"import kumi.client.KumiClient
import kumi.client.KumiResult
import kumi.client.TeamsRemoveMemberError
import kumi.client.TeamsRemoveMemberInput
import kumi.client.TeamsShowError
import kumi.client.TeamsShowInput
import kumi.client.TeamsShowOutput
import java.util.concurrent.CopyOnWriteArrayList

fun main(args: Array<String>) {
    val client = KumiClient(args[0])
    val said = ArrayList<String>()
    for (team in listOf("..", ".", "", "a..b", "ops")) {
        val r = client.teamsRemoveMember(TeamsRemoveMemberInput(team = team, id = 7))
        said.add(
            when (r) {
                is KumiResult.Ok -> "ok"
                is KumiResult.Failed -> if (r.error == TeamsRemoveMemberError.INVALID && r.failure.status == 0) "invalid" else "other:" + r.failure.code
            }
        )
    }
    println("calls " + said.joinToString(","))
    // A subscription to a page that cannot be asked for: one delivery, the same error, no request.
    val seen = CopyOnWriteArrayList<KumiResult<TeamsShowOutput, TeamsShowError>>()
    val watching = client.watchTeamsShow(TeamsShowInput(team = "..")) { seen.add(it) }
    var tries = 0
    while (tries < 100 && seen.isEmpty()) {
        Thread.sleep(50)
        tries++
    }
    Thread.sleep(300)
    watching.close()
    val first = seen.firstOrNull()
    println("watch " + seen.size + " " + (if (first is KumiResult.Failed && first.error == TeamsShowError.INVALID) "invalid" else "other"))
}
"#,
    );
    let run = |program: &str, args: &[&str]| {
        let out = tool(program).args(args).current_dir(dir.join("clients/kotlin")).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let (ok, out) = run(&kotlinc, &["Client.kt", "Probe.kt", "-Werror", "-include-runtime", "-d", "probe.jar"]);
    assert!(ok, "kotlinc does not compile the generated client and the probe without a warning:\n{out}");
    // A server that answers every request the same way and keeps its first line.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let kept = lines.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Read, Write};
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            kept.lock().unwrap().push(first.trim().trim_end_matches(" HTTP/1.1").to_string());
            let mut stream = stream;
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"gone\":0}");
        }
    });
    let (ok, out) = run("java", &["-jar", "probe.jar", &format!("http://{addr}")]);
    assert!(ok, "{out}");
    assert!(out.contains("calls invalid,invalid,invalid,ok,ok"), "what each call answered:\n{out}");
    assert!(out.contains("watch 1 invalid"), "what the subscription delivered:\n{out}");
    assert_eq!(*lines.lock().unwrap(), ["POST /teams/a..b/members/7/remove", "POST /teams/ops/members/7/remove"], "what reached the server");
}

/// A server that answers every request with `{"gone":0}` and keeps its request line.
fn recording_server() -> (std::net::SocketAddr, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let kept = lines.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Read, Write};
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            kept.lock().unwrap().push(first.trim().trim_end_matches(" HTTP/1.1").to_string());
            let mut stream = stream;
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"gone\":0}");
        }
    });
    (addr, lines)
}

/// The same for the Swift client, compiled with `swiftc` (in the Swift 5 and the Swift 6
/// language modes) and run against a server that writes down every request line. Tried once
/// with the check taken out (Swift 6.4 on macOS): `URLSession` sent `team: ".."` as written,
/// `POST /teams/../members/7/remove`, so there it is a proxy between the client and the app
/// that would make it another route, and other versions of the library are free to resolve it
/// themselves. The client does not leave it to either: it answers `.`, `..` and an empty
/// segment itself, as `invalid` with status 0, for a call and for a subscription (one
/// delivery, then the stream ends), and sends nothing.
#[test]
fn the_swift_client_does_not_send_a_path_parameter_of_dots() {
    if !cfg!(target_os = "macos") || !tool("swiftc").arg("--version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: Apple swiftc (macOS) not available (the Swift client was generated and holds the check, but was NOT compiled or run)");
        return;
    }
    let dir = app("review2-swift-run", "Remove a member.");
    let (ok, out) = kumi(&dir, &["client", "swift"]);
    assert!(ok, "{out}");
    write(
        &dir,
        "clients/swift/probe.swift",
        r#"import Foundation

@main
struct Probe {
    static func main() async {
        let client = KumiClient(baseURL: CommandLine.arguments[1])
        var said: [String] = []
        for team in ["..", ".", "", "a..b", "ops"] {
            do {
                _ = try await client.teamsRemoveMember(TeamsRemoveMemberInput(team: team, id: 7))
                said.append("ok")
            } catch {
                switch error {
                case .invalid(let failure): said.append(failure.status == 0 ? "invalid" : "other:invalid with status \(failure.status)")
                default: said.append("other:" + error.failure.code)
                }
            }
        }
        print("calls " + said.joined(separator: ","))
        // A subscription to a page that cannot be asked for: one delivery, the same error, then the end.
        var seen: [String] = []
        for team in ["..", ".", ""] {
            var deliveries = 0
            var what = "nothing"
            for await result in client.watchTeamsShow(TeamsShowInput(team: team)) {
                deliveries += 1
                switch result {
                case .failure(.invalid(let failure)): what = failure.status == 0 ? "invalid" : "other"
                default: what = "other"
                }
            }
            seen.append("\(deliveries) \(what)")
        }
        print("watch " + seen.joined(separator: ","))
    }
}
"#,
    );
    let swift = dir.join("clients/swift");
    let run = |program: &str, args: &[&str]| {
        let out = tool(program).args(args).current_dir(&swift).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let (ok, out) = run("swiftc", &["-parse-as-library", "Client.swift", "probe.swift", "-o", "probe"]);
    assert!(ok, "swiftc does not compile the generated client and the probe:\n{out}");
    let (ok, out) = run("swiftc", &["-swift-version", "6", "-parse-as-library", "-typecheck", "Client.swift", "probe.swift"]);
    assert!(ok, "the generated client and the probe do not pass in the Swift 6 language mode:\n{out}");
    let (addr, lines) = recording_server();
    // A stream that did not end would keep the probe waiting: it gets a minute, not for ever.
    let mut child = tool(swift.join("probe"))
        .arg(format!("http://{addr}"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run the probe");
    let started = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > std::time::Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the probe did not finish: a subscription with a path parameter of dots did not end. Requests so far: {:?}", lines.lock().unwrap());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let done = child.wait_with_output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success(), "{out}");
    assert!(out.contains("calls invalid,invalid,invalid,ok,ok"), "what each call answered:\n{out}");
    assert!(out.contains("watch 1 invalid,1 invalid,1 invalid"), "what each subscription delivered:\n{out}");
    assert_eq!(*lines.lock().unwrap(), ["POST /teams/a..b/members/7/remove", "POST /teams/ops/members/7/remove"], "what reached the server");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Swift client holds the same check, in the same two places: the generated text, looked
/// at where there is no Swift compiler. `the_swift_client_does_not_send_a_path_parameter_of_dots`
/// compiles and runs it where there is one.
#[test]
fn the_swift_client_holds_the_same_check() {
    let dir = app("review2-swift-dots", "Remove a member.");
    let (ok, out) = kumi(&dir, &["client", "swift"]);
    assert!(ok, "{out}");
    let swift = std::fs::read_to_string(dir.join("clients/swift/Client.swift")).unwrap();
    let at = |what: &str| swift.find(what).unwrap_or_else(|| panic!("Client.swift has no `{what}`"));
    // The rule itself: not the root, and no segment after the first slash that is empty, `.`, `..`, slash, backslash, control, or percent-encoded traversal.
    assert!(
        swift.contains(r#"path != "/" && path.split(separator: "/", omittingEmptySubsequences: false).dropFirst().contains { badSegment($0) }"#)
            && swift.contains("static func badSegment(_ raw: Substring) -> Bool"),
        "the rule"
    );
    // In `call`, before anything is sent, answered as `invalid`.
    let call = at("private func call<T: Decodable>(");
    let guard = at(r#"if Self.strays(path) {
            throw KumiFailure(code: "invalid", status: 0,"#);
    assert!(call < guard && guard < at("try await send(method, path, query, body)"), "the check comes first in `call`");
    // In `watch`, before the stream is asked for: one delivery of the typed call's answer, then the end.
    let watch = at("private func watch<T: Equatable & Sendable, E: KumiError>(");
    let stop = at("if Self.strays(path) {
                    _ = await Self.deliver(get, &last, continuation)
                    continuation.finish()
                    return
                }");
    assert!(
        watch < stop && stop < at(r#"self.request("GET", path, query, nil, "text/event-stream, application/json", token)"#),
        "the check comes first in `watch`"
    );
    // In `fileURL`, `call`, `file` (a script that answers a file) and in `watch`.
    assert_eq!(swift.matches("Self.strays(").count(), 4);
}
