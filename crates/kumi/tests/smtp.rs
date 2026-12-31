//! Mail by SMTP, end to end: an app is built, started with `KUMI_MAIL=smtp`, and a small
//! SMTP server in this test takes what it sends. How a message is written is unit-tested in
//! the runtime (`kumi-rt/src/smtp.rs`).
use crate::background;
use background::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// What the server in this test was told in one session: sender, recipients, the message.
#[derive(Debug)]
struct Taken {
    from: String,
    to: Vec<String>,
    data: String,
}

/// An SMTP server that accepts every message. `refuse` makes it answer the first `refuse`
/// messages with `451` instead.
fn sink(refuse: usize) -> (u16, Receiver<Taken>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut refused = 0;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut taken = Taken { from: String::new(), to: Vec::new(), data: String::new() };
            let _ = stream.write_all(b"220 sink ready\r\n");
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let command = line.trim_end().to_string();
                let upper = command.to_ascii_uppercase();
                let answer: &[u8] = if upper.starts_with("EHLO") {
                    b"250-sink\r\n250 SIZE 1000000\r\n"
                } else if let Some(rest) = upper.strip_prefix("MAIL FROM:") {
                    taken.from = command[command.len() - rest.len()..].to_string();
                    b"250 ok\r\n"
                } else if let Some(rest) = upper.strip_prefix("RCPT TO:") {
                    taken.to.push(command[command.len() - rest.len()..].to_string());
                    b"250 ok\r\n"
                } else if upper == "DATA" {
                    let _ = stream.write_all(b"354 go on\r\n");
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == ".\r\n" {
                            break;
                        }
                        taken.data.push_str(&line);
                    }
                    if refused < refuse {
                        refused += 1;
                        b"451 try again later\r\n"
                    } else {
                        let _ = tx.send(std::mem::replace(&mut taken, Taken { from: String::new(), to: Vec::new(), data: String::new() }));
                        b"250 taken\r\n"
                    }
                } else if upper == "QUIT" {
                    let _ = stream.write_all(b"221 bye\r\n");
                    break;
                } else {
                    b"500 what\r\n"
                };
                let _ = stream.write_all(answer);
            }
        }
    });
    (port, rx)
}

/// An app with one script: `POST /hello` queues a mail to the address it is given.
fn app(name: &str) -> AppDir {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-smtp-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let script = dir.join("scripts/mail/hello");
    std::fs::create_dir_all(&script).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"bg\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE greeted (id INTEGER PRIMARY KEY, email TEXT NOT NULL);\n").unwrap();
    std::fs::write(
        script.join("spec.toml"),
        r#"kind = "action"
route = "POST /hello"
actor = "public"

[input]
email = { type = "text", max = 200 }
subject = { type = "text", max = 200 }
text = { type = "text", max = 2000 }

[output]
id = "int"

[effects]
write = ["greeted"]
mail = true

[query.insert]
sql = "INSERT INTO greeted (email) VALUES (:email)"
args = { email = "text" }
returns = "id"

[[example]]
name = "queues a mail"
input = { email = "ada@example.org", subject = "Hello", text = "Hello Ada." }
ok = { id = 1 }
mails = 1
"#,
    )
    .unwrap();
    std::fs::write(
        script.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(&input.email)?;\n    cx.mail.send(&input.email, &input.subject, &input.text);\n    Ok(Output { id })\n}\n",
    )
    .unwrap();
    AppDir(dir)
}

#[test]
fn a_message_reaches_the_smtp_server_once() {
    let app = app("once");
    let binary = build(&app);
    let (port, taken) = sink(0);
    let smtp = format!("127.0.0.1:{port}");
    let mut s = start(&app, &binary, &[("KUMI_MAIL", "smtp"), ("KUMI_SMTP", &smtp), ("KUMI_MAIL_FROM", "hello@example.com")], None);
    let (status, body) =
        request(&s, "POST", "/hello", &[JSON], r#"{"email":"ada@example.org","subject":"Grüße, Ada","text":"Hello Ada.\n.A line that starts with a dot.\n"}"#);
    assert_eq!((status, body.as_str()), (200, r#"{"id":1}"#));
    let m = taken.recv_timeout(Duration::from_secs(10)).expect("the message arrives");
    assert_eq!((m.from.as_str(), m.to.as_slice()), ("<hello@example.com>", &["<ada@example.org>".to_string()][..]));
    let (head, text) = m.data.split_once("\r\n\r\n").expect("headers, an empty line, the text");
    for line in [
        "From: <hello@example.com>",
        "To: <ada@example.org>",
        "Subject: =?UTF-8?B?R3LDvMOfZSwgQWRh?=",
        "Content-Type: text/plain; charset=utf-8",
        "Content-Transfer-Encoding: 7bit",
    ] {
        assert!(head.split("\r\n").any(|l| l == line), "no line {line:?} in\n{head}");
    }
    assert!(head.contains("\r\nDate: ") && head.contains("\r\nMessage-ID: <"), "{head}");
    // The dot at the start of a line is doubled on the wire, which is how the receiver gets one back.
    assert_eq!(text, "Hello Ada.\r\n..A line that starts with a dot.\r\n\r\n");
    // It is marked sent, and it is not sent again.
    let mut c = db(&app);
    eventually("the message is marked sent", 5, || int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NOT NULL AND attempts = 0") == 1);
    assert!(taken.recv_timeout(Duration::from_millis(500)).is_err(), "the message was sent a second time");
    s.stop();
    assert!(s.stderr().lines().all(|l| l.contains("\"level\":\"info\"")), "nothing went wrong, so only info startup lines may be logged:\n{}", s.stderr());
}

#[test]
fn a_message_the_server_refuses_stays_in_the_outbox_with_the_reason() {
    let app = app("refused");
    let binary = build(&app);
    let (port, taken) = sink(1);
    let smtp = format!("127.0.0.1:{port}");
    let mut s = start(&app, &binary, &[("KUMI_MAIL", "smtp"), ("KUMI_SMTP", &smtp), ("KUMI_MAIL_FROM", "hello@example.com")], None);
    assert_eq!(request(&s, "POST", "/hello", &[JSON], r#"{"email":"ada@example.org","subject":"Hello","text":"Hello Ada."}"#).0, 200);
    let mut c = db(&app);
    eventually("the failed delivery is recorded", 10, || {
        int(
            &mut c,
            "SELECT COUNT(*) FROM kumi_outbox WHERE sent_ms IS NULL AND attempts = 1 AND error LIKE 'smtp: after%451 try again later' AND retry_ms IS NOT NULL",
        ) == 1
    });
    assert!(taken.try_recv().is_err(), "a refused message does not count as sent");
    s.stop();
}

#[test]
fn smtp_without_its_settings_does_not_start() {
    let app = app("settings");
    let binary = build(&app);
    let run = |env: &[(&str, &str)]| {
        let out = Command::new(&binary)
            .env("KUMI_DEV", "1")
            .env("KUMI_ADDR", "127.0.0.1:0")
            .env("KUMI_DB", db_path(&app))
            .env("KUMI_MAIL", "smtp")
            .env_remove("KUMI_SMTP")
            .env_remove("KUMI_MAIL_FROM")
            .envs(env.iter().copied())
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let (ok, said) = run(&[]);
    assert!(!ok && said.contains("KUMI_MAIL=smtp needs KUMI_SMTP and KUMI_MAIL_FROM set"), "{said}");
    let (ok, said) = run(&[("KUMI_SMTP", "mailhost.example:25")]);
    assert!(!ok && said.contains("KUMI_MAIL=smtp needs KUMI_MAIL_FROM set"), "{said}");
    let (ok, said) = run(&[("KUMI_SMTP", "mailhost"), ("KUMI_MAIL_FROM", "hello@example.com")]);
    assert!(!ok && said.contains("KUMI_SMTP=mailhost is not `host:port`"), "{said}");
}
