//! Files to and from other servers: `cx.http.get_file` saves an answer's body to a file as
//! it arrives, held to a size and to content types, and `cx.http.post_file`/`put_file` send
//! a file's bytes as a request's body under its own type. Against a server this test starts
//! on a port the system picks; the file store lives in a folder the test binary owns.
//!
//!   cargo test -p kumi --test outbound_files
use crate::tmpkit;

use kumi_rt::files::{self, File, Files, Folder};
use kumi_rt::outbound::{Host, Http, Memo};
use kumi_rt::sqlite::Sqlite;
use kumi_rt::tx::Tx;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::OnceLock;

static HOSTS: &[Host] = &[
    Host {
        host: "127.0.0.1",
        secret: None,
        header: None,
        answer: (200, "{}"),
        headers: &[],
        bearer: false,
        field: None,
        timeout_secs: Some(10),
        max_bytes: Some(5_000_000),
        user_agent: None,
        follow_redirects: false,
        basic: false,
        raw_authorization: false,
        upgrade_http: false,
        allow_http: false,
        allow_private: false,
        json_secrets: &[],
    },
    // The same server under another name, whose request bodies may be 2 KB at the most.
    Host {
        host: "localhost",
        secret: None,
        header: None,
        answer: (200, "{}"),
        headers: &[],
        bearer: false,
        field: None,
        timeout_secs: Some(10),
        max_bytes: Some(2048),
        user_agent: None,
        follow_redirects: false,
        basic: false,
        raw_authorization: false,
        upgrade_http: false,
        allow_http: false,
        allow_private: false,
        json_secrets: &[],
    },
];

/// A PNG of `n` bytes: the signature, then filler.
fn png(n: usize) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend((0..n - 8).map(|i| (i % 251) as u8));
    b
}

/// The file store (once per binary: it is the process's), and the server's port.
fn setup() -> (PathBuf, u16) {
    static ONCE: OnceLock<(PathBuf, u16)> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-outbound-files-{}", std::process::id())));
        files::configure(Box::new(Folder::open(&dir).unwrap()), "test-secret");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                std::thread::spawn(move || answer(conn));
            }
        });
        (dir, port)
    })
    .clone()
}

/// One request per connection: what each path answers.
fn answer(conn: std::net::TcpStream) {
    let mut r = BufReader::new(conn.try_clone().unwrap());
    let mut head = String::new();
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
        head.push_str(&line);
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body).unwrap();
    let path = head.split(' ').nth(1).unwrap_or("").to_string();
    let mut w = conn;
    let (status, ctype, out): (&str, &str, Vec<u8>) = match path.as_str() {
        "/img" => ("200 OK", "image/png", png(300_000)),
        "/text" => ("200 OK", "text/plain", b"hello".to_vec()),
        "/missing" => ("404 Not Found", "text/plain", b"no".to_vec()),
        "/chunked" => {
            // Chunked, with more than the cap: refused on the way, not after.
            let _ = w.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
            for _ in 0..40 {
                let _ = w.write_all(format!("{:x}\r\n", 4096).as_bytes());
                let _ = w.write_all(&[7u8; 4096]);
                let _ = w.write_all(b"\r\n");
            }
            let _ = w.write_all(b"0\r\n\r\n");
            return;
        }
        "/upload" => {
            let lower = head.to_ascii_lowercase();
            let ctype = lower.lines().find_map(|l| l.strip_prefix("content-type:")).map(|v| v.trim().to_string()).unwrap_or_default();
            let keyed = head.to_ascii_lowercase().contains("idempotency-key:");
            let sha = kumi_rt::sha::hex(&kumi_rt::sha::sha256(&body));
            ("201 Created", "application/json", format!("{{\"type\":\"{ctype}\",\"size\":{},\"sha\":\"{sha}\",\"keyed\":{keyed}}}", body.len()).into_bytes())
        }
        _ => ("404 Not Found", "text/plain", Vec::new()),
    };
    let _ = write!(w, "HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", out.len());
    let _ = w.write_all(&out);
}

/// What lies half-done in the store's own folder for files on their way.
fn left_over(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir.join("tmp")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

/// The tests that look at the store's folder for files on their way, one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn with_http<T>(job: impl FnOnce(&mut Http) -> T) -> (T, Option<String>) {
    let mut c = Sqlite::memory();
    let tx = Tx::share(&mut c, true, false);
    let mut http = Http::new("media/fetch", HOSTS, tx.clone(), 7, true, false, Memo::default());
    let out = job(&mut http);
    let (_, refused, _) = http.finish();
    (out, refused.map(|e| e.0))
}

#[test]
fn a_fetched_file_is_saved_as_it_arrives_and_kept() {
    let _one = serial();
    let (dir, port) = setup();
    let (file, refused) = with_http(|h| h.get_file(&format!("http://127.0.0.1:{port}/img"), "render.png", &["image/png"], 1_000_000));
    assert_eq!(refused, None);
    let file = file.expect("the image");
    let want = png(300_000);
    assert_eq!((file.name.as_str(), file.size, file.content_type.as_str()), ("render.png", 300_000, "image/png"));
    assert_eq!(file.sha256, kumi_rt::sha::hex(&kumi_rt::sha::sha256(&want)));
    assert_eq!(file.bytes(usize::MAX).as_deref(), Some(want.as_slice()));
    let mut call = Files::with_ids(1, "media/fetch", false);
    let id = call.keep(&file).expect("kept");
    assert!(id > 0 && call.kept[0].content_type == "image/png");
    assert!(dir.join(&file.sha256[..2]).join(&file.sha256).exists(), "the store has the bytes");
    drop(file);
    assert!(left_over(&dir).is_empty(), "{:?}", left_over(&dir));
}

#[test]
fn a_file_over_the_cap_of_another_type_or_not_ok_is_refused_and_nothing_stays() {
    let _one = serial();
    let (dir, port) = setup();
    let url = |p: &str| format!("http://127.0.0.1:{port}{p}");
    // Over the cap by Content-Length: refused before a byte of the body is read.
    let (got, refused) = with_http(|h| h.get_file(&url("/img"), "a.png", &["image/png"], 1000));
    assert_eq!(got.unwrap_err(), "no file: the answer was larger than 1000 bytes");
    assert_eq!(refused, None, "a file that is refused is the body's to handle, not a failed call");
    // Over the cap in chunks: refused on the way.
    let (got, _) = with_http(|h| h.get_file(&url("/chunked"), "a.png", &[], 50_000));
    assert_eq!(got.unwrap_err(), "no file: the answer was larger than 50000 bytes");
    // A type outside the list, by what the host says and the bytes do not contradict.
    let (got, _) = with_http(|h| h.get_file(&url("/text"), "a.png", &["image/png", "image/jpeg"], 1000));
    assert_eq!(got.unwrap_err(), "the file is text/plain, and this field takes image/png, image/jpeg");
    // A status outside 200 to 299.
    let (got, _) = with_http(|h| h.get_file(&url("/missing"), "a.png", &[], 1000));
    assert_eq!(got.unwrap_err(), "the host answered 404");
    // Nobody there.
    let dead = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (got, _) = with_http(|h| h.get_file(&format!("http://127.0.0.1:{dead}/img"), "a.png", &[], 1000));
    assert!(got.unwrap_err().starts_with("no file: "));
    assert!(left_over(&dir).is_empty(), "{:?}", left_over(&dir));
}

#[test]
fn a_host_the_script_does_not_declare_fails_the_call() {
    let _one = serial();
    let (_, port) = setup();
    let (got, refused) = with_http(|h| h.get_file("https://api.other.example/img", "a.png", &[], 1000));
    assert!(got.is_err());
    assert!(refused.unwrap().contains("is not a host this script declares"));
    let (_, refused) = with_http(|h| h.get_file(&format!("http://127.0.0.1:{port}/img"), "a.png", &[], 0));
    assert!(refused.unwrap().contains("max_bytes is at least 1"));
}

#[test]
fn a_file_goes_out_as_the_body_under_its_own_type() {
    let (_, port) = setup();
    let bytes = png(200_000);
    let file = File::test("clip.png", "image/png", &bytes);
    let (answer, refused) = with_http(|h| h.post_file(&format!("http://127.0.0.1:{port}/upload"), &file));
    assert_eq!(refused, None);
    assert_eq!(answer.status, 201, "{answer:?}");
    assert_eq!(answer.text("type").as_deref(), Some("image/png"));
    assert_eq!(answer.int("size"), Some(200_000));
    assert_eq!(answer.text("sha").as_deref(), Some(file.sha256.as_str()));
    assert_eq!(answer.flag("keyed"), Some(true), "a request with a body carries an Idempotency-Key");
    let (answer, _) = with_http(|h| h.put_file(&format!("http://127.0.0.1:{port}/upload"), &file));
    assert_eq!(answer.int("size"), Some(200_000));
    // Over the host's max_bytes: refused before anything is sent, and the call fails.
    let (answer, refused) = with_http(|h| h.post_file(&format!("http://localhost:{port}/upload"), &file));
    assert_eq!(answer.status, 0);
    assert!(refused.unwrap().contains("a request body to `localhost` is at most 2048"));
}

#[test]
fn in_a_test_the_hosts_declared_answer_is_the_file() {
    setup();
    let mut c = Sqlite::memory();
    let tx = Tx::share(&mut c, true, false);
    let mut http = Http::new("media/fetch", HOSTS, tx.clone(), 7, true, true, Memo::default());
    let file = http.get_file("http://127.0.0.1/x.json", "x.json", &[], 1000).expect("the declared answer");
    assert_eq!((file.size, file.text(100).as_deref()), (2, Some("{}")));
    assert!(http.get_file("http://127.0.0.1/x.json", "x.json", &[], 1).is_err(), "over the cap in a test too");
    let (sent, refused, _) = http.finish();
    assert_eq!((sent.len(), refused.map(|e| e.0)), (2, None));
}
