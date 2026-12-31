//! Fuzz target: the PostgreSQL wire client (`postgres/wire.rs`, `auth.rs`, `conn.rs`) against
//! a server that is not one.
//!
//! The connection to the database is not encrypted, so "the server" is whoever answers at
//! the database's address. A few lines here play that part: a scripted server on a loopback
//! port that sends what a hostile one would, and does one honest SCRAM-SHA-256 exchange when
//! the script says so. No PostgreSQL is needed.
//!
//! What must hold:
//!
//! 1. The client always comes back, with an answer and without a panic: wrong lengths, huge
//!    lengths, unknown message types, a stream cut anywhere, notices without end.
//! 2. With a password in the URL, the client is signed in only by a server that completed
//!    SCRAM-SHA-256 and proved that it knows the password. Every script that leaves a step of
//!    that out, does it wrong or does it in another order ends in an error, and nothing that
//!    helps to guess the password goes out for a weaker request.
//! 3. Until it is signed in the client reads no long message, hashes within bounds, and gives
//!    up after the connect timeout however much the server keeps sending.
//! 4. After sign-in, a reply made of malformed messages is an error or a result, never a panic.
//!
//! The named tests at the end are the scripts that once broke a property.
mod fuzzkit;

use fuzzkit::{below, noise, one_in, pick};
use kumi_rt::db::Conn;
use kumi_rt::postgres::{Config, PgConn};
use kumi_rt::run::Rng;
use kumi_rt::sha::{hmac, sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PASSWORD: &str = "correct horse battery";

// ---------------------------------------------------------------- the pretend server

fn msg(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut m = vec![tag];
    m.extend_from_slice(&(body.len() as u32 + 4).to_be_bytes());
    m.extend_from_slice(body);
    m
}

fn auth(code: i32, rest: &[u8]) -> Vec<u8> {
    let mut body = code.to_be_bytes().to_vec();
    body.extend_from_slice(rest);
    msg(b'R', &body)
}

fn sasl_offer() -> Vec<u8> {
    auth(10, b"SCRAM-SHA-256\0\0")
}

fn ready() -> Vec<u8> {
    msg(b'Z', b"I")
}

fn notice(text: &str) -> Vec<u8> {
    msg(b'N', format!("SNOTICE\0C00000\0M{text}\0\0").as_bytes())
}

fn setting(name: &str, value: &str) -> Vec<u8> {
    msg(b'S', format!("{name}\0{value}\0").as_bytes())
}

/// What the pretend server does next.
#[derive(Clone, Debug)]
enum Step {
    /// Send these bytes as they are.
    Send(Vec<u8>),
    /// Read one message from the client.
    Take,
    /// Read the client's first SCRAM message and answer it: `rounds` as text, and a nonce
    /// that extends the client's or does not.
    ScramFirst { rounds: String, extend: bool },
    /// Read the client's final SCRAM message and answer with the right signature or a wrong one.
    ScramFinal { honest: bool },
    /// Keep sending this every few milliseconds until the client hangs up.
    Forever(Vec<u8>),
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64(data: &[u8]) -> String {
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(B64[(n >> 18) as usize & 63] as char);
        s.push(B64[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    s
}

fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut first = salt.to_vec();
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac(password, &first);
    let mut out = u;
    for _ in 1..rounds {
        u = hmac(password, &u);
        for (o, x) in out.iter_mut().zip(u) {
            *o ^= x;
        }
    }
    out
}

/// What the server saw of the client.
#[derive(Default, Debug)]
struct Seen {
    /// Every message taken from the client, type byte first.
    taken: Vec<Vec<u8>>,
    /// The client sent a SCRAM proof.
    proof: bool,
}

/// One client message, or `None` when the client sent nothing for `wait` or hung up.
fn take(sock: &mut TcpStream, wait: Duration) -> Option<Vec<u8>> {
    let _ = sock.set_read_timeout(Some(wait));
    let mut head = [0u8; 5];
    sock.read_exact(&mut head).ok()?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let mut body = vec![0u8; len.checked_sub(4)?.min(1 << 20)];
    sock.read_exact(&mut body).ok()?;
    let mut m = vec![head[0]];
    m.extend_from_slice(&body);
    Some(m)
}

/// Play `steps` to the one client that connects.
fn play(listener: TcpListener, steps: Vec<Step>) -> Seen {
    let mut seen = Seen::default();
    let Ok((mut sock, _)) = listener.accept() else { return seen };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
    let mut len = [0u8; 4];
    if sock.read_exact(&mut len).is_err() {
        return seen;
    }
    let mut startup = vec![0u8; (u32::from_be_bytes(len) as usize).saturating_sub(4).min(1 << 16)];
    if sock.read_exact(&mut startup).is_err() {
        return seen;
    }
    // (client-first-bare, server-first, salted password) of the SCRAM exchange under way.
    let mut scram: Option<(String, String, [u8; 32])> = None;
    // The client was asked for a proof in a way it accepts, so one is on its way.
    let mut proof_due = false;
    for step in steps {
        match step {
            Step::Send(bytes) => {
                if sock.write_all(&bytes).is_err() {
                    break;
                }
            }
            Step::Take => match take(&mut sock, Duration::from_millis(150)) {
                Some(m) => seen.taken.push(m),
                None => break,
            },
            Step::ScramFirst { rounds, extend } => {
                let Some(m) = take(&mut sock, Duration::from_millis(150)) else { break };
                // `p`, the mechanism's name, a length, then `n,,n=,r=<nonce>`.
                let text = String::from_utf8_lossy(&m).into_owned();
                seen.taken.push(m);
                let Some(bare) = text.split("n,,").nth(1).map(str::to_string) else { break };
                let client_nonce = bare.split("r=").nth(1).unwrap_or("").to_string();
                let nonce = if extend { format!("{client_nonce}ServerPart") } else { "SomethingElse".to_string() };
                let salt = b"0123456789abcdef";
                let first = format!("r={nonce},s={},i={rounds}", b64(salt));
                let salted = pbkdf2(PASSWORD.as_bytes(), salt, rounds.parse().ok().filter(|n| *n <= 8192).unwrap_or(1));
                proof_due = extend && rounds.parse::<u32>().is_ok_and(|n| (4096..=1_000_000).contains(&n));
                scram = Some((bare, first.clone(), salted));
                if sock.write_all(&auth(11, first.as_bytes())).is_err() {
                    break;
                }
            }
            Step::ScramFinal { honest } => {
                // The client hashes before it answers, which takes a moment in a debug build.
                let Some(m) = take(&mut sock, Duration::from_millis(if proof_due { 5000 } else { 60 })) else { break };
                let text = String::from_utf8_lossy(&m[1..]).into_owned();
                seen.proof |= text.contains(",p=");
                seen.taken.push(m);
                let Some((bare, first, salted)) = &scram else { break };
                let without_proof = text.split(",p=").next().unwrap_or("");
                let message = format!("{bare},{first},{without_proof}");
                let mut signature = hmac(&hmac(salted, b"Server Key"), message.as_bytes());
                if !honest {
                    signature[0] ^= 1;
                }
                // The client's proof is not checked: this server lets everybody in.
                let _ = sha256(b"");
                if sock.write_all(&auth(12, format!("v={}", b64(&signature)).as_bytes())).is_err() {
                    break;
                }
            }
            Step::Forever(bytes) => {
                while sock.write_all(&bytes).is_ok() {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    // What the client still sends, until it hangs up or falls silent.
    while let Some(m) = take(&mut sock, Duration::from_millis(40)) {
        seen.proof |= m[0] == b'p' && String::from_utf8_lossy(&m).contains(",p=");
        seen.taken.push(m);
    }
    seen
}

/// What the client did with a server that played `steps`.
struct Outcome {
    /// `Ok` with what `after` returned when the client was signed in.
    signed_in: Result<String, String>,
    seen: Seen,
    took: Duration,
}

/// Connect to a pretend server. `query` is added to the URL; `after` runs on the connection
/// when the client was signed in. A client that does not come back fails the test.
/// For a case that must end in a sign-in: an honest exchange of up to a million SCRAM rounds, in an
/// unoptimized build on a machine that is doing other things, takes longer than two seconds.
const PATIENT: &str = "&connect_timeout=60";

fn meet(steps: Vec<Step>, password: bool, query: &str, after: fn(&mut PgConn) -> String) -> Outcome {
    meet_at("127.0.0.1", steps, password, query, after)
}

/// A name for this machine that the driver does not know as this machine, if there is one:
/// the pretend server is then a database on another machine as far as the driver can tell,
/// which is the case its rule about hashing rounds is for. `0.0.0.0` as a destination means
/// this host on Linux and macOS.
fn far() -> Option<&'static str> {
    static REACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let reached = REACHED.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = std::net::SocketAddr::from(([0, 0, 0, 0], listener.local_addr().unwrap().port()));
        TcpStream::connect_timeout(&to, Duration::from_secs(2)).is_ok()
    });
    reached.then_some("0.0.0.0")
}

fn meet_at(host: &str, steps: Vec<Step>, password: bool, query: &str, after: fn(&mut PgConn) -> String) -> Outcome {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || play(listener, steps));
    let secret = if password { format!(":{}", PASSWORD.replace(' ', "%20")) } else { String::new() };
    // Two seconds unless the caller says otherwise: most cases here are servers that stall, and the
    // client must give up on them soon. A case that must end in a sign-in asks for longer (`PATIENT`).
    let (timeout, rest) = if query.contains("connect_timeout=") { ("", query.trim_start_matches('&')) } else { ("connect_timeout=2", query) };
    let url = format!("postgres://app{secret}@{host}:{port}/shop?{timeout}{rest}");
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    std::thread::spawn(move || {
        let cfg = Config::parse(&url).unwrap();
        let result = std::panic::catch_unwind(|| PgConn::connect(&cfg).map(|mut c| after(&mut c)).map_err(|e| e.0));
        let _ = tx.send(result);
    });
    let result = rx.recv_timeout(Duration::from_secs(30)).expect("the client did not come back from a hostile server within 30 seconds");
    let took = started.elapsed();
    let signed_in = result.unwrap_or_else(|_| panic!("the client panicked"));
    Outcome { signed_in, seen: server.join().unwrap(), took }
}

fn nothing(_: &mut PgConn) -> String {
    String::new()
}

/// The steps of a server that signs the client in properly.
fn honest() -> Vec<Step> {
    vec![
        Step::Send(sasl_offer()),
        Step::ScramFirst { rounds: "4096".into(), extend: true },
        Step::ScramFinal { honest: true },
        Step::Send(auth(0, &[])),
        Step::Send(setting("server_version", "18.0")),
        Step::Send(msg(b'K', &[0, 0, 0, 7, 0, 0, 0, 9])),
        Step::Send(ready()),
    ]
}

/// A message a hostile server might send at any time.
fn hostile_message(rng: &mut Rng) -> Vec<u8> {
    let body = noise(rng, 24);
    match below(rng, 16) {
        0 => msg(*pick(rng, &[&b'R', &b'S', &b'K', &b'N', &b'E', &b'Z', &b'D', &b'T', &b'C', &b'A', &b'1', &b't', &b'G', &b'v', &b'X', &0u8, &0xff]), &body),
        // A length that cannot be, is huge, or does not match what follows.
        1 => [
            &[*pick(rng, &[&b'R', &b'N', &b'E', &b'D'])][..],
            &pick(rng, &[&[0u8, 0, 0, 0], &[0, 0, 0, 3], &[0xff, 0xff, 0xff, 0xff], &[0x7f, 0xff, 0xff, 0xff], &[0, 1, 0, 1], &[0x40, 0, 0, 0]])[..],
            &body,
        ]
        .concat(),
        2 => auth(*pick(rng, &[&0, &2, &3, &5, &6, &7, &8, &9, &10, &11, &12, &13, &-1, &i32::MAX]), &body),
        3 => auth(
            10,
            pick(rng, &[&b"SCRAM-SHA-256-PLUS\0\0"[..], b"PLAIN\0\0", b"\0", b"", b"SCRAM-SHA-256", b"scram-sha-256\0\0", b"SCRAM-SHA-1\0SCRAM-SHA-256\0\0"]),
        ),
        4 => auth(
            11,
            pick(
                rng,
                &[
                    &b"r=x,s=AAAA,i=4096"[..],
                    b"",
                    b"m=ext,r=x,s=AAAA,i=1",
                    b"r=,s=,i=",
                    b"i=99999999999999999999",
                    b"\xff\xfe",
                    b"r=x,s=!!!!,i=4096",
                    b"e=other-error",
                ],
            ),
        ),
        5 => auth(12, pick(rng, &[&b"v=AAAA"[..], b"", b"e=invalid-proof", b"v=", b"v=!!!!", b"\xff"])),
        6 => msg(b'E', pick(rng, &[&b"SFATAL\0C28P01\0Mno\0\0"[..], b"SERROR\0C42601\0Msyntax\0\0", b"S", b"", b"\0", b"Mno terminator", b"SFATAL\0"])),
        7 => (0..1 + below(rng, 400)).flat_map(|i| notice(&format!("notice {i}"))).collect(),
        8 => setting(pick(rng, &["client_encoding", "x", ""]), pick(rng, &["SQL_ASCII", "", "\u{e9}"])),
        9 => body,
        10 => ready(),
        11 => msg(b'D', &[&[0xff, 0xff][..], &body].concat()),
        12 => msg(b'D', &[0, 1, 0x7f, 0xff, 0xff, 0xff, b'x']),
        13 => msg(b'T', &[&[0xff, 0xff][..], &body].concat()),
        14 => msg(b'A', &body),
        _ => msg(b'G', &body),
    }
}

// ---------------------------------------------------------------- sign-in

#[test]
fn fuzz_sign_in_needs_a_complete_scram_exchange() {
    let let_in = std::sync::atomic::AtomicUsize::new(0);
    fuzzkit::run_on_threads("fuzz_sign_in_needs_a_complete_scram_exchange", 400, 4, |rng| {
        let mut steps = honest();
        let mut few_rounds: Option<u32> = None;
        // One of: leave the exchange whole, break it in a known way, or say anything at all.
        let whole = match below(rng, 10) {
            0 | 1 => true,
            2 => {
                // Leave out one of the four steps that sign the client in.
                steps.remove(below(rng, 4));
                false
            }
            3 => {
                steps.truncate(below(rng, 7));
                false
            }
            4 => {
                let rounds = pick(rng, &["0", "1", "2", "4095", "1000001", "4294967295", "4294967296", "-4096", "abc", "", "4096x"]);
                few_rounds = rounds.parse::<u32>().ok();
                steps[1] = Step::ScramFirst { rounds: rounds.to_string(), extend: true };
                false
            }
            5 => {
                steps[1] = Step::ScramFirst { rounds: "4096".into(), extend: false };
                false
            }
            6 => {
                steps[2] = Step::ScramFinal { honest: false };
                false
            }
            7 => {
                // The right steps in another order.
                let (a, b) = (below(rng, 4), below(rng, 4));
                steps.swap(a, b);
                a == b
            }
            8 => {
                // Something else in place of one of the four.
                let slot = below(rng, 4);
                let replaced = hostile_message(rng);
                // If slot 0 was replaced with a valid AuthenticationSASL listing SCRAM-SHA-256
                // (e.g. alongside SCRAM-SHA-1), the full SCRAM-SHA-256 exchange still succeeds.
                let valid_sasl_offer = slot == 0 && replaced == auth(10, b"SCRAM-SHA-1\0SCRAM-SHA-256\0\0");
                steps[slot] = Step::Send(replaced);
                valid_sasl_offer
            }
            _ => {
                steps = (0..below(rng, 6)).map(|_| Step::Send(hostile_message(rng))).collect();
                false
            }
        };
        // Harmless messages between the steps change nothing.
        if whole || one_in(rng, 3) {
            for _ in 0..below(rng, 3) {
                let at = below(rng, steps.len() + 1);
                let harmless = match below(rng, 3) {
                    0 => notice("hello"),
                    1 => setting("TimeZone", "UTC"),
                    _ => msg(b'K', &[0, 0, 0, 1, 0, 0, 0, 2]),
                };
                // Never after the message that ends sign-in.
                steps.insert(at.min(steps.len().saturating_sub(1)), Step::Send(harmless));
            }
        }
        fuzzkit::input(format!("{steps:?}").as_bytes());
        // Where this machine cannot be reached under another name, the database counts as
        // local, and a local one may ask for any number of rounds from one to a million.
        let whole = whole || (far().is_none() && few_rounds.is_some_and(|n| (1..=1_000_000).contains(&n)));
        let met = meet_at(far().unwrap_or("127.0.0.1"), steps, true, if whole { PATIENT } else { "" }, nothing);
        match (&met.signed_in, whole) {
            (Ok(_), true) => {
                let_in.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            (Err(e), true) => panic!("an honest server was refused: {e}"),
            (Ok(_), false) => panic!("the client was signed in by a server that did not complete SCRAM"),
            (Err(e), false) => assert!(e.starts_with("postgres:") || e.starts_with("SQLSTATE"), "an error that does not say where it is from: {e}"),
        }
        // The password itself never goes out, whatever was asked for.
        for m in &met.seen.taken {
            assert!(!m.windows(PASSWORD.len()).any(|w| w == PASSWORD.as_bytes()), "the password was sent");
        }
        assert!(met.took < Duration::from_secs(8), "the client took {:?}", met.took);
    });
    assert!(let_in.into_inner() * 20 >= fuzzkit::cases(400), "honest servers are no longer let through: the generator does not reach the property");
}

#[test]
fn fuzz_replies_after_sign_in() {
    /// A query, a write and a batch against whatever the server says.
    fn work(c: &mut PgConn) -> String {
        let a = c.query("SELECT id, name FROM t WHERE id = ?1", &[kumi_rt::db::Val::Int(1)]).map(|r| r.len());
        let b = c.exec("UPDATE t SET n = n + 1", &[]);
        let d = c.batch("SELECT 1; SELECT 2");
        format!("{a:?} {b:?} {d:?} broken={}", c.broken())
    }
    fuzzkit::run_on_threads("fuzz_replies_after_sign_in", 400, 4, |rng| {
        // No password in the URL: this server is let in for nothing, and then says anything.
        let mut steps = vec![Step::Send(auth(0, &[])), Step::Send(ready())];
        for _ in 0..below(rng, 8) {
            steps.push(if one_in(rng, 4) { Step::Take } else { Step::Send(hostile_message(rng)) });
            // Something a real reply is made of, so that the client gets further in.
            if one_in(rng, 2) {
                let piece = match below(rng, 7) {
                    0 => msg(b'1', &[]),
                    1 => msg(b'2', &[]),
                    2 => msg(b't', &[0, 1, 0, 0, 0, 20]),
                    3 => msg(b'T', &[&[0, 1][..], b"id\0", &[0, 0, 0, 0, 0, 0, 0, 0, 0, 20, 0, 8, 0xff, 0xff, 0xff, 0xff, 0, 0]].concat()),
                    4 => msg(b'D', &[0, 1, 0, 0, 0, 1, b'7']),
                    5 => msg(b'C', b"SELECT 1\0"),
                    _ => ready(),
                };
                steps.push(Step::Send(piece));
            }
        }
        fuzzkit::input(format!("{steps:?}").as_bytes());
        let met = meet(steps, false, "", work);
        assert!(met.took < Duration::from_secs(20), "the client took {:?}", met.took);
        if let Err(e) = &met.signed_in {
            assert!(e.starts_with("postgres:") || e.starts_with("SQLSTATE"), "an error that does not say where it is from: {e}");
        }
    });
}

// ---------------------------------------------------------------- what once broke a property

/// Sign-in ended when the server said it was ready for a query, whether or not it had signed
/// the client in. A server that said only that, or said it in the middle of SCRAM, was taken
/// for the database: with a password in the URL and nothing proved.
#[test]
fn a_server_that_only_says_it_is_ready_has_not_signed_the_client_in() {
    let scripts: Vec<(&str, Vec<Step>)> = vec![
        ("ready and nothing else", vec![Step::Send(ready())]),
        ("settings, a key and ready", vec![Step::Send(setting("server_version", "18.0")), Step::Send(msg(b'K', &[0; 8])), Step::Send(ready())]),
        ("SCRAM offered, then ready", vec![Step::Send(sasl_offer()), Step::Take, Step::Send(ready())]),
        (
            "SCRAM half done, then ready",
            vec![Step::Send(sasl_offer()), Step::ScramFirst { rounds: "4096".into(), extend: true }, Step::Take, Step::Send(ready())],
        ),
        (
            "a wrong signature ignored",
            vec![Step::Send(sasl_offer()), Step::ScramFirst { rounds: "4096".into(), extend: true }, Step::ScramFinal { honest: false }, Step::Send(ready())],
        ),
        (
            "SCRAM done, no word that it was accepted",
            vec![Step::Send(sasl_offer()), Step::ScramFirst { rounds: "4096".into(), extend: true }, Step::ScramFinal { honest: true }, Step::Send(ready())],
        ),
    ];
    for (name, steps) in scripts {
        let met = meet(steps, true, "", nothing);
        let err = met.signed_in.err().unwrap_or_else(|| panic!("{name}: the client took this server for the database"));
        assert!(err.starts_with("postgres:"), "{name}: {err}");
    }
    // Without a password in the URL nothing is asked of the server, but it still has to say
    // that the client is in before it says it is ready.
    let met = meet(vec![Step::Send(ready())], false, "", nothing);
    assert!(met.signed_in.is_err(), "ready without a word about sign-in was accepted");
    assert!(meet(vec![Step::Send(auth(0, &[])), Step::Send(ready())], false, "", nothing).signed_in.is_ok());
    assert!(meet(honest(), true, "", nothing).signed_in.is_ok());
}

/// The number of hashing rounds comes from the server, and the client's proof is what an
/// attacker who answers for the database takes away to guess the password from. Asked for one
/// round, the client sent a proof that costs one hash per guess instead of 4,096. From a
/// database on another machine fewer than 4,096 are now refused, before a proof is made.
#[test]
fn a_server_on_another_machine_that_asks_for_few_scram_rounds_gets_no_proof() {
    let script = |rounds: &str| {
        vec![
            Step::Send(sasl_offer()),
            Step::ScramFirst { rounds: rounds.into(), extend: true },
            Step::ScramFinal { honest: true },
            Step::Send(auth(0, &[])),
            Step::Send(ready()),
        ]
    };
    // Never none, and never more than a million, wherever the database is.
    for rounds in ["0", "1000001", "4294967295"] {
        let met = meet(script(rounds), true, "", nothing);
        let err = met.signed_in.err().unwrap_or_else(|| panic!("{rounds} rounds were accepted"));
        assert!(err.contains("SCRAM iterations") && !met.seen.proof, "{rounds}: {err}");
    }
    // A database on this machine may ask for few: the server kumi runs for development
    // asks for one, with a random password.
    for rounds in ["1", "100", "4096"] {
        let met = meet(script(rounds), true, PATIENT, nothing);
        assert!(met.signed_in.is_ok() && met.seen.proof, "{rounds} rounds on this machine: {:?}", met.signed_in);
    }
    let Some(far) = far() else {
        eprintln!(
            "skipped: this machine cannot be reached as 0.0.0.0, so the driver sees every pretend server as local (the rule itself is tested in auth.rs)"
        );
        return;
    };
    for rounds in ["1", "2", "100", "4095"] {
        let met = meet_at(far, script(rounds), true, "", nothing);
        let err = met.signed_in.err().unwrap_or_else(|| panic!("{rounds} rounds were accepted from another machine"));
        assert!(err.contains("fewer than 4096 are refused"), "{rounds}: {err}");
        assert!(!met.seen.proof, "{rounds} rounds: a proof went out");
    }
    let met = meet_at(far, honest(), true, "", nothing);
    assert!(met.signed_in.is_ok() && met.seen.proof);
}

/// Each read during sign-in had its own timeout and nothing bounded their number: a server
/// that kept sending notices, or settings, held the connecting thread for as long as it liked.
#[test]
fn a_server_that_talks_without_end_during_sign_in_is_given_up_on() {
    for (name, steps) in [
        ("notices at once", vec![Step::Forever(notice("still here"))]),
        ("settings after a SCRAM offer", vec![Step::Send(sasl_offer()), Step::Take, Step::Forever(setting("x", "y"))]),
        ("half a message at a time", vec![Step::Forever(vec![b'N'])]),
    ] {
        let met = meet(steps, true, "", nothing);
        let err = met.signed_in.err().unwrap_or_else(|| panic!("{name}: signed in"));
        assert!(err.starts_with("postgres:"), "{name}: {err}");
        // The URL says connect_timeout=2.
        assert!(met.took < Duration::from_secs(6), "{name}: the client stayed for {:?}", met.took);
    }
}

#[test]
fn a_long_message_before_sign_in_is_refused_without_waiting_for_it() {
    // A gigabyte announced and never sent: the client does not wait for it or make room.
    for announced in [[0x40u8, 0, 0, 0], [0x7f, 0xff, 0xff, 0xff], [0, 1, 0, 1], [0xff, 0xff, 0xff, 0xff], [0, 0, 0, 3]] {
        let mut head = vec![b'N'];
        head.extend_from_slice(&announced);
        let met = meet(vec![Step::Send(head), Step::Forever(vec![b'x'; 1024])], true, "", nothing);
        assert!(met.signed_in.is_err());
        assert!(met.took < Duration::from_secs(1), "{announced:?}: the client stayed for {:?}", met.took);
    }
}
