//! Kept files in S3-compatible object storage (AWS S3, Cloudflare R2, MinIO and the like),
//! chosen with `KUMI_FILES=s3`: a deployed app then needs no disk of its own for them.
//!
//! - One object per kept file, under `<KUMI_S3_PREFIX><hash>`, in the bucket
//!   `KUMI_S3_BUCKET` at `KUMI_S3_ENDPOINT` (path-style addresses:
//!   `<endpoint>/<bucket>/<key>`), signed with AWS Signature Version 4 written out here on
//!   the runtime's own SHA-256 and HMAC. No SDK.
//! - Bytes are never all in memory on their way: a put streams the upload from its temp
//!   file, an open hands out the answer's body piece by piece. The payload's SHA-256 is the
//!   file's hash, which the upload already has, so every put is signed over its bytes.
//! - A kept file's address on the server (`files::url`) is answered with a redirect to a
//!   presigned GET of a few minutes, under the type and name the file is served with
//!   anywhere else: the bytes go from the bucket to the browser, never through the app.
//! - With `KUMI_FILES_PUBLIC_URL` (a CDN or a public bucket) `files::public_url` leads
//!   there.
//! - What differs from a folder: the sweep looks at an object's age and then deletes it, in
//!   two requests. A put of the same bytes in the instant between them is lost with the
//!   old object. A folder moves the file aside first; object storage has no such move.
use crate::multipart::{Bytes, Upload};
use crate::sha;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// How to reach a bucket.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// `https://<account>.r2.cloudflarestorage.com`, `https://s3.<region>.amazonaws.com`,
    /// `http://127.0.0.1:9000`. No path.
    pub endpoint: String,
    pub bucket: String,
    /// `auto` for R2, the bucket's region for S3, anything for MinIO (`us-east-1`).
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// Put in front of every key: `files/`, or one prefix per environment in a shared bucket.
    pub prefix: String,
    /// Where the bucket's objects can be read without a signature (a CDN, a public bucket),
    /// without a trailing `/`. Empty: nowhere.
    pub public_base: String,
}

impl Config {
    /// The settings `KUMI_FILES=s3` reads. `Err` names what is missing or wrong.
    pub fn from_env() -> Result<Config, String> {
        let var = |name: &str| crate::run::env_kumi(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let need = |name: &str| var(name).ok_or_else(|| format!("KUMI_FILES=s3 needs {name}"));
        let region = var("KUMI_S3_REGION").unwrap_or_else(|| "us-east-1".to_string());
        let endpoint = var("KUMI_S3_ENDPOINT").unwrap_or_else(|| format!("https://s3.{region}.amazonaws.com"));
        let config = Config {
            bucket: need("KUMI_S3_BUCKET")?,
            access_key_id: need("KUMI_S3_ACCESS_KEY_ID")?,
            secret_access_key: need("KUMI_S3_SECRET_ACCESS_KEY")?,
            prefix: var("KUMI_S3_PREFIX").unwrap_or_default(),
            public_base: var("KUMI_FILES_PUBLIC_URL").unwrap_or_default().trim_end_matches('/').to_string(),
            endpoint,
            region,
        };
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        Endpoint::parse(&self.endpoint)?;
        if self.bucket.is_empty() || !self.bucket.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) {
            return Err(format!("KUMI_S3_BUCKET is not a bucket's name: {:?}", self.bucket));
        }
        if self.prefix.bytes().any(|b| b.is_ascii_control() || b == b'?' || b == b'#') || self.prefix.starts_with('/') {
            return Err(format!("KUMI_S3_PREFIX cannot be part of a key: {:?}", self.prefix));
        }
        if self.region.is_empty() || !self.region.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(format!("KUMI_S3_REGION is not a region: {:?}", self.region));
        }
        if !self.public_base.is_empty() && !self.public_base.starts_with("https://") && !self.public_base.starts_with("http://") {
            return Err(format!("KUMI_FILES_PUBLIC_URL must start with https:// or http://: {:?}", self.public_base));
        }
        Ok(())
    }
}

/// An endpoint taken apart: scheme, host, port.
#[derive(Clone, Debug, PartialEq)]
struct Endpoint {
    tls: bool,
    host: String,
    port: u16,
}

impl Endpoint {
    fn parse(url: &str) -> Result<Endpoint, String> {
        let bad = || format!("KUMI_S3_ENDPOINT must be https://host[:port] or http://host[:port], and is {url:?}");
        let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(bad());
        };
        let rest = rest.trim_end_matches('/');
        if rest.is_empty() || rest.contains(['/', '?', '#', '@']) || rest.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
            return Err(bad());
        }
        let default = if tls { 443 } else { 80 };
        let (host, port) = match rest.rsplit_once(':') {
            // `[::1]` has colons of its own; `[::1]:9000` a port after them.
            Some((h, p)) if !rest.ends_with(']') => (h.to_string(), p.parse::<u16>().map_err(|_| bad())?),
            _ => (rest.to_string(), default),
        };
        if host.is_empty() {
            return Err(bad());
        }
        Ok(Endpoint { tls, host, port })
    }

    /// The `Host` header: the port only where it is not the scheme's own.
    fn authority(&self) -> String {
        if self.port == if self.tls { 443 } else { 80 } { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }
}

// ---------------------------------------------------------------- AWS Signature Version 4

/// Percent-encoding as SigV4 wants it: every byte but `A-Z a-z 0-9 - _ . ~` (and `/` when
/// `keep_slash`) as `%XX` in capitals.
pub fn uri_encode(text: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (keep_slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What is signed: the request as SigV4 sees it.
pub struct Signed<'a> {
    pub method: &'a str,
    /// The path, already encoded (`uri_encode(path, true)`).
    pub path: &'a str,
    /// The query's pairs, not encoded; any order.
    pub query: &'a [(String, String)],
    /// The headers that are signed, any case and order. `host` among them.
    pub headers: &'a [(String, String)],
    /// The payload's SHA-256 in hex, or `UNSIGNED-PAYLOAD`.
    pub payload: &'a str,
}

/// The key a day's signatures are made with.
fn signing_key(secret: &str, day: &str, region: &str) -> [u8; 32] {
    let k = sha::hmac(format!("AWS4{secret}").as_bytes(), day.as_bytes());
    let k = sha::hmac(&k, region.as_bytes());
    let k = sha::hmac(&k, b"s3");
    sha::hmac(&k, b"aws4_request")
}

/// The canonical query string: pairs encoded, sorted by key then value, joined by `&`.
fn canonical_query(query: &[(String, String)]) -> String {
    let mut pairs: Vec<(String, String)> = query.iter().map(|(k, v)| (uri_encode(k, false), uri_encode(v, false))).collect();
    pairs.sort();
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// The signature of `req` at `amz_date` (`20130524T000000Z`), with the names of the signed
/// headers: `(signature, signed_headers)`.
pub fn sign(req: &Signed, amz_date: &str, region: &str, secret: &str) -> (String, String) {
    let mut headers: Vec<(String, String)> =
        req.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    headers.sort();
    let signed: Vec<&str> = headers.iter().map(|(k, _)| k.as_str()).collect();
    let signed = signed.join(";");
    let mut canonical = format!("{}\n{}\n{}\n", req.method, req.path, canonical_query(req.query));
    for (k, v) in &headers {
        canonical.push_str(&format!("{k}:{v}\n"));
    }
    canonical.push_str(&format!("\n{signed}\n{}", req.payload));
    let day = &amz_date[..8.min(amz_date.len())];
    let scope = format!("{day}/{region}/s3/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha::hex(&sha::sha256(canonical.as_bytes())));
    (sha::hex(&sha::hmac(&signing_key(secret, day, region), to_sign.as_bytes())), signed)
}

/// `20130524T000000Z` for Unix milliseconds.
pub fn amz_date(ms: i64) -> String {
    let mut iso = String::new();
    crate::time::iso_into(&mut iso, crate::time::DateTime::from_ms(ms));
    // `2013-05-24T00:00:00Z` or with milliseconds: the digits only.
    let digits: String = iso.chars().filter(char::is_ascii_digit).take(14).collect();
    format!("{}T{}Z", &digits[..8], &digits[8..14])
}

// ---------------------------------------------------------------- the store

/// A bucket that keeps files.
pub struct S3 {
    config: Config,
    endpoint: Endpoint,
}

trait Wire: Read + Write + Send {}
impl<T: Read + Write + Send> Wire for T {}

/// An answer's head, and its body still to read.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: BufReader<Box<dyn Wire>>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn length(&self) -> Option<u64> {
        self.header("content-length").and_then(|v| v.trim().parse().ok())
    }
    /// The whole body, at most `max` bytes.
    fn read_all(mut self, max: u64) -> std::io::Result<Vec<u8>> {
        let chunked = self.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let mut out = Vec::new();
        if chunked {
            loop {
                let mut line = String::new();
                if (&mut self.body).take(1024).read_line(&mut line)? == 0 {
                    return Err(std::io::Error::other("s3: the answer ended in the middle"));
                }
                let size = u64::from_str_radix(line.trim().split(';').next().unwrap_or("").trim(), 16)
                    .map_err(|_| std::io::Error::other("s3: a chunk without a size"))?;
                if size == 0 {
                    break;
                }
                if (out.len() as u64).saturating_add(size) > max {
                    return Err(std::io::Error::other("s3: the answer is too large"));
                }
                (&mut self.body).take(size).read_to_end(&mut out)?;
                let mut end = [0u8; 2];
                self.body.read_exact(&mut end)?;
            }
        } else if let Some(len) = self.length() {
            if len > max {
                return Err(std::io::Error::other("s3: the answer is too large"));
            }
            (&mut self.body).take(len).read_to_end(&mut out)?;
            if (out.len() as u64) < len {
                return Err(std::io::Error::other("s3: the answer ended in the middle"));
            }
        } else {
            (&mut self.body).take(max.saturating_add(1)).read_to_end(&mut out)?;
            if out.len() as u64 > max {
                return Err(std::io::Error::other("s3: the answer is too large"));
            }
        }
        Ok(out)
    }
    /// An answer that is not a success, as an error: `NotFound` for 404.
    fn failure(self, what: &str) -> std::io::Error {
        let status = self.status;
        let text = self.read_all(16 << 10).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let code = between(&text, "<Code>", "</Code>").unwrap_or("");
        let kind = if status == 404 { std::io::ErrorKind::NotFound } else { std::io::ErrorKind::Other };
        std::io::Error::new(kind, format!("s3: {what} was answered {status} {code}").trim_end().to_string())
    }
}

/// The text between the first `open` and the `close` after it.
fn between<'t>(text: &'t str, open: &str, close: &str) -> Option<&'t str> {
    let start = text.find(open)? + open.len();
    let len = text[start..].find(close)?;
    Some(&text[start..start + len])
}

/// The longest answer that is read whole (an error, a page of a listing).
const MAX_ANSWER: u64 = 8 << 20;
/// The largest object read from an answer that does not say its length.
const NO_LENGTH: u64 = 64 << 20;

impl S3 {
    /// A store for the bucket `config` names. Nothing is asked of the bucket yet.
    pub fn new(config: Config) -> Result<S3, String> {
        config.check()?;
        let endpoint = Endpoint::parse(&config.endpoint)?;
        Ok(S3 { config, endpoint })
    }

    /// The store `KUMI_FILES=s3` and the `KUMI_S3_*` settings describe.
    pub fn from_env() -> Result<S3, String> {
        S3::new(Config::from_env()?)
    }

    /// The object's key for a file hash (64 lowercase hex digits) or a direct-upload key
    /// (`"u:<32..=64 lowercase hex>"`). Nothing else is ever made into an object key.
    fn key(&self, hash: &str) -> std::io::Result<String> {
        if let Some(tok) = super::upload_token(hash) {
            return Ok(format!("{}uploads/{tok}", self.config.prefix));
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(std::io::Error::other("not the hash of a file"));
        }
        Ok(format!("{}{hash}", self.config.prefix))
    }

    /// The encoded path of an object (or of the bucket, for an empty key).
    fn path(&self, key: &str) -> String {
        if key.is_empty() { uri_encode(&format!("/{}", self.config.bucket), true) } else { uri_encode(&format!("/{}/{key}", self.config.bucket), true) }
    }

    fn connect(&self) -> std::io::Result<Box<dyn Wire>> {
        let addrs = (self.endpoint.host.trim_start_matches('[').trim_end_matches(']'), self.endpoint.port).to_socket_addrs()?;
        let mut last = std::io::Error::other("s3: the endpoint's host has no address");
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
                Ok(stream) => {
                    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
                    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
                    let _ = stream.set_nodelay(true);
                    if !self.endpoint.tls {
                        return Ok(Box::new(stream));
                    }
                    let tls = crate::tls::connect_verified(stream, &self.endpoint.host).map_err(std::io::Error::other)?;
                    return Ok(Box::new(tls));
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Send a request whose body (of `len` bytes, with the SHA-256 `payload`) `body` writes,
    /// and read the head of the answer.
    fn request(
        &self,
        method: &str,
        key: &str,
        query: &[(String, String)],
        payload: &str,
        len: u64,
        body: &mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>,
    ) -> std::io::Result<Answer> {
        let path = self.path(key);
        let date = amz_date(crate::run::now_ms());
        let host = self.endpoint.authority();
        let mut headers = vec![("host".to_string(), host), ("x-amz-content-sha256".to_string(), payload.to_string()), ("x-amz-date".to_string(), date.clone())];
        let (signature, signed) =
            sign(&Signed { method, path: &path, query, headers: &headers, payload }, &date, &self.config.region, &self.config.secret_access_key);
        let day = &date[..8];
        headers.push((
            "authorization".to_string(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{day}/{}/s3/aws4_request, SignedHeaders={signed}, Signature={signature}",
                self.config.access_key_id, self.config.region
            ),
        ));
        let query = canonical_query(query);
        let mut head = format!("{method} {path}{}{query} HTTP/1.1\r\n", if query.is_empty() { "" } else { "?" });
        for (k, v) in &headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        if method == "PUT" || len > 0 {
            head.push_str(&format!("content-length: {len}\r\n"));
        }
        head.push_str("connection: close\r\n\r\n");
        let mut wire = self.connect()?;
        {
            let mut out = std::io::BufWriter::with_capacity(64 << 10, &mut wire);
            out.write_all(head.as_bytes())?;
            body(&mut out)?;
            out.flush()?;
        }
        let mut reader = BufReader::with_capacity(64 << 10, wire);
        let mut status_line = String::new();
        (&mut reader).take(8 << 10).read_line(&mut status_line)?;
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| std::io::Error::other("s3: the endpoint did not answer HTTP"))?;
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            if (&mut reader).take(16 << 10).read_line(&mut line)? == 0 {
                return Err(std::io::Error::other("s3: the answer ended in its head"));
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                break;
            }
            if headers.len() > 200 {
                return Err(std::io::Error::other("s3: an answer with too many headers"));
            }
            if let Some((k, v)) = line.split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        Ok(Answer { status, headers, body: reader })
    }

    fn no_body(&self, method: &str, key: &str, query: &[(String, String)]) -> std::io::Result<Answer> {
        // The SHA-256 of nothing.
        const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        self.request(method, key, query, EMPTY, 0, &mut |_| Ok(()))
    }

    /// A presigned GET of the object for `hash`, good for `seconds`, with the headers its
    /// answer is to carry (`response-content-type`, `response-content-disposition`,
    /// `response-cache-control`).
    pub fn presign_get(&self, hash: &str, seconds: u64, answer_headers: &[(&str, &str)]) -> std::io::Result<String> {
        self.presign_get_at(hash, seconds, answer_headers, crate::run::now_ms())
    }

    /// As `presign_get`, signed at the time `now_ms`.
    pub fn presign_get_at(&self, hash: &str, seconds: u64, answer_headers: &[(&str, &str)], now_ms: i64) -> std::io::Result<String> {
        let key = self.key(hash)?;
        let path = self.path(&key);
        let date = amz_date(now_ms);
        let mut query: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".to_string(), "AWS4-HMAC-SHA256".to_string()),
            ("X-Amz-Credential".to_string(), format!("{}/{}/{}/s3/aws4_request", self.config.access_key_id, &date[..8], self.config.region)),
            ("X-Amz-Date".to_string(), date.clone()),
            // S3 takes at most seven days.
            ("X-Amz-Expires".to_string(), seconds.clamp(1, 604_800).to_string()),
            ("X-Amz-SignedHeaders".to_string(), "host".to_string()),
        ];
        for (k, v) in answer_headers {
            query.push((format!("response-{k}"), v.to_string()));
        }
        let headers = [("host".to_string(), self.endpoint.authority())];
        let (signature, _) = sign(
            &Signed { method: "GET", path: &path, query: &query, headers: &headers, payload: "UNSIGNED-PAYLOAD" },
            &date,
            &self.config.region,
            &self.config.secret_access_key,
        );
        query.push(("X-Amz-Signature".to_string(), signature));
        Ok(format!("{}{path}?{}", self.config.endpoint.trim_end_matches('/'), canonical_query(&query)))
    }

    /// A presigned PUT of a direct client upload object (`hash` = `"u:<hex>"`), good for
    /// `seconds` (clamped to `60..=3600`), binding the `Content-Type` header.
    pub fn presign_put(&self, hash: &str, content_type: &str, seconds: u64) -> std::io::Result<String> {
        self.presign_put_at(hash, content_type, seconds, crate::run::now_ms())
    }

    /// As `presign_put`, signed at the time `now_ms`.
    pub fn presign_put_at(&self, hash: &str, content_type: &str, seconds: u64, now_ms: i64) -> std::io::Result<String> {
        if super::upload_token(hash).is_none() {
            return Err(std::io::Error::other("presign_put requires a direct-upload key"));
        }
        let ct = content_type.trim();
        if ct.is_empty() || ct.len() > 128 || ct.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(std::io::Error::other("invalid content_type for presigned PUT"));
        }
        let key = self.key(hash)?;
        let path = self.path(&key);
        let date = amz_date(now_ms);
        let mut query: Vec<(String, String)> = vec![
            ("X-Amz-Algorithm".to_string(), "AWS4-HMAC-SHA256".to_string()),
            ("X-Amz-Credential".to_string(), format!("{}/{}/{}/s3/aws4_request", self.config.access_key_id, &date[..8], self.config.region)),
            ("X-Amz-Date".to_string(), date.clone()),
            ("X-Amz-Expires".to_string(), seconds.clamp(60, 3600).to_string()),
            ("X-Amz-SignedHeaders".to_string(), "content-type;host".to_string()),
        ];
        let headers = [("content-type".to_string(), ct.to_string()), ("host".to_string(), self.endpoint.authority())];
        let (signature, _) = sign(
            &Signed { method: "PUT", path: &path, query: &query, headers: &headers, payload: "UNSIGNED-PAYLOAD" },
            &date,
            &self.config.region,
            &self.config.secret_access_key,
        );
        query.push(("X-Amz-Signature".to_string(), signature));
        Ok(format!("{}{path}?{}", self.config.endpoint.trim_end_matches('/'), canonical_query(&query)))
    }

    /// The object's address under `KUMI_FILES_PUBLIC_URL`, when that is set.
    pub fn public(&self, hash: &str) -> Option<String> {
        if self.config.public_base.is_empty() {
            return None;
        }
        let key = self.key(hash).ok()?;
        Some(format!("{}/{}", self.config.public_base, uri_encode(&key, true)))
    }

    /// The objects under the prefix (or under `prefix + start`), with how long ago each was
    /// put, a page of at most 1000 at a time.
    fn listing(&self, start: &str) -> std::io::Result<Vec<(String, Duration)>> {
        let now = crate::run::now_ms();
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut query = vec![("list-type".to_string(), "2".to_string()), ("prefix".to_string(), format!("{}{start}", self.config.prefix))];
            if let Some(t) = &token {
                query.push(("continuation-token".to_string(), t.clone()));
            }
            let answer = self.no_body("GET", "", &query)?;
            if answer.status != 200 {
                return Err(answer.failure("a listing"));
            }
            let page = answer.read_all(MAX_ANSWER)?;
            let page = String::from_utf8_lossy(&page);
            let mut rest: &str = &page;
            while let Some(at) = rest.find("<Contents>") {
                let end = rest[at..].find("</Contents>").map_or(rest.len(), |e| at + e);
                let item = &rest[at..end];
                rest = &rest[end..];
                let (Some(key), Some(when)) = (between(item, "<Key>", "</Key>"), between(item, "<LastModified>", "</LastModified>")) else { continue };
                let Some(rel) = key.strip_prefix(self.config.prefix.as_str()) else { continue };
                // Only what this store could have put: a 64-hex hash or `uploads/<tok>`.
                let logical = if let Some(tok) = rel.strip_prefix("uploads/") {
                    if (32..=64).contains(&tok.len()) && tok.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                        format!("u:{tok}")
                    } else {
                        continue;
                    }
                } else if rel.len() == 64 && rel.bytes().all(|b| b.is_ascii_hexdigit()) {
                    rel.to_string()
                } else {
                    continue;
                };
                let put = crate::time::DateTime::parse(when).map_or(now, |t| t.ms());
                out.push((logical, Duration::from_millis(now.saturating_sub(put).max(0) as u64)));
            }
            let truncated = between(&page, "<IsTruncated>", "</IsTruncated>") == Some("true");
            let next = between(&page, "<NextContinuationToken>", "</NextContinuationToken>").map(|t| t.replace("&amp;", "&"));
            if !truncated || next.is_none() {
                return Ok(out);
            }
            // A bucket that hands out the same page again would be listed for ever.
            if next == token {
                return Err(std::io::Error::other("s3: a listing that does not move on"));
            }
            token = next;
        }
    }
}

impl super::Store for S3 {
    fn put(&self, hash: &str, upload: &Upload) -> std::io::Result<()> {
        let key = self.key(hash)?;
        // The upload's hash is of its bytes: the payload is signed as it is, never as
        // `UNSIGNED-PAYLOAD`, and a store that received other bytes refuses them.
        let payload = upload.sha256.clone();
        if payload != hash {
            return Err(std::io::Error::other("the bytes are not those of the hash"));
        }
        let answer = self.request("PUT", &key, &[], &payload, upload.size, &mut |out| match &upload.bytes {
            Bytes::Mem(b) => out.write_all(b),
            Bytes::Temp(t) => std::io::copy(&mut std::fs::File::open(&t.path)?, out).map(|_| ()),
        })?;
        if answer.status / 100 != 2 {
            return Err(answer.failure("a put"));
        }
        Ok(())
    }

    fn get(&self, hash: &str) -> std::io::Result<Vec<u8>> {
        let (mut bytes, len) = self.open(hash)?;
        let mut out = Vec::with_capacity(len.min(MAX_ANSWER) as usize);
        bytes.read_to_end(&mut out)?;
        Ok(out)
    }

    fn open(&self, hash: &str) -> std::io::Result<(Box<dyn Read + Send>, u64)> {
        let key = self.key(hash)?;
        let answer = self.no_body("GET", &key, &[])?;
        if answer.status != 200 {
            return Err(answer.failure("a get"));
        }
        match answer.length() {
            Some(len) => Ok((Box::new(Exact { inner: answer.body.take(len), left: len }), len)),
            // No length (a chunked answer, which no bucket sends for an object): read whole,
            // as a store without pieces does, up to a bound.
            None => {
                let bytes = answer.read_all(NO_LENGTH)?;
                let len = bytes.len() as u64;
                Ok((Box::new(std::io::Cursor::new(bytes)), len))
            }
        }
    }

    fn remove_older(&self, hash: &str, older_than: Duration) -> std::io::Result<bool> {
        let key = self.key(hash)?;
        let start = key.strip_prefix(self.config.prefix.as_str()).unwrap_or(&key);
        let Some((_, age)) = self.listing(start)?.into_iter().find(|(h, _)| h == hash) else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "s3: no such object"));
        };
        if age < older_than {
            return Ok(false);
        }
        let answer = self.no_body("DELETE", &key, &[])?;
        if answer.status / 100 != 2 {
            return Err(answer.failure("a delete"));
        }
        Ok(true)
    }

    fn list(&self) -> std::io::Result<Vec<(String, Duration)>> {
        self.listing("")
    }

    fn free(&self) -> Option<u64> {
        // Uploads still arrive on this machine's disk, in its temp folder: that is the
        // space the floor holds.
        super::disk_free(&std::env::temp_dir())
    }

    fn presign(&self, hash: &str, seconds: u64, answer_headers: &[(&str, &str)]) -> Option<String> {
        self.presign_get(hash, seconds, answer_headers).ok()
    }

    fn presign_put(&self, hash: &str, content_type: &str, seconds: u64) -> Option<String> {
        self.presign_put(hash, content_type, seconds).ok()
    }

    fn head(&self, hash: &str) -> std::io::Result<Option<u64>> {
        S3::head(self, hash)
    }

    fn public_url(&self, hash: &str) -> Option<String> {
        self.public(hash)
    }

    fn remote(&self) -> bool {
        true
    }
}

impl S3 {
    /// The HEAD of an object: its size, or `None` when there is none.
    pub fn head(&self, hash: &str) -> std::io::Result<Option<u64>> {
        let key = self.key(hash)?;
        let answer = self.no_body("HEAD", &key, &[])?;
        match answer.status {
            200 => Ok(Some(answer.length().unwrap_or(0))),
            404 => Ok(None),
            status => Err(std::io::Error::other(format!("s3: a head was answered {status}"))),
        }
    }
}

/// A body of a known length: one that ends early is an error, not a short file.
struct Exact<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "s3: the object ended in the middle"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoint_is_scheme_host_and_port() {
        assert_eq!(
            Endpoint::parse("https://abc.r2.cloudflarestorage.com").unwrap(),
            Endpoint { tls: true, host: "abc.r2.cloudflarestorage.com".into(), port: 443 }
        );
        assert_eq!(Endpoint::parse("http://127.0.0.1:9000/").unwrap(), Endpoint { tls: false, host: "127.0.0.1".into(), port: 9000 });
        assert_eq!(Endpoint::parse("http://127.0.0.1:9000").unwrap().authority(), "127.0.0.1:9000");
        assert_eq!(Endpoint::parse("https://s3.amazonaws.com:443").unwrap().authority(), "s3.amazonaws.com");
        for bad in ["", "s3.amazonaws.com", "ftp://x", "https://", "https://x/bucket", "https://u@x", "https://x:port", "https://x y"] {
            assert!(Endpoint::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_date_is_written_as_sigv4_wants_it() {
        // 2013-05-24T00:00:00Z
        assert_eq!(amz_date(1_369_353_600_000), "20130524T000000Z");
        assert_eq!(amz_date(1_369_353_600_999 + 3_723_000), "20130524T010203Z");
    }

    #[test]
    fn encoding_keeps_only_unreserved_bytes() {
        assert_eq!(uri_encode("a b/c~d*e", false), "a%20b%2Fc~d%2Ae");
        assert_eq!(uri_encode("/test$file.text", true), "/test%24file.text");
        assert_eq!(uri_encode("caf\u{e9}", false), "caf%C3%A9");
    }

    #[test]
    fn presign_put_signs_content_type_and_uploads_key() {
        let s3 = S3::new(Config {
            endpoint: "https://acct.r2.cloudflarestorage.com".into(),
            bucket: "docs".into(),
            region: "auto".into(),
            access_key_id: "AKIAEXAMPLE".into(),
            secret_access_key: "secret-key".into(),
            prefix: "app/".into(),
            public_base: "https://cdn.example.com".into(),
        })
        .unwrap();
        let key = "u:0123456789abcdef0123456789abcdef";
        assert_eq!(s3.key(key).unwrap(), "app/uploads/0123456789abcdef0123456789abcdef");
        assert_eq!(s3.public(key).as_deref(), Some("https://cdn.example.com/app/uploads/0123456789abcdef0123456789abcdef"));

        let url = s3.presign_put_at(key, "application/pdf", 900, 1_700_000_000_000).unwrap();
        assert!(url.starts_with("https://acct.r2.cloudflarestorage.com/docs/app/uploads/0123456789abcdef0123456789abcdef?"), "{url}");
        assert!(url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"), "{url}");
        assert!(url.contains("X-Amz-Expires=900"), "{url}");
        assert!(url.contains("X-Amz-SignedHeaders=content-type%3Bhost"), "{url}");
        assert!(url.contains("X-Amz-Signature="), "{url}");

        // Reject non-upload keys and bad content types.
        assert!(s3.presign_put_at(&"a".repeat(64), "application/pdf", 900, 1_700_000_000_000).is_err());
        assert!(s3.presign_put_at(key, "text/plain\r\nX-Bad: 1", 900, 1_700_000_000_000).is_err());
    }
}
