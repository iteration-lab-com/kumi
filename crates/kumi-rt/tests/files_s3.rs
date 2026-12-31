//! Kept files in S3-compatible object storage: the signature against AWS's published
//! examples, and the store against a fake bucket this test starts on a port the system
//! picks (no network). The fake checks every signature it is sent. One process with one
//! configured store, which is why this is a test file of its own.
mod fuzzkit;

use kumi_rt::db::{Conn, Dialect, Val};
use kumi_rt::files::s3::{self, Config, S3, Signed};
use kumi_rt::files::{self, Files, Store};
use kumi_rt::http::Req;
use kumi_rt::multipart::Upload;
use kumi_rt::sqlite::Sqlite;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";
const SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
// 2013-05-24T00:00:00Z, the moment of AWS's examples.
const MAY_24_2013: i64 = 1_369_353_600_000;

/// "Signature Calculations for the Authorization Header", example "GET Object", and
/// "Authenticating Requests: Using Query Parameters", in the Amazon S3 API reference.
#[test]
fn signatures_match_the_examples_aws_publishes() {
    let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let headers = [
        ("Host".to_string(), "examplebucket.s3.amazonaws.com".to_string()),
        ("Range".to_string(), "bytes=0-9".to_string()),
        ("x-amz-content-sha256".to_string(), empty.to_string()),
        ("x-amz-date".to_string(), "20130524T000000Z".to_string()),
    ];
    let (sig, signed) =
        s3::sign(&Signed { method: "GET", path: "/test.txt", query: &[], headers: &headers, payload: empty }, "20130524T000000Z", "us-east-1", SECRET);
    assert_eq!(signed, "host;range;x-amz-content-sha256;x-amz-date");
    assert_eq!(sig, "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41");

    let query: Vec<(String, String)> = [
        ("X-Amz-Algorithm", "AWS4-HMAC-SHA256"),
        ("X-Amz-Credential", "AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request"),
        ("X-Amz-Date", "20130524T000000Z"),
        ("X-Amz-Expires", "86400"),
        ("X-Amz-SignedHeaders", "host"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let host = [("host".to_string(), "examplebucket.s3.amazonaws.com".to_string())];
    let (sig, _) = s3::sign(
        &Signed { method: "GET", path: "/test.txt", query: &query, headers: &host, payload: "UNSIGNED-PAYLOAD" },
        "20130524T000000Z",
        "us-east-1",
        SECRET,
    );
    assert_eq!(sig, "aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404");
    assert_eq!(s3::amz_date(MAY_24_2013), "20130524T000000Z");
}

// ---------------------------------------------------------------- a fake bucket

/// Objects by key: bytes and when they were put (Unix milliseconds).
type Objects = Arc<Mutex<BTreeMap<String, (Vec<u8>, i64)>>>;

/// A bucket on 127.0.0.1, answering path-style S3 requests signed with `SECRET`. Stopped
/// when dropped.
struct Fake {
    port: u16,
    objects: Objects,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Fake {
    fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let objects: Objects = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (o, s) = (objects.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(conn) = conn {
                    let o = o.clone();
                    std::thread::spawn(move || answer(conn, port, &o));
                }
            }
        });
        Fake { port, objects, stop, thread: Some(thread) }
    }

    fn config(&self, prefix: &str, public_base: &str) -> Config {
        Config {
            endpoint: format!("http://127.0.0.1:{}", self.port),
            bucket: "media".to_string(),
            region: "auto".to_string(),
            access_key_id: KEY_ID.to_string(),
            secret_access_key: SECRET.to_string(),
            prefix: prefix.to_string(),
            public_base: public_base.to_string(),
        }
    }

    /// Make the object under `key` look as if it was put `ms` earlier.
    fn age(&self, key: &str, ms: i64) {
        self.objects.lock().unwrap().get_mut(key).unwrap().1 -= ms;
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn reply(conn: &mut TcpStream, status: u16, headers: &[(&str, String)], body: &[u8], head_only: bool) {
    let mut out = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("connection: close\r\n\r\n");
    let _ = conn.write_all(out.as_bytes());
    if !head_only {
        let _ = conn.write_all(body);
    }
}

fn iso(ms: i64) -> String {
    let mut out = String::new();
    kumi_rt::time::iso_into(&mut out, kumi_rt::time::DateTime::from_ms(ms));
    out
}

fn answer(mut conn: TcpStream, port: u16, objects: &Objects) {
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).unwrap();
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap();
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let len: usize = header("content-length").map_or(0, |v| v.parse().unwrap());
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    let (path, raw_query) = target.split_once('?').unwrap_or((&target, ""));
    let query: Vec<(String, String)> =
        raw_query.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (decode(k), decode(v))).collect();
    let q = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    assert_eq!(header("host").as_deref(), Some(format!("127.0.0.1:{port}").as_str()));

    // Every request is signed, in its header or in its query.
    let refused = |conn: &mut TcpStream, why: &str| {
        let xml = format!("<?xml version=\"1.0\"?><Error><Code>SignatureDoesNotMatch</Code><Message>{why}</Message></Error>");
        reply(conn, 403, &[], xml.as_bytes(), method == "HEAD");
    };
    if let Some(given) = q("X-Amz-Signature") {
        let date = q("X-Amz-Date").unwrap();
        let rest: Vec<(String, String)> = query.iter().filter(|(k, _)| k != "X-Amz-Signature").cloned().collect();
        let host = [("host".to_string(), header("host").unwrap())];
        let (want, _) = s3::sign(&Signed { method: &method, path, query: &rest, headers: &host, payload: "UNSIGNED-PAYLOAD" }, &date, "auto", SECRET);
        if want != given {
            return refused(&mut conn, "query signature");
        }
        assert_eq!(q("X-Amz-Credential").unwrap(), format!("{KEY_ID}/{}/auto/s3/aws4_request", &date[..8]));
        let expires: i64 = q("X-Amz-Expires").unwrap().parse().unwrap();
        let signed_at =
            kumi_rt::time::DateTime::parse(&format!("{}-{}-{}T{}:{}:{}Z", &date[0..4], &date[4..6], &date[6..8], &date[9..11], &date[11..13], &date[13..15]))
                .unwrap()
                .ms();
        if kumi_rt::run::now_ms() > signed_at + expires * 1000 {
            return refused(&mut conn, "expired");
        }
    } else {
        let Some(auth) = header("authorization") else { return refused(&mut conn, "no signature") };
        let field = |name: &str| auth.split([' ', ',']).find_map(|p| p.strip_prefix(name)).unwrap_or("").to_string();
        let names = field("SignedHeaders=");
        let signed: Vec<(String, String)> = names.split(';').map(|n| (n.to_string(), header(n).unwrap_or_default())).collect();
        let payload = header("x-amz-content-sha256").unwrap();
        let date = header("x-amz-date").unwrap();
        let (want, _) = s3::sign(&Signed { method: &method, path, query: &query, headers: &signed, payload: &payload }, &date, "auto", SECRET);
        if want != field("Signature=") || !field("Credential=").starts_with(KEY_ID) {
            return refused(&mut conn, "header signature");
        }
        assert!(names.contains("host") && names.contains("x-amz-date") && names.contains("x-amz-content-sha256"), "{names}");
        if payload != "UNSIGNED-PAYLOAD" && payload != kumi_rt::sha::hex(&kumi_rt::sha::sha256(&body)) {
            let xml = "<Error><Code>XAmzContentSHA256Mismatch</Code></Error>";
            return reply(&mut conn, 400, &[], xml.as_bytes(), false);
        }
    }

    let key = decode(path.strip_prefix("/media").unwrap_or(path).trim_start_matches('/'));
    let mut objects = objects.lock().unwrap();
    match (method.as_str(), key.is_empty()) {
        ("GET", true) => {
            assert_eq!(q("list-type").as_deref(), Some("2"));
            let prefix = q("prefix").unwrap_or_default();
            let after = q("continuation-token").unwrap_or_default();
            // Two to a page, so that a listing has to follow its continuation.
            let keys: Vec<&String> = objects.keys().filter(|k| k.starts_with(&prefix) && **k > after).collect();
            let page = &keys[..keys.len().min(2)];
            let mut xml = "<?xml version=\"1.0\"?><ListBucketResult><Name>media</Name>".to_string();
            for k in page {
                xml.push_str(&format!("<Contents><Key>{k}</Key><LastModified>{}</LastModified><Size>1</Size></Contents>", iso(objects[*k].1)));
            }
            let more = keys.len() > page.len();
            xml.push_str(&format!("<IsTruncated>{more}</IsTruncated>"));
            if more {
                xml.push_str(&format!("<NextContinuationToken>{}</NextContinuationToken>", page.last().unwrap()));
            }
            xml.push_str("</ListBucketResult>");
            reply(&mut conn, 200, &[("content-type", "application/xml".to_string())], xml.as_bytes(), false);
        }
        ("PUT", false) => {
            objects.insert(key, (body, kumi_rt::run::now_ms()));
            reply(&mut conn, 200, &[("etag", "\"x\"".to_string())], b"", false);
        }
        ("GET" | "HEAD", false) => match objects.get(&key) {
            Some((bytes, _)) => {
                let mut extra = Vec::new();
                for (k, v) in &query {
                    if let Some(h) = k.strip_prefix("response-") {
                        extra.push((h, v.clone()));
                    }
                }
                reply(&mut conn, 200, &extra, bytes, method == "HEAD");
            }
            None => reply(&mut conn, 404, &[], b"<Error><Code>NoSuchKey</Code></Error>", method == "HEAD"),
        },
        ("DELETE", false) => {
            objects.remove(&key);
            reply(&mut conn, 204, &[], b"", false);
        }
        _ => reply(&mut conn, 400, &[], b"<Error><Code>InvalidRequest</Code></Error>", false),
    }
}

/// A plain GET of `url` (an `http://127.0.0.1` address): status, headers, body.
fn fetch(url: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let rest = url.strip_prefix("http://").unwrap();
    let (authority, target) = rest.split_at(rest.find('/').unwrap());
    let mut conn = TcpStream::connect(authority).unwrap();
    write!(conn, "GET {target} HTTP/1.1\r\nhost: {authority}\r\nconnection: close\r\n\r\n").unwrap();
    let mut all = Vec::new();
    conn.read_to_end(&mut all).unwrap();
    let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(all[..at].to_vec()).unwrap();
    let mut lines = head.lines();
    let status = lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    (status, headers, all[at + 4..].to_vec())
}

fn upload(bytes: &[u8]) -> Upload {
    Upload::from_bytes("f", "a.bin", "application/octet-stream", bytes.to_vec())
}

#[test]
fn a_bucket_keeps_reads_lists_and_removes_bytes_by_their_hash() {
    let fake = Fake::start();
    let bucket = S3::new(fake.config("app/", "")).unwrap();
    let small = upload(b"hello, bucket");
    // Larger than any buffer on the way: written and read piece by piece.
    let large: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    let large = upload(&large);
    bucket.put(&small.sha256, &small).unwrap();
    bucket.put(&small.sha256, &small).unwrap();
    bucket.put(&large.sha256, &large).unwrap();
    assert_eq!(bucket.get(&small.sha256).unwrap(), b"hello, bucket");
    let (mut reader, len) = bucket.open(&large.sha256).unwrap();
    assert_eq!(len, 3_000_000);
    let mut back = Vec::new();
    reader.read_to_end(&mut back).unwrap();
    assert!(back == *large.head(usize::MAX).unwrap(), "the large file came back whole");
    assert_eq!(bucket.head(&small.sha256).unwrap(), Some(13));
    assert!(fake.objects.lock().unwrap().contains_key(&format!("app/{}", small.sha256)), "under the prefix");

    // A listing follows its continuation, and sees only what this store could have put.
    let third = upload(b"third");
    bucket.put(&third.sha256, &third).unwrap();
    fake.objects.lock().unwrap().insert("app/not-a-hash".to_string(), (Vec::new(), 0));
    fake.objects.lock().unwrap().insert(format!("other/{}", small.sha256), (Vec::new(), 0));
    let mut listed: Vec<String> = bucket
        .list()
        .unwrap()
        .into_iter()
        .map(|(h, age)| {
            assert!(age < Duration::from_secs(60), "{age:?}");
            h
        })
        .collect();
    listed.sort();
    let mut want = vec![small.sha256.clone(), large.sha256.clone(), third.sha256.clone()];
    want.sort();
    assert_eq!(listed, want);

    // Put a moment ago: it stays. Unnamed for two hours: it goes.
    assert!(!bucket.remove_older(&small.sha256, Duration::from_secs(3600)).unwrap());
    fake.age(&format!("app/{}", small.sha256), 2 * 3600 * 1000);
    assert!(bucket.list().unwrap().iter().any(|(h, age)| *h == small.sha256 && *age >= Duration::from_secs(7200)));
    assert!(bucket.remove_older(&small.sha256, Duration::from_secs(3600)).unwrap());
    let gone = bucket.get(&small.sha256).unwrap_err();
    assert_eq!(gone.kind(), std::io::ErrorKind::NotFound, "{gone}");
    assert_eq!(bucket.head(&small.sha256).unwrap(), None);

    // Nothing but a hash is ever made into a key.
    for no in ["../../etc/passwd", "", "ABCDEF", &"g".repeat(64)] {
        assert!(bucket.get(no).is_err() && bucket.put(no, &small).is_err() && bucket.remove_older(no, Duration::ZERO).is_err(), "{no:?}");
    }
    // Bytes that are not those of the hash are not put.
    assert!(bucket.put(&large.sha256, &small).is_err());

    // A bucket that refuses the signature: a failure that says what was answered.
    let mut wrong = fake.config("app/", "");
    wrong.secret_access_key = "not the secret".to_string();
    let err = S3::new(wrong).unwrap().put(&third.sha256, &third).unwrap_err().to_string();
    assert!(err.contains("403") && err.contains("SignatureDoesNotMatch"), "{err}");
}

#[test]
fn a_presigned_get_reads_one_object_with_the_headers_it_was_signed_with() {
    let fake = Fake::start();
    let bucket = S3::new(fake.config("", "")).unwrap();
    let file = upload(b"%PDF-1.7 a document");
    bucket.put(&file.sha256, &file).unwrap();
    let url = bucket.presign_get(&file.sha256, 120, &[("content-type", "application/pdf"), ("content-disposition", "inline; filename=\"a.pdf\"")]).unwrap();
    assert!(url.starts_with(&format!("http://127.0.0.1:{}/media/{}?", fake.port, file.sha256)), "{url}");
    assert!(url.contains("X-Amz-Expires=120") && url.contains("X-Amz-SignedHeaders=host"), "{url}");
    let (status, headers, body) = fetch(&url);
    assert_eq!((status, body.as_slice()), (200, b"%PDF-1.7 a document".as_slice()));
    assert!(headers.contains(&("content-type".to_string(), "application/pdf".to_string())), "{headers:?}");
    // Another file, another header, or a signature run out: refused.
    assert_eq!(fetch(&url.replace("X-Amz-Expires=120", "X-Amz-Expires=121")).0, 403);
    assert_eq!(fetch(&url.replace("application%2Fpdf", "text%2Fhtml")).0, 403);
    let old = bucket.presign_get_at(&file.sha256, 60, &[], kumi_rt::run::now_ms() - 120_000).unwrap();
    assert_eq!(fetch(&old).0, 403);
}

#[test]
fn settings_that_describe_no_bucket_are_refused_before_anything_is_asked() {
    let fake = Fake::start();
    let good = fake.config("", "");
    for (what, change) in [
        ("endpoint", Box::new(|c: &mut Config| c.endpoint = "s3.amazonaws.com".to_string()) as Box<dyn Fn(&mut Config)>),
        ("endpoint with a path", Box::new(|c: &mut Config| c.endpoint = "https://s3.amazonaws.com/media".to_string())),
        ("bucket", Box::new(|c: &mut Config| c.bucket = "a/b".to_string())),
        ("prefix", Box::new(|c: &mut Config| c.prefix = "/files".to_string())),
        ("region", Box::new(|c: &mut Config| c.region = "eu west".to_string())),
        ("public base", Box::new(|c: &mut Config| c.public_base = "cdn.example.com".to_string())),
    ] {
        let mut c = good.clone();
        change(&mut c);
        assert!(S3::new(c).is_err(), "{what}");
    }
}

/// The whole way: a call keeps a file into the bucket, its row is written, and the server's
/// addresses for it lead to a presigned GET and to the public base.
#[test]
fn a_kept_files_addresses_lead_to_the_bucket() {
    let fake = Fake::start();
    let bucket = S3::new(fake.config("kept/", "https://cdn.example.com/media")).unwrap();
    files::configure(Box::new(bucket), "a secret for this test");
    let mut c = Sqlite::memory();
    c.batch(&kumi_rt::sysschema::system_schema(Dialect::Sqlite)).unwrap();
    let mut call = Files::with_ids(7, "media/add", true);
    let id = call.keep(&files::File::test("photo.png", "image/png", b"\x89PNG\r\n\x1a\nnot really")).unwrap();
    let page = call.keep(&files::File::test("page.html", "text/html", b"<script>alert(1)</script>")).unwrap();
    files::flush(&mut c, 1_000, &call.kept, &call.forgotten).unwrap();
    assert_eq!(fake.objects.lock().unwrap().len(), 2, "the bytes are in the bucket");

    let pool: RefCell<Option<Box<dyn Conn>>> = RefCell::new(Some(Box::new(c)));
    let serve = |address: &str| {
        let mut take = || pool.borrow_mut().take();
        let mut give = |conn: Box<dyn Conn>| *pool.borrow_mut() = Some(conn);
        files::serve(&mut take, &mut give, &Req::test("GET", address, ""))
    };
    let location = |served: &files::Served| served.resp.headers.iter().find(|(k, _)| k == "location").map(|(_, v)| v.clone()).unwrap();

    // A signed address without `Origin` (e.g. `<img>`, `<a>`): a redirect to a presigned GET,
    // under the type and name it is served with from the server itself, with `Vary: Origin`.
    let served = serve(&call.url(id));
    assert_eq!(served.resp.status, 302);
    assert!(served.file.is_none(), "the bytes do not pass through the server");
    assert!(served.resp.headers.iter().any(|(k, v)| k == "vary" && v == "Origin"), "{:?}", served.resp.headers);
    let (status, headers, body) = fetch(&location(&served));
    assert_eq!((status, body.as_slice()), (200, b"\x89PNG\r\n\x1a\nnot really".as_slice()));
    assert!(headers.contains(&("content-type".to_string(), "image/png".to_string())), "{headers:?}");
    assert!(headers.iter().any(|(k, v)| k == "content-disposition" && v.starts_with("inline; filename=\"photo.png\"")), "{headers:?}");

    // A cross-origin CORS fetch (`Origin` header present, no `Range`, size <= 16 MiB) streams
    // directly with 200 OK instead of 302 so browsers never downgrade `Origin` to `Origin: null`.
    let mut cors_req = Req::test("GET", &call.url(id), "");
    cors_req.headers.push(("origin".to_string(), "https://app.example.com".to_string()));
    let cors_served = {
        let mut take = || pool.borrow_mut().take();
        let mut give = |conn: Box<dyn Conn>| *pool.borrow_mut() = Some(conn);
        files::serve(&mut take, &mut give, &cors_req)
    };
    assert_eq!(cors_served.resp.status, 200);
    assert_eq!(cors_served.resp.ctype, "image/png");
    assert!(cors_served.resp.headers.iter().any(|(k, v)| k == "vary" && v == "Origin"), "{:?}", cors_served.resp.headers);
    let mut streamed = Vec::new();
    cors_served.file.expect("proxied file stream").bytes.read_to_end(&mut streamed).unwrap();
    assert_eq!(streamed, b"\x89PNG\r\n\x1a\nnot really");

    // A CORS fetch with a `Range` header still redirects to S3 so byte-range requests work natively.
    let mut range_req = Req::test("GET", &call.url(id), "");
    range_req.headers.push(("origin".to_string(), "https://app.example.com".to_string()));
    range_req.headers.push(("range".to_string(), "bytes=0-3".to_string()));
    let range_served = {
        let mut take = || pool.borrow_mut().take();
        let mut give = |conn: Box<dyn Conn>| *pool.borrow_mut() = Some(conn);
        files::serve(&mut take, &mut give, &range_req)
    };
    assert_eq!(range_served.resp.status, 302);
    assert!(range_served.file.is_none());

    // `KUMI_FILES_PROXY=0` disables auto-proxying; `KUMI_FILES_PROXY=1` forces direct streaming.
    // SAFETY: single-threaded check inside this test; restored immediately after.
    unsafe { std::env::set_var("KUMI_FILES_PROXY", "0") };
    let no_proxy = {
        let mut take = || pool.borrow_mut().take();
        let mut give = |conn: Box<dyn Conn>| *pool.borrow_mut() = Some(conn);
        files::serve(&mut take, &mut give, &cors_req)
    };
    assert_eq!(no_proxy.resp.status, 302);
    unsafe { std::env::set_var("KUMI_FILES_PROXY", "1") };
    let forced_proxy = serve(&call.url(id));
    assert_eq!(forced_proxy.resp.status, 200);
    assert!(forced_proxy.file.is_some());
    unsafe { std::env::remove_var("KUMI_FILES_PROXY") };

    // A page is still a download, never something that runs.
    let (_, headers, _) = fetch(&location(&serve(&files::url(page))));
    assert!(headers.contains(&("content-type".to_string(), "application/octet-stream".to_string())), "{headers:?}");
    assert!(headers.iter().any(|(k, v)| k == "content-disposition" && v.starts_with("attachment;")), "{headers:?}");

    // The lasting address: to the public base, cached.
    let public = serve(&call.public_url(id));
    assert_eq!(public.resp.status, 302);
    let sha = kumi_rt::sha::hex(&kumi_rt::sha::sha256(b"\x89PNG\r\n\x1a\nnot really"));
    assert_eq!(location(&public), format!("https://cdn.example.com/media/kept/{sha}"));
    assert!(public.resp.headers.iter().any(|(k, v)| k == "cache-control" && v.starts_with("public")));

    // Addresses not signed by this server, or for no file: as before.
    assert_eq!(serve(&format!("/_kumi/files/{id}?p=0000")).resp.status, 403);
    assert_eq!(serve(&files::url(12345)).resp.status, 404);
    assert_eq!(serve(&format!("/_kumi/files/{id}")).resp.status, 404);

    // The sweep removes from the bucket what no row names, once it is old.
    let mut c = pool.borrow_mut().take().unwrap();
    c.exec(&format!("DELETE FROM {} WHERE id = ?1", files::TABLE), &[Val::Int(page)]).unwrap();
    assert_eq!(files::sweep(c.as_mut(), Duration::from_secs(3600)).unwrap(), 0, "too young");
    let page_key = fake.objects.lock().unwrap().keys().find(|k| !k.ends_with(&sha)).cloned().unwrap();
    fake.age(&page_key, 2 * 3600 * 1000);
    assert_eq!(files::sweep(c.as_mut(), Duration::from_secs(3600)).unwrap(), 1);
    assert_eq!(fake.objects.lock().unwrap().keys().cloned().collect::<Vec<_>>(), [format!("kept/{sha}")]);
}

// ---------------------------------------------------------------- a bucket that answers anything

/// Fuzz target: what the store reads from a bucket (a status line, headers, a body with a
/// length or in chunks, a listing's XML) may be anything an endpoint sends. The store comes
/// back from every call without a panic, holds no more than its bounds, and reports bytes
/// only for an answer that was a success.
#[test]
fn fuzz_a_bucket_that_answers_anything() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer: Arc<Mutex<Vec<u8>>> = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let (a, s) = (answer.clone(), stop.clone());
    let thread = std::thread::spawn(move || {
        for conn in listener.incoming() {
            if s.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut conn) = conn else { continue };
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim_end().is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let _ = std::io::copy(&mut (&mut reader).take(len as u64), &mut std::io::sink());
            let bytes = a.lock().unwrap().clone();
            let _ = conn.write_all(&bytes);
        }
    });
    let mut config = Config {
        endpoint: format!("http://127.0.0.1:{port}"),
        bucket: "media".to_string(),
        region: "auto".to_string(),
        access_key_id: KEY_ID.to_string(),
        secret_access_key: SECRET.to_string(),
        prefix: "p/".to_string(),
        public_base: String::new(),
    };
    let bucket = S3::new(config.clone()).unwrap();
    config.prefix.clear();
    let bare = S3::new(config).unwrap();
    let file = upload(b"some bytes");
    let hash = file.sha256.clone();
    let listing = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: 999\r\n\r\n<ListBucketResult><Contents><Key>p/{hash}</Key><LastModified>2026-12-09T10:00:00.000Z</LastModified></Contents><IsTruncated>true</IsTruncated><NextContinuationToken>a&amp;b</NextContinuationToken></ListBucketResult>"
    );
    let object = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nETag: x\r\n\r\nsome bytes".to_string();
    let chunked = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n4\r\nsome\r\n6;x=y\r\n bytes\r\n0\r\n\r\n".to_string();
    let refused = "HTTP/1.1 403 Forbidden\r\ncontent-length: 60\r\n\r\n<Error><Code>AccessDenied</Code><Message>no</Message></Error>".to_string();
    let empty = "HTTP/1.1 204 No Content\r\n\r\n".to_string();
    let bases = [listing.as_str(), object.as_str(), chunked.as_str(), refused.as_str(), empty.as_str()];
    fuzzkit::run("s3 answers", 400, |rng| {
        let mut bytes = if fuzzkit::one_in(rng, 8) { fuzzkit::noise(rng, 600) } else { fuzzkit::pick(rng, &bases).as_bytes().to_vec() };
        for _ in 0..fuzzkit::below(rng, 4) {
            fuzzkit::mutate(rng, &mut bytes);
        }
        fuzzkit::input(&bytes);
        // What the store reads as the status: the second word of the first line.
        let first = bytes.split(|b| *b == b'\n').next().unwrap_or(&[]);
        let success = String::from_utf8_lossy(first).split_whitespace().nth(1) == Some("200");
        *answer.lock().unwrap() = bytes;
        let store = if fuzzkit::one_in(rng, 2) { &bucket } else { &bare };
        if let Ok(got) = store.get(&hash) {
            assert!(success, "bytes from an answer that was no success");
            assert!(got.len() <= 64 << 20);
        }
        if let Ok((reader, len)) = store.open(&hash) {
            let mut back = Vec::new();
            if reader.take(1 << 20).read_to_end(&mut back).is_ok() {
                assert!(back.len() as u64 == len || back.len() == 1 << 20, "{} of {len}", back.len());
            }
        }
        if let Ok(listed) = store.list() {
            assert!(listed.iter().all(|(h, _)| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())), "{listed:?}");
        }
        let _ = store.head(&hash);
        let _ = store.remove_older(&hash, Duration::ZERO);
        let _ = store.put(&hash, &file);
    });
    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(("127.0.0.1", port));
    let _ = thread.join();
}
