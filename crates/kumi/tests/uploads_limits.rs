//! What an upload may cost the server before anyone has decided to keep it, and what a
//! download may: who is asked first, how much uploads under way may hold on the disk, the
//! free space nothing touches, what is left when a connection ends in the middle, and
//! that a file is sent from the disk and not from memory. Against a running binary.
use crate::pgkit;
use pgkit::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MB: usize = 1_000_000;

fn spec(route: &str, actor: &str, example_actor: &str, max_bytes: usize) -> String {
    format!(
        r#"kind = "action"
route = "POST {route}"
actor = "{actor}"

[input]
blob = {{ type = "file", max_bytes = {max_bytes} }}

[output]
file = "int"
size = "int"

[errors]

[effects]
files = true

[[example]]
name = "keeps what it is sent"
{example_actor}input = {{ blob = {{ name = "x.bin", base64 = "AAECAw==" }} }}
ok = {{ size = 4 }}
"#
    )
}

const KEEP: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let file = cx.files.keep(&input.blob)?;\n    Ok(Output { file, size: input.blob.size })\n}\n";

const LINK: &str = r#"kind = "page"
route = "GET /file/:file"
actor = "public"
title = "File"

[input]
file = { type = "int", min = 1 }

[output]
file = "int"

[effects]

[[example]]
name = "links"
input = { file = 9 }
ok = { file = 9 }
html_contains = ["/_kumi/files/9?e="]
"#;

/// An app whose scripts keep one file each: `/put` for whoever is signed in, `/staff` for
/// one role, `/drop` for anybody, `/big` for a large one, and a page that links a kept file.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"inbox\"\nlogin = \"/signin\"\n");
    script(
        &dir,
        "inbox/signin",
        "kind = \"page\"\nroute = \"GET /signin\"\nactor = \"public\"\ntitle = \"Sign in\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"shows\"\ninput = {}\nok = { n = 1 }\n",
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n",
    );
    write(&dir, "scripts/inbox/signin/view.html", "<main>sign in {{ n }}</main>\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT NOT NULL);\n");
    script(&dir, "inbox/put", &spec("/put", "user", "", 4 * MB), KEEP);
    script(&dir, "inbox/staff", &spec("/staff", "role:admin", "actor = { id = 1, role = \"admin\" }\n", 4 * MB), KEEP);
    script(&dir, "inbox/drop", &spec("/drop", "public", "", 4 * MB), KEEP);
    script(&dir, "inbox/big", &spec("/big", "user", "", 20 * MB), KEEP);
    script(&dir, "inbox/link", LINK, "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { file: input.file })\n}\n");
    write(&dir, "scripts/inbox/link/view.html", "<main><a href=\"{{ file | file_url }}\">the file</a></main>\n");
    dir
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    fn int(&self, key: &str) -> i64 {
        let text = self.text();
        let rest = text.split(&format!("\"{key}\":")).nth(1).unwrap_or_else(|| panic!("no {key} in {text}"));
        rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    }
}

/// Everything the server says until it closes the connection or says nothing for `secs`.
fn reply(mut c: &TcpStream, secs: u64) -> Reply {
    // A connection the server has closed already may refuse the setting (macOS): what it
    // sent is still there to be read.
    let _ = c.set_read_timeout(Some(Duration::from_secs(secs)));
    let mut all = Vec::new();
    let _ = c.read_to_end(&mut all);
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").map_or(all.len(), |at| at + 4);
    let head = String::from_utf8_lossy(&all[..split]).into_owned();
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    Reply { status, head, body: all[split..].to_vec() }
}

/// A form with one file of `size` bytes under `blob`, as a browser posts it: the request's
/// head and its body.
fn form(path: &str, actor: Option<&str>, size: usize) -> (String, Vec<u8>) {
    let boundary = "----kumitestQ2xhdWRl";
    let mut body =
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"blob\"; filename=\"x.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n")
            .into_bytes();
    // Bytes that differ from file to file of another size, and never hold the boundary.
    body.extend((0..size).map(|i| (i % 251) as u8 ^ (size % 7) as u8));
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let who = actor.map(|a| format!("x-kumi-actor: {a}\r\n")).unwrap_or_default();
    let head = format!(
        "POST {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n{who}accept: application/json\r\ncontent-type: multipart/form-data; boundary={boundary}\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    (head, body)
}

/// Post the whole form and read the answer.
fn post(addr: &str, path: &str, actor: Option<&str>, size: usize) -> Reply {
    let (head, body) = form(path, actor, size);
    let mut c = TcpStream::connect(addr).unwrap();
    let _ = c.write_all(head.as_bytes()).and_then(|()| c.write_all(&body));
    reply(&c, 30)
}

/// Begin to post a form and stop after `sent` bytes of its body: the connection stays open.
fn begin(addr: &str, path: &str, actor: Option<&str>, size: usize, sent: usize) -> TcpStream {
    let (head, body) = form(path, actor, size);
    let mut c = TcpStream::connect(addr).unwrap();
    c.write_all(head.as_bytes()).unwrap();
    let _ = c.write_all(&body[..sent]);
    c
}

fn get(addr: &str, target: &str) -> Reply {
    let mut c = TcpStream::connect(addr).unwrap();
    c.write_all(format!("GET {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").as_bytes()).unwrap();
    reply(&c, 30)
}

/// The bytes of the files directly in `dir`.
fn bytes_in(dir: &Path) -> u64 {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

/// The kept files of a store: every file outside its `tmp`.
fn kept_in(store: &Path) -> usize {
    let shelves = std::fs::read_dir(store).into_iter().flatten().flatten().filter(|e| e.file_name() != "tmp");
    shelves.map(|shelf| std::fs::read_dir(shelf.path()).into_iter().flatten().count()).sum()
}

struct Run {
    server: Server,
    store: PathBuf,
}

fn serve(binary: &Path, tag: &str, env: &[(&str, &str)]) -> Run {
    let db = tmp(&format!("{tag}.db"));
    // Beside the database file, where a server on SQLite keeps files; owned by this test.
    let store = tmp(&format!("{tag}.db.files"));
    assert_eq!(store, PathBuf::from(format!("{}.files", db.display())));
    Run { server: Server::start(binary, db.to_str().unwrap(), tag, env).unwrap(), store }
}

fn built() -> PathBuf {
    let dir = app("limits");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    build_plain(&dir)
}

/// The same app in a folder of another name, for a test that runs beside the other one.
fn built_as(name: &str) -> PathBuf {
    build_plain(&app(name))
}

/// A script that takes files and is not for this caller answered so only after the whole
/// upload had been written to the disk: anyone could have a server write `max_bytes` per
/// connection without ever being signed in.
fn nothing_is_read_from_a_caller_the_script_turns_away(binary: &Path) {
    let run = serve(binary, "limits-who", &[]);
    let addr = &run.server.addr;
    let tmp_dir = run.store.join("tmp");
    // Nobody signed in, 3 MB announced, 1 MB sent, and then silence: the answer does not
    // wait for the rest.
    let stalled = begin(addr, "/put", None, 3 * MB, MB);
    let answer = reply(&stalled, 5);
    assert_eq!(answer.status, 401, "{}{}", answer.head, answer.text());
    assert!(answer.text().contains("unauthorized"), "{}", answer.text());
    assert_eq!(bytes_in(&tmp_dir), 0, "nothing of it is on the disk");
    // A browser is sent to the app's sign-in page, as the script would send it, and as
    // early: its form is not read either.
    let (head, body) = form("/put", None, 3 * MB);
    let mut browser = TcpStream::connect(addr).unwrap();
    browser.write_all(head.replace("accept: application/json", "accept: text/html").as_bytes()).unwrap();
    let _ = browser.write_all(&body[..MB]);
    let answer = reply(&browser, 5);
    assert_eq!(answer.status, 303, "{}{}", answer.head, answer.text());
    assert!(answer.head.to_ascii_lowercase().contains("location: /signin\r\n"), "{}", answer.head);
    assert_eq!(bytes_in(&tmp_dir), 0);
    // Signed in without the role the script asks for: the same, as 403.
    let stalled = begin(addr, "/staff", Some("1:user"), 3 * MB, MB);
    let answer = reply(&stalled, 5);
    assert_eq!(answer.status, 403, "{}{}", answer.head, answer.text());
    assert_eq!(bytes_in(&tmp_dir), 0);
    // Whoever the script is for is read as before: with the role, signed in, and anybody
    // where the script is for anybody.
    for (path, actor) in [("/staff", Some("1:admin")), ("/put", Some("1:user")), ("/drop", None)] {
        let answer = post(addr, path, actor, 2 * MB + path.len());
        assert_eq!((answer.status, answer.int("size")), (200, (2 * MB + path.len()) as i64), "{path}: {}{}", answer.head, answer.text());
    }
    assert_eq!((kept_in(&run.store), bytes_in(&tmp_dir)), (3, 0));
}

/// Nothing bounded what uploads under way held on the disk together, and an upload whose
/// connection went away is off the disk at once.
fn uploads_under_way_hold_no_more_than_they_may(binary: &Path) {
    // The least there is: room for one request of the largest script (20 MB and the fields).
    let run = serve(binary, "limits-space", &[("KUMI_UPLOAD_SPACE", "1")]);
    let (addr, tmp_dir) = (&run.server.addr, run.store.join("tmp"));
    let slow = begin(addr, "/big", Some("1:user"), 19 * MB, 18 * MB);
    eventually("most of the slow upload is on the disk", 20, || bytes_in(&tmp_dir) > 17 * MB as u64, || format!("{} bytes", bytes_in(&tmp_dir)));
    // Another one beside it would be more than the room there is: refused before it is read.
    let (head, _) = form("/put", Some("1:user"), 3 * MB + 500_000);
    let mut second = TcpStream::connect(addr).unwrap();
    second.write_all(head.as_bytes()).unwrap();
    let answer = reply(&second, 5);
    assert_eq!(answer.status, 503, "{}{}", answer.head, answer.text());
    // A small form that needs no disk at all is not in anybody's way.
    assert_eq!(post(addr, "/put", Some("1:user"), 1000).status, 200);
    // The slow one goes away in the middle: its bytes are off the disk, and there is room again.
    drop(slow);
    eventually("the abandoned upload is off the disk", 10, || bytes_in(&tmp_dir) == 0, || format!("{} bytes", bytes_in(&tmp_dir)));
    assert_eq!(post(addr, "/put", Some("1:user"), 3 * MB + 500_000).status, 200);
    assert_eq!((kept_in(&run.store), bytes_in(&tmp_dir)), (2, 0));
    drop(run);

    // Callers who are not signed in share a quarter of the room: here 10 MB of 40.
    let run = serve(binary, "limits-share", &[("KUMI_UPLOAD_SPACE", "40000000")]);
    let (addr, tmp_dir) = (&run.server.addr, run.store.join("tmp"));
    let anonymous: Vec<TcpStream> = (0..2).map(|i| begin(addr, "/drop", None, 3_900_000 + i, 3_600_000)).collect();
    eventually("both are on the disk", 20, || bytes_in(&tmp_dir) > 7 * MB as u64, || format!("{} bytes", bytes_in(&tmp_dir)));
    let (head, _) = form("/drop", None, 3 * MB + 500_000);
    let mut third = TcpStream::connect(addr).unwrap();
    third.write_all(head.as_bytes()).unwrap();
    let answer = reply(&third, 5);
    assert_eq!(answer.status, 503, "a third upload of nobody's: {}{}", answer.head, answer.text());
    // Someone who is signed in is not kept out by them.
    assert_eq!(post(addr, "/put", Some("1:user"), 3 * MB + 500_000).status, 200);
    drop(anonymous);
    eventually("they are off the disk", 10, || bytes_in(&tmp_dir) == 0, || format!("{} bytes", bytes_in(&tmp_dir)));
    assert_eq!(post(addr, "/drop", None, 3 * MB + 500_000).status, 200);
}

/// Kept files and the database share a disk unless someone decided otherwise, and nothing
/// stopped uploads from filling it.
fn below_the_floor_of_free_space_no_file_is_taken(binary: &Path) {
    if !std::process::Command::new("df").arg("-Pk").arg("/").output().is_ok_and(|o| o.status.success()) {
        println!("skipped: df not found (the free space of a disk cannot be measured here, and the floor is not held)");
        return;
    }
    // More free space than any disk has must stay free: nothing can be taken.
    let run = serve(binary, "limits-floor", &[("KUMI_FILES_MIN_FREE", "4611686018427387904")]);
    let addr = &run.server.addr;
    let answer = post(addr, "/put", Some("1:user"), 2 * MB);
    assert_eq!(answer.status, 507, "{}{}", answer.head, answer.text());
    // Before it was read: the same for an upload that never finishes.
    let stalled = begin(addr, "/put", Some("1:user"), 3 * MB, MB);
    assert_eq!(reply(&stalled, 5).status, 507);
    // A file inside a JSON body is not kept either.
    let body = "{\"blob\":{\"name\":\"a.bin\",\"base64\":\"AAECAw==\"}}";
    let head = format!(
        "POST /put HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\nx-kumi-actor: 1:user\r\naccept: application/json\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    let mut c = TcpStream::connect(addr).unwrap();
    c.write_all(format!("{head}{body}").as_bytes()).unwrap();
    let answer = reply(&c, 30);
    assert_eq!(answer.status, 507, "{}{}", answer.head, answer.text());
    assert!(answer.text().contains("insufficient_storage"), "{}", answer.text());
    // What takes no file answers as ever.
    assert_eq!(get(addr, "/file/7").status, 200);
    assert!(!run.store.exists() || (kept_in(&run.store), bytes_in(&run.store.join("tmp"))) == (0, 0), "nothing was written");
    drop(run);
    // Without a floor the same requests are taken.
    let run = serve(binary, "limits-no-floor", &[("KUMI_FILES_MIN_FREE", "0")]);
    assert_eq!(post(&run.server.addr, "/put", Some("1:user"), 2 * MB).status, 200);
    // A setting that is not a number stops the server at start, with its name.
    let db = tmp("limits-bad.db");
    let refused = Server::start(binary, db.to_str().unwrap(), "limits-bad", &[("KUMI_FILES_MIN_FREE", "plenty")]).err().unwrap_or_default();
    assert!(refused.contains("KUMI_FILES_MIN_FREE must be a number of bytes"), "{refused}");
}

/// The memory the process `pid` holds, in bytes, as `ps` says.
fn memory_of(pid: u32) -> Option<u64> {
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok().map(|kb| kb * 1024)
}

/// Ask for `target` and take nothing of the answer: the connection stays open.
fn ask(addr: &str, target: &str) -> TcpStream {
    let mut c = TcpStream::connect(addr).unwrap();
    c.write_all(format!("GET {target} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").as_bytes()).unwrap();
    c
}

/// A kept file was read whole into memory for every caller who asked for it: one address
/// of a large file, asked for many times at once, cost its size times the requests.
fn a_kept_file_is_sent_from_the_disk_and_not_from_memory(binary: &Path) {
    let run = serve(binary, "limits-send", &[("KUMI_FILE_DOWNLOADS", "9")]);
    let addr = &run.server.addr;
    let size = 16 * MB;
    let kept = post(addr, "/big", Some("1:user"), size);
    assert_eq!(kept.status, 200, "{}{}", kept.head, kept.text());
    let page = get(addr, &format!("/file/{}", kept.int("file"))).text();
    let at = page.split("href=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no link in {page}")).replace("&amp;", "&");
    // The whole file arrives as it was sent, under its length.
    let (_, form) = form("/big", None, size);
    let sent = &form[form.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4..][..size];
    let got = get(addr, &at);
    assert_eq!((got.status, got.body.len()), (200, size), "{}", got.head);
    assert!(got.body == sent, "the bytes are the ones that were kept");
    assert!(got.head.to_ascii_lowercase().contains(&format!("content-length: {size}\r\n")), "{}", got.head);
    // Asked about only (HEAD): the length, and no byte of it.
    let mut c = TcpStream::connect(addr).unwrap();
    c.write_all(format!("HEAD {at} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").as_bytes()).unwrap();
    let head = reply(&c, 30);
    assert_eq!((head.status, head.body.len()), (200, 0), "{}", head.head);
    assert!(head.head.to_ascii_lowercase().contains(&format!("content-length: {size}\r\n")), "{}", head.head);

    // Eight callers ask for it at once and take nothing: the server holds eight buffers,
    // not eight files.
    let pid = run.server.child.id();
    let before = memory_of(pid);
    let waiting: Vec<TcpStream> = (0..8).map(|_| ask(addr, &at)).collect();
    std::thread::sleep(Duration::from_millis(1500));
    match (before, memory_of(pid)) {
        (Some(before), Some(now)) => {
            let grown = now.saturating_sub(before);
            assert!(grown < 40 * MB as u64, "eight callers of a {size} byte file cost the server {grown} bytes of memory");
        }
        _ => println!("skipped: ps does not say how much memory a process holds here (the memory of a download was not measured)"),
    }
    // No more than the server was told may be on their way at once: the tenth is asked to
    // come back, and gets the file once the others are gone.
    let ninth = ask(addr, &at);
    std::thread::sleep(Duration::from_millis(300));
    let tenth = get(addr, &at);
    assert_eq!(tenth.status, 503, "{}", tenth.head);
    assert!(tenth.head.to_ascii_lowercase().contains("retry-after: 1"), "{}", tenth.head);
    drop(waiting);
    drop(ninth);
    eventually("there is a place again", 10, || get(addr, &at).status == 200, String::new);
    assert_eq!(get(addr, &at).body.len(), size);
}

#[test]
fn what_a_download_may_cost() {
    a_kept_file_is_sent_from_the_disk_and_not_from_memory(&built_as("limits-down"));
}

#[test]
fn what_an_upload_may_cost_before_anyone_keeps_it() {
    let binary = built();
    nothing_is_read_from_a_caller_the_script_turns_away(&binary);
    uploads_under_way_hold_no_more_than_they_may(&binary);
    below_the_floor_of_free_space_no_file_is_taken(&binary);
}
