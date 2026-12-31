//! Several messages over one SMTP connection (`smtp::Connection`), which is how a pass of the
//! worker sends them: against a server played by this test that can close the connection
//! between two messages, say `421`, refuse one recipient or go away in the middle of a
//! message. Whatever it does, a message it took arrives once and a message it did not take
//! is reported as not sent.
use kumi_rt::smtp::{Connection, Letter};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the server does besides taking mail.
#[derive(Clone, Copy, Default)]
struct Manner {
    /// Close the connection after this many messages on it, without a word.
    close_after: Option<usize>,
    /// Answer `421` to `MAIL FROM` once a connection has carried this many messages, and close.
    busy_after: Option<usize>,
    /// Go away after reading the text of a message for this recipient, without answering.
    vanish_at: Option<&'static str>,
}

/// What the server saw: per connection, the recipients of the messages it took.
type Seen = Arc<Mutex<Vec<Vec<String>>>>;

fn serve(mut stream: TcpStream, manner: Manner, seen: Seen, at: usize) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut say = |text: &str| stream.write_all(format!("{text}\r\n").as_bytes()).is_ok();
    say("220 test server");
    let (mut taken, mut to) = (0usize, String::new());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let line = line.trim_end();
        let ok = if line.starts_with("EHLO") || line.starts_with("HELO") {
            say("250 hello")
        } else if line.starts_with("MAIL FROM:") {
            if manner.busy_after.is_some_and(|n| taken >= n) {
                say("421 too many messages on this connection");
                return;
            }
            say("250 ok")
        } else if let Some(rcpt) = line.strip_prefix("RCPT TO:") {
            to = rcpt.trim_matches(['<', '>']).to_string();
            if to.starts_with("refused") { say("451 try this one later") } else { say("250 ok") }
        } else if line == "DATA" {
            say("354 go on");
            loop {
                let mut text = String::new();
                if reader.read_line(&mut text).unwrap_or(0) == 0 {
                    return;
                }
                if text == ".\r\n" {
                    break;
                }
            }
            if manner.vanish_at == Some(to.as_str()) {
                return;
            }
            seen.lock().unwrap()[at].push(to.clone());
            taken += 1;
            let answered = say("250 taken");
            if manner.close_after.is_some_and(|n| taken >= n) {
                return;
            }
            answered
        } else if line == "QUIT" {
            say("221 bye");
            return;
        } else {
            say("500 what")
        };
        if !ok {
            return;
        }
    }
}

/// A server on a port of its own. Returns the port and what it sees.
fn server(manner: Manner) -> (u16, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let at = {
                let mut all = log.lock().unwrap();
                all.push(Vec::new());
                all.len() - 1
            };
            let log = log.clone();
            std::thread::spawn(move || serve(stream, manner, log, at));
        }
    });
    (port, seen)
}

fn send(connection: &mut Connection, to: &str) -> Result<(), String> {
    connection.send(&Letter { from: "app@example.com", to, subject: "Hello", text: "A line.\n.A line that starts with a dot.\n" }, 1_800_000_000_000, 7)
}

/// Every message the server took, over all its connections, in order of arrival per connection.
fn all(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().iter().flatten().cloned().collect()
}

fn connection(port: u16) -> Connection {
    Connection::within("127.0.0.1", port, Duration::from_secs(5))
}

#[test]
fn the_messages_of_a_pass_go_over_one_connection() {
    let (port, seen) = server(Manner::default());
    let mut c = connection(port);
    for to in ["a@example.com", "b@example.com", "c@example.com"] {
        send(&mut c, to).unwrap();
    }
    drop(c);
    assert_eq!(*seen.lock().unwrap(), [["a@example.com", "b@example.com", "c@example.com"]]);
}

#[test]
fn a_server_that_closes_between_two_messages_gets_the_next_on_a_new_connection() {
    let (port, seen) = server(Manner { close_after: Some(1), ..Manner::default() });
    let mut c = connection(port);
    for to in ["a@example.com", "b@example.com", "c@example.com"] {
        send(&mut c, to).unwrap();
    }
    // Three connections, one message each, none twice.
    assert_eq!(*seen.lock().unwrap(), [["a@example.com"], ["b@example.com"], ["c@example.com"]]);
}

#[test]
fn a_server_that_says_421_gets_the_message_on_a_new_connection() {
    let (port, seen) = server(Manner { busy_after: Some(2), ..Manner::default() });
    let mut c = connection(port);
    for to in ["a@example.com", "b@example.com", "c@example.com", "d@example.com", "e@example.com"] {
        send(&mut c, to).unwrap();
    }
    assert_eq!(*seen.lock().unwrap(), [vec!["a@example.com", "b@example.com"], vec!["c@example.com", "d@example.com"], vec!["e@example.com"]]);
}

#[test]
fn a_message_the_server_refuses_fails_alone_and_the_ones_after_it_start_afresh() {
    let (port, seen) = server(Manner::default());
    let mut c = connection(port);
    send(&mut c, "a@example.com").unwrap();
    let refused = send(&mut c, "refused@example.com").unwrap_err();
    assert!(refused.contains("after RCPT") && refused.contains("451 try this one later"), "{refused}");
    send(&mut c, "b@example.com").unwrap();
    // The refused one was tried on the open connection and never taken; that connection was
    // closed with it, and the one after it went over a new one.
    assert_eq!(*seen.lock().unwrap(), [["a@example.com"], ["b@example.com"]]);
    assert_eq!(all(&seen), ["a@example.com", "b@example.com"]);
}

#[test]
fn a_server_that_goes_away_inside_a_message_leaves_it_reported_as_not_sent() {
    let (port, seen) = server(Manner { vanish_at: Some("lost@example.com"), ..Manner::default() });
    let mut c = connection(port);
    send(&mut c, "a@example.com").unwrap();
    let lost = send(&mut c, "lost@example.com").unwrap_err();
    assert!(lost.contains("the server closed the connection") || lost.contains("no answer from the server"), "{lost}");
    // The worker keeps that message for later. What came before it is not sent again, and
    // what comes after it goes out once, on a new connection.
    send(&mut c, "b@example.com").unwrap();
    assert_eq!(all(&seen), ["a@example.com", "b@example.com"]);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn a_connection_carries_fifty_messages_and_then_a_new_one_is_opened() {
    let (port, seen) = server(Manner::default());
    let mut c = connection(port);
    for n in 0..120 {
        send(&mut c, &format!("m{n}@example.com")).unwrap();
    }
    drop(c);
    let per: Vec<usize> = seen.lock().unwrap().iter().map(Vec::len).collect();
    assert_eq!(per, [50, 50, 20]);
    assert_eq!(all(&seen), (0..120).map(|n| format!("m{n}@example.com")).collect::<Vec<_>>());
}

#[test]
fn an_address_that_is_not_one_is_refused_before_anything_is_sent() {
    let (port, seen) = server(Manner::default());
    let mut c = connection(port);
    send(&mut c, "a@example.com").unwrap();
    // The rules of a single message hold for every message of a pass.
    for bad in ["two@example.com\r\nRCPT TO:<x@example.com>", "ünï@example.com", "no-at-sign", "a@example.com, b@example.com"] {
        assert!(send(&mut c, bad).unwrap_err().contains("is not one mail address in plain ASCII"), "{bad}");
    }
    send(&mut c, "b@example.com").unwrap();
    drop(c);
    // Nothing of the refused ones reached the server, and the connection stayed as it was.
    assert_eq!(*seen.lock().unwrap(), [["a@example.com", "b@example.com"]]);
}
