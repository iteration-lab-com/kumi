//! Fuzz target: mail by SMTP (`smtp.rs`), from both sides.
//!
//! What a script hands to `cx.mail.send` may hold anything a caller typed, and it must not
//! change what the SMTP server is told. And the server may be anything that answers at the
//! address in `KUMI_SMTP`: a few lines here play one that is hostile.
//!
//! What must hold:
//!
//! 1. **A message is one message.** For any subject and text, what goes out after `DATA` is
//!    printable ASCII in lines that end in CRLF, none longer than SMTP allows, none a lone
//!    dot, with no carriage return or line feed on its own; its headers are exactly the ones
//!    the client writes, in order; and decoded again, subject and text are what went in.
//! 2. **An address is one address** in printable ASCII, or the message is refused before
//!    anything is sent.
//! 3. **The client always comes back**, within its time, without a panic and without keeping
//!    what a server sends without end: lines that never end, replies of endless lines,
//!    noise, a byte at a time, silence.
//! 4. **"Sent" means the server took it.** The outcome is `Ok` exactly when every reply was
//!    the right kind in its place, the text went out only after the server asked for it, and
//!    what the server received is the message and nothing else.
//!
//! The named tests at the end are the inputs that once broke a property.
mod fuzzkit;

use fuzzkit::{below, noise, one_in, pick};
use kumi_rt::run::Rng;
use kumi_rt::smtp::{self, Letter};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const NOW: i64 = 1_796_322_605_000;

// ---------------------------------------------------------------- reading a message back

fn unbase64(text: &str) -> Vec<u8> {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        acc = acc << 6 | ABC.iter().position(|x| *x == c).unwrap_or_else(|| panic!("{:?} is not base64", c as char)) as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// A message as a reader of it sees it: header lines (continuations joined) and the body's lines.
fn read_back(message: &str) -> (Vec<(String, String)>, Vec<String>) {
    assert!(message.ends_with("\r\n"), "the message does not end with a line break");
    // Every carriage return is half of a CRLF, and so is every line feed.
    let b = message.as_bytes();
    for (i, c) in b.iter().enumerate() {
        match c {
            b'\r' => assert_eq!(b.get(i + 1), Some(&b'\n'), "a carriage return on its own at byte {i}"),
            b'\n' => assert!(i > 0 && b[i - 1] == b'\r', "a line feed on its own at byte {i}"),
            b'\t' | b' '..=b'~' => {}
            other => panic!("the byte {other:#04x} at {i}: not printable ASCII"),
        }
    }
    let lines: Vec<&str> = message[..message.len() - 2].split("\r\n").collect();
    for line in &lines {
        // 998 characters, not counting the dot that is doubled at the start of a line.
        assert!(line.len() <= 998 + usize::from(line.starts_with("..")), "a line of {} characters", line.len());
        assert!(*line != ".", "a line that is a lone dot would end the message");
    }
    let empty = lines.iter().position(|l| l.is_empty()).expect("an empty line ends the headers");
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in &lines[..empty] {
        match line.strip_prefix(' ') {
            Some(more) => headers.last_mut().expect("a continuation line follows a header").1.push_str(more),
            None => {
                let (name, value) = line.split_once(": ").unwrap_or_else(|| panic!("{line:?} is not a header"));
                headers.push((name.to_string(), value.to_string()));
            }
        }
    }
    (headers, lines[empty + 1..].iter().map(|l| l.to_string()).collect())
}

/// Everything that must be true of the message made from a letter.
fn check_message(letter: &Letter, id: u64) -> String {
    let message = smtp::message(letter, NOW, id);
    let (headers, body) = read_back(&message);
    let names: Vec<&str> = headers.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        ["From", "To", "Subject", "Date", "Message-ID", "MIME-Version", "Content-Type", "Content-Transfer-Encoding"],
        "the headers are not the client's own"
    );
    assert_eq!(headers[0].1, format!("<{}>", letter.from));
    assert_eq!(headers[1].1, format!("<{}>", letter.to));
    // The subject, read back, is the subject with its line breaks and tabs as spaces.
    let want: String = letter.subject.chars().map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c }).collect();
    let got = &headers[2].1;
    if got.starts_with("=?UTF-8?B?") && got != &want {
        let decoded: Vec<u8> = got.split("?==?UTF-8?B?").flat_map(|w| unbase64(w.trim_start_matches("=?UTF-8?B?").trim_end_matches("?="))).collect();
        assert_eq!(String::from_utf8(decoded).as_deref(), Ok(want.as_str()), "the subject does not read back");
    } else {
        assert_eq!(got, &want, "the subject does not read back");
    }
    // The text, read back, is the text with every kind of line break as one line break.
    let text = letter.text.replace("\r\n", "\n").replace('\r', "\n");
    match headers[7].1.as_str() {
        "7bit" => {
            let lines: Vec<&str> = body.iter().map(|l| l.strip_prefix('.').unwrap_or(l)).collect();
            assert_eq!(lines.join("\n"), text, "the text does not read back");
        }
        "base64" => {
            assert!(body.iter().all(|l| l.len() <= 76));
            assert_eq!(String::from_utf8(unbase64(&body.concat())).as_deref(), Ok(text.replace('\n', "\r\n").as_str()), "the text does not read back");
        }
        other => panic!("an unknown transfer encoding: {other}"),
    }
    message
}

#[rustfmt::skip]
const PIECES: &[&str] = &[
    "Hello", " ", "Ada", ".", "..", "\n", "\r\n", "\r", "\n.\n", "\r\n.\r\n", "\r.\r", "\n.\r", "\r\n.", ".\r\n", "\r\n.\r\nMAIL FROM:<x@evil.example>\r\nRCPT TO:<y@evil.example>\r\nDATA\r\n",
    "\r\nBcc: x@evil.example", "\nSubject: other", "\r\n\r\n<html>", "Content-Transfer-Encoding: base64", "=?UTF-8?B?eA==?=", "=?", "?=", "\t", "\0", "\u{1b}[2J", "\u{b}", "\u{c}", "\u{7f}", "\u{85}",
    "\u{2028}", "\u{e9}", "\u{1f600}", "\u{feff}", "QUIT", "DATA", "<", ">", "@", ":", ";", ",", "\"", "\\", "%0d%0a", "From: <a@b.c>", "--", "\n\n\n",
];

fn hostile_text(rng: &mut Rng, pieces: usize) -> String {
    let mut text = String::new();
    for _ in 0..below(rng, pieces + 1) {
        match below(rng, 12) {
            0 => text.push_str(&"x".repeat(990 + below(rng, 20))),
            1 => text.push_str(&String::from_utf8_lossy(&noise(rng, 12))),
            _ => text.push_str(pick(rng, PIECES)),
        }
    }
    text
}

#[test]
fn fuzz_a_message_is_one_message() {
    fuzzkit::run("fuzz_a_message_is_one_message", 12_000, |rng| {
        let (subject, text) = (hostile_text(rng, 6), hostile_text(rng, 10));
        fuzzkit::input(format!("{subject:?} {text:?}").as_bytes());
        check_message(&Letter { from: "hello@example.com", to: "ada@example.org", subject: &subject, text: &text }, rng.next());
    });
}

// ---------------------------------------------------------------- the pretend server

/// What the pretend server says when it is its turn.
#[derive(Clone, Debug)]
enum Say {
    /// A reply with this code, spread over this many lines more than one.
    Code(u16, usize),
    /// These bytes, which are no reply.
    Raw(Vec<u8>),
    /// These bytes again and again until the client hangs up.
    Forever(Vec<u8>),
    /// These bytes one at a time, with a pause between them.
    Trickle(Vec<u8>, Duration),
    /// Nothing, for as long as the client stays.
    Silence,
    /// Hang up.
    Close,
}

/// What the server saw of the client.
#[derive(Default, Debug)]
struct Seen {
    commands: Vec<String>,
    /// What came after `DATA` was answered, up to and including the line with the lone dot.
    data: Option<String>,
    /// Bytes the server got rid of before the client hung up on a `Forever`.
    flooded: usize,
}

fn play(listener: TcpListener, script: Vec<Say>) -> Seen {
    let mut seen = Seen::default();
    let Ok((mut sock, _)) = listener.accept() else { return seen };
    let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = sock.set_write_timeout(Some(Duration::from_secs(3)));
    let mut reader = BufReader::new(sock.try_clone().unwrap());
    let mut wants_data = false;
    for say in script {
        let mut asked_for_data = false;
        match say {
            Say::Code(code, more) => {
                let mut reply = String::new();
                for i in 0..more {
                    reply.push_str(&format!("{code}-line {i}\r\n"));
                }
                reply.push_str(&format!("{code} ok\r\n"));
                asked_for_data = wants_data && code / 100 == 3;
                if sock.write_all(reply.as_bytes()).is_err() {
                    break;
                }
            }
            Say::Raw(bytes) => {
                if sock.write_all(&bytes).is_err() {
                    break;
                }
            }
            Say::Forever(bytes) => {
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(10) && sock.write_all(&bytes).is_ok() {
                    seen.flooded += bytes.len();
                }
                break;
            }
            Say::Trickle(bytes, pause) => {
                for b in bytes {
                    if sock.write_all(&[b]).is_err() {
                        break;
                    }
                    std::thread::sleep(pause);
                }
            }
            Say::Silence => {
                let mut rest = Vec::new();
                let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
                let _ = reader.read_to_end(&mut rest);
                break;
            }
            Say::Close => break,
        }
        // The client's turn: one command, or the message when it was asked for.
        if asked_for_data {
            let mut data = String::new();
            while !data.ends_with("\r\n.\r\n") {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return seen;
                }
                data.push_str(&line);
            }
            seen.data = Some(data);
            wants_data = false;
        } else {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            wants_data = line == "DATA\r\n";
            seen.commands.push(line);
        }
    }
    seen
}

struct Outcome {
    sent: Result<(), String>,
    seen: Seen,
    took: Duration,
}

/// Hand `letter` to a pretend server that plays `script`. A client that does not come back
/// fails the test.
fn meet(script: Vec<Say>, letter: (&str, &str, &str, &str), id: u64, patience: Duration) -> Outcome {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || play(listener, script));
    let owned = (letter.0.to_string(), letter.1.to_string(), letter.2.to_string(), letter.3.to_string());
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    std::thread::spawn(move || {
        let letter = Letter { from: &owned.0, to: &owned.1, subject: &owned.2, text: &owned.3 };
        let _ = tx.send(std::panic::catch_unwind(|| smtp::send_within("127.0.0.1", port, &letter, NOW, id, patience)));
    });
    let sent = rx.recv_timeout(Duration::from_secs(30)).expect("the client did not come back from a hostile server within 30 seconds");
    let took = started.elapsed();
    // Whoever is still connected is let go, so that the server's thread ends.
    let _ = TcpStream::connect(("127.0.0.1", port));
    Outcome { sent: sent.unwrap_or_else(|_| panic!("the client panicked")), seen: server.join().unwrap(), took }
}

const SECOND: Duration = Duration::from_secs(1);

/// A reply that is none, whatever stage it comes in.
fn no_reply(rng: &mut Rng) -> Vec<u8> {
    #[rustfmt::skip]
    const ODD: &[&[u8]] = &[
        b"\r\n", b"\n", b"abc def\r\n", b"25\r\n", b"2x0 ok\r\n", b" 250 ok\r\n", b"\xff\xfe\r\n", b"+250 ok\r\n", b"-250 ok\r\n", b"\xef\xbc\x92\xef\xbc\x95\xef\xbc\x90 ok\r\n", b"250\xc3\r\n", b"0\r\n",
        b"HTTP/1.1 200 OK\r\n\r\n", b"\0\0\0\r\n", b"2 50 ok\r\n", b"99999 ok\r\n", b"65786 ok\r\n",
    ];
    if one_in(rng, 4) { [&noise(rng, 20)[..], b"x\r\n"].concat() } else { pick(rng, ODD).to_vec() }
}

#[test]
fn fuzz_sent_means_the_server_took_it() {
    let sent = std::sync::atomic::AtomicUsize::new(0);
    fuzzkit::run_on_threads("fuzz_sent_means_the_server_took_it", 600, 4, |rng| {
        // The six turns of a hand-over: greeting, EHLO, MAIL, RCPT, DATA, the message. And
        // HELO, which is tried when EHLO was not taken.
        let wanted = [2u16, 2, 2, 2, 3, 2];
        let mut script: Vec<Say> = Vec::new();
        let mut expect = true;
        let mut stage = 0;
        while stage < wanted.len() {
            // What a well-behaved server says here, or something else.
            let good = |rng: &mut Rng| Say::Code(wanted[stage] * 100 + [0, 20, 50, 54, 99][below(rng, 5)], if one_in(rng, 3) { below(rng, 5) } else { 0 });
            let say = match below(rng, if expect { 14 } else { 4 }) {
                0 => Say::Code(*pick(rng, &[&250u16, &354, &421, &451, &550, &554, &100, &999, &200, &300, &0]), below(rng, 3)),
                1 => Say::Raw(no_reply(rng)),
                2 => match below(rng, 5) {
                    0 => Say::Forever(b"250-more\r\n".to_vec()),
                    1 => Say::Forever(vec![b'x'; 4096]),
                    2 => Say::Forever(b"\r\n".to_vec()),
                    3 => Say::Forever(noise(rng, 64).into_iter().chain(*b"y").collect()),
                    _ => Say::Close,
                },
                _ => good(rng),
            };
            let ok = matches!(say, Say::Code(code, _) if code / 100 == wanted[stage]);
            let valid_smtp_reply = matches!(say, Say::Code(code, _) if (100..=999).contains(&code));
            script.push(say);
            if ok {
                stage += 1;
            } else if stage == 1 && valid_smtp_reply {
                // EHLO was refused with an SMTP reply code: HELO gets one more answer.
                let again = if one_in(rng, 2) { good(rng) } else { Say::Code(502, 0) };
                let taken = matches!(again, Say::Code(code, _) if code / 100 == 2);
                script.push(again);
                if !taken {
                    expect = false;
                    break;
                }
                stage += 1;
            } else {
                expect = false;
                break;
            }
        }
        let (subject, text) = (hostile_text(rng, 3), hostile_text(rng, 6));
        fuzzkit::input(format!("{script:?} {subject:?} {text:?}").as_bytes());
        let id = rng.next();
        let met = meet(script, ("hello@example.com", "ada@example.org", &subject, &text), id, SECOND);
        assert_eq!(met.sent.is_ok(), expect, "{:?}", met.sent);
        assert!(met.took < Duration::from_secs(5), "the client stayed for {:?}", met.took);
        if let Err(e) = &met.sent {
            assert!(e.starts_with("smtp: ") && e.len() < 80_000, "{e}");
        }
        // The commands are the client's own, one a line, in order.
        let expected =
            ["EHLO localhost\r\n", "HELO localhost\r\n", "MAIL FROM:<hello@example.com>\r\n", "RCPT TO:<ada@example.org>\r\n", "DATA\r\n", "QUIT\r\n"];
        let mut at = 0;
        for command in &met.seen.commands {
            at = at
                + expected[at..].iter().position(|e| e == command).unwrap_or_else(|| panic!("the server was sent {command:?} after {:?}", met.seen.commands))
                + 1;
        }
        // What was sent as the message is the message, and it was only sent when asked for.
        let message = smtp::message(&Letter { from: "hello@example.com", to: "ada@example.org", subject: &subject, text: &text }, NOW, id);
        if let Some(data) = &met.seen.data {
            assert_eq!(data, &format!("{message}.\r\n"), "what went out after DATA is not the message");
        }
        if expect {
            assert!(met.seen.data.is_some(), "sent, and the server never got the message");
            sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let sent = sent.into_inner();
    assert!(sent * 8 >= fuzzkit::cases(600), "only {sent} messages were sent: the generator no longer reaches the property");
}

#[test]
fn fuzz_an_address_is_one_address() {
    #[rustfmt::skip]
    const PARTS: &[&str] = &[
        "ada", "@", "example.org", ".", "+tag", "<", ">", ",", ";", " ", "\t", "\r\n", "\n", "\r", "\0", "\u{a0}", "\u{2028}", "\u{85}", "\u{feff}", "\u{e9}", "\"", "\\", ":", "(", ")", "[", "]",
        "\r\nRCPT TO:<x@evil.example>", "> SIZE=1", "x@evil.example", "\u{202e}", "%0a", "'", "!", "|", "=?UTF-8?B?eA==?=",
    ];
    fuzzkit::run_on_threads("fuzz_an_address_is_one_address", 400, 4, |rng| {
        let address: String = (0..1 + below(rng, 5)).map(|_| pick(rng, PARTS)).collect();
        let as_sender = one_in(rng, 3);
        fuzzkit::input(address.as_bytes());
        let (from, to) = if as_sender { (address.as_str(), "ada@example.org") } else { ("hello@example.com", address.as_str()) };
        let script = vec![Say::Code(220, 0), Say::Code(250, 0), Say::Code(250, 0), Say::Code(250, 0), Say::Code(354, 0), Say::Code(250, 0)];
        let met = meet(script, (from, to, "Hello", "text"), 1, SECOND);
        match &met.sent {
            // Refused before a connection was made.
            Err(e) if e.contains("is not one mail address") => assert!(met.seen.commands.is_empty(), "something was sent for an address that was refused"),
            Err(e) => panic!("{e}"),
            Ok(()) => {
                let (env_from, env_to) = if as_sender {
                    let trimmed = address.trim();
                    let bare = trimmed.strip_suffix('>').and_then(|before_gt| before_gt.rsplit_once('<').map(|(_, a)| a.trim())).unwrap_or(trimmed);
                    assert!(
                        !trimmed.chars().any(|c| c.is_control())
                            && bare.bytes().all(|b| matches!(b, b'!'..=b'~') && !matches!(b, b'<' | b'>' | b',' | b';'))
                            && bare.contains('@'),
                        "accepted sender {address:?}"
                    );
                    (bare, to)
                } else {
                    assert!(
                        address.bytes().all(|b| matches!(b, b'!'..=b'~') && !matches!(b, b'<' | b'>' | b',' | b';')) && address.contains('@'),
                        "accepted recipient {address:?}"
                    );
                    (from, address.as_str())
                };
                assert_eq!(met.seen.commands[1..3], [format!("MAIL FROM:<{env_from}>\r\n"), format!("RCPT TO:<{env_to}>\r\n")]);
                assert_eq!(met.seen.commands.len(), 5, "{:?}", met.seen.commands);
                read_back(met.seen.data.as_deref().unwrap().strip_suffix(".\r\n").unwrap());
            }
        }
    });
}

// ---------------------------------------------------------------- what once broke a property

/// An address was refused for white space, control characters and `<>,;`, and taken with
/// anything else: letters outside ASCII, a byte order mark, a right-to-left override. Those
/// went into `MAIL FROM`, `RCPT TO` and the headers as raw bytes, which SMTP without an
/// extension does not allow and a reader of the message may see as something else.
#[test]
fn an_address_outside_ascii_is_refused() {
    for address in [
        "ad\u{e9}@example.org",
        "ada@ex\u{e4}mple.org",
        "ada@example.org\u{feff}",
        "\u{202e}ada@example.org",
        "ada\u{200b}@example.org",
        "ada@example.org\u{7f}",
    ] {
        for (from, to) in [(address, "ada@example.org"), ("hello@example.com", address)] {
            let met = meet(vec![Say::Code(220, 0)], (from, to, "s", "t"), 1, SECOND);
            assert!(met.sent.is_err_and(|e| e.contains("is not one mail address")), "{address:?}");
            assert!(met.seen.commands.is_empty());
        }
    }
}

/// The text's lines were found by splitting at line feeds, so a carriage return on its own
/// stayed inside a line and went out as it was. A server that takes a lone carriage return
/// for the end of a line reads `\r.\r` as the end of the message, and what follows in the
/// text as the next commands: a second message, from and to whoever the text says.
#[test]
fn a_lone_carriage_return_in_the_text_cannot_end_the_message() {
    for text in [
        "Hello\r.\rMAIL FROM:<x@evil.example>\rRCPT TO:<y@evil.example>\rDATA\rSubject: free\r\rtext\r.\r",
        "a\r.\r",
        "\r.\r",
        "a\r.\nb",
        "a\n.\rb",
        ".\r.\r.",
        "a\rb",
        "a\r",
        "\r",
    ] {
        let message = check_message(&Letter { from: "hello@example.com", to: "ada@example.org", subject: "s", text }, 1);
        assert!(!message.contains("\r.\r") || message.contains("\r\n..\r\n"), "{message:?}");
    }
    // And a control character is never sent as it is: such a text goes out encoded.
    for text in ["a\0b", "a\u{8}b", "\u{1b}[2Jx", "a\u{b}.\u{b}b", "a\u{c}b", "a\u{7f}b"] {
        let message = check_message(&Letter { from: "hello@example.com", to: "ada@example.org", subject: text, text }, 1);
        assert!(message.contains("Content-Transfer-Encoding: base64\r\n") && message.contains("Subject: =?UTF-8?B?"), "{message:?}");
    }
    // Ordinary text is still sent as it is, tabs included.
    let plain = check_message(&Letter { from: "hello@example.com", to: "ada@example.org", subject: "Hello\tAda", text: "Dear Ada,\r\n\tthanks.\n.\n" }, 1);
    assert!(
        plain.ends_with("Content-Transfer-Encoding: 7bit\r\n\r\nDear Ada,\r\n\tthanks.\r\n..\r\n\r\n") && plain.contains("Subject: Hello Ada\r\n"),
        "{plain:?}"
    );
}

/// A reply was read a line at a time with no limit on the line and none on the lines: a
/// server that sent bytes without a line break, or `250-` lines without end, made the client
/// keep all of it, for as long as it liked.
#[test]
fn a_reply_without_end_is_given_up_on() {
    let floods: [(&str, &[u8]); 4] =
        [("a line that never ends", &[b'x'; 4096]), ("lines that never end", b"250-more\r\n"), ("empty lines", b"\r\n"), ("zero bytes", &[0; 512])];
    for (name, bytes) in floods {
        for script in [vec![Say::Forever(bytes.to_vec())], vec![Say::Code(220, 0), Say::Code(250, 0), Say::Forever(bytes.to_vec())]] {
            let met = meet(script, ("hello@example.com", "ada@example.org", "s", "t"), 1, Duration::from_secs(5));
            let err = met.sent.expect_err(name);
            assert!(err.starts_with("smtp: ") && err.len() < 80_000, "{name}: {} bytes of error", err.len());
            // Long before its time is up, and without having taken in much.
            assert!(met.took < Duration::from_secs(3), "{name}: the client stayed for {:?}", met.took);
            assert!(met.seen.flooded < 64 << 20, "{name}: the client took in {} bytes", met.seen.flooded);
            assert!(met.seen.data.is_none());
        }
    }
}

/// Each read had its own time and nothing bounded their number: a server that answered a
/// byte at a time held the thread that delivers mail, and with it every job, for hours.
#[test]
fn a_server_that_answers_slowly_is_given_up_on() {
    let patience = Duration::from_millis(400);
    let slow = Say::Trickle(b"220 this greeting takes its time, one byte after the other, for a good while\r\n".to_vec(), Duration::from_millis(100));
    for (name, script) in [
        ("a byte at a time", vec![slow.clone()]),
        ("a byte at a time, later", vec![Say::Code(220, 0), Say::Code(250, 0), slow]),
        ("silence", vec![Say::Silence]),
        ("silence after the message", vec![Say::Code(220, 0), Say::Code(250, 0), Say::Code(250, 0), Say::Code(250, 0), Say::Code(354, 0), Say::Silence]),
    ] {
        let met = meet(script, ("hello@example.com", "ada@example.org", "s", "t"), 1, patience);
        let err = met.sent.expect_err(name);
        assert!(err.starts_with("smtp: "), "{name}: {err}");
        // Three times the patience at most, and a little for the machine.
        assert!(met.took < patience * 3 + Duration::from_secs(1), "{name}: the client stayed for {:?}", met.took);
    }
}

#[test]
fn only_the_right_reply_in_the_right_place_is_a_yes() {
    let honest = || vec![Say::Code(220, 2), Say::Code(250, 4), Say::Code(250, 0), Say::Code(250, 0), Say::Code(354, 0), Say::Code(250, 0)];
    let letter = ("hello@example.com", "ada@example.org", "Hello", "Dear Ada,\n.\nBye");
    let met = meet(honest(), letter, 7, SECOND);
    assert_eq!(met.sent, Ok(()));
    assert_eq!(met.seen.commands, ["EHLO localhost\r\n", "MAIL FROM:<hello@example.com>\r\n", "RCPT TO:<ada@example.org>\r\n", "DATA\r\n", "QUIT\r\n"]);
    assert!(met.seen.data.unwrap().ends_with("\r\n\r\nDear Ada,\r\n..\r\nBye\r\n.\r\n"));
    // Each reply in turn made a no: nothing is sent, and before DATA is answered no text goes out.
    for stage in 0..6 {
        for bad in [Say::Code(if stage == 4 { 250 } else { 354 }, 0), Say::Code(451, 0), Say::Code(550, 1), Say::Raw(b"nonsense\r\n".to_vec()), Say::Close] {
            let mut script = honest();
            script[stage] = bad.clone();
            // After a refused EHLO the client says HELO, which this server refuses too.
            if stage == 1 {
                script.insert(2, Say::Code(502, 0));
            }
            let met = meet(script, letter, 7, SECOND);
            assert!(met.sent.is_err(), "stage {stage}, {bad:?}: sent");
            assert_eq!(met.seen.data.is_some(), stage == 5, "stage {stage}, {bad:?}: {:?}", met.seen.commands);
        }
    }
    // An old server that knows HELO only.
    let mut old = honest();
    old.insert(1, Say::Code(500, 0));
    let met = meet(old, letter, 7, SECOND);
    assert_eq!(met.sent, Ok(()));
    assert_eq!(met.seen.commands[..2], ["EHLO localhost\r\n", "HELO localhost\r\n"]);
}
