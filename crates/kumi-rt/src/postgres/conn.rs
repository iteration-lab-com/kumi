//! One connection: startup and authentication, the statement cache, and the `Conn` implementation.
use super::wire::{self, Cur, ServerError, Stream, Wire};
use super::{Auth, Config, SslMode, auth, sql};
use crate::db::{Conn, DbError, Val};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

/// PostgreSQL SSLRequest message: length 8, protocol code 80877103 (`(1234 << 16) | 5679`).
const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];

/// Prepared statements kept per connection. When full, the least-recently-used statements
/// are evicted incrementally via pipelined `Close` messages (preserving hot statements).
const MAX_STATEMENTS: usize = 256;
const EVICT_BATCH: usize = 16;
/// PostgreSQL's limit for one value, and a safe bound for one message.
const MAX_BYTES: usize = 0x3fff_ffff;
/// The longest message read from a server that has not signed the client in yet.
const MAX_BEFORE_SIGN_IN: usize = 64 * 1024;
const BEGIN_WRITE: &str = "BEGIN ISOLATION LEVEL SERIALIZABLE";
/// Read only: the server itself refuses a write in a transaction of a script that declared
/// none, including one made by a function the query calls.
const BEGIN_READ: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY";
const BEGIN_WRITE_RC: &str = "BEGIN ISOLATION LEVEL READ COMMITTED";
const BEGIN_READ_RC: &str = "BEGIN ISOLATION LEVEL READ COMMITTED READ ONLY";

/// How a result column's text becomes a `Val`.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// int2, int4, int8, oid.
    Int,
    /// float4, float8.
    Float,
    /// bool: `t` is 1, `f` is 0.
    Bool,
    /// A computed numeric (an aggregate, an expression): an integer when it is written without
    /// a fraction and fits 64 bits, text otherwise.
    Whole,
    Text,
}

struct Stmt {
    name: String,
    /// One entry per parameter: true when the server expects a bool there.
    bool_params: Vec<bool>,
    cols: Vec<Kind>,
    returns_rows: bool,
    use_seq: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Exec,
    Query,
    Insert,
}

/// Everything the server said up to ReadyForQuery.
#[derive(Default)]
struct Done {
    rows: Vec<Vec<Val>>,
    affected: u64,
    /// The last command ended as ROLLBACK (a COMMIT of a failed transaction does).
    rolled_back: bool,
    error: Option<ServerError>,
    status: u8,
    /// One entry per parameter: true when the server expects a bool there.
    params: Option<Vec<bool>>,
    cols: Option<Vec<Kind>>,
    notifications: Vec<String>,
    /// A text value was not UTF-8 (possible in a database whose encoding is SQL_ASCII).
    invalid_text: bool,
}

pub struct PgConn {
    wire: Wire,
    /// Keyed by the SQL text as the caller wrote it.
    stmts: HashMap<String, Stmt>,
    next_stmt: u64,
    stmt_use_clock: u64,
    /// The server's transaction status after its last reply: `I` idle, `T` in a transaction,
    /// `E` in a failed transaction.
    status: u8,
    /// `begin` was called and nothing has been sent yet: the BEGIN travels with the first statement.
    pending_begin: Option<&'static str>,
    /// The server stopped a statement of the open transaction in a way that makes running the
    /// whole transaction again the right answer (`rerun`). Kept until the next `begin`, so the
    /// caller can ask after rolling back, whatever the code in between made of the error.
    stopped: Option<DbError>,
    broken: bool,
    /// Statements whose parameters turned out to have other types (`learn`).
    retyped: Vec<String>,
    pid: i32,
    /// `wire.ready` when the connection was last handed out for a call.
    handed_out_at: u64,
    /// While set: the notifications that arrived on this connection (see `hear`).
    heard: Option<Vec<String>>,
}

fn lost(e: std::io::Error) -> DbError {
    DbError(format!("postgres: connection lost: {e}"))
}

fn parse_i64(b: &[u8]) -> Option<i64> {
    let (neg, digits) = match b.first()? {
        b'-' => (true, &b[1..]),
        _ => (false, b),
    };
    if digits.is_empty() {
        return None;
    }
    // Accumulate below zero so the smallest value fits.
    let mut n: i64 = 0;
    for &d in digits {
        if !d.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_sub((d - b'0') as i64)?;
    }
    if neg { Some(n) } else { n.checked_neg() }
}

/// `None` for bytes that are not UTF-8: handing back a repaired copy would let a script
/// store the repair over the original.
fn text(b: &[u8]) -> Option<Val> {
    std::str::from_utf8(b).ok().map(|s| Val::Text(s.to_string()))
}

fn decode(kind: Kind, b: &[u8]) -> Option<Val> {
    match kind {
        Kind::Bool => Some(Val::Int((b == b"t") as i64)),
        Kind::Int | Kind::Whole => parse_i64(b).map(Val::Int).or_else(|| text(b)),
        Kind::Float => std::str::from_utf8(b).ok().and_then(|s| s.parse::<f64>().ok().filter(|f| f.is_finite()).map(Val::Float)).or_else(|| text(b)),
        Kind::Text => text(b),
    }
}

fn row_kinds(body: &[u8]) -> Result<Vec<Kind>, DbError> {
    let mut c = Cur::new(body);
    let n = c.i16()? as u16 as usize;
    let mut kinds = Vec::with_capacity(n);
    for _ in 0..n {
        c.cstr()?;
        let table = c.i32()?;
        c.i16()?;
        let oid = c.i32()? as u32;
        c.i16()?;
        c.i32()?;
        c.i16()?;
        kinds.push(match oid {
            20 | 21 | 23 | 26 => Kind::Int,
            700 | 701 => Kind::Float,
            16 => Kind::Bool,
            // A numeric that is a table's own column stays text whatever it holds.
            1700 if table == 0 => Kind::Whole,
            _ => Kind::Text,
        });
    }
    Ok(kinds)
}

/// A ParameterDescription: which parameters are bools.
fn bool_params(body: &[u8]) -> Result<Vec<bool>, DbError> {
    let mut c = Cur::new(body);
    let n = c.i16()? as u16 as usize;
    let mut bools = Vec::with_capacity(n);
    for _ in 0..n {
        bools.push(c.i32()? as u32 == 16);
    }
    Ok(bools)
}

/// Read replies until ReadyForQuery. An `Err` means the connection can no longer be used.
fn collect(wire: &mut Wire, cols: Option<&[Kind]>) -> Result<Done, DbError> {
    let mut d = Done::default();
    loop {
        let (tag, body) = wire.read().map_err(lost)?;
        match tag {
            b'Z' => {
                d.status = body.first().copied().unwrap_or(b'I');
                return Ok(d);
            }
            b'D' => {
                let Some(kinds) = cols else { continue };
                // What the server says of this very answer wins over what was remembered.
                let kinds = d.cols.as_deref().unwrap_or(kinds);
                let mut c = Cur::new(body);
                let n = c.i16()? as u16 as usize;
                let mut row = Vec::with_capacity(n);
                for i in 0..n {
                    let len = c.i32()?;
                    row.push(if len < 0 {
                        Val::Null
                    } else {
                        decode(kinds.get(i).copied().unwrap_or(Kind::Text), c.bytes(len as usize)?).unwrap_or_else(|| {
                            d.invalid_text = true;
                            Val::Null
                        })
                    });
                }
                d.rows.push(row);
            }
            b'C' => {
                let tag = body.strip_suffix(&[0]).unwrap_or(body);
                d.rolled_back = tag == b"ROLLBACK";
                if let Some(n) = tag.rsplit(|&x| x == b' ').next().and_then(parse_i64) {
                    d.affected = n as u64;
                }
            }
            b'E' => {
                let e = ServerError::parse(body);
                if e.fatal() {
                    return Err(e.into_db());
                }
                d.error.get_or_insert(e);
            }
            b'T' => d.cols = Some(row_kinds(body)?),
            b't' => d.params = Some(bool_params(body)?),
            b'A' => {
                let mut c = Cur::new(body);
                c.i32()?;
                c.cstr()?;
                d.notifications.push(String::from_utf8_lossy(c.cstr()?).into_owned());
            }
            // COPY ... FROM STDIN would wait for data we will never send: refuse it.
            b'G' | b'W' => {
                let at = wire::begin(&mut wire.out, b'f');
                wire::cstr(&mut wire.out, "COPY FROM STDIN is not supported by this driver");
                wire::end(&mut wire.out, at);
                wire.flush().map_err(lost)?;
            }
            // Parse, Bind and Close done; no data; notices and settings; empty query; COPY TO STDOUT data.
            b'1' | b'2' | b'3' | b'n' | b'N' | b'S' | b'I' | b's' | b'H' | b'd' | b'c' | b'K' => {}
            other => return Err(DbError(format!("postgres: unexpected message `{}` from the server", other.escape_ascii()))),
        }
    }
}

fn bind(out: &mut Vec<u8>, stmt: &str, args: &[Val], bools: &[bool]) -> Result<(), DbError> {
    let at = wire::begin(out, b'B');
    wire::cstr(out, "");
    wire::cstr(out, stmt);
    // No format codes: every parameter and every result column travels as text.
    wire::i16(out, 0);
    wire::i16(out, args.len() as u16 as i16);
    for (i, a) in args.iter().enumerate() {
        match a {
            Val::Null => wire::i32(out, -1),
            Val::Int(n) if bools.get(i) == Some(&true) => {
                wire::i32(out, 1);
                out.push(if *n != 0 { b't' } else { b'f' });
            }
            Val::Int(n) => {
                let len_at = out.len();
                wire::i32(out, 0);
                let _ = write!(out, "{n}");
                let len = (out.len() - len_at - 4) as i32;
                out[len_at..len_at + 4].copy_from_slice(&len.to_be_bytes());
            }
            Val::Float(f) => {
                if !f.is_finite() {
                    return Err(DbError("postgres: float parameter must be finite".into()));
                }
                let len_at = out.len();
                wire::i32(out, 0);
                let v = if *f == 0.0 { 0.0 } else { *f };
                let _ = write!(out, "{v:?}");
                let len = (out.len() - len_at - 4) as i32;
                out[len_at..len_at + 4].copy_from_slice(&len.to_be_bytes());
            }
            Val::Text(s) => {
                if s.len() > MAX_BYTES {
                    return Err(DbError("postgres: a text value is larger than 1 GB".into()));
                }
                wire::i32(out, s.len() as i32);
                out.extend_from_slice(s.as_bytes());
            }
        }
    }
    wire::i16(out, 0);
    if out.len() - at > MAX_BYTES {
        return Err(DbError("postgres: the parameters of one statement are larger than 1 GB".into()));
    }
    wire::end(out, at);
    Ok(())
}

/// `sql` as the unnamed statement: PostgreSQL plans it for the values it is given on every
/// execution and never switches to a generic plan. It is described every time as well: it is
/// parsed afresh, so after a migration its columns are the new ones, and nothing but the
/// description says so (a named statement whose result changed is refused by the server).
fn parse_custom(out: &mut Vec<u8>, sql: &str) {
    let at = wire::begin(out, b'P');
    wire::cstr(out, "");
    wire::cstr(out, &sql::rewrite(sql));
    wire::i16(out, 0);
    wire::end(out, at);
    let at = wire::begin(out, b'D');
    out.push(b'S');
    wire::cstr(out, "");
    wire::end(out, at);
}

fn execute(out: &mut Vec<u8>) {
    let at = wire::begin(out, b'E');
    wire::cstr(out, "");
    wire::i32(out, 0);
    wire::end(out, at);
}

fn close_statement(out: &mut Vec<u8>, name: &str) {
    let at = wire::begin(out, b'C');
    out.push(b'S');
    wire::cstr(out, name);
    wire::end(out, at);
}

fn sync(out: &mut Vec<u8>) {
    let at = wire::begin(out, b'S');
    wire::end(out, at);
}

/// The server refused the session. Say so, and add what we know about TLS-only servers.
fn refused(e: ServerError, encrypted: bool) -> DbError {
    let m = e.message.to_lowercase();
    let wants_tls = !encrypted && (m.contains("no encryption") || m.contains("ssl") || m.contains("tls") || m.contains("insecure"));
    let mut d = e.into_db();
    d.0 = format!("postgres: the server refused the connection: {}", d.0);
    if wants_tls {
        d.0.push_str("\n  The connection was not encrypted. Add sslmode=require (or sslmode=verify-full) to the database URL to connect over TLS.");
    }
    d
}

impl PgConn {
    /// Open a connection and sign in. SCRAM-SHA-256, MD5, a cleartext password and trust are
    /// understood; which of them are accepted is `cfg.auth`. The server names the method, and
    /// on an unencrypted connection anyone who can answer for the database's address is the
    /// server: so a weaker method than the URL allows is refused before anything is sent for it.
    pub fn connect(cfg: &Config) -> Result<PgConn, DbError> {
        Self::connect_inner(cfg, None)
    }

    fn connect_inner(cfg: &Config, ca_override: Option<&Path>) -> Result<PgConn, DbError> {
        let at = format!("{}:{}", cfg.host, cfg.port);
        let addrs = (cfg.host.as_str(), cfg.port).to_socket_addrs().map_err(|e| DbError(format!("postgres: cannot resolve {at}: {e}")))?;
        let mut sock = Err(DbError(format!("postgres: {at} has no address")));
        for a in addrs {
            match TcpStream::connect_timeout(&a, cfg.connect_timeout) {
                Ok(s) => {
                    sock = Ok(s);
                    break;
                }
                Err(e) => sock = Err(DbError(format!("postgres: cannot connect to {at}: {e}"))),
            }
        }
        let mut sock = sock?;
        let _ = sock.set_nodelay(true);
        sock.set_read_timeout(Some(cfg.connect_timeout)).map_err(lost)?;
        sock.set_write_timeout(Some(cfg.connect_timeout)).map_err(lost)?;

        let (stream, encrypted) = match cfg.sslmode {
            SslMode::Disable => (Stream::Plain(sock), false),
            mode => {
                sock.write_all(&SSL_REQUEST).and_then(|()| sock.flush()).map_err(lost)?;
                let mut ans = [0u8; 1];
                sock.read_exact(&mut ans).map_err(|e| DbError(format!("postgres: {at} did not answer SSLRequest: {e}")))?;
                match ans[0] {
                    b'S' => {
                        let tls = match mode {
                            SslMode::Prefer | SslMode::Require => crate::tls::connect_no_verify(sock, &cfg.host),
                            SslMode::VerifyCa => match ca_override {
                                Some(ca) => crate::tls::connect_verify_ca_with_ca(sock, &cfg.host, Some(ca)),
                                None => crate::tls::connect_verify_ca(sock, &cfg.host),
                            },
                            SslMode::VerifyFull => match ca_override {
                                Some(ca) => crate::tls::connect_verified_with_ca(sock, &cfg.host, Some(ca)),
                                None => crate::tls::connect_verified(sock, &cfg.host),
                            },
                            SslMode::Disable => unreachable!(),
                        }
                        .map_err(|e| DbError(format!("postgres: {at}: {e}")))?;
                        (Stream::Tls(Box::new(tls)), true)
                    }
                    b'N' => match mode {
                        SslMode::Prefer => (Stream::Plain(sock), false),
                        _ => return Err(DbError(format!("postgres: {at} does not support TLS (sslmode={})", mode.as_str()))),
                    },
                    other => return Err(DbError(format!("postgres: {at} sent an unexpected SSLRequest response `{}`", other.escape_ascii()))),
                }
            }
        };

        let mut wire = Wire::new(stream);
        wire.limit = MAX_BEFORE_SIGN_IN;
        // Sign-in as a whole has the connect timeout, however much the server sends meanwhile.
        wire.deadline = Some(std::time::Instant::now() + cfg.connect_timeout);

        // The startup message has no type byte: length, protocol 3.0, then name and value pairs.
        let out = &mut wire.out;
        wire::i32(out, 0);
        wire::i32(out, 196608);
        let mut settings = vec![
            ("user", cfg.user.as_str()),
            ("database", cfg.database.as_str()),
            ("application_name", cfg.app_name.as_str()),
            // Fixed so that text results read the same everywhere and literals lex one way.
            ("client_encoding", "UTF8"),
            ("DateStyle", "ISO"),
            ("TimeZone", "UTC"),
            ("standard_conforming_strings", "on"),
        ];
        if let Some(o) = &cfg.options {
            settings.push(("options", o));
        }
        for (k, v) in settings {
            wire::cstr(out, k);
            wire::cstr(out, v);
        }
        out.push(0);
        wire::end(out, 0);
        wire.flush().map_err(lost)?;

        let hello = |e: std::io::Error| match e.kind() {
            ErrorKind::UnexpectedEof if !encrypted => DbError(format!(
                "postgres: {at} closed the connection during sign-in. If the server only accepts TLS, add sslmode=require (or sslmode=verify-full) to the database URL."
            )),
            ErrorKind::UnexpectedEof => DbError(format!("postgres: {at} closed the connection during sign-in")),
            _ => DbError(format!("postgres: no answer from {at} during sign-in: {e}")),
        };
        // Why a weaker method is refused, and the URL setting that would allow it.
        let weaker = |asks: &str, risk: &str, setting: &str| {
            DbError(format!(
                "postgres: {at} {asks}, and the database URL allows nothing weaker than {}. {risk} \
                 Have the server use scram-sha-256 for this user (pg_hba.conf, and a password stored as SCRAM), \
                 or add auth={setting} to the database URL to accept this.",
                match cfg.auth {
                    Auth::Scram => "SCRAM-SHA-256, in which the server has to prove that it knows the password too",
                    Auth::Md5 => "an MD5 answer",
                    Auth::Password | Auth::Any => "a password",
                }
            ))
        };
        let mut scram: Option<auth::Scram> = None;
        // The weakest method answered so far.
        let mut answered: Option<Auth> = None;
        let mut pid = 0;
        // The server said the client is in, after everything the URL requires of it.
        let mut signed_in = false;
        loop {
            let (tag, body) = wire.read().map_err(hello)?;
            let body = body.to_vec();
            let mut c = Cur::new(&body);
            match tag {
                b'R' => {
                    let method = c.i32()?;
                    let password = || cfg.password.as_deref().ok_or_else(|| DbError("postgres: the server asks for a password and the URL has none".into()));
                    let mut answer: Option<Vec<u8>> = None;
                    // Bound to this TLS connection is only a finished SCRAM-SHA-256-PLUS. Whoever
                    // sits between the two could otherwise ask for something weaker instead.
                    if cfg.channel_binding == super::ChannelBinding::Require
                        && (matches!(method, 3 | 5) || (method == 0 && !scram.as_ref().is_some_and(auth::Scram::verified)))
                    {
                        return Err(DbError(format!(
                            "postgres: channel_binding=require was requested, but {at} would sign the client in without it. No password was sent."
                        )));
                    }
                    match method {
                        0 => {
                            if scram.as_ref().is_some_and(|s| !s.verified()) {
                                return Err(DbError("postgres: the server skipped the end of SCRAM authentication".into()));
                            }
                            // Let in without having been asked for anything: nothing shows who answered.
                            if scram.is_none() && answered.is_none() && cfg.auth < Auth::Any {
                                return Err(weaker(
                                    "let the app in without asking for the password",
                                    "So nothing shows that it is the database the URL names: the connection is not encrypted, and whoever answers at that address could do the same and serve made-up data.",
                                    "any",
                                ));
                            }
                            signed_in = true;
                        }
                        3 => {
                            if cfg.auth < Auth::Password {
                                return Err(weaker(
                                    "asks for the password in clear text",
                                    "It was not sent: the connection is not encrypted, and whoever answers at that address would have the password.",
                                    "password",
                                ));
                            }
                            answered = Some(Auth::Password);
                            let mut m = password()?.as_bytes().to_vec();
                            m.push(0);
                            answer = Some(m);
                        }
                        5 => {
                            if cfg.auth < Auth::Md5 {
                                return Err(weaker(
                                    "asks for an MD5 answer",
                                    "It was not sent: an MD5 answer can be replayed and the password worked out from it, and it does not show that the server knows the password.",
                                    "md5",
                                ));
                            }
                            answered = Some(answered.map_or(Auth::Md5, |a| a.max(Auth::Md5)));
                            let mut m = auth::md5_password(&cfg.user, password()?, c.bytes(4)?).into_bytes();
                            m.push(0);
                            answer = Some(m);
                        }
                        10 => {
                            let offered: Vec<&[u8]> = c.rest().split(|&x| x == 0).filter(|m| !m.is_empty()).collect();
                            let peer_cb = wire.sock.tls_server_end_point();
                            let wants_plus = match cfg.channel_binding {
                                super::ChannelBinding::Disable => false,
                                super::ChannelBinding::Prefer => peer_cb.is_some() && offered.contains(&&b"SCRAM-SHA-256-PLUS"[..]),
                                super::ChannelBinding::Require => {
                                    if peer_cb.is_none() {
                                        return Err(DbError(
                                            "postgres: channel_binding=require requires TLS (add sslmode=require or verify-full to the database URL)".into(),
                                        ));
                                    }
                                    if !offered.contains(&&b"SCRAM-SHA-256-PLUS"[..]) {
                                        return Err(DbError(
                                            "postgres: channel_binding=require was requested, but the server does not offer SCRAM-SHA-256-PLUS".into(),
                                        ));
                                    }
                                    true
                                }
                            };
                            let (mech, binding): (&[u8], Option<&[u8]>) = if wants_plus {
                                (b"SCRAM-SHA-256-PLUS\0", peer_cb.as_deref())
                            } else if offered.contains(&&b"SCRAM-SHA-256"[..]) {
                                (b"SCRAM-SHA-256\0", None)
                            } else {
                                return Err(DbError("postgres: the server offers no authentication method this driver knows (it knows SCRAM-SHA-256)".into()));
                            };
                            let (mut s, first) = auth::Scram::start_with_binding("", password()?, &auth::b64(&auth::random(18)), binding);
                            // See `auth::MIN_SCRAM_ROUNDS`.
                            if cfg.host == "localhost" || cfg.host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
                                s.on_this_machine();
                            }
                            scram = Some(s);
                            let mut m = mech.to_vec();
                            m.extend_from_slice(&(first.len() as i32).to_be_bytes());
                            m.extend_from_slice(first.as_bytes());
                            answer = Some(m);
                        }
                        11 | 12 => {
                            let s = scram.as_mut().ok_or_else(|| DbError("postgres: unexpected SCRAM message from the server".into()))?;
                            let msg = String::from_utf8_lossy(c.rest()).into_owned();
                            if method == 11 {
                                answer = Some(s.respond(&msg).map_err(|e| DbError(format!("postgres: {e}")))?.into_bytes());
                            } else {
                                s.finish(&msg).map_err(|e| DbError(format!("postgres: {e}")))?;
                            }
                        }
                        other => {
                            let name = match other {
                                2 => "Kerberos".to_string(),
                                7 | 8 => "GSSAPI".to_string(),
                                9 => "SSPI".to_string(),
                                n => format!("number {n}"),
                            };
                            return Err(DbError(format!(
                                "postgres: the server asks for authentication method {name}, which this driver does not know (it knows scram-sha-256, md5, password and trust)"
                            )));
                        }
                    }
                    if let Some(m) = answer {
                        let at = wire::begin(&mut wire.out, b'p');
                        wire.out.extend_from_slice(&m);
                        wire::end(&mut wire.out, at);
                        wire.flush().map_err(lost)?;
                    }
                }
                b'K' => pid = c.i32()?,
                b'E' => return Err(refused(ServerError::parse(&body), encrypted)),
                b'Z' if signed_in => break,
                // Ready for a query, and no word that the client was signed in: taking that
                // for a sign-in would let anyone who answers at the address skip it.
                b'Z' => {
                    return Err(DbError(format!(
                        "postgres: {at} said it is ready without signing the client in. Nothing shows that it is the database the URL names, so the connection was dropped."
                    )));
                }
                // Settings, notices, and the reply to a protocol version we did not ask for.
                b'S' | b'N' | b'v' => {}
                other => return Err(DbError(format!("postgres: {at} does not answer like a PostgreSQL server (message `{}`)", other.escape_ascii()))),
            }
        }
        wire.limit = i32::MAX as usize;
        wire.deadline = None;
        wire.sock.set_read_timeout(None).map_err(lost)?;
        wire.sock.set_write_timeout(None).map_err(lost)?;
        let handed_out_at = wire.ready;
        Ok(PgConn {
            wire,
            stmts: HashMap::new(),
            next_stmt: 0,
            stmt_use_clock: 0,
            status: b'I',
            pending_begin: None,
            stopped: None,
            broken: false,
            retyped: Vec::new(),
            pid,
            handed_out_at,
            heard: None,
        })
    }

    /// True unless the server has closed this idle connection or said something on it. Asks
    /// the socket without waiting, so it costs no round trip. An idle server says nothing, so
    /// bytes waiting here are its goodbye (it is shutting down) and the connection is as good
    /// as closed. (What TLS says for itself on such a connection is no goodbye.)
    fn idle_and_open(&mut self) -> bool {
        !self.broken && self.wire.idle_and_open()
    }

    /// The server process that serves this connection.
    pub fn backend_pid(&self) -> i32 {
        self.pid
    }

    /// How many prepared statements this connection holds.
    pub fn cached_statements(&self) -> usize {
        self.stmts.len()
    }

    pub(super) fn socket(&self) -> Option<TcpStream> {
        self.wire.sock.try_clone_raw().ok()
    }

    fn usable(&self) -> Result<(), DbError> {
        if self.broken { Err(DbError("postgres: the connection is broken".into())) } else { Ok(()) }
    }

    fn send(&mut self) -> Result<(), DbError> {
        self.wire.flush().map_err(|e| {
            self.broken = true;
            lost(e)
        })
    }

    /// Record what a reply means for the connection and turn a server error into `Err`.
    fn settle(&mut self, reply: Result<Done, DbError>) -> Result<Done, DbError> {
        match reply {
            Err(e) => {
                self.broken = true;
                Err(e)
            }
            Ok(mut d) => {
                self.status = d.status;
                if let Some(heard) = &mut self.heard {
                    heard.append(&mut d.notifications);
                }
                match d.error.take() {
                    Some(e) => {
                        let e = e.into_db();
                        if self.status != b'I' && rerun(&e) && self.stopped.is_none() {
                            self.stopped = Some(e.clone());
                        }
                        Err(e)
                    }
                    None if d.invalid_text => Err(DbError(
                        "a text value in the result is not valid UTF-8, so it was not read (it would come back altered). The database holds bytes some other program stored; repair them there".into(),
                    )),
                    None => Ok(d),
                }
            }
        }
    }

    /// The simple query protocol: any number of statements, no parameters.
    fn simple(&mut self, sql: &str) -> Result<Done, DbError> {
        self.usable()?;
        if sql.contains('\0') {
            return Err(DbError("postgres: SQL cannot contain a zero byte".into()));
        }
        let out = &mut self.wire.out;
        out.clear();
        let at = wire::begin(out, b'Q');
        wire::cstr(out, sql);
        if out.len() > MAX_BYTES {
            return Err(DbError("postgres: the SQL text is larger than 1 GB".into()));
        }
        wire::end(out, at);
        self.send()?;
        let reply = collect(&mut self.wire, None);
        self.settle(reply)
    }

    /// Send the BEGIN that `begin` only noted.
    fn flush_begin(&mut self) -> Result<(), DbError> {
        if let Some(sql) = self.pending_begin.take() {
            self.simple(sql)?;
        }
        Ok(())
    }

    /// Evict the least-recently-used prepared statements (excluding any in `keep_sqls`) and
    /// append `Close` (`'C'`, `'S'`, name) messages directly to `self.wire.out` so they travel
    /// in the same pipelined round trip as the `Parse` messages that follow.
    fn evict_lru_into_out(&mut self, keep_sqls: &[&str], need_free: usize) {
        let target = need_free.max(EVICT_BATCH).min(self.stmts.len());
        if target == 0 {
            return;
        }
        let mut victims: Vec<(u64, String)> =
            self.stmts.iter().filter(|(k, _)| !keep_sqls.contains(&k.as_str())).map(|(k, st)| (st.use_seq, k.clone())).collect();
        victims.sort_unstable_by_key(|(seq, _)| *seq);
        for (_, sql_key) in victims.into_iter().take(target) {
            if let Some(st) = self.stmts.remove(&sql_key) {
                close_statement(&mut self.wire.out, &st.name);
            }
        }
    }

    /// Parse and describe a statement and put it in the cache.
    fn prepare(&mut self, sql: &str) -> Result<(), DbError> {
        if sql.contains('\0') {
            return Err(DbError("postgres: SQL cannot contain a zero byte".into()));
        }
        self.wire.out.clear();
        // Skip eviction in a failed transaction. Parse below reports that state.
        if self.stmts.len() >= MAX_STATEMENTS && self.status != b'E' {
            self.evict_lru_into_out(&[sql], 1);
        }
        self.next_stmt += 1;
        let name = format!("e{}", self.next_stmt);
        let text = sql::rewrite(sql);
        let out = &mut self.wire.out;
        let at = wire::begin(out, b'P');
        wire::cstr(out, &name);
        wire::cstr(out, &text);
        // No parameter types: the server works them out from the statement.
        wire::i16(out, 0);
        if out.len() - at > MAX_BYTES {
            return Err(DbError("postgres: the SQL text is larger than 1 GB".into()));
        }
        wire::end(out, at);
        let at = wire::begin(out, b'D');
        out.push(b'S');
        wire::cstr(out, &name);
        wire::end(out, at);
        sync(out);
        self.send()?;
        let reply = collect(&mut self.wire, None);
        let d = self.settle(reply)?;
        let returns_rows = d.cols.is_some();
        let bool_params = d.params.unwrap_or_default();
        self.stmt_use_clock += 1;
        let use_seq = self.stmt_use_clock;
        self.stmts.insert(sql.to_string(), Stmt { name, bool_params, cols: d.cols.unwrap_or_default(), returns_rows, use_seq });
        Ok(())
    }

    /// Flush a batch of Close messages on exceptional paths. Close is valid
    /// even in a failed transaction. Preserve the original query error and
    /// discard a connection that could not synchronize its statement cache.
    fn finish_closes(&mut self) {
        if self.broken || self.wire.out.is_empty() {
            return;
        }
        sync(&mut self.wire.out);
        if self.send().is_ok() {
            let reply = collect(&mut self.wire, None);
            if self.settle(reply).is_err() {
                self.broken = true;
            }
        }
    }

    fn forget<'a>(&mut self, sqls: impl IntoIterator<Item = &'a str>) {
        self.wire.out.clear();
        for sql in sqls {
            let raw = sql.strip_prefix(crate::db::CUSTOM_PLAN_PREFIX).unwrap_or(sql);
            if let Some(st) = self.stmts.remove(raw) {
                close_statement(&mut self.wire.out, &st.name);
            }
        }
        self.finish_closes();
    }

    fn run_once(&mut self, sql: &str, args: &[Val], mode: Mode) -> Result<Done, DbError> {
        let (custom, raw_sql) = match sql.strip_prefix(crate::db::CUSTOM_PLAN_PREFIX) {
            Some(s) => (true, s),
            None => (false, sql),
        };
        if !self.stmts.contains_key(raw_sql) {
            self.prepare(raw_sql)?;
        }
        self.stmt_use_clock += 1;
        let seq = self.stmt_use_clock;
        if let Some(st) = self.stmts.get_mut(raw_sql) {
            st.use_seq = seq;
        }
        let st = &self.stmts[raw_sql];
        if st.bool_params.len() != args.len() {
            return Err(DbError(format!("the statement has {} parameters and {} values were given: {raw_sql}", st.bool_params.len(), args.len())));
        }
        if mode == Mode::Insert && !st.returns_rows {
            return Err(DbError(format!(
                "this INSERT returns nothing, so there is no new id to give back. PostgreSQL has no \"last inserted id\": end the statement with `RETURNING id`. Statement: {raw_sql}"
            )));
        }
        let out = &mut self.wire.out;
        out.clear();
        if let Some(begin_sql) = self.pending_begin {
            // The BEGIN rides in front of the first statement: one round trip instead of two.
            // Both are in one Sync group, so if the BEGIN fails the statement is skipped.
            let at = wire::begin(out, b'P');
            wire::cstr(out, "");
            wire::cstr(out, begin_sql);
            wire::i16(out, 0);
            wire::end(out, at);
            bind(out, "", &[], &[])?;
            execute(out);
        }
        if custom {
            parse_custom(out, raw_sql);
            bind(out, "", args, &st.bool_params)?;
        } else {
            bind(out, &st.name, args, &st.bool_params)?;
        }
        execute(out);
        sync(out);
        self.pending_begin = None;
        if let Err(e) = self.wire.flush() {
            self.broken = true;
            return Err(lost(e));
        }
        let reply = collect(&mut self.wire, if mode == Mode::Exec { None } else { Some(&st.cols) });
        if custom && let Ok(d) = &reply {
            self.learn(raw_sql, d.params.as_deref());
        }
        self.settle(reply)
    }

    /// The parameters of a statement that was parsed again for this call are of these types.
    /// When they are not those the values were written for, the statement is noted: it has to
    /// be prepared again before its next use.
    fn learn(&mut self, raw_sql: &str, params: Option<&[bool]>) {
        if let Some(params) = params
            && self.stmts.get(raw_sql).is_some_and(|st| st.bool_params != params)
        {
            self.retyped.push(raw_sql.to_string());
        }
    }

    /// Forget the statements `learn` noted. True when there were any.
    fn forget_retyped(&mut self) -> bool {
        if self.retyped.is_empty() {
            return false;
        }
        let sqls = std::mem::take(&mut self.retyped);
        self.forget(sqls.iter().map(String::as_str));
        true
    }

    fn run(&mut self, sql: &str, args: &[Val], mode: Mode) -> Result<Done, DbError> {
        self.usable()?;
        let alone = self.status == b'I' && self.pending_begin.is_none();
        let first = self.run_once(sql, args, mode);
        // A value was written for a type its parameter no longer has. If the server refused
        // it, nothing was done.
        let retyped = self.forget_retyped();
        match first {
            Err(e) if retyped && alone && !self.broken && e.0.starts_with("SQLSTATE ") => {
                let again = self.run_once(sql, args, mode);
                self.forget_retyped();
                again
            }
            Err(e) if stale(&e) => {
                // The table changed under a cached statement, or the server lost it. Outside a
                // transaction nothing was done, so prepare again and run once more.
                self.forget([sql]);
                if alone && !self.broken { self.run_once(sql, args, mode) } else { Err(e) }
            }
            r => r,
        }
    }

    /// Prepare all SQL statements not already cached in one single pipelined Sync round trip.
    fn prepare_many(&mut self, sqls: &[&str]) -> Result<(), DbError> {
        let mut missing: Vec<&str> = Vec::new();
        for &sql in sqls {
            if sql.contains('\0') {
                return Err(DbError("postgres: SQL cannot contain a zero byte".into()));
            }
            if !self.stmts.contains_key(sql) && !missing.contains(&sql) {
                missing.push(sql);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        self.wire.out.clear();
        if self.stmts.len() + missing.len() > MAX_STATEMENTS && self.status != b'E' {
            let need_free = (self.stmts.len() + missing.len()).saturating_sub(MAX_STATEMENTS);
            self.evict_lru_into_out(sqls, need_free);
        }
        let mut names: Vec<String> = Vec::with_capacity(missing.len());
        let out = &mut self.wire.out;
        for &sql in &missing {
            self.next_stmt += 1;
            let name = format!("e{}", self.next_stmt);
            let text = sql::rewrite(sql);
            let at = wire::begin(out, b'P');
            wire::cstr(out, &name);
            wire::cstr(out, &text);
            wire::i16(out, 0);
            if out.len() - at > MAX_BYTES {
                return Err(DbError("postgres: the SQL text is larger than 1 GB".into()));
            }
            wire::end(out, at);
            let at = wire::begin(out, b'D');
            out.push(b'S');
            wire::cstr(out, &name);
            wire::end(out, at);
            names.push(name);
        }
        sync(out);
        self.send()?;

        let mut prepared = 0;
        let mut d = Done::default();
        let mut param_sets: Vec<Vec<bool>> = Vec::with_capacity(missing.len());
        let mut col_sets: Vec<(Vec<Kind>, bool)> = Vec::with_capacity(missing.len());
        let read: Result<(), DbError> = (|| {
            loop {
                let (tag, body) = self.wire.read().map_err(lost)?;
                match tag {
                    b'Z' => {
                        d.status = body.first().copied().unwrap_or(b'I');
                        return Ok(());
                    }
                    b't' => param_sets.push(bool_params(body)?),
                    b'T' => col_sets.push((row_kinds(body)?, true)),
                    b'n' => col_sets.push((Vec::new(), false)),
                    b'E' => {
                        let e = ServerError::parse(body);
                        if e.fatal() {
                            return Err(e.into_db());
                        }
                        d.error.get_or_insert(e);
                    }
                    b'A' => {
                        let mut c = Cur::new(body);
                        c.i32()?;
                        c.cstr()?;
                        d.notifications.push(String::from_utf8_lossy(c.cstr()?).into_owned());
                    }
                    b'1' => prepared += 1,
                    b'2' | b'3' | b'N' | b'S' | b'I' | b's' | b'H' | b'd' | b'c' | b'K' => {}
                    other => return Err(DbError(format!("postgres: unexpected message `{}` from the server", other.escape_ascii()))),
                }
            }
        })();
        let settled = self.settle(read.map(|()| d));
        if settled.is_err() || param_sets.len() != missing.len() || col_sets.len() != missing.len() {
            // An error skips later messages up to Sync. Earlier successful
            // Parses already created session-scoped statements on the server.
            self.wire.out.clear();
            for name in names.iter().take(prepared) {
                close_statement(&mut self.wire.out, name);
            }
            self.finish_closes();
            settled?;
            return Err(DbError(format!(
                "postgres: pipeline prepare expected {} descriptions, got {} params and {} rows",
                missing.len(),
                param_sets.len(),
                col_sets.len()
            )));
        }
        for (((sql, name), bool_params), (cols, returns_rows)) in missing.into_iter().zip(names).zip(param_sets).zip(col_sets) {
            self.stmt_use_clock += 1;
            let use_seq = self.stmt_use_clock;
            self.stmts.insert(sql.to_string(), Stmt { name, bool_params, cols, returns_rows, use_seq });
        }
        Ok(())
    }

    fn run_pipeline_once(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let parsed: Vec<(bool, &str, &[Val])> = queries
            .iter()
            .map(|(s, a)| match s.strip_prefix(crate::db::CUSTOM_PLAN_PREFIX) {
                Some(raw) => (true, raw, *a),
                None => (false, *s, *a),
            })
            .collect();
        let sqls: Vec<&str> = parsed.iter().map(|(_, s, _)| *s).collect();
        self.prepare_many(&sqls)?;
        for (_, raw_sql, args) in &parsed {
            self.stmt_use_clock += 1;
            let seq = self.stmt_use_clock;
            if let Some(st) = self.stmts.get_mut(*raw_sql) {
                st.use_seq = seq;
            }
            let st = &self.stmts[*raw_sql];
            if st.bool_params.len() != args.len() {
                return Err(DbError(format!("the statement has {} parameters and {} values were given: {raw_sql}", st.bool_params.len(), args.len())));
            }
        }
        let out = &mut self.wire.out;
        out.clear();
        let mut skip_begin_complete = false;
        if let Some(sql) = self.pending_begin {
            let at = wire::begin(out, b'P');
            wire::cstr(out, "");
            wire::cstr(out, sql);
            wire::i16(out, 0);
            wire::end(out, at);
            bind(out, "", &[], &[])?;
            execute(out);
            skip_begin_complete = true;
        }
        for (custom, raw_sql, args) in &parsed {
            let st = &self.stmts[*raw_sql];
            if *custom {
                parse_custom(out, raw_sql);
                bind(out, "", args, &st.bool_params)?;
            } else {
                bind(out, &st.name, args, &st.bool_params)?;
            }
            execute(out);
        }
        sync(out);
        self.pending_begin = None;
        if let Err(e) = self.wire.flush() {
            self.broken = true;
            return Err(lost(e));
        }

        let mut results: Vec<Vec<Vec<Val>>> = (0..queries.len()).map(|_| Vec::new()).collect();
        let mut idx = 0usize;
        // What the server says of the statement at `idx` for this very answer (`parse_custom`).
        let mut fresh: Option<Vec<Kind>> = None;
        let mut told: Vec<(usize, Vec<bool>)> = Vec::new();
        let mut d = Done::default();
        let read: Result<(), DbError> = (|| {
            loop {
                let (tag, body) = self.wire.read().map_err(lost)?;
                match tag {
                    b'Z' => {
                        d.status = body.first().copied().unwrap_or(b'I');
                        return Ok(());
                    }
                    b'D' => {
                        if let Some((_, raw_sql, _)) = parsed.get(idx) {
                            let kinds = fresh.as_deref().unwrap_or(&self.stmts[*raw_sql].cols);
                            let mut c = Cur::new(body);
                            let n = c.i16()? as u16 as usize;
                            let mut row = Vec::with_capacity(n);
                            for i in 0..n {
                                let len = c.i32()?;
                                row.push(if len < 0 {
                                    Val::Null
                                } else {
                                    decode(kinds.get(i).copied().unwrap_or(Kind::Text), c.bytes(len as usize)?).unwrap_or_else(|| {
                                        d.invalid_text = true;
                                        Val::Null
                                    })
                                });
                            }
                            results[idx].push(row);
                        }
                    }
                    b'C' | b'I' => {
                        if skip_begin_complete {
                            skip_begin_complete = false;
                        } else {
                            idx += 1;
                            fresh = None;
                        }
                    }
                    b'T' => fresh = Some(row_kinds(body)?),
                    b't' => told.push((idx, bool_params(body)?)),
                    b'E' => {
                        let e = ServerError::parse(body);
                        if e.fatal() {
                            return Err(e.into_db());
                        }
                        d.error.get_or_insert(e);
                    }
                    b'A' => {
                        let mut c = Cur::new(body);
                        c.i32()?;
                        c.cstr()?;
                        d.notifications.push(String::from_utf8_lossy(c.cstr()?).into_owned());
                    }
                    b'G' | b'W' => {
                        let at = wire::begin(&mut self.wire.out, b'f');
                        wire::cstr(&mut self.wire.out, "COPY FROM STDIN is not supported by this driver");
                        wire::end(&mut self.wire.out, at);
                        self.wire.flush().map_err(lost)?;
                    }
                    b'1' | b'2' | b'3' | b'n' | b'N' | b'S' | b's' | b'H' | b'd' | b'c' | b'K' => {}
                    other => return Err(DbError(format!("postgres: unexpected message `{}` from the server", other.escape_ascii()))),
                }
            }
        })();
        for (at, params) in told {
            if let Some((_, raw_sql, _)) = parsed.get(at) {
                self.learn(raw_sql, Some(&params));
            }
        }
        self.settle(read.map(|()| d))?;
        Ok(results)
    }

    fn run_pipeline(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
        self.usable()?;
        if queries.len() <= 1 {
            return match queries {
                [] => Ok(Vec::new()),
                [(sql, args)] => Ok(vec![self.run(sql, args, Mode::Query)?.rows]),
                _ => unreachable!(),
            };
        }
        let alone = self.status == b'I' && self.pending_begin.is_none();
        let first = self.run_pipeline_once(queries);
        let retyped = self.forget_retyped();
        let result = match first {
            Err(e) if retyped && alone && !self.broken && e.0.starts_with("SQLSTATE ") => {
                let again = self.run_pipeline_once(queries);
                self.forget_retyped();
                again
            }
            Err(e) if stale(&e) => {
                self.forget(queries.iter().map(|(sql, _)| *sql));
                if alone && !self.broken { self.run_pipeline_once(queries) } else { Err(e) }
            }
            r => r,
        };
        // All statements in a pipeline stay pinned until the last row is
        // decoded. An unusually wide pipeline can exceed the normal bound.
        if self.stmts.len() > MAX_STATEMENTS && !self.broken {
            self.wire.out.clear();
            self.evict_lru_into_out(&[], self.stmts.len() - MAX_STATEMENTS);
            self.finish_closes();
        }
        result
    }

    /// Wait up to `idle` for notifications on the channels this connection listens to.
    /// Returns the payloads that arrived, none when the time passed quietly.
    pub(super) fn notifications(&mut self, idle: Duration) -> Result<Vec<String>, DbError> {
        self.usable()?;
        self.wire.sock.set_read_timeout(Some(idle)).map_err(lost)?;
        let mut got = Vec::new();
        loop {
            // Block for the first one, then take whatever arrived with it.
            let (tag, body) = if got.is_empty() {
                match self.wire.read() {
                    Ok(m) => m,
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(got),
                    Err(e) => {
                        self.broken = true;
                        return Err(lost(e));
                    }
                }
            } else {
                match self.wire.read_buffered() {
                    Ok(Some(m)) => m,
                    Ok(None) => return Ok(got),
                    Err(e) => {
                        self.broken = true;
                        return Err(lost(e));
                    }
                }
            };
            match tag {
                b'A' => {
                    let mut c = Cur::new(body);
                    c.i32()?;
                    c.cstr()?;
                    got.push(String::from_utf8_lossy(c.cstr()?).into_owned());
                }
                // An error on an idle connection is the server saying goodbye.
                b'E' => {
                    let e = ServerError::parse(body).into_db();
                    self.broken = true;
                    return Err(e);
                }
                _ => {}
            }
        }
    }

    /// Ask the server for a sign of life within `patience`. Notifications that arrive on the way are returned.
    pub(super) fn ping(&mut self, patience: Duration) -> Result<Vec<String>, DbError> {
        self.usable()?;
        self.wire.sock.set_read_timeout(Some(patience)).map_err(lost)?;
        self.wire.sock.set_write_timeout(Some(patience)).map_err(lost)?;
        Ok(self.simple("")?.notifications)
    }
}

/// One result column as the server describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct DescribedCol {
    pub name: String,
    /// The table the column comes straight from, as an OID; 0 for a computed column.
    pub table: u32,
    /// The column's number in that table; 0 for a computed column.
    pub column: i16,
    /// The type OID.
    pub ty: u32,
}

/// What the server says about a statement without running it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Described {
    /// The type OID the server worked out for each parameter.
    pub params: Vec<u32>,
    /// The result columns; empty for a statement that returns no rows.
    pub cols: Vec<DescribedCol>,
    /// Notices and log messages the server sent while parsing, each as `(message, detail)`.
    pub notices: Vec<(String, String)>,
}

impl PgConn {
    /// Parse a statement and describe it: parameter types, result columns, and whatever the
    /// server said on the way. Nothing runs and nothing is kept in the statement cache.
    /// This is what `kumi check` reads; a running app never calls it.
    pub fn describe(&mut self, sql: &str) -> Result<Described, DbError> {
        self.usable()?;
        self.flush_begin()?;
        if sql.contains('\0') {
            return Err(DbError("postgres: SQL cannot contain a zero byte".into()));
        }
        let text = sql::rewrite(sql);
        let out = &mut self.wire.out;
        out.clear();
        let at = wire::begin(out, b'P');
        wire::cstr(out, "");
        wire::cstr(out, &text);
        wire::i16(out, 0);
        if out.len() > MAX_BYTES {
            return Err(DbError("postgres: the SQL text is larger than 1 GB".into()));
        }
        wire::end(out, at);
        let at = wire::begin(out, b'D');
        out.push(b'S');
        wire::cstr(out, "");
        wire::end(out, at);
        sync(out);
        self.send()?;
        let mut d = Described::default();
        let mut error: Option<ServerError> = None;
        let read = (|| -> Result<(), DbError> {
            loop {
                let (tag, body) = self.wire.read().map_err(lost)?;
                let mut c = Cur::new(body);
                match tag {
                    b'Z' => {
                        self.status = body.first().copied().unwrap_or(b'I');
                        return Ok(());
                    }
                    b't' => {
                        for _ in 0..c.i16()? as u16 {
                            d.params.push(c.i32()? as u32);
                        }
                    }
                    b'T' => {
                        for _ in 0..c.i16()? as u16 {
                            let name = String::from_utf8_lossy(c.cstr()?).into_owned();
                            let table = c.i32()? as u32;
                            let column = c.i16()?;
                            let ty = c.i32()? as u32;
                            c.i16()?;
                            c.i32()?;
                            c.i16()?;
                            d.cols.push(DescribedCol { name, table, column, ty });
                        }
                    }
                    b'N' => {
                        let n = ServerError::parse(body);
                        d.notices.push((n.message, n.detail.unwrap_or_default()));
                    }
                    b'E' => {
                        let e = ServerError::parse(body);
                        if e.fatal() {
                            return Err(e.into_db());
                        }
                        error.get_or_insert(e);
                    }
                    _ => {}
                }
            }
        })();
        if let Err(e) = read {
            self.broken = true;
            return Err(e);
        }
        match error {
            Some(e) => Err(e.into_db()),
            None => Ok(d),
        }
    }
}

/// A cached statement the server no longer has, or whose result type changed under it (another
/// process migrated the table). The statement did not run.
pub(super) fn stale(e: &DbError) -> bool {
    e.0.starts_with("SQLSTATE 26000:") || (e.0.starts_with("SQLSTATE 0A000:") && e.0.contains("cached plan must not change result type"))
}

/// True when the right answer to this error is to roll back and run the whole transaction
/// again: the server stopped it for colliding with another one (`retryable`), or a statement
/// it had cached went stale, which the next attempt prepares afresh. Nothing was changed.
pub(super) fn rerun(e: &DbError) -> bool {
    super::retryable(e) || stale(e)
}

impl PgConn {
    /// Keep (`true`) or stop keeping the notifications that arrive on this connection with
    /// the replies to its own statements, for `take_topics`. A connection that listens on its
    /// schema's channel hears what it commits itself: that is how a generated test learns what
    /// a call pushes, from the same triggers a server's listener hears.
    pub(crate) fn hear(&mut self, on: bool) {
        self.heard = on.then(Vec::new);
    }
}

impl Conn for PgConn {
    fn take_topics(&mut self) -> Vec<String> {
        if self.heard.is_none() {
            return Vec::new();
        }
        // A notification is delivered when the transaction is over; one that was still on its
        // way when the commit was answered arrives with the answer to this empty statement.
        let _ = self.simple("");
        self.heard.as_mut().map(std::mem::take).unwrap_or_default()
    }

    fn begin(&mut self, write: bool) -> Result<(), DbError> {
        self.usable()?;
        if self.pending_begin.is_some() || self.status != b'I' {
            return Err(DbError("begin: a transaction is already open on this connection".into()));
        }
        self.pending_begin = Some(if write { BEGIN_WRITE } else { BEGIN_READ });
        self.stopped = None;
        Ok(())
    }

    fn begin_read_committed(&mut self, write: bool) -> Result<(), DbError> {
        self.usable()?;
        if self.pending_begin.is_some() || self.status != b'I' {
            return Err(DbError("begin: a transaction is already open on this connection".into()));
        }
        self.pending_begin = Some(if write { BEGIN_WRITE_RC } else { BEGIN_READ_RC });
        self.stopped = None;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), DbError> {
        if self.pending_begin.take().is_some() {
            // Nothing ran in this transaction, so the server never heard of it.
            return Ok(());
        }
        self.usable()?;
        if self.status == b'I' {
            return Err(DbError("commit: no transaction is open on this connection".into()));
        }
        if self.simple("COMMIT")?.rolled_back {
            return Err(DbError("the transaction was rolled back, not committed: a statement in it had failed".into()));
        }
        Ok(())
    }

    fn rollback(&mut self) -> Result<(), DbError> {
        if self.pending_begin.take().is_some() {
            return Ok(());
        }
        self.usable()?;
        if self.status == b'I' {
            return Ok(());
        }
        self.simple("ROLLBACK").map(|_| ())
    }

    fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
        self.run(sql, args, Mode::Exec).map(|d| d.affected)
    }

    fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
        let d = self.run(sql, args, Mode::Insert)?;
        match d.rows.first().and_then(|r| r.first()) {
            Some(Val::Int(id)) => Ok(*id),
            Some(other) => Err(DbError(format!("the first RETURNING column of an INSERT must be the integer id, got {other:?}: {sql}"))),
            None => Err(DbError(format!("the INSERT stored no row, so there is no id: {sql}"))),
        }
    }

    fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
        self.run(sql, args, Mode::Query).map(|d| d.rows)
    }

    fn query_pipeline(&mut self, queries: &[(&str, &[Val])]) -> Result<Vec<Vec<Vec<Val>>>, DbError> {
        self.run_pipeline(queries)
    }

    fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        self.flush_begin()?;
        self.simple(sql).map(|_| ())
    }

    fn broken(&self) -> bool {
        self.broken
    }

    fn checkout(&mut self, probe: bool) -> bool {
        if probe && !self.idle_and_open() {
            self.broken = true;
            return false;
        }
        self.wire.trim_buffers();
        self.handed_out_at = self.wire.ready;
        !self.broken
    }

    fn untouched(&self) -> bool {
        self.broken && self.wire.ready == self.handed_out_at
    }

    fn take_stopped(&mut self) -> Option<DbError> {
        self.stopped.take()
    }
}

impl Drop for PgConn {
    fn drop(&mut self) {
        if !self.broken {
            // Terminate: lets the server close the session at once instead of noticing a dead socket.
            self.wire.out.clear();
            let at = wire::begin(&mut self.wire.out, b'X');
            wire::end(&mut self.wire.out, at);
            let _ = self.wire.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_parse_to_the_edges() {
        assert_eq!(parse_i64(b"0"), Some(0));
        assert_eq!(parse_i64(b"-7"), Some(-7));
        assert_eq!(parse_i64(b"9223372036854775807"), Some(i64::MAX));
        assert_eq!(parse_i64(b"-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_i64(b"9223372036854775808"), None);
        assert_eq!(parse_i64(b"12.50"), None);
        assert_eq!(parse_i64(b"-"), None);
        assert_eq!(parse_i64(b""), None);
        assert_eq!(parse_i64(b"NaN"), None);
    }

    #[test]
    fn values_decode_by_kind() {
        assert_eq!(decode(Kind::Bool, b"t"), Some(Val::Int(1)));
        assert_eq!(decode(Kind::Bool, b"f"), Some(Val::Int(0)));
        assert_eq!(decode(Kind::Int, b"42"), Some(Val::Int(42)));
        assert_eq!(decode(Kind::Whole, b"42"), Some(Val::Int(42)));
        assert_eq!(decode(Kind::Whole, b"42.0"), Some(Val::Text("42.0".into())));
        assert_eq!(decode(Kind::Whole, b"99999999999999999999"), Some(Val::Text("99999999999999999999".into())));
        assert_eq!(decode(Kind::Text, b"42"), Some(Val::Text("42".into())));
        // Bytes that are not UTF-8 are not handed back repaired.
        assert_eq!(decode(Kind::Text, b"caf\xe9"), None);
    }

    fn send_msg(w: &mut dyn Write, tag: u8, body: &[u8]) {
        let len = (body.len() + 4) as u32;
        let _ = w.write_all(&[tag]);
        let _ = w.write_all(&len.to_be_bytes());
        let _ = w.write_all(body);
        let _ = w.flush();
    }

    fn read_startup_and_auth(rw: &mut (impl Read + Write), password: &str) {
        // Read StartupMessage (length + protocol 3.0 + params).
        let mut len_b = [0u8; 4];
        if rw.read_exact(&mut len_b).is_err() {
            return;
        }
        let len = u32::from_be_bytes(len_b) as usize;
        let mut body = vec![0u8; len.saturating_sub(4)];
        if rw.read_exact(&mut body).is_err() {
            return;
        }
        assert_eq!(&body[..4], &196608i32.to_be_bytes());

        // Offer SCRAM-SHA-256 (AuthenticationSASL = 10).
        let mut sasl = 10i32.to_be_bytes().to_vec();
        sasl.extend_from_slice(b"SCRAM-SHA-256\0\0");
        send_msg(rw, b'R', &sasl);

        // Read SASLInitialResponse ('p').
        let mut hdr = [0u8; 5];
        if rw.read_exact(&mut hdr).is_err() {
            return;
        }
        assert_eq!(hdr[0], b'p');
        let plen = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize - 4;
        let mut pbody = vec![0u8; plen];
        if rw.read_exact(&mut pbody).is_err() {
            return;
        }
        let nul = pbody.iter().position(|&b| b == 0).unwrap();
        assert_eq!(&pbody[..nul], b"SCRAM-SHA-256");
        let first_len = u32::from_be_bytes([pbody[nul + 1], pbody[nul + 2], pbody[nul + 3], pbody[nul + 4]]) as usize;
        let client_first = std::str::from_utf8(&pbody[nul + 5..nul + 5 + first_len]).unwrap().to_string();
        let client_first_bare = client_first.strip_prefix("n,,").unwrap();
        let c_nonce = client_first_bare.split(',').find_map(|p| p.strip_prefix("r=")).unwrap();

        // Send AuthenticationSASLContinue (11).
        let salt = b"salty-test-bytes";
        let rounds = 4096u32;
        let full_nonce = format!("{c_nonce}SERVERNONCE12345");
        let server_first = format!("r={full_nonce},s={},i={rounds}", auth::b64(salt));
        let mut cont = 11i32.to_be_bytes().to_vec();
        cont.extend_from_slice(server_first.as_bytes());
        send_msg(rw, b'R', &cont);

        // Read SASLResponse ('p').
        if rw.read_exact(&mut hdr).is_err() {
            return;
        }
        let plen = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize - 4;
        let mut pbody = vec![0u8; plen];
        if rw.read_exact(&mut pbody).is_err() {
            return;
        }
        let client_final = std::str::from_utf8(&pbody).unwrap();
        let without_proof = client_final.rsplit_once(",p=").unwrap().0;
        let auth_msg = format!("{client_first_bare},{server_first},{without_proof}");
        let salted = auth::pbkdf2(password.as_bytes(), salt, rounds);
        let server_key = crate::sha::hmac(&salted, b"Server Key");
        let server_sig = crate::sha::hmac(&server_key, auth_msg.as_bytes());

        // Send AuthenticationSASLFinal (12), AuthenticationOk (0), ReadyForQuery ('Z').
        let mut fin = 12i32.to_be_bytes().to_vec();
        fin.extend_from_slice(format!("v={}", auth::b64(&server_sig)).as_bytes());
        send_msg(rw, b'R', &fin);
        send_msg(rw, b'R', &0i32.to_be_bytes());
        send_msg(rw, b'Z', b"I");

        // Handle one simple query ('Q') or terminate ('X').
        while rw.read_exact(&mut hdr).is_ok() {
            let tag = hdr[0];
            let mlen = u32::from_be_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize - 4;
            let mut mbody = vec![0u8; mlen];
            if rw.read_exact(&mut mbody).is_err() {
                break;
            }
            if tag == b'X' {
                break;
            }
            if tag == b'Q' {
                // Reply CommandComplete + ReadyForQuery for batch("SELECT 1").
                send_msg(rw, b'C', b"SELECT 1\0");
                send_msg(rw, b'Z', b"I");
            }
        }
    }

    fn mock_pg_server(accept_ssl: bool, password: &'static str) -> (u16, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let cfg = crate::tls::test_support::server_config();
        let handle = std::thread::spawn(move || {
            let Ok((mut sock, _)) = listener.accept() else { return };
            let mut req = [0u8; 8];
            if sock.read_exact(&mut req).is_err() {
                return;
            }
            assert_eq!(req, SSL_REQUEST);
            if accept_ssl {
                if sock.write_all(b"S").is_err() || sock.flush().is_err() {
                    return;
                }
                let conn = rustls::ServerConnection::new(cfg).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, sock);
                read_startup_and_auth(&mut tls, password);
            } else {
                let _ = sock.write_all(b"N");
                let _ = sock.flush();
                read_startup_and_auth(&mut sock, password);
            }
        });
        (port, handle)
    }

    #[test]
    fn postgres_ssl_request_and_scram_over_tls() {
        let ca = crate::tls::test_support::ca_file();

        // sslmode=require over TLS with SCRAM-SHA-256 auth + query.
        let (port, h) = mock_pg_server(true, "s3cret");
        let cfg = Config::parse(&format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=require")).unwrap();
        let mut conn = PgConn::connect(&cfg).unwrap();
        assert!(matches!(conn.wire.sock, Stream::Tls(_)));
        conn.batch("SELECT 1").unwrap();
        drop(conn);
        h.join().unwrap();

        // sslmode=verify-full succeeds with trusted CA and matching host ("localhost" / "127.0.0.1").
        let (port, h) = mock_pg_server(true, "s3cret");
        let cfg = Config::parse(&format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=verify-full")).unwrap();
        let mut conn = PgConn::connect_inner(&cfg, Some(&ca)).unwrap();
        assert!(matches!(conn.wire.sock, Stream::Tls(_)));
        conn.batch("SELECT 1").unwrap();
        drop(conn);
        h.join().unwrap();

        // sslmode=verify-full fails without the custom CA.
        let (port, h) = mock_pg_server(true, "s3cret");
        let cfg = Config::parse(&format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=verify-full")).unwrap();
        let err = PgConn::connect_inner(&cfg, None).err().unwrap().0;
        assert!(err.contains("tls:"), "{err}");
        let _ = h.join();

        // sslmode=prefer upgrades on 'S' and falls back to plain on 'N'.
        let (port, h) = mock_pg_server(true, "s3cret");
        let cfg = Config::parse(&format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=prefer")).unwrap();
        let mut conn = PgConn::connect(&cfg).unwrap();
        assert!(matches!(conn.wire.sock, Stream::Tls(_)));
        conn.batch("SELECT 1").unwrap();
        drop(conn);
        h.join().unwrap();

        let (port, h) = mock_pg_server(false, "s3cret");
        let cfg = Config::parse(&format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=prefer")).unwrap();
        let mut conn = PgConn::connect(&cfg).unwrap();
        assert!(matches!(conn.wire.sock, Stream::Plain(_)));
        conn.batch("SELECT 1").unwrap();
        drop(conn);
        h.join().unwrap();

        // sslmode=require fails clearly when server responds 'N'.
        let (port, h) = mock_pg_server(false, "s3cret");
        let cfg = Config::parse(&format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=require")).unwrap();
        let err = PgConn::connect(&cfg).err().unwrap().0;
        assert!(err.contains("does not support TLS (sslmode=require)"), "{err}");
        let _ = h.join();
    }

    /// A client on TLS and its server, which does `idle` with the connection each time the
    /// returned function is called, and answers a query in between. The client has read all that
    /// was said before by then: what `idle` sends does not come in with an answer.
    fn idle_server(idle: fn(&mut rustls::StreamOwned<rustls::ServerConnection, TcpStream>) -> bool) -> (PgConn, impl Fn()) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done, when) = std::sync::mpsc::channel();
        let (go, next) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            sock.read_exact(&mut [0u8; 8]).unwrap();
            sock.write_all(b"S").unwrap();
            let conn = rustls::ServerConnection::new(crate::tls::test_support::server_config()).unwrap();
            let mut tls = rustls::StreamOwned::new(conn, sock);
            let mut len = [0u8; 4];
            tls.read_exact(&mut len).unwrap();
            tls.read_exact(&mut vec![0u8; u32::from_be_bytes(len) as usize - 4]).unwrap();
            send_msg(&mut tls, b'R', &0i32.to_be_bytes());
            send_msg(&mut tls, b'Z', b"I");
            let answer = |tls: &mut rustls::StreamOwned<rustls::ServerConnection, TcpStream>| {
                let mut head = [0u8; 5];
                if tls.read_exact(&mut head).is_err() || head[0] != b'Q' {
                    return false;
                }
                let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize - 4;
                tls.read_exact(&mut vec![0u8; len]).unwrap();
                send_msg(tls, b'C', b"SELECT 1\0");
                send_msg(tls, b'Z', b"I");
                true
            };
            while answer(&mut tls) && next.recv().is_ok() {
                let goes_on = idle(&mut tls);
                done.send(()).unwrap();
                if !goes_on {
                    // The socket stays open until the client is done with it.
                    let _ = next.recv();
                    return;
                }
            }
        });
        let cfg = Config::parse(&format!("postgres://app@127.0.0.1:{port}/db?sslmode=require")).unwrap();
        let mut c = PgConn::connect(&cfg).unwrap();
        c.batch("SELECT 1").unwrap();
        (c, move || {
            go.send(()).unwrap();
            when.recv().unwrap();
        })
    }

    /// A TLS 1.3 server says things of its own on a connection nobody uses (session tickets,
    /// new keys). Seen on the socket they looked like the server's goodbye, and a pool threw
    /// the connection away.
    #[test]
    fn what_tls_says_on_an_idle_connection_does_not_end_it() {
        let (mut c, server_speaks) = idle_server(|tls| {
            tls.conn.refresh_traffic_keys().unwrap();
            tls.flush().unwrap();
            true
        });
        for _ in 0..3 {
            server_speaks();
            assert!(c.checkout(true));
            c.batch("SELECT 1").unwrap();
        }
    }

    #[test]
    fn a_goodbye_on_an_idle_tls_connection_ends_it() {
        // A message of the database's, as it says when it is shut down.
        let (mut c, server_speaks) = idle_server(|tls| {
            send_msg(tls, b'E', b"SFATAL\0C57P01\0Mterminating connection\0\0");
            false
        });
        server_speaks();
        assert!(!c.checkout(true));
        // TLS's own goodbye, the socket still open.
        let (mut c, server_speaks) = idle_server(|tls| {
            tls.conn.send_close_notify();
            tls.flush().unwrap();
            false
        });
        server_speaks();
        assert!(!c.checkout(true));
        // And no goodbye at all.
        let (mut c, server_speaks) = idle_server(|tls| {
            tls.sock.shutdown(std::net::Shutdown::Both).unwrap();
            false
        });
        server_speaks();
        assert!(!c.checkout(true));
    }

    /// `channel_binding=require` held only when the server asked for SCRAM: one that asked for
    /// the password in clear text, for MD5, or for nothing was let through.
    #[test]
    fn required_channel_binding_is_held_whatever_the_server_asks_for() {
        for asks in [&[0, 0, 0, 0][..], &[0, 0, 0, 3], &[0, 0, 0, 5, 1, 2, 3, 4]] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (mut sock, _) = listener.accept().unwrap();
                sock.read_exact(&mut [0u8; 8]).unwrap();
                sock.write_all(b"S").unwrap();
                let conn = rustls::ServerConnection::new(crate::tls::test_support::server_config()).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, sock);
                let mut len = [0u8; 4];
                tls.read_exact(&mut len).unwrap();
                tls.read_exact(&mut vec![0u8; u32::from_be_bytes(len) as usize - 4]).unwrap();
                send_msg(&mut tls, b'R', asks);
                if asks[3] == 0 {
                    send_msg(&mut tls, b'Z', b"I");
                }
                // What the client answers, if anything.
                let mut sent = Vec::new();
                let mut byte = [0u8; 1];
                while !sent.windows(7).any(|w| w == b"s3cret\0") && matches!(tls.read(&mut byte), Ok(1)) {
                    sent.push(byte[0]);
                }
                sent
            });
            let url = format!("postgres://app:s3cret@127.0.0.1:{port}/db?sslmode=require&channel_binding=require&auth=any&connect_timeout=5");
            let refused = PgConn::connect(&Config::parse(&url).unwrap()).err().unwrap_or_else(|| panic!("signed in after {asks:?}")).0;
            assert!(refused.contains("channel_binding=require"), "{refused}");
            assert_eq!(server.join().unwrap(), b"", "{asks:?}");
        }
    }

    /// The server is told to stop while it answers: its goodbye comes in with the answer, and
    /// lay in this side's buffer, where nobody looked before the connection was used again.
    #[test]
    fn a_goodbye_that_came_with_the_last_answer_is_seen() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut len = [0u8; 4];
            sock.read_exact(&mut len).unwrap();
            sock.read_exact(&mut vec![0u8; u32::from_be_bytes(len) as usize - 4]).unwrap();
            send_msg(&mut sock, b'R', &0i32.to_be_bytes());
            send_msg(&mut sock, b'Z', b"I");
            sock.read_exact(&mut [0u8; 5 + 9]).unwrap();
            let mut all = Vec::new();
            send_msg(&mut all, b'C', b"SELECT 1\0");
            send_msg(&mut all, b'Z', b"I");
            send_msg(&mut all, b'E', b"SFATAL\0C57P01\0Mterminating connection\0\0");
            sock.write_all(&all).unwrap();
            // Open until the client is done with it.
            let _ = sock.read(&mut [0u8; 64]);
        });
        let cfg = Config::parse(&format!("postgres://app@127.0.0.1:{port}/db?sslmode=disable&auth=any")).unwrap();
        let mut c = PgConn::connect(&cfg).unwrap();
        c.batch("SELECT 1").unwrap();
        assert!(!c.checkout(true));
        drop(c);
        server.join().unwrap();
    }
}
