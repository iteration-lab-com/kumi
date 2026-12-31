//! Framing for the PostgreSQL wire protocol, version 3: a buffered socket, message builders
//! and a reader for message bodies. Every message after startup is one type byte, a four-byte
//! length that counts itself, and the body.
use crate::db::DbError;
use crate::tls::TlsStream;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const START_BUF: usize = 16 * 1024;

/// Underlying transport for a PostgreSQL connection: plain TCP or TLS over TCP.
pub enum Stream {
    Plain(TcpStream),
    Tls(Box<TlsStream>),
}

impl Stream {
    fn raw(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) => s,
            Stream::Tls(t) => t.get_ref(),
        }
    }

    pub fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.raw().set_read_timeout(dur)
    }

    pub fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.raw().set_write_timeout(dur)
    }

    /// True unless the server closed this idle connection or said something on it. Never waits.
    pub fn idle_and_open(&mut self) -> bool {
        match self {
            Stream::Plain(s) => {
                if s.set_nonblocking(true).is_err() {
                    return false;
                }
                let quiet = matches!(s.peek(&mut [0u8; 1]), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
                s.set_nonblocking(false).is_ok() && quiet
            }
            Stream::Tls(t) => crate::tls::idle_and_open(t),
        }
    }

    pub fn try_clone_raw(&self) -> io::Result<TcpStream> {
        self.raw().try_clone()
    }

    /// RFC 5929 `tls-server-end-point` channel-binding digest of the peer TLS leaf certificate,
    /// using the certificate's own signature hash (SHA-384 / SHA-512 when signed with those,
    /// SHA-256 otherwise), or `None` on plain TCP.
    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        match self {
            Stream::Plain(_) => None,
            Stream::Tls(t) => t.conn.peer_certificates().and_then(|certs| certs.first()).map(|c| cert_end_point_hash(c.as_ref())),
        }
    }
}

/// Compute the RFC 5929 `tls-server-end-point` hash for a DER-encoded X.509 certificate.
fn cert_end_point_hash(der: &[u8]) -> Vec<u8> {
    fn der_tlv(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let &tag = buf.first()?;
        let &b1 = buf.get(1)?;
        let (len, hdr) = if b1 & 0x80 == 0 {
            (b1 as usize, 2)
        } else {
            let n = (b1 & 0x7f) as usize;
            if n == 0 || n > 4 || buf.len() < 2 + n {
                return None;
            }
            let mut len = 0usize;
            for &b in &buf[2..2 + n] {
                len = (len << 8) | (b as usize);
            }
            (len, 2 + n)
        };
        let end = hdr.checked_add(len)?;
        if end > buf.len() {
            return None;
        }
        Some((tag, &buf[hdr..end], &buf[end..]))
    }

    // Certificate ::= SEQUENCE { tbsCertificate, signatureAlgorithm AlgorithmIdentifier, ... }
    if let Some((0x30, cert_body, _)) = der_tlv(der)
        && let Some((0x30, _tbs, after_tbs)) = der_tlv(cert_body)
        && let Some((0x30, sig_alg, _)) = der_tlv(after_tbs)
        && let Some((0x06, oid, params)) = der_tlv(sig_alg)
    {
        // sha384WithRSAEncryption (1.2.840.113549.1.1.12) or ecdsa-with-SHA384 (1.2.840.10045.4.3.3)
        if oid == [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c] || oid == [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03] {
            return crate::sha::sha384(der).to_vec();
        }
        // sha512WithRSAEncryption (1.2.840.113549.1.1.13) or ecdsa-with-SHA512 (1.2.840.10045.4.3.4)
        if oid == [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d] || oid == [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x04] {
            return crate::sha::sha512(der).to_vec();
        }
        // id-RSASSA-PSS (1.2.840.113549.1.1.10): inspect hashAlgorithm OID in parameters if present.
        if oid == [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0a] {
            const OID_SHA384: [u8; 9] = [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
            const OID_SHA512: [u8; 9] = [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];
            if params.windows(OID_SHA384.len()).any(|w| w == OID_SHA384) {
                return crate::sha::sha384(der).to_vec();
            }
            if params.windows(OID_SHA512.len()).any(|w| w == OID_SHA512) {
                return crate::sha::sha512(der).to_vec();
            }
        }
    }
    crate::sha::sha256(der).to_vec()
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(t) => t.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(t) => t.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(t) => t.flush(),
        }
    }
}

pub struct Wire {
    pub sock: Stream,
    buf: Vec<u8>,
    /// First byte not yet handed out.
    start: usize,
    /// One past the last byte read from the socket.
    end: usize,
    /// Messages built and not yet sent.
    pub out: Vec<u8>,
    /// The longest message accepted. Small until sign-in is complete: nothing an unknown
    /// server has to say before that is long, and the buffer grows to whatever it announces.
    pub limit: usize,
    /// How many times the server has said it is ready for the next command (`ReadyForQuery`):
    /// once after sign-in and once for every group of messages it has dealt with.
    pub ready: u64,
    /// When reading has to be over. Set for sign-in as a whole: a timeout per read does not
    /// bound a server that keeps sending, a notice at a time or a byte at a time.
    pub deadline: Option<std::time::Instant>,
}

impl Wire {
    pub fn new(sock: Stream) -> Wire {
        Wire { sock, buf: vec![0; START_BUF], start: 0, end: 0, out: Vec::with_capacity(1024), limit: i32::MAX as usize, ready: 0, deadline: None }
    }

    /// Send everything in `out`.
    pub fn flush(&mut self) -> io::Result<()> {
        let sent = self.sock.write_all(&self.out).and_then(|()| self.sock.flush());
        self.out.clear();
        sent
    }

    /// `Stream::idle_and_open`, and nothing the server said is waiting in the buffer either: a
    /// goodbye can come in with the last answer.
    pub fn idle_and_open(&mut self) -> bool {
        self.start == self.end && self.sock.idle_and_open()
    }

    /// Release oversized scratch buffers once an idle connection is checked back out,
    /// so one large query payload does not pin megabytes of heap forever in the pool.
    pub fn trim_buffers(&mut self) {
        const MAX_IDLE_BUF: usize = 256 * 1024;
        if self.start == self.end && self.buf.capacity() > MAX_IDLE_BUF {
            self.buf = vec![0; START_BUF];
            self.start = 0;
            self.end = 0;
        }
        if self.out.is_empty() && self.out.capacity() > MAX_IDLE_BUF {
            self.out = Vec::with_capacity(1024);
        }
    }

    /// Where the next message's body lies in the buffer, if the whole message has arrived.
    fn peek(&self) -> io::Result<Option<(u8, usize, usize)>> {
        let have = self.end - self.start;
        if have < 5 {
            return Ok(None);
        }
        let b = &self.buf[self.start..];
        let len = u32::from_be_bytes([b[1], b[2], b[3], b[4]]) as usize;
        if !(4..=i32::MAX as usize).contains(&len) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the server sent a message with an impossible length"));
        }
        if len > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the server announced a message of {len} bytes where at most {} are accepted", self.limit),
            ));
        }
        if have < 1 + len {
            return Ok(None);
        }
        Ok(Some((b[0], self.start + 5, self.start + 1 + len)))
    }

    /// Read more bytes from the socket. A timeout leaves what has arrived in place.
    fn fill(&mut self) -> io::Result<()> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
            if self.buf.len() > 64 * START_BUF {
                self.buf = vec![0; START_BUF];
            }
        }
        if self.end == self.buf.len() {
            if self.start > 0 {
                self.buf.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            } else {
                let grown = self.buf.len() * 2;
                self.buf.resize(grown, 0);
            }
        }
        if let Some(deadline) = self.deadline {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "it took longer than the connect timeout"));
            }
            self.sock.set_read_timeout(Some(left))?;
        }
        let n = loop {
            match self.sock.read(&mut self.buf[self.end..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => break other?,
            }
        };
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server closed the connection"));
        }
        self.end += n;
        Ok(())
    }

    /// The next message: its type and body. Blocks until it has arrived.
    pub fn read(&mut self) -> io::Result<(u8, &[u8])> {
        loop {
            if let Some((tag, from, to)) = self.peek()? {
                self.start = to;
                self.ready += (tag == b'Z') as u64;
                return Ok((tag, &self.buf[from..to]));
            }
            self.fill()?;
        }
    }

    /// The next message if it is already in the buffer; never touches the socket.
    pub fn read_buffered(&mut self) -> io::Result<Option<(u8, &[u8])>> {
        match self.peek()? {
            Some((tag, from, to)) => {
                self.start = to;
                self.ready += (tag == b'Z') as u64;
                Ok(Some((tag, &self.buf[from..to])))
            }
            None => Ok(None),
        }
    }
}

/// Start a message; returns where its length goes. Finish it with `end`.
pub fn begin(out: &mut Vec<u8>, tag: u8) -> usize {
    out.push(tag);
    out.extend_from_slice(&[0; 4]);
    out.len() - 4
}

pub fn end(out: &mut [u8], at: usize) {
    let len = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&len.to_be_bytes());
}

/// A zero-terminated string. Callers make sure the text holds no zero byte.
pub fn cstr(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

pub fn i16(out: &mut Vec<u8>, n: i16) {
    out.extend_from_slice(&n.to_be_bytes());
}

pub fn i32(out: &mut Vec<u8>, n: i32) {
    out.extend_from_slice(&n.to_be_bytes());
}

/// Reads a message body field by field.
pub struct Cur<'a> {
    b: &'a [u8],
}

fn short() -> DbError {
    DbError("postgres: the server sent a message that ends too early".into())
}

impl<'a> Cur<'a> {
    pub fn new(b: &'a [u8]) -> Cur<'a> {
        Cur { b }
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], DbError> {
        if self.b.len() < n {
            return Err(short());
        }
        let (head, tail) = self.b.split_at(n);
        self.b = tail;
        Ok(head)
    }
    pub fn u8(&mut self) -> Result<u8, DbError> {
        Ok(self.bytes(1)?[0])
    }
    pub fn i16(&mut self) -> Result<i16, DbError> {
        let b = self.bytes(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }
    pub fn i32(&mut self) -> Result<i32, DbError> {
        let b = self.bytes(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// A zero-terminated string.
    pub fn cstr(&mut self) -> Result<&'a [u8], DbError> {
        let at = self.b.iter().position(|&x| x == 0).ok_or_else(short)?;
        let s = &self.b[..at];
        self.b = &self.b[at + 1..];
        Ok(s)
    }
    pub fn rest(&self) -> &'a [u8] {
        self.b
    }
}

/// An ErrorResponse or NoticeResponse.
#[derive(Debug, Default, Clone)]
pub struct ServerError {
    pub severity: String,
    pub code: String,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    pub position: Option<String>,
}

impl ServerError {
    pub fn parse(body: &[u8]) -> ServerError {
        let mut e = ServerError::default();
        let mut c = Cur::new(body);
        while let Ok(field) = c.u8() {
            if field == 0 {
                break;
            }
            let Ok(text) = c.cstr() else { break };
            let text = String::from_utf8_lossy(text).into_owned();
            match field {
                // `V` is the severity that is never translated; prefer it over `S`.
                b'V' => e.severity = text,
                b'S' if e.severity.is_empty() => e.severity = text,
                b'C' => e.code = text,
                b'M' => e.message = text,
                b'D' => e.detail = Some(text),
                b'H' => e.hint = Some(text),
                b'P' => e.position = Some(text),
                _ => {}
            }
        }
        e
    }

    /// The server ends the connection after an error of this severity.
    pub fn fatal(&self) -> bool {
        self.severity == "FATAL" || self.severity == "PANIC"
    }

    /// The error as the rest of the runtime sees it. The text always starts with
    /// `SQLSTATE <code>: `; see `postgres::sqlstate`.
    pub fn into_db(self) -> DbError {
        let mut s = format!("SQLSTATE {}: {}", if self.code.len() == 5 { &self.code } else { "XX000" }, self.message);
        if let Some(p) = &self.position {
            s.push_str(&format!(" (at character {p} of the statement)"));
        }
        if let Some(d) = &self.detail {
            s.push_str(&format!("\n  detail: {d}"));
        }
        if let Some(h) = &self.hint {
            s.push_str(&format!("\n  hint: {h}"));
        }
        DbError(s)
    }
}
