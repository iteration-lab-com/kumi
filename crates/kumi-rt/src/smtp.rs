//! Mail by SMTP (`KUMI_MAIL=smtp`): messages handed to the server named in `KUMI_SMTP`,
//! with optional TLS (`KUMI_SMTP_TLS`) and authentication (`KUMI_SMTP_USER` /
//! `KUMI_SMTP_PASS`). The messages of one pass of the worker go over one connection
//! (`Connection`); a single message has a connection of its own (`send`).
//!
//! The message is plain text in UTF-8. A subject that is not ASCII is written as RFC 2047
//! encoded words, and a body that is not ASCII, or has a line too long for SMTP, is sent as
//! base64, so the session needs no extension of the server.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long connecting, and each read and write, may take. The whole hand-over of a message
/// may take three times as long: a timeout per read alone does not bound a server that
/// answers a byte at a time.
const PATIENCE: Duration = Duration::from_secs(20);
/// The longest line of a reply that is read (SMTP allows 512), and the most lines of one reply.
const MAX_REPLY_LINE: usize = 1024;
const MAX_REPLY_LINES: usize = 64;
/// The longest line SMTP allows, without its line break.
const MAX_LINE: usize = 998;

/// How an SMTP connection negotiates TLS (`KUMI_SMTP_TLS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TlsMode {
    /// `auto` (default): implicit TLS on port 465, `STARTTLS` on port 587 or whenever the server
    /// advertises `STARTTLS` in `EHLO`, plain otherwise.
    #[default]
    Auto,
    /// `starttls`: require `STARTTLS` upgrade after `EHLO`.
    StartTls,
    /// `implicit`: wrap the TCP connection in TLS from byte 0 (e.g. port 465).
    Implicit,
    /// `off`: plain text only, never negotiate TLS.
    Off,
}

/// Parse `KUMI_SMTP_TLS`.
pub fn parse_tls_mode(value: &str) -> Result<TlsMode, String> {
    match value.trim() {
        "" | "auto" => Ok(TlsMode::Auto),
        "starttls" => Ok(TlsMode::StartTls),
        "implicit" => Ok(TlsMode::Implicit),
        "off" => Ok(TlsMode::Off),
        other => Err(format!("KUMI_SMTP_TLS={other} is not a mode this server knows. Use `auto` (default), `starttls`, `implicit` or `off`.")),
    }
}

/// Connection options for SMTP: TLS mode, optional credentials, and timeout.
#[derive(Debug, Clone)]
pub struct Options {
    pub tls: TlsMode,
    pub user: Option<String>,
    pub pass: Option<String>,
    pub patience: Duration,
    ca_override: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Options { tls: TlsMode::Auto, user: None, pass: None, patience: PATIENCE, ca_override: None }
    }
}

impl Options {
    /// Read `KUMI_SMTP_TLS`, `KUMI_SMTP_USER`, and `KUMI_SMTP_PASS` from the environment
    /// and validate them. Pure string checks only (does not pull TLS into binaries that never
    /// send SMTP mail).
    pub fn from_env() -> Result<Options, String> {
        let tls = match crate::run::env_kumi("KUMI_SMTP_TLS") {
            Some(v) => parse_tls_mode(&v)?,
            None => TlsMode::Auto,
        };
        let user = crate::run::env_kumi("KUMI_SMTP_USER").filter(|v| !v.is_empty());
        let pass = crate::run::env_kumi("KUMI_SMTP_PASS").filter(|v| !v.is_empty());
        let (user, pass) = match (user, pass) {
            (None, None) => (None, None),
            (Some(u), Some(p)) => {
                if u.contains(['\r', '\n', '\0']) || p.contains(['\r', '\n', '\0']) {
                    return Err("KUMI_SMTP_USER and KUMI_SMTP_PASS must be a single line with no control bytes".into());
                }
                (Some(u), Some(p))
            }
            _ => return Err("KUMI_SMTP_USER and KUMI_SMTP_PASS must both be set together (or neither)".into()),
        };
        Ok(Options { tls, user, pass, patience: PATIENCE, ca_override: None })
    }
}

/// `host:port` out of `KUMI_SMTP`, or why it cannot be one.
pub fn parse_addr(value: &str) -> Result<(String, u16), String> {
    let bad = || format!("KUMI_SMTP={value} is not `host:port` (for example `127.0.0.1:25`)");
    let (host, port) = value.rsplit_once(':').ok_or_else(bad)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match port.parse::<u16>() {
        Ok(port) if !host.is_empty() && port != 0 => Ok((host.to_string(), port)),
        _ => Err(bad()),
    }
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn refuses_plaintext_auth(host: &str, encrypted: bool, opts: &Options) -> bool {
    !encrypted && !is_loopback(host) && opts.tls != TlsMode::Off
}

/// An address that can stand between `<` and `>` in the envelope and in a header.
fn address(what: &str, value: &str) -> Result<(), String> {
    // ASCII only: an address with other characters needs an extension of SMTP (SMTPUTF8) that
    // this client does not ask for, and would go into the envelope and the headers as raw bytes.
    let ok = value.contains('@') && value.is_ascii() && !value.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';'));
    if ok { Ok(()) } else { Err(format!("smtp: the {what} {value:?} is not one mail address in plain ASCII")) }
}

/// Split an RFC 5322 sender such as `"Alerts <alerts@example.com>"` or `"alerts@example.com"`
/// into `(optional_display_name, bare_email_address)` and validate the email address.
pub(crate) fn split_mailbox<'a>(what: &str, raw: &'a str) -> Result<(Option<&'a str>, &'a str), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err(format!("smtp: the {what} {raw:?} is not one mail address in plain ASCII"));
    }
    if let Some(before_gt) = trimmed.strip_suffix('>')
        && let Some((display, addr)) = before_gt.rsplit_once('<')
    {
        let addr = addr.trim();
        address(what, addr)?;
        let display = display.trim().trim_matches('"').trim();
        return Ok(((!display.is_empty()).then_some(display), addr));
    }
    address(what, trimmed)?;
    Ok((None, trimmed))
}

fn from_header(from: &str) -> String {
    match split_mailbox("sender", from) {
        Ok((Some(display), addr)) => format!("{} <{addr}>", subject_header(display)),
        Ok((None, addr)) => format!("<{addr}>"),
        Err(_) => format!("<{from}>"),
    }
}

pub(crate) fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= chunk.len() { ABC[(n >> shift) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// The subject as a header value: as it is when it is plain ASCII, otherwise as RFC 2047
/// encoded words of at most 75 characters each. Line breaks become spaces either way, so a
/// subject can never start a header of its own.
fn subject_header(subject: &str) -> String {
    let flat: String = subject.chars().map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c }).collect();
    // Any other control character goes out encoded too, never as a raw byte in a header.
    if flat.is_ascii() && flat.len() <= 900 && !flat.chars().any(|c| c.is_control()) {
        return flat;
    }
    let mut words = Vec::new();
    let mut part = String::new();
    for c in flat.chars() {
        // 36 bytes are 48 characters of base64, 60 with the `=?UTF-8?B?` and `?=` around them:
        // a line of at most 76 with `Subject: ` in front of the first.
        if part.len() + c.len_utf8() > 36 {
            words.push(format!("=?UTF-8?B?{}?=", base64(part.as_bytes())));
            part.clear();
        }
        part.push(c);
    }
    words.push(format!("=?UTF-8?B?{}?=", base64(part.as_bytes())));
    words.join("\r\n ")
}

/// `Thu, 03 Dec 2026 18:30:05 +0000` for Unix milliseconds.
fn date_header(ms: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let ymd = crate::fmt::date(ms);
    let mut parts = ymd.splitn(3, '-').map(|p| p.parse::<usize>().unwrap_or(1));
    let (year, month, day) = (parts.next().unwrap_or(1970), parts.next().unwrap_or(1), parts.next().unwrap_or(1));
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    let weekday = DAYS[ms.div_euclid(86_400_000).rem_euclid(7) as usize];
    format!("{weekday}, {day:02} {} {year} {:02}:{:02}:{:02} +0000", MONTHS[(month - 1).min(11)], secs / 3600, secs / 60 % 60, secs % 60)
}

/// One message: who it is from, the one address it goes to, its subject and its plain text.
pub struct Letter<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub text: &'a str,
}

/// The message as it goes over the wire after `DATA`: headers, an empty line, the text, with
/// CRLF line ends and without the closing dot line. `id` makes the `Message-ID` unique.
pub fn message(letter: &Letter, now_ms: i64, id: u64) -> String {
    message_rich(letter, None, None, now_ms, id)
}

/// Like [`message`], with an optional HTML alternative body and an optional `Reply-To` address.
pub fn message_rich(letter: &Letter, html: Option<&str>, reply_to: Option<&str>, now_ms: i64, id: u64) -> String {
    message_full(letter, html, reply_to, None, now_ms, id)
}

/// Like [`message_rich`], also supporting an optional `List-Unsubscribe` header (and RFC 8058
/// `List-Unsubscribe-Post: List-Unsubscribe=One-Click` when an `https://` URL is present).
pub fn message_full(letter: &Letter, html: Option<&str>, reply_to: Option<&str>, list_unsubscribe: Option<&str>, now_ms: i64, id: u64) -> String {
    let Letter { from, to, subject, text } = *letter;
    let bare_from = split_mailbox("sender", from).map(|(_, a)| a).unwrap_or(from);
    let from_hdr = from_header(from);
    let domain = bare_from.rsplit_once('@').map_or("localhost", |(_, d)| d);
    // A carriage return on its own is a line break as well. Left inside a line it would go
    // out as it is, and a server that takes it for the end of a line reads `\r.\r` in a
    // message's text as the end of the message and what follows as commands.
    let text = &text.replace("\r\n", "\n").replace('\r', "\n");
    let reply_hdr = match reply_to {
        Some(r) if !r.is_empty() => format!("Reply-To: <{r}>\r\n"),
        _ => String::new(),
    };
    let unsub_hdr = match list_unsubscribe.map(str::trim) {
        Some(u) if !u.is_empty() && !u.bytes().any(|b| b < 0x20 || b == 0x7f) => {
            let val = if u.starts_with('<') { u.to_string() } else { format!("<{u}>") };
            if val.contains("https://") {
                format!("List-Unsubscribe: {val}\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n")
            } else {
                format!("List-Unsubscribe: {val}\r\n")
            }
        }
        _ => String::new(),
    };
    if let Some(html_raw) = html {
        let html_norm = html_raw.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n");
        let text_norm = text.replace('\n', "\r\n");
        let boundary = format!("kumi-{id:016x}-{now_ms}");
        let mut m = format!(
            "From: {from_hdr}\r\nTo: <{to}>\r\n{reply_hdr}{unsub_hdr}Subject: {}\r\nDate: {}\r\nMessage-ID: <{id:016x}.{now_ms}@{domain}>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n",
            subject_header(subject),
            date_header(now_ms),
        );
        m.push_str(&format!("--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"));
        for chunk in base64(text_norm.as_bytes()).as_bytes().chunks(76) {
            m.push_str(&String::from_utf8_lossy(chunk));
            m.push_str("\r\n");
        }
        m.push_str(&format!("--{boundary}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"));
        for chunk in base64(html_norm.as_bytes()).as_bytes().chunks(76) {
            m.push_str(&String::from_utf8_lossy(chunk));
            m.push_str("\r\n");
        }
        m.push_str(&format!("--{boundary}--\r\n"));
        return m;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let plain = text.is_ascii() && lines.iter().all(|l| l.len() <= MAX_LINE && !l.chars().any(|c| c.is_control() && c != '\t'));
    let mut m = format!(
        "From: {from_hdr}\r\nTo: <{to}>\r\n{reply_hdr}{unsub_hdr}Subject: {}\r\nDate: {}\r\nMessage-ID: <{id:016x}.{now_ms}@{domain}>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: {}\r\n\r\n",
        subject_header(subject),
        date_header(now_ms),
        if plain { "7bit" } else { "base64" }
    );
    if plain {
        for line in &lines {
            // A line that starts with a dot gets a second one: a lone dot ends the message.
            if line.starts_with('.') {
                m.push('.');
            }
            m.push_str(line);
            m.push_str("\r\n");
        }
    } else {
        let encoded = base64(lines.join("\r\n").as_bytes());
        for chunk in encoded.as_bytes().chunks(76) {
            m.push_str(&String::from_utf8_lossy(chunk));
            m.push_str("\r\n");
        }
    }
    m
}

/// Underlying transport for an SMTP session: plain TCP or TLS over TCP.
enum Transport {
    Plain(TcpStream),
    Tls(Box<crate::tls::TlsStream>),
}

impl Transport {
    fn raw(&self) -> &TcpStream {
        match self {
            Transport::Plain(s) => s,
            Transport::Tls(t) => t.get_ref(),
        }
    }

    fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.raw().set_read_timeout(dur)
    }

    fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.raw().set_write_timeout(dur)
    }
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let res = match self {
                Transport::Plain(s) => s.read(buf),
                Transport::Tls(t) => t.read(buf),
            };
            match res {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Transport::Plain(s) => s.write(buf),
            Transport::Tls(t) => t.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Transport::Plain(s) => s.flush(),
            Transport::Tls(t) => t.flush(),
        }
    }
}

/// Capabilities parsed from an `EHLO` reply.
#[derive(Default)]
struct EhloCaps {
    starttls: bool,
    auth_advertised: bool,
    auth_plain: bool,
    auth_login: bool,
}

impl EhloCaps {
    fn parse(lines: &[String]) -> EhloCaps {
        let mut caps = EhloCaps::default();
        for line in lines.iter().skip(1) {
            let ext = line.get(4..).unwrap_or("").trim();
            let upper = ext.to_ascii_uppercase();
            if upper == "STARTTLS" || upper.starts_with("STARTTLS ") {
                caps.starttls = true;
            } else if let Some(rest) = upper.strip_prefix("AUTH ").or_else(|| upper.strip_prefix("AUTH=")) {
                caps.auth_advertised = true;
                for mech in rest.split(|c: char| c.is_ascii_whitespace() || c == '=') {
                    match mech {
                        "PLAIN" => caps.auth_plain = true,
                        "LOGIN" => caps.auth_login = true,
                        _ => {}
                    }
                }
            }
        }
        caps
    }
}

/// The time left until `until`, at most `patience`; an error when there is none.
fn left(until: Instant, patience: Duration) -> Result<Duration, String> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() { Err("smtp: the server took too long".to_string()) } else { Ok(left.min(patience)) }
}

/// One line of a reply, without waiting past `until` and without keeping more than
/// `MAX_REPLY_LINE` bytes of it.
fn line(reader: &mut BufReader<Transport>, until: Instant, patience: Duration) -> Result<String, String> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        reader.get_ref().set_read_timeout(Some(left(until, patience)?)).map_err(|e| format!("smtp: {e}"))?;
        let buf = reader.fill_buf().map_err(|e| format!("smtp: no answer from the server: {e}"))?;
        if buf.is_empty() {
            return Err("smtp: the server closed the connection".to_string());
        }
        let (used, done) = match buf.iter().position(|b| *b == b'\n') {
            Some(at) => (at + 1, true),
            None => (buf.len(), false),
        };
        line.extend_from_slice(&buf[..used.min(MAX_REPLY_LINE + 1)]);
        reader.consume(used);
        if line.len() > MAX_REPLY_LINE {
            return Err(format!("smtp: the server sent a line of more than {MAX_REPLY_LINE} bytes, which is not an SMTP reply"));
        }
        if done {
            return String::from_utf8(line).map_err(|_| "smtp: not an SMTP reply: it is not text".to_string());
        }
    }
}

/// One reply of the server, which may span lines (`250-...` then `250 ...`): its code and lines.
fn reply_lines(reader: &mut BufReader<Transport>, until: Instant, patience: Duration) -> Result<(u16, Vec<String>), String> {
    let mut lines = Vec::new();
    for _ in 0..MAX_REPLY_LINES {
        let l = line(reader, until, patience)?;
        let l = l.trim_end();
        let code = l.get(..3).and_then(|c| c.parse::<u16>().ok()).ok_or_else(|| format!("smtp: not an SMTP reply: {l:?}"))?;
        lines.push(l.to_string());
        if l.as_bytes().get(3) != Some(&b'-') {
            return Ok((code, lines));
        }
    }
    Err(format!("smtp: the server sent a reply of more than {MAX_REPLY_LINES} lines"))
}

/// A connection and the time by which the hand-over has to be over.
struct Session {
    reader: BufReader<Transport>,
    until: Instant,
    patience: Duration,
}

/// Why a step of the session did not go as wanted.
enum Fault {
    /// The connection: it could not be written to or read from, or the server closed it.
    Line(String),
    /// The server's answer, with its code.
    Reply(u16, String),
}

impl Fault {
    fn text(self) -> String {
        match self {
            Fault::Line(e) | Fault::Reply(_, e) => e,
        }
    }
}

fn connect_tls(stream: TcpStream, host: &str, opts: &Options, until: Instant) -> Result<crate::tls::TlsStream, String> {
    let t = left(until, opts.patience)?;
    stream.set_read_timeout(Some(t)).map_err(|e| format!("smtp: {e}"))?;
    stream.set_write_timeout(Some(t)).map_err(|e| format!("smtp: {e}"))?;
    let tls = match &opts.ca_override {
        Some(ca) => crate::tls::connect_verified_with_ca(stream, host, Some(ca)),
        None => crate::tls::connect_verified(stream, host),
    };
    tls.map_err(|e| format!("smtp: {e}"))
}

impl Session {
    /// Send `command` (nothing for the greeting) and expect a reply whose code starts with `want`.
    fn step(&mut self, command: Option<&str>, want: u16) -> Result<(), String> {
        self.ask(command, want).map(|_| ()).map_err(Fault::text)
    }

    fn ask(&mut self, command: Option<&str>, want: u16) -> Result<Vec<String>, Fault> {
        let label = command.map_or("connecting", |c| c.split(' ').next().unwrap_or(c));
        self.ask_labeled(command, label, want)
    }

    /// Like `ask`, with an explicit `label` used in errors so credentials are never echoed.
    fn ask_labeled(&mut self, command: Option<&str>, label: &str, want: u16) -> Result<Vec<String>, Fault> {
        if let Some(command) = command {
            // In pieces, so that a server that reads slowly is held to the same deadline.
            for piece in command.as_bytes().chunks(16 * 1024).chain(std::iter::once(&b"\r\n"[..])) {
                let t = left(self.until, self.patience).map_err(Fault::Line)?;
                self.reader
                    .get_ref()
                    .set_write_timeout(Some(t))
                    .and_then(|_| self.reader.get_mut().write_all(piece))
                    .map_err(|e| Fault::Line(format!("smtp: could not send to the server: {e}")))?;
            }
            self.reader.get_mut().flush().map_err(|e| Fault::Line(format!("smtp: could not send to the server: {e}")))?;
        }
        let (code, lines) = reply_lines(&mut self.reader, self.until, self.patience).map_err(Fault::Line)?;
        if code / 100 == want { Ok(lines) } else { Err(Fault::Reply(code, format!("smtp: after {label}: {}", lines.join(" / ")))) }
    }

    fn ehlo(&mut self) -> Result<EhloCaps, Fault> {
        let lines = self.ask(Some("EHLO localhost"), 2)?;
        Ok(EhloCaps::parse(&lines))
    }

    fn upgrade_starttls(mut self, host: &str, opts: &Options) -> Result<Session, String> {
        self.step(Some("STARTTLS"), 2)?;
        // RFC 3207: discard/reject any pipelined plaintext sent after 220 before TLS starts.
        if !self.reader.buffer().is_empty() {
            return Err("smtp: unexpected buffered data after STARTTLS".into());
        }
        let sock = match self.reader.into_inner() {
            Transport::Plain(s) => s,
            Transport::Tls(_) => return Err("smtp: already encrypted".into()),
        };
        let tls = connect_tls(sock, host, opts, self.until)?;
        Ok(Session { reader: BufReader::new(Transport::Tls(Box::new(tls))), until: self.until, patience: self.patience })
    }

    fn authenticate(&mut self, caps: &EhloCaps, user: &str, pass: &str) -> Result<(), String> {
        if !caps.auth_plain && caps.auth_login {
            return self.auth_login(user, pass);
        }
        let mut raw = Vec::with_capacity(user.len() + pass.len() + 2);
        raw.push(0);
        raw.extend_from_slice(user.as_bytes());
        raw.push(0);
        raw.extend_from_slice(pass.as_bytes());
        let cmd = format!("AUTH PLAIN {}", base64(&raw));
        match self.ask_labeled(Some(&cmd), "AUTH PLAIN", 2) {
            Ok(_) => Ok(()),
            Err(Fault::Reply(504, _)) if caps.auth_login || !caps.auth_advertised => self.auth_login(user, pass),
            Err(e) => Err(e.text()),
        }
    }

    fn auth_login(&mut self, user: &str, pass: &str) -> Result<(), String> {
        self.ask_labeled(Some("AUTH LOGIN"), "AUTH LOGIN", 3).map_err(Fault::text)?;
        self.ask_labeled(Some(&base64(user.as_bytes())), "AUTH LOGIN", 3).map_err(Fault::text)?;
        self.ask_labeled(Some(&base64(pass.as_bytes())), "AUTH LOGIN", 2).map_err(Fault::text)?;
        Ok(())
    }

    /// Connect, negotiate TLS if configured/advertised, read the greeting, say hello, and
    /// authenticate when credentials are provided.
    fn open(host: &str, port: u16, until: Instant, opts: &Options) -> Result<Session, String> {
        let addrs = (host, port).to_socket_addrs().map_err(|e| format!("smtp: {host}:{port}: {e}"))?;
        let mut last = format!("smtp: {host}:{port} has no address");
        let mut stream = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, left(until, opts.patience)?) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last = format!("smtp: could not connect to {addr}: {e}"),
            }
        }
        let stream = stream.ok_or(last)?;
        stream.set_nodelay(true).map_err(|e| format!("smtp: {e}"))?;

        let implicit = opts.tls == TlsMode::Implicit || (opts.tls == TlsMode::Auto && port == 465);
        let (transport, mut encrypted) = if implicit {
            let tls = connect_tls(stream, host, opts, until)?;
            (Transport::Tls(Box::new(tls)), true)
        } else {
            (Transport::Plain(stream), false)
        };

        let mut s = Session { reader: BufReader::new(transport), until, patience: opts.patience };
        s.step(None, 2)?;
        let mut caps = match s.ehlo() {
            Ok(caps) => caps,
            Err(_) if !implicit && opts.tls != TlsMode::StartTls && !(opts.tls == TlsMode::Auto && port == 587) => {
                s.step(Some("HELO localhost"), 2)?;
                EhloCaps::default()
            }
            Err(e) => return Err(e.text()),
        };

        if !encrypted {
            let need_starttls = match opts.tls {
                TlsMode::Off => false,
                TlsMode::StartTls => {
                    if !caps.starttls {
                        return Err("smtp: KUMI_SMTP_TLS=starttls requires STARTTLS, which the server did not advertise".into());
                    }
                    true
                }
                TlsMode::Auto => {
                    if port == 587 {
                        if !caps.starttls {
                            return Err(
                                "smtp: port 587 requires STARTTLS, which the server did not advertise (set KUMI_SMTP_TLS=off to allow plain text)".into()
                            );
                        }
                        true
                    } else {
                        caps.starttls
                    }
                }
                TlsMode::Implicit => unreachable!(),
            };
            if need_starttls {
                s = s.upgrade_starttls(host, opts)?;
                encrypted = true;
                caps = s.ehlo().map_err(Fault::text)?;
            }
        }

        if let (Some(user), Some(pass)) = (&opts.user, &opts.pass) {
            if refuses_plaintext_auth(host, encrypted, opts) {
                return Err(
                    "smtp: refusing to send credentials over an unencrypted connection to a non-loopback host (use TLS, or explicitly set KUMI_SMTP_TLS=off)"
                        .into(),
                );
            }
            s.authenticate(&caps, user, pass)?;
        }

        Ok(s)
    }

    /// The rest of one message after its `MAIL FROM` was accepted.
    fn hand_over(
        &mut self,
        letter: &Letter,
        html: Option<&str>,
        reply_to: Option<&str>,
        list_unsubscribe: Option<&str>,
        now_ms: i64,
        id: u64,
    ) -> Result<(), String> {
        self.step(Some(&format!("RCPT TO:<{}>", letter.to)), 2)?;
        self.step(Some("DATA"), 3)?;
        let mut data = message_full(letter, html, reply_to, list_unsubscribe, now_ms, id);
        data.push('.');
        self.step(Some(&data), 2)
    }
}

/// The most messages that go over one connection before a new one is opened. Servers set a
/// limit of their own (Postfix: 100 by default) and say so by closing or by `421`, which is
/// handled; staying below the usual limit keeps that from happening at all.
const MAX_PER_CONNECTION: usize = 50;

/// A connection to the server over which messages go one after another: what one pass of
/// the worker sends its messages through. It is opened at the first message, opened again
/// when the server has closed it between two messages, and says goodbye when it is dropped.
///
/// What `send` promises is what a connection per message promised. `Ok` means the server
/// took the message (its `250` after the text). A failure leaves this message not sent, as far
/// as can be known, and the connection closed, so the next message starts on a new one and
/// nothing of a failed hand-over is left on the line for it.
pub struct Connection {
    host: String,
    port: u16,
    opts: Options,
    session: Option<Session>,
    /// Messages handed over on the open connection.
    sent: usize,
}

impl Connection {
    pub fn new(host: &str, port: u16) -> Connection {
        Connection::within(host, port, PATIENCE)
    }

    /// `new`, with the time connecting and each read and write may take.
    pub fn within(host: &str, port: u16, patience: Duration) -> Connection {
        Connection::with_options(host, port, Options { patience, ..Options::default() })
    }

    /// Open a reusable SMTP connection with explicit TLS, authentication, and timeout options.
    pub fn with_options(host: &str, port: u16, opts: Options) -> Connection {
        Connection { host: host.to_string(), port, opts, session: None, sent: 0 }
    }

    /// Hand one message to the server. The whole hand-over may take three times `patience`.
    pub fn send(&mut self, letter: &Letter, now_ms: i64, id: u64) -> Result<(), String> {
        self.send_rich(letter, None, None, now_ms, id)
    }

    /// Hand one message (with optional HTML alternative and `Reply-To`) to the server.
    pub fn send_rich(&mut self, letter: &Letter, html: Option<&str>, reply_to: Option<&str>, now_ms: i64, id: u64) -> Result<(), String> {
        self.send_full(letter, html, reply_to, None, now_ms, id)
    }

    /// Hand one message (with optional HTML, `Reply-To`, and `List-Unsubscribe`) to the server.
    pub fn send_full(
        &mut self,
        letter: &Letter,
        html: Option<&str>,
        reply_to: Option<&str>,
        list_unsubscribe: Option<&str>,
        now_ms: i64,
        id: u64,
    ) -> Result<(), String> {
        let Letter { from, to, .. } = *letter;
        let (_, envelope_from) = split_mailbox("sender (KUMI_MAIL_FROM)", from)?;
        address("recipient", to)?;
        if let Some(r) = reply_to {
            address("reply-to", r)?;
        }
        let until = Instant::now() + self.opts.patience * 3;
        if self.sent >= MAX_PER_CONNECTION {
            self.close();
        }
        let mail_from = format!("MAIL FROM:<{envelope_from}>");
        // On a connection that has carried a message already, the server may have closed it
        // since (an idle limit, a limit on messages), or says `421` to close it now. Nothing
        // of this message has been accepted then, so it goes over a new connection, once.
        let mut started = false;
        if let Some(session) = self.session.as_mut() {
            session.until = until;
            match session.ask(Some(&mail_from), 2) {
                Ok(_) => started = true,
                Err(Fault::Line(_)) | Err(Fault::Reply(421, _)) => self.close(),
                Err(Fault::Reply(_, text)) => {
                    self.close();
                    return Err(text);
                }
            }
        }
        if !started {
            let mut session = Session::open(&self.host, self.port, until, &self.opts)?;
            session.step(Some(&mail_from), 2)?;
            self.session = Some(session);
            self.sent = 0;
        }
        let session = self.session.as_mut().expect("opened above");
        match session.hand_over(letter, html, reply_to, list_unsubscribe, now_ms, id) {
            Ok(()) => {
                self.sent += 1;
                Ok(())
            }
            Err(e) => {
                // Whatever state the session is in, the next message does not inherit it.
                self.session = None;
                Err(e)
            }
        }
    }

    /// Say goodbye, if a connection is open. A goodbye that fails changes nothing: every
    /// message that was answered `250` is the server's.
    fn close(&mut self) {
        if let Some(mut session) = self.session.take() {
            let _ = session.reader.get_ref().set_write_timeout(Some(Duration::from_secs(1)));
            let _ = session.reader.get_mut().write_all(b"QUIT\r\n");
            let _ = session.reader.get_mut().flush();
        }
        self.sent = 0;
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

/// Hand one message to the server at `host:port`. `Ok` means the server took it (its `250`
/// after the text), so a failure before that leaves nothing sent.
pub fn send(host: &str, port: u16, letter: &Letter, now_ms: i64, id: u64) -> Result<(), String> {
    send_within(host, port, letter, now_ms, id, PATIENCE)
}

/// `send`, with the time connecting and each read and write may take. The whole hand-over
/// may take three times that.
pub fn send_within(host: &str, port: u16, letter: &Letter, now_ms: i64, id: u64, patience: Duration) -> Result<(), String> {
    Connection::within(host, port, patience).send(letter, now_ms, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_address_setting_is_host_and_port() {
        assert_eq!(parse_addr("127.0.0.1:2525"), Ok(("127.0.0.1".to_string(), 2525)));
        assert_eq!(parse_addr("mail.internal:25"), Ok(("mail.internal".to_string(), 25)));
        assert_eq!(parse_addr("[::1]:25"), Ok(("::1".to_string(), 25)));
        for bad in ["", "mail.internal", ":25", "mail:0", "mail:port", "mail:99999"] {
            assert!(parse_addr(bad).unwrap_err().contains("host:port"), "{bad}");
        }
    }

    #[test]
    fn tls_mode_parses() {
        assert_eq!(parse_tls_mode(""), Ok(TlsMode::Auto));
        assert_eq!(parse_tls_mode("auto"), Ok(TlsMode::Auto));
        assert_eq!(parse_tls_mode("starttls"), Ok(TlsMode::StartTls));
        assert_eq!(parse_tls_mode("implicit"), Ok(TlsMode::Implicit));
        assert_eq!(parse_tls_mode("off"), Ok(TlsMode::Off));
        assert!(parse_tls_mode("bogus").unwrap_err().contains("KUMI_SMTP_TLS=bogus"));
    }

    #[test]
    fn a_plain_message_is_sent_as_it_is() {
        let m = message(
            &Letter { from: "hello@example.com", to: "ada@example.org", subject: "Welcome, Ada", text: "Hello Ada.\n.hidden\nBye" },
            1_796_322_605_000,
            0xabc,
        );
        assert_eq!(
            m,
            "From: <hello@example.com>\r\nTo: <ada@example.org>\r\nSubject: Welcome, Ada\r\nDate: Thu, 03 Dec 2026 18:30:05 +0000\r\n\
             Message-ID: <0000000000000abc.1796322605000@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
             Content-Transfer-Encoding: 7bit\r\n\r\nHello Ada.\r\n..hidden\r\nBye\r\n"
        );
    }

    #[test]
    fn text_that_is_not_ascii_is_encoded() {
        let m = message(&Letter { from: "hello@example.com", to: "ada@example.org", subject: "Grüße, Ada", text: "Schöne Grüße" }, 0, 1);
        assert!(m.contains("Subject: =?UTF-8?B?R3LDvMOfZSwgQWRh?=\r\n"), "{m}");
        assert!(m.contains("Content-Transfer-Encoding: base64\r\n\r\nU2Now7ZuZSBHcsO8w59l\r\n"), "{m}");
        assert!(m.is_ascii());
        // A long subject is split into words that each fit a header line, at character borders.
        let long = message(&Letter { from: "a@b.c", to: "d@e.f", subject: &"ü".repeat(60), text: "x" }, 0, 1);
        let subject: Vec<&str> =
            long.split("\r\n").skip_while(|l| !l.starts_with("Subject: ")).take_while(|l| l.starts_with("Subject: ") || l.starts_with(' ')).collect();
        assert_eq!(subject.len(), 4, "{subject:?}");
        assert!(subject.iter().all(|l| l.len() <= 76), "{subject:?}");
    }

    #[test]
    fn a_subject_or_an_address_cannot_start_a_header() {
        let m = message(&Letter { from: "a@b.c", to: "d@e.f", subject: "Hello\r\nBcc: x@y.z", text: "text" }, 0, 1);
        assert!(m.contains("Subject: Hello  Bcc: x@y.z\r\n") && !m.contains("\r\nBcc:"), "{m}");
        for bad in ["d@e.f\r\nBcc: x@y.z", "d@e.f, x@y.z", "<d@e.f>", "nobody", "a b@c.d", "d\u{e9}@e.f", "d@e.f\u{202e}"] {
            assert!(
                send("127.0.0.1", 9, &Letter { from: "a@b.c", to: bad, subject: "s", text: "t" }, 0, 1).unwrap_err().contains("is not one mail address"),
                "{bad}"
            );
        }
    }

    #[test]
    fn base64_pads() {
        assert_eq!([base64(b""), base64(b"a"), base64(b"ab"), base64(b"abc"), base64(b"abcd")], ["", "YQ==", "YWI=", "YWJj", "YWJjZA=="].map(String::from));
    }

    #[test]
    fn dates_name_the_right_weekday() {
        assert_eq!(date_header(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(date_header(951_782_399_000), "Mon, 28 Feb 2000 23:59:59 +0000");
        assert_eq!(date_header(951_782_400_000), "Tue, 29 Feb 2000 00:00:00 +0000");
    }

    fn serve_smtp_dialog<S: Read + Write>(rw: &mut S, auth_cap: &str, log: &Arc<Mutex<Vec<String>>>) {
        let mut reader = BufReader::new(rw);
        let say = |r: &mut BufReader<&mut S>, msg: &str| {
            let _ = r.get_mut().write_all(format!("{msg}\r\n").as_bytes());
            let _ = r.get_mut().flush();
        };
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let cmd = line.trim_end().to_string();
            log.lock().unwrap().push(cmd.clone());
            if cmd.starts_with("EHLO") {
                say(&mut reader, &format!("250-mock\r\n250 {auth_cap}"));
            } else if cmd.starts_with("AUTH PLAIN ") {
                say(&mut reader, "235 ok");
            } else if cmd == "AUTH LOGIN" {
                say(&mut reader, "334 VXNlcm5hbWU6");
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                log.lock().unwrap().push(format!("LOGIN_USER:{}", line.trim_end()));
                say(&mut reader, "334 UGFzc3dvcmQ6");
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                log.lock().unwrap().push(format!("LOGIN_PASS:{}", line.trim_end()));
                say(&mut reader, "235 ok");
            } else if cmd.starts_with("MAIL FROM:") || cmd.starts_with("RCPT TO:") {
                say(&mut reader, "250 ok");
            } else if cmd == "DATA" {
                say(&mut reader, "354 go");
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    if line == ".\r\n" {
                        break;
                    }
                }
                say(&mut reader, "250 queued");
            } else if cmd == "QUIT" {
                say(&mut reader, "221 bye");
                return;
            } else {
                say(&mut reader, "500 unknown");
            }
        }
    }

    #[test]
    fn starttls_upgrade_and_auth_plain() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let server_log = log.clone();
        let cfg = crate::tls::test_support::server_config();
        let handle = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(sock);
            let _ = reader.get_mut().write_all(b"220 mock smtp\r\n");
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("EHLO"));
            let _ = reader.get_mut().write_all(b"250-mock\r\n250 STARTTLS\r\n");
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), "STARTTLS");
            let _ = reader.get_mut().write_all(b"220 ready\r\n");
            let _ = reader.get_mut().flush();
            let sock = reader.into_inner();
            let conn = rustls::ServerConnection::new(cfg).unwrap();
            let mut tls = rustls::StreamOwned::new(conn, sock);
            serve_smtp_dialog(&mut tls, "AUTH PLAIN LOGIN", &server_log);
        });

        let opts = Options {
            tls: TlsMode::StartTls,
            user: Some("resend".into()),
            pass: Some("re_secret_123".into()),
            patience: Duration::from_secs(5),
            ca_override: Some(crate::tls::test_support::ca_file()),
        };
        let mut conn = Connection::with_options("127.0.0.1", port, opts);
        conn.send(&Letter { from: "a@example.com", to: "b@example.com", subject: "Hi", text: "Hello" }, 0, 1).unwrap();
        drop(conn);
        handle.join().unwrap();

        let cmds = log.lock().unwrap();
        let expected_auth = format!("AUTH PLAIN {}", base64(b"\0resend\0re_secret_123"));
        assert!(cmds.iter().any(|c| c == &expected_auth), "{cmds:?}");
        assert!(cmds.iter().any(|c| c == "DATA"), "{cmds:?}");
    }

    #[test]
    fn implicit_tls_and_auth_login() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let server_log = log.clone();
        let cfg = crate::tls::test_support::server_config();
        let handle = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let conn = rustls::ServerConnection::new(cfg).unwrap();
            let mut tls = rustls::StreamOwned::new(conn, sock);
            let _ = tls.write_all(b"220 mock implicit tls\r\n");
            let _ = tls.flush();
            serve_smtp_dialog(&mut tls, "AUTH LOGIN", &server_log);
        });

        let opts = Options {
            tls: TlsMode::Implicit,
            user: Some("alice".into()),
            pass: Some("hunter2".into()),
            patience: Duration::from_secs(5),
            ca_override: Some(crate::tls::test_support::ca_file()),
        };
        let mut conn = Connection::with_options("localhost", port, opts);
        conn.send(&Letter { from: "a@example.com", to: "b@example.com", subject: "Hi", text: "Hello" }, 0, 1).unwrap();
        drop(conn);
        handle.join().unwrap();

        let cmds = log.lock().unwrap();
        assert!(cmds.iter().any(|c| c == "AUTH LOGIN"), "{cmds:?}");
        assert!(cmds.iter().any(|c| c == &format!("LOGIN_USER:{}", base64(b"alice"))), "{cmds:?}");
        assert!(cmds.iter().any(|c| c == &format!("LOGIN_PASS:{}", base64(b"hunter2"))), "{cmds:?}");
    }

    #[test]
    fn starttls_required_fails_when_server_does_not_advertise_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.write_all(b"220 plain only\r\n");
            let mut buf = [0u8; 64];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(b"250-plain\r\n250 PIPELINING\r\n");
        });
        let opts = Options { tls: TlsMode::StartTls, patience: Duration::from_secs(5), ..Options::default() };
        let mut conn = Connection::with_options("127.0.0.1", port, opts);
        let err = conn.send(&Letter { from: "a@example.com", to: "b@example.com", subject: "Hi", text: "Hello" }, 0, 1).unwrap_err();
        assert!(err.contains("requires STARTTLS"), "{err}");
        let _ = handle.join();
    }

    #[test]
    fn plaintext_credentials_refusal_check() {
        // Loopback allows plaintext credentials in auto mode; non-loopback does not.
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("localhost"));
        assert!(is_loopback("::1"));
        assert!(!is_loopback("smtp.example.com"));
        assert!(!is_loopback("10.0.0.5"));
        // Verify credential policy helper directly for non-loopback host without TLS.
        let opts_auto = Options { tls: TlsMode::Auto, user: Some("u".into()), pass: Some("p".into()), ..Options::default() };
        assert!(refuses_plaintext_auth("smtp.example.com", false, &opts_auto));
        assert!(!refuses_plaintext_auth("smtp.example.com", true, &opts_auto));
        assert!(!refuses_plaintext_auth("127.0.0.1", false, &opts_auto));
        let opts_off = Options { tls: TlsMode::Off, user: Some("u".into()), pass: Some("p".into()), ..Options::default() };
        assert!(!refuses_plaintext_auth("smtp.example.com", false, &opts_off));
    }

    #[test]
    fn multipart_html_and_reply_to_message() {
        let letter = Letter { from: "app@example.com", to: "ada@example.org", subject: "Mandagsmail", text: "Hej Ada" };
        let wire = message_rich(&letter, Some("<h1>Hej Ada</h1>"), Some("support@example.com"), 1_800_000_000_000, 99);
        assert!(wire.contains("Reply-To: <support@example.com>\r\n"), "{wire}");
        assert!(wire.contains("Content-Type: multipart/alternative; boundary=\"kumi-"), "{wire}");
        assert!(wire.contains("Content-Type: text/plain; charset=utf-8\r\n"), "{wire}");
        assert!(wire.contains("Content-Type: text/html; charset=utf-8\r\n"), "{wire}");
        assert!(wire.contains(&base64(b"<h1>Hej Ada</h1>")), "{wire}");
        let mut conn = Connection::new("127.0.0.1", 9);
        let err = conn.send_rich(&letter, None, Some("bad\r\nBcc: x@y.z"), 0, 1).unwrap_err();
        assert!(err.contains("is not one mail address"), "{err}");
    }
}
