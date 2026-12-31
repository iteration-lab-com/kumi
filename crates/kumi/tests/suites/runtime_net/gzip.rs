//! gzip for answers (`KUMI_GZIP=1`), against the example app as a built binary. What the
//! encoder writes is checked against the system's `gunzip` here and, on many more inputs,
//! in `kumi-rt/src/gzip.rs`.
use crate::capkit;
use capkit::*;
use std::io::Write;

const GZIP: (&str, &str) = ("accept-encoding", "gzip, deflate, br");
const HTML: (&str, &str) = ("accept", "text/html");

/// What the system's `gunzip` makes of `z`; `None` when there is none.
fn gunzip(z: &[u8]) -> Option<Vec<u8>> {
    let mut child = std::process::Command::new("gunzip")
        .arg("-c")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = z.to_vec();
    let feed = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = child.wait_with_output().ok()?;
    let _ = feed.join();
    assert!(out.status.success(), "gunzip refused the answer: {}", String::from_utf8_lossy(&out.stderr));
    Some(out.stdout)
}

#[test]
fn without_the_setting_public_static_is_compressed_and_authenticated_pages_are_not() {
    let off = serve_example("gzip-off", &[("KUMI_GZIP", "0")]);
    for path in ["/static/app.css", "/"] {
        let r = off.request("GET", path, &[ADA, HTML, GZIP], "");
        assert!(r.status == 200 && r.header("content-encoding").is_none() && r.header("vary").is_none(), "{path}: {}", r.head);
    }
    // Default (KUMI_GZIP unset): public static files compress; authenticated pages stay uncompressed (BREACH).
    let def = serve_example("gzip-default", &[]);
    let css = def.request("GET", "/static/app.css", &[ADA, HTML, GZIP], "");
    assert!(css.status == 200 && css.header("content-encoding") == Some("gzip"), "{}", css.head);
    let page = def.request("GET", "/", &[ADA, HTML, GZIP], "");
    assert!(page.status == 200 && page.header("content-encoding").is_none(), "{}", page.head);
}

#[test]
fn with_the_setting_text_answers_are_compressed_for_whoever_takes_gzip() {
    if gunzip(&kumi_rt::gzip::gzip(b"probe")).is_none() {
        println!("skipped: gunzip not found, so compressed answers were NOT checked");
        return;
    }
    let s = serve_example("gzip-on", &[("KUMI_GZIP", "1"), ("KUMI_ETAG", "1")]);
    let css = std::fs::read(repo().join("examples/invoicing/static/app.css")).unwrap();
    assert!(css.len() >= kumi_rt::gzip::MIN);

    // A static file: compressed for a request that takes gzip, as it is for one that does not.
    let plain = s.request("GET", "/static/app.css", &[], "");
    assert!(plain.status == 200 && plain.bytes == css && plain.header("content-encoding").is_none(), "{}", plain.head);
    assert_eq!(plain.header("vary"), Some("accept-encoding"));
    let z = s.request("GET", "/static/app.css", &[GZIP], "");
    assert!(z.status == 200 && z.header("content-encoding") == Some("gzip") && z.header("vary") == Some("accept-encoding"), "{}", z.head);
    assert_eq!(z.header("content-length").and_then(|n| n.parse::<usize>().ok()), Some(z.bytes.len()));
    assert!(z.bytes.len() < css.len() * 2 / 3, "{} of {}", z.bytes.len(), css.len());
    assert_eq!(gunzip(&z.bytes).unwrap(), css);
    // The second time it is the kept copy: the same bytes.
    assert_eq!(s.request("GET", "/static/app.css", &[GZIP], "").bytes, z.bytes);
    // The compressed answer has a tag of its own, and both tags get their 304.
    let (tag, ztag) = (plain.header("etag").unwrap().to_string(), z.header("etag").unwrap().to_string());
    assert!(ztag != tag && ztag == format!("{}-gzip\"", tag.trim_end_matches('"')), "{tag} {ztag}");
    for given in [&tag, &ztag] {
        let again = s.request("GET", "/static/app.css", &[GZIP, ("if-none-match", given)], "");
        assert!(again.status == 304 && again.bytes.is_empty() && again.header("content-encoding").is_none(), "{}", again.head);
    }
    // A request that refuses gzip, or takes only something else, gets the file as it is.
    for refuse in ["gzip;q=0", "br, deflate", "identity"] {
        let r = s.request("GET", "/static/app.css", &[("accept-encoding", refuse)], "");
        assert!(r.header("content-encoding").is_none() && r.bytes == css, "{refuse}: {}", r.head);
    }

    // A page and its JSON: compressed when they are long enough, and the same bytes after gunzip.
    for accept in [HTML, ("accept", "application/json")] {
        let plain = s.request("GET", "/", &[ADA, accept], "");
        let z = s.request("GET", "/", &[ADA, accept, GZIP], "");
        assert!(plain.status == 200 && z.status == 200, "{} {}", plain.head, z.head);
        if plain.bytes.len() >= kumi_rt::gzip::MIN {
            assert!(z.header("content-encoding") == Some("gzip") && z.header("vary") == Some("accept, accept-encoding"), "{}", z.head);
            assert_eq!(gunzip(&z.bytes).unwrap(), plain.bytes);
            assert!(z.bytes.len() < plain.bytes.len());
            // With tags on, the page's 304 works from the compressed answer's tag.
            let ztag = z.header("etag").unwrap();
            assert!(ztag.ends_with("-gzip\""), "{ztag}");
            assert_eq!(s.request("GET", "/", &[ADA, accept, GZIP, ("if-none-match", ztag)], "").status, 304);
        } else {
            assert!(z.header("content-encoding").is_none() && z.bytes == plain.bytes, "{}", z.head);
        }
    }
    // HEAD says what GET would send, without sending it.
    let head = s.request("HEAD", "/static/app.css", &[GZIP], "");
    assert!(head.bytes.is_empty() && head.header("content-encoding") == Some("gzip"), "{}", head.head);
    assert_eq!(head.header("content-length").and_then(|n| n.parse::<usize>().ok()), Some(z.bytes.len()));
    // A short answer is sent as it is, and says nothing about encodings.
    let short = s.request("POST", "/logout", &[JSON, GZIP], "{}");
    assert!(short.status == 200 && short.header("content-encoding").is_none() && short.header("vary").is_none(), "{} {}", short.head, short.body);
    // A live page's stream is never compressed: its first bytes are the stream's own.
    use std::io::Read;
    let mut c = std::net::TcpStream::connect(&s.addr).unwrap();
    c.write_all(
        format!("GET /invoices/1 HTTP/1.1\r\nhost: {}\r\nx-kumi-actor: 1:user\r\naccept: text/event-stream\r\naccept-encoding: gzip\r\n\r\n", s.addr)
            .as_bytes(),
    )
    .unwrap();
    c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let mut got = Vec::new();
    let mut buf = [0u8; 2048];
    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = c.read(&mut buf).unwrap();
        assert!(n > 0, "the stream ended before its head");
        got.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&got).to_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("content-type: text/event-stream") && !head.contains("content-encoding"), "{head}");
}
