//! The Swift client's subscription on the live protocol as it is now: a stream starts with the
//! comment line `: open`, a change arrives as `event: patch` (or `event: html` for a whole
//! render), and comment lines in between are pings. Compiled with `swiftc` and run against a
//! server that plays those lines one at a time and counts how often the page is fetched, so
//! what makes the client fetch is seen, not read off its source. Skipped where there is no
//! `swiftc`.
use crate::pgkit;
use pgkit::*;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SPEC: &str = r#"kind = "page"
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

const PROBE: &str = r#"import Foundation

@main
struct Probe {
    static func main() async {
        let client = KumiClient(baseURL: CommandLine.arguments[1])
        var seen: [Int] = []
        for await result in client.watchTeamsShow(TeamsShowInput(team: "ops")) {
            switch result {
            case .success(let page): seen.append(page.n)
            case .failure(let error): print("failed " + error.failure.code)
            }
            if seen.count == 4 {
                break
            }
        }
        print("seen " + seen.map { String($0) }.joined(separator: ","))
    }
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
fn the_swift_subscription_follows_open_patch_and_html() {
    if !cfg!(target_os = "macos") || !tool("swiftc").arg("--version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: Apple swiftc (macOS) not available (the Swift client's subscription was not compiled or run against the live protocol)");
        return;
    }
    let dir = tmp("live-swift");
    write(&dir, "kumi.toml", "name = \"teams\"\n");
    write(&dir, "schema.sql", "CREATE TABLE members (id INTEGER PRIMARY KEY, team TEXT NOT NULL);\nCREATE INDEX members_team ON members (team);\n");
    script(&dir, "teams/show", SPEC, "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { n: cx.db.n(&input.team)? })\n}\n");
    write(&dir, "scripts/teams/show/view.html", "<main data-live>members: {{ n }}</main>\n");
    let (ok, out) = kumi(&dir, &["client", "swift"]);
    assert!(ok, "{out}");
    let swift = dir.join("clients/swift");
    write(&dir, "clients/swift/probe.swift", PROBE);
    let built = tool("swiftc").args(["-parse-as-library", "Client.swift", "probe.swift", "-o", "probe"]).current_dir(&swift).output().unwrap();
    assert!(built.status.success(), "swiftc does not compile the generated client and the probe:\n{}", String::from_utf8_lossy(&built.stderr));

    // The server: every fetch of the page as data answers the number of the fetch, and the
    // one stream is played line by line, each step waiting for the fetch the one before caused.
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
                    let n = count.fetch_add(1, Ordering::SeqCst) + 1;
                    let body = format!("{{\"n\":{n}}}");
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
                // The first fetch is made while the stream opens, the second at `: open`.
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
                // Held open until the client has what it came for and goes.
                std::thread::sleep(Duration::from_secs(2));
            });
        }
    });

    let mut child = tool(swift.join("probe"))
        .arg(format!("http://{addr}"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run the probe");
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(90) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the probe did not finish; the server saw: {:?}", notes.lock().unwrap());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let done = child.wait_with_output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    // The probe leaves at its fourth delivery; the server's thread notes that fetch a moment
    // later, when its next look at the counter finds it.
    let noted = Instant::now();
    while notes.lock().unwrap().len() < 5 && noted.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let seen = notes.lock().unwrap().clone();
    assert!(done.status.success(), "{out}\n{seen:?}");
    // One delivery per fetch: at the start, at `: open`, at the patch, at the whole render.
    assert!(out.contains("seen 1,2,3,4"), "what the subscription delivered:\n{out}\n{seen:?}");
    assert_eq!(seen, ["stream GET /teams/ops", "after open: fetched", "after ping: 2 fetches", "after patch: fetched", "after html: fetched"], "{out}");
}
