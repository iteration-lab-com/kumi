//! Signed webhooks on the wire (third review, 2026-12-05): what the server does with the
//! requests a sender, a proxy in between or someone without the secret can actually put on a
//! connection. `webhook.rs` holds every way of being wrongly signed; this holds the framing
//! and the header: a body sent in chunks, a body said to be compressed, the signature header
//! twice, many signatures in one header, a header too long to be one, a body too large to
//! be read, and what a refusal says.
//!
//!   cargo test -p kumi --test review3_webhooks -- --nocapture
use crate::capkit;
use capkit::*;
use kumi_rt::webhook::{Encoding, Scheme, Webhook, sign};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const SPEC: &str = r#"kind = "action"
route = "POST /hooks/stripe"
actor = "public"
doc = "Take an event from another server."

[webhook]
secret = "STRIPE_WEBHOOK_SECRET"
scheme = "stripe"

[input]
id = { type = "text", min = 1, max = 100 }

[output]
stored = "bool"

[effects]
write = ["events"]

[query.store]
sql = "INSERT INTO events (event_id) VALUES (:event)"
args = { event = "text" }
returns = "id"

[[example]]
name = "stores a signed event"
payload = '{"id": "evt_1"}'
ok = { stored = true }

[[example]]
name = "a request with a wrong signature never reaches the script"
payload = '{"id": "evt_2"}'
signed = false
err = "unauthorized"
"#;

const HOOK: Webhook = Webhook {
    script: "hooks/stripe",
    secret: "STRIPE_WEBHOOK_SECRET",
    scheme: Scheme::Stripe,
    header: "stripe-signature",
    encoding: Encoding::Hex,
    prefix: "",
    timestamp: None,
    tolerance: 300,
};
const SECRET: &str = "whsec_review3_5e1f";

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A request written byte for byte, and the status and whole answer that came back.
fn raw(addr: &str, request: &[u8]) -> (u16, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    // The server may answer and close before all of a refused request is written.
    let _ = c.write_all(request);
    let mut answer = Vec::new();
    let _ = c.read_to_end(&mut answer);
    let text = String::from_utf8_lossy(&answer).into_owned();
    (text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0), text)
}

fn head(addr: &str, lines: &[String]) -> String {
    format!(
        "POST /hooks/stripe HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\ncontent-type: application/json\r\n{}\r\n",
        lines.iter().map(|l| format!("{l}\r\n")).collect::<String>()
    )
}

/// The value of the signature header for `body`, signed now.
fn signature(body: &[u8]) -> String {
    sign(&HOOK, SECRET, body, now_ms()).remove(0).1
}

#[test]
fn what_is_signed_is_the_body_as_it_is_whatever_carries_it() {
    let dir = app(
        "r3-hooks",
        &[
            ("schema.sql", "CREATE TABLE events (id INTEGER PRIMARY KEY, event_id TEXT NOT NULL UNIQUE);\n"),
            ("scripts/hooks/stripe/spec.toml", SPEC),
            (
                "scripts/hooks/stripe/body.rs",
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.store(&input.id)?;\n    Ok(Output { stored: true })\n}\n",
            ),
        ],
    );
    let server = serve(&dir, "r3-hooks", &[("STRIPE_WEBHOOK_SECRET", SECRET), ("KUMI_MAX_BODY", "65536")]);
    let addr = server.addr.clone();
    let stored = |id: &str| server.sql_int(&format!("SELECT COUNT(*) FROM events WHERE event_id = '{id}'"));
    let event = |id: &str| format!("{{\"id\": \"{id}\", \"type\": \"invoice.paid\"}}");
    let with_length = |lines: &[String], body: &[u8]| {
        let mut all = lines.to_vec();
        all.push(format!("content-length: {}", body.len()));
        [head(&addr, &all).as_bytes(), body].concat()
    };

    // In chunks: the signature is over the body, not over how it travelled.
    let body = event("evt_chunked");
    let (a, b) = body.split_at(11);
    let chunked = format!("{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", a.len(), b.len());
    let request =
        [head(&addr, &[format!("stripe-signature: {}", signature(body.as_bytes())), "transfer-encoding: chunked".into()]).as_bytes(), chunked.as_bytes()]
            .concat();
    let (status, text) = raw(&addr, &request);
    assert!(status == 200 && stored("evt_chunked") == 1, "{text}");
    // In chunks, with one byte of the body another: refused, and nothing stored.
    let other = event("evt_chunkeD");
    let (a, b) = other.split_at(11);
    let chunked = format!("{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", a.len(), b.len());
    let request =
        [head(&addr, &[format!("stripe-signature: {}", signature(body.as_bytes())), "transfer-encoding: chunked".into()]).as_bytes(), chunked.as_bytes()]
            .concat();
    let (status, text) = raw(&addr, &request);
    assert!(status == 401 && text.contains("does not match the request's body") && stored("evt_chunkeD") == 0, "{text}");

    // Said to be compressed: the server unpacks nothing. A signature over bytes that are not
    // JSON passes the check and is then no input (400); the script does not run on them.
    let packed = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\x03not json at all";
    let (status, text) = raw(&addr, &with_length(&[format!("stripe-signature: {}", signature(packed)), "content-encoding: gzip".into()], packed));
    assert!(status == 400 && text.contains("bad_request"), "{text}");
    // The header alone changes nothing about a body that is JSON and rightly signed.
    let body = event("evt_said_gzip");
    let (status, text) =
        raw(&addr, &with_length(&[format!("stripe-signature: {}", signature(body.as_bytes())), "content-encoding: gzip".into()], body.as_bytes()));
    assert!(status == 200 && stored("evt_said_gzip") == 1, "{text}");

    // The signature header twice: the first one counts. A forger gains nothing from adding a
    // second header, and a right one after a wrong one is not looked for.
    let body = event("evt_twice");
    let right = signature(body.as_bytes());
    let wrong = sign(&HOOK, "not the secret", body.as_bytes(), now_ms()).remove(0).1;
    let (status, text) = raw(&addr, &with_length(&[format!("stripe-signature: {wrong}"), format!("stripe-signature: {right}")], body.as_bytes()));
    assert!(status == 401 && stored("evt_twice") == 0, "{text}");
    // Two headers folded into one by a proxy (joined with a comma) name the time twice: not read.
    let (status, text) = raw(&addr, &with_length(&[format!("stripe-signature: {wrong}, {right}")], body.as_bytes()));
    assert!(status == 401 && text.contains("cannot be read") && stored("evt_twice") == 0, "{text}");

    // Several signatures in one header (a secret being rolled): one right one is enough,
    // in upper case and with spaces around the parts too. Past the eighth none is tried.
    let (time, sig) = right.split_once(",v1=").unwrap();
    let zeros = "0".repeat(64);
    let rolled = format!("{time},v1={zeros},v0=whatever, v1={} ", sig.to_uppercase());
    let (status, text) = raw(&addr, &with_length(&[format!("Stripe-Signature:   {rolled}")], body.as_bytes()));
    assert!(status == 200 && stored("evt_twice") == 1, "{text}");
    let body = event("evt_ninth");
    let right = signature(body.as_bytes());
    let (time, sig) = right.split_once(",v1=").unwrap();
    let ninth = format!("{time}{},v1={sig}", format!(",v1={zeros}").repeat(8));
    let (status, text) = raw(&addr, &with_length(&[format!("stripe-signature: {ninth}")], body.as_bytes()));
    assert!(status == 401 && stored("evt_ninth") == 0, "{text}");

    // A header too long to be a header, and a body too large to be read: refused by the
    // connection, before anything is hashed, and the server goes on.
    let long = format!("stripe-signature: {time}{}", format!(",v1={zeros}").repeat(4000));
    let (status, text) = raw(&addr, &with_length(&[long], body.as_bytes()));
    assert!((400..500).contains(&status) && status != 401 && stored("evt_ninth") == 0, "{status}: {}", &text[..text.len().min(300)]);
    let large = format!("{{\"id\": \"evt_large\", \"pad\": \"{}\"}}", "x".repeat(70_000));
    let (status, text) = raw(&addr, &with_length(&[format!("stripe-signature: {}", signature(large.as_bytes()))], large.as_bytes()));
    assert!(status == 413 && stored("evt_large") == 0, "{status}: {}", &text[..text.len().min(300)]);

    // What a refusal says: that it is one, and which of five kinds. Nothing of the secret,
    // and nothing of what the right signature would have been.
    let body = event("evt_refused");
    let expected = signature(body.as_bytes());
    let expected_sig = expected.split_once(",v1=").unwrap().1;
    let (status, text) = raw(&addr, &with_length(&[format!("stripe-signature: {time},v1={zeros}")], body.as_bytes()));
    assert!(status == 401 && text.contains("\"error\":\"unauthorized\""), "{text}");
    assert!(!text.contains(SECRET) && !text.contains(expected_sig) && !text.contains(&expected_sig[..16]), "{text}");
    let answer_body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    assert!(answer_body.len() < 300, "{answer_body}");
    drop(server);

    // A secret with a space or a line end around it (as an env file or a shell leaves one):
    // the server does not start, and says so. Started, it would refuse every request as
    // wrongly signed, and nobody would know why.
    let built = std::process::Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(&dir).output().unwrap();
    let binary = String::from_utf8_lossy(&built.stdout).lines().last().unwrap().to_string();
    for secret in [format!("{SECRET} "), format!(" {SECRET}"), format!("{SECRET}\t")] {
        let out = std::process::Command::new(&binary)
            .env("KUMI_DEV", "1")
            .env("KUMI_ADDR", "127.0.0.1:0")
            .env("KUMI_DB", dir.join("refused.db"))
            .env("STRIPE_WEBHOOK_SECRET", &secret)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            !out.status.success() && said.contains("set STRIPE_WEBHOOK_SECRET") && said.contains("without a space at its beginning or end"),
            "{secret:?}: {said}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
