//! Uploaded files: what a script sees of one, where a kept one lives, and how it is served.
//!
//! - A script's input of type `file` is a [`File`]: a handle with a name for display, a
//!   size, a content type and a hash. The body can read it within a bound (`text`, `bytes`)
//!   or keep it (`cx.files.keep`), which gives an id to store in a row.
//! - The content type is a label and decides one thing only: how the file is served. It
//!   comes from the bytes where that is cheap and safe (a few image types, PDF, text) and
//!   from the sender otherwise; a sender's word against the bytes loses.
//! - A kept file lives in a [`Store`] under the hash of its bytes, with a row in
//!   `kumi_files` that says what it is. The row is written with the script's transaction;
//!   the bytes are put first, so a row never names bytes that are not there. Bytes no row
//!   names are removed by [`sweep`].
//! - A kept file is served from `/_kumi/files/<id>` to whoever holds an address the
//!   server signed ([`url`]), until that address runs out. It is never served as something
//!   a browser would run: see [`serve`].
//! - A script can answer a file itself ([`FileAnswer`], `[output] file = { .. }` in its
//!   spec): bytes it built, or a kept file by its id. It goes out under the same rules as a
//!   kept file does ([`answer`]).
//! - The store is a folder by default, and a bucket of S3-compatible object storage with
//!   `KUMI_FILES=s3` ([`s3`]). A bucket's files are not sent through the app: their
//!   address on the server answers with a redirect to a presigned GET of a few minutes,
//!   and [`public_url`] leads to `KUMI_FILES_PUBLIC_URL` (a CDN) where that is set.
pub mod s3;

use crate::db::{Conn, DbError, Val};
use crate::http::{Req, Resp};
use crate::multipart::{Bytes, Upload};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// The system table of kept files.
pub const TABLE: &str = "kumi_files";

/// The content types a file is shown under in the browser itself. Every other file is a
/// download. None of these can carry script that runs in the app's origin.
const INLINE: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "application/pdf"];

/// True when `head` starts with an ISO BMFF `ftyp` box declaring AVIF (`avif`/`avis` as major
/// brand, or as a compatible brand under `mif1`/`msf1`).
fn is_avif(head: &[u8]) -> bool {
    if head.len() < 12 || &head[4..8] != b"ftyp" {
        return false;
    }
    let box_len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if box_len != 0 && box_len < 16 {
        return false;
    }
    let major = &head[8..12];
    if major == b"avif" || major == b"avis" {
        return true;
    }
    if major == b"mif1" || major == b"msf1" {
        let end = if box_len == 0 { head.len() } else { box_len.min(head.len()) };
        let mut at = 16;
        while at + 4 <= end {
            let brand = &head[at..at + 4];
            if brand == b"avif" || brand == b"avis" {
                return true;
            }
            at += 4;
        }
    }
    false
}

/// What the first bytes say a file is, for the few types that say so themselves.
pub fn sniff(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if head.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        Some("image/webp")
    } else if is_avif(head) {
        Some("image/avif")
    } else if head.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else {
        None
    }
}

/// True when `head`, the beginning of a file, reads as text: UTF-8 (a character cut off at
/// the very end is let through) with no control characters but tab and line ends.
fn reads_as_text(head: &[u8]) -> bool {
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        Err(e) if head.len() - e.valid_up_to() < 4 && e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or(""),
        Err(_) => return false,
    };
    !text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

/// True when `head` is valid UTF-8 text whose root XML element (after optional UTF-8 BOM,
/// whitespace, `<?...?>` XML declarations, `<!--...-->` comments, and `<!DOCTYPE svg ...>`)
/// is `<svg`. Prevents HTML or binary payloads spoofed as `image/svg+xml`.
fn reads_as_svg(head: &[u8]) -> bool {
    if !reads_as_text(head) {
        return false;
    }
    let raw = match std::str::from_utf8(head) {
        Ok(t) => t,
        Err(e) if head.len() - e.valid_up_to() < 4 && e.error_len().is_none() => std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or(""),
        Err(_) => return false,
    };
    let mut s = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("<?") {
            let Some(end) = rest.find("?>") else { return false };
            s = &rest[end + 2..];
        } else if let Some(rest) = s.strip_prefix("<!--") {
            let Some(end) = rest.find("-->") else { return false };
            s = &rest[end + 3..];
        } else if let Some(rest) = after_word(s, "<!doctype") {
            let Some(end) = rest.find('>') else { return false };
            let decl = rest[..end].trim_start();
            if !after_word(decl, "svg").is_some_and(|more| more.chars().next().is_none_or(|c| c.is_ascii_whitespace())) {
                return false;
            }
            s = &rest[end + 1..];
        } else {
            break;
        }
    }
    after_word(s, "<svg").is_some_and(|more| more.chars().next().is_none_or(|c| c.is_ascii_whitespace() || matches!(c, '>' | '/' | ':')))
}

/// What follows `word` (ASCII, any case) at the start of `s`. `s` is what a stranger sent: it
/// may hold a character of several bytes where the word would end.
fn after_word<'a>(s: &'a str, word: &str) -> Option<&'a str> {
    s.get(..word.len()).filter(|start| start.eq_ignore_ascii_case(word)).map(|_| &s[word.len()..])
}

/// The content type a file is labelled with: what its bytes say where they say anything,
/// the sender's word where it is one of the text types and the bytes read as text (or
/// `image/svg+xml` when the bytes read as an `<svg>` document), and `application/octet-stream`
/// when the sender's word is contradicted or is no content type.
pub fn label(declared: &str, head: &[u8]) -> String {
    if let Some(found) = sniff(head) {
        return found.to_string();
    }
    let declared = declared.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let token = |s: &str| !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b));
    let well_formed = declared.split_once('/').is_some_and(|(a, b)| token(a) && token(b));
    // A type the bytes would have shown, and did not: the sender's word is wrong.
    let lies =
        INLINE.contains(&declared.as_str()) || (declared.starts_with("text/") && !reads_as_text(head)) || (declared == "image/svg+xml" && !reads_as_svg(head));
    if !well_formed || lies { "application/octet-stream".to_string() } else { declared }
}

/// A file name for display: the last path component, without control characters, at most
/// 200 characters. Never used as a path.
pub fn display_name(sent: &str) -> String {
    let last = sent.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last.chars().filter(|c| !c.is_control()).take(200).collect();
    let clean = clean.trim().trim_matches('.').trim();
    if clean.is_empty() { "file".to_string() } else { clean.to_string() }
}

/// An uploaded file as a script's body sees it.
#[derive(Clone)]
pub struct File {
    /// The name it was sent under, cleaned for display. A label: never a path.
    pub name: String,
    /// Its size in bytes.
    pub size: i64,
    /// What it is: from its bytes where they say, otherwise as the sender said.
    pub content_type: String,
    /// SHA-256 of its bytes, in hex.
    pub sha256: String,
    /// True when the bytes arrived as a raw HTTP request body rather than a multipart or JSON upload.
    pub raw: bool,
    upload: Arc<Upload>,
}

impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "File {{ name: {:?}, size: {}, content_type: {:?}, sha256: {:?}, raw: {} }}", self.name, self.size, self.content_type, self.sha256, self.raw)
    }
}

impl PartialEq for File {
    fn eq(&self, other: &File) -> bool {
        self.name == other.name && self.sha256 == other.sha256 && self.content_type == other.content_type && self.raw == other.raw
    }
}

/// What a file field takes: the most bytes, and the content types (none: any).
pub struct Rule {
    pub max_bytes: i64,
    pub accept: &'static [&'static str],
}

impl File {
    /// The file of an upload, held to the field's rule. `Err` says what is wrong with it.
    pub fn of(upload: &Arc<Upload>, rule: &Rule) -> Result<File, String> {
        if upload.size > rule.max_bytes.max(0) as u64 {
            return Err(format!("is {} bytes, and at most {} are taken", upload.size, rule.max_bytes));
        }
        let head = upload.head(4096).map_err(|e| format!("could not be read: {e}"))?;
        let content_type = label(&upload.declared, &head);
        if !rule.accept.is_empty() && !rule.accept.contains(&content_type.as_str()) {
            return Err(format!("is {content_type}, and this field takes {}", rule.accept.join(", ")));
        }
        Ok(File {
            name: display_name(&upload.name),
            size: upload.size as i64,
            content_type,
            sha256: upload.sha256.clone(),
            raw: upload.raw,
            upload: upload.clone(),
        })
    }

    /// A file made of bytes, for tests.
    pub fn test(name: &str, declared: &str, bytes: &[u8]) -> File {
        let upload = Arc::new(Upload::from_bytes("", name, declared, bytes.to_vec()));
        File::of(&upload, &Rule { max_bytes: i64::MAX, accept: &[] }).expect("a file with no rule to break")
    }

    /// The bytes, when the file is at most `max` bytes. `None` when it is larger (or can no
    /// longer be read).
    pub fn bytes(&self, max: usize) -> Option<Vec<u8>> {
        if self.upload.size > max as u64 {
            return None;
        }
        match &self.upload.bytes {
            Bytes::Mem(b) => Some(b.clone()),
            Bytes::Temp(t) => std::fs::read(&t.path).ok(),
        }
    }

    /// Open a streaming reader over this file's bytes without buffering the whole file in memory.
    pub(crate) fn open_reader(&self) -> std::io::Result<Box<dyn std::io::Read + '_>> {
        match &self.upload.bytes {
            Bytes::Mem(b) => Ok(Box::new(std::io::Cursor::new(b.as_slice()))),
            Bytes::Temp(t) => Ok(Box::new(std::fs::File::open(&t.path)?)),
        }
    }

    /// The file as text, when it is at most `max` bytes of UTF-8. `None` otherwise.
    pub fn text(&self, max: usize) -> Option<String> {
        String::from_utf8(self.bytes(max)?).ok()
    }
}

/// A file a call keeps: the row `kumi_files` gets.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub id: i64,
    pub sha256: String,
    pub size: i64,
    pub content_type: String,
    pub name: String,
    pub script: &'static str,
}

/// A short-lived signed PUT URL for uploading a file directly from a browser or mobile client
/// to object storage (Cloudflare R2 / S3) or local dev storage without buffering the bytes
/// through the application action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresignedUpload {
    /// Opaque upload key (`"u:<hex>"`) to pass back to `cx.files.confirm_upload`.
    pub key: String,
    /// Presigned PUT URL (`https://...` for S3/R2, or `/_kumi/upload/<tok>?...` in local dev).
    pub url: String,
    /// Required `Content-Type` header the client must send on the PUT request.
    pub content_type: String,
    /// Maximum allowed byte size enforced on confirm (and on local dev PUT).
    pub max_bytes: i64,
    /// Validity window in seconds (`60..=3600`).
    pub expires_in: i64,
}

/// Extract the hex token from a direct-upload key (`"u:<32..=64 lowercase hex>"`).
pub(crate) fn upload_token(hash: &str) -> Option<&str> {
    let tok = hash.strip_prefix("u:")?;
    ((32..=64).contains(&tok.len()) && tok.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then_some(tok)
}

fn clean_content_type(ct: &str) -> Result<String, DbError> {
    let ct = ct.trim();
    if ct.is_empty() || ct.len() > 128 || ct.bytes().any(|b| b < 0x20 || b == 0x7f) || !ct.contains('/') {
        return Err(DbError(format!(
            "invalid content_type `{ct}` (validate user-supplied MIME types with `one_of` in spec.toml or return Error::Invalid before calling presign_upload)"
        )));
    }
    Ok(ct.to_string())
}

fn clean_upload_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    let cleaned: String = base.chars().filter(|c| !c.is_control()).take(200).collect();
    if cleaned.is_empty() { "upload".to_string() } else { cleaned }
}

/// The capability to keep files (`[effects] files = true`): `cx.files`.
pub struct Files {
    rng: crate::run::Rng,
    script: &'static str,
    pub kept: Vec<Kept>,
    pub forgotten: Vec<i64>,
}

impl Files {
    /// `seed` is the call's: in a test the ids a call gives out are the same on every run.
    /// In a server they owe nothing to it (`keep`).
    pub fn new(seed: u64, script: &'static str) -> Files {
        Files { rng: crate::run::Rng::new(seed ^ 0x6669_6c65_735f_6964), script, kept: Vec::new(), forgotten: Vec::new() }
    }

    /// As `new`, with ids made as a server makes them (`true`) or as a test does.
    pub fn with_ids(seed: u64, script: &'static str, from_the_system: bool) -> Files {
        Files { rng: crate::run::Rng::with_tokens(seed ^ 0x6669_6c65_735f_6964, from_the_system), script, kept: Vec::new(), forgotten: Vec::new() }
    }

    /// Keep `file`: its bytes go into the app's file store now, and when the call commits
    /// there is a row for it. Returns the id to store in a row of your own; a view shows
    /// the file with `{{ file_url(id) }}`. A call that fails keeps no row, and bytes that
    /// no row names are removed later.
    ///
    /// The id is a number below 2^53. In a server it is taken from the operating system, as
    /// a token is (`Rng::token`): it follows from nothing else the call hands out, another
    /// id of the same call included. (It used to be a number of the call's generator, whose
    /// numbers give each other away.) Access never rests on the id: an address is signed.
    /// In a test it is the generator's, the same on every run.
    pub fn keep(&mut self, file: &File) -> Result<i64, DbError> {
        if let Some(store) = STORE.get() {
            // The check before the call ran (507) saw the same: this is for the file that
            // is kept after the disk filled up meanwhile.
            if !room(file.size.max(0) as u64) {
                return Err(DbError("the file store takes no file: the disk has less free space than KUMI_FILES_MIN_FREE leaves alone".to_string()));
            }
            store.put(&file.sha256, &file.upload).map_err(|e| DbError(format!("the file store could not take a file: {e}")))?;
        }
        let drawn = u64::from_str_radix(&self.rng.token()[..16], 16).unwrap_or(0);
        let id = (drawn & ((1 << 53) - 1)).max(1) as i64;
        self.kept.push(Kept {
            id,
            sha256: file.sha256.clone(),
            size: file.size,
            content_type: file.content_type.clone(),
            name: file.name.clone(),
            script: self.script,
        });
        Ok(id)
    }

    /// Keep a file the script made itself: `cx.files.keep_text("export.csv", "text/csv",
    /// text)?`. For what is too large or too slow to build while a caller waits: a job
    /// builds it and keeps it, and a page answers it with `FileAnswer::kept(id)`, which is
    /// sent from the store. Its type is labelled as an upload's is: by its bytes where
    /// they say what they are.
    pub fn keep_text(&mut self, name: &str, content_type: &str, text: String) -> Result<i64, DbError> {
        self.keep_bytes(name, content_type, text.into_bytes())
    }

    /// As `keep_text`, for bytes.
    pub fn keep_bytes(&mut self, name: &str, content_type: &str, bytes: Vec<u8>) -> Result<i64, DbError> {
        let upload = Arc::new(Upload::from_bytes("", name, content_type, bytes));
        let file = File::of(&upload, &Rule { max_bytes: i64::MAX, accept: &[] }).map_err(|why| DbError(format!("the file {why}")))?;
        self.keep(&file)
    }

    /// Request a short-lived signed PUT URL so a browser or mobile client can upload directly
    /// to R2/S3 (or `/_kumi/upload/...` in local dev) without passing the file body through
    /// this action. Follow up with `cx.files.confirm_upload` once the client finishes the PUT.
    pub fn presign_upload(&mut self, content_type: &str, max_bytes: i64, ttl_secs: i64) -> Result<PresignedUpload, DbError> {
        let ct = clean_content_type(content_type)?;
        if max_bytes <= 0 {
            return Err(DbError("presign_upload: max_bytes must be positive".to_string()));
        }
        let ttl = ttl_secs.clamp(60, 3600);
        let tok = self.rng.token();
        let tok = &tok[..32.min(tok.len())];
        let key = format!("u:{tok}");
        let url = match STORE.get().and_then(|s| s.presign_put(&key, &ct, ttl as u64)) {
            Some(s3_url) => s3_url,
            None => local_upload_url(tok, &ct, max_bytes, ttl as u64),
        };
        Ok(PresignedUpload { key, url, content_type: ct, max_bytes, expires_in: ttl })
    }

    /// Confirm a previously presigned direct upload (`key` from `presign_upload`), verifying via
    /// `HEAD` that the object exists in storage and fits within `max_bytes`, and recording a
    /// normal `kumi_files` row in this transaction. The returned `id` works with
    /// `cx.files.url(id)`, `cx.files.public_url(id)`, `FileAnswer::kept(id)`, and `cx.files.forget(id)`.
    pub fn confirm_upload(&mut self, key: &str, name: &str, content_type: &str, max_bytes: i64) -> Result<i64, DbError> {
        if upload_token(key).is_none() {
            return Err(DbError("confirm_upload: invalid upload key".to_string()));
        }
        if max_bytes <= 0 {
            return Err(DbError("confirm_upload: max_bytes must be positive".to_string()));
        }
        let ct = clean_content_type(content_type)?;
        let size = if let Some(store) = STORE.get() {
            match store.head(key) {
                Ok(None) => return Err(DbError("confirm_upload: uploaded file not found in file store".to_string())),
                Ok(Some(0)) => return Err(DbError("confirm_upload: uploaded file is empty".to_string())),
                Ok(Some(actual)) if actual > max_bytes as u64 => {
                    return Err(DbError(format!("confirm_upload: uploaded file ({actual} bytes) exceeds max_bytes ({max_bytes})")));
                }
                Ok(Some(actual)) => actual as i64,
                Err(e) => return Err(DbError(format!("confirm_upload: could not verify upload in file store: {e}"))),
            }
        } else {
            1
        };
        let drawn = u64::from_str_radix(&self.rng.token()[..16], 16).unwrap_or(0);
        let id = (drawn & ((1 << 53) - 1)).max(1) as i64;
        self.kept.push(Kept { id, sha256: key.to_string(), size, content_type: ct, name: clean_upload_name(name), script: self.script });
        Ok(id)
    }

    /// The address of a kept file, as a view's `{{ file_url(id) }}` gives it: signed by this
    /// server, good for one to two hours ([`url`]). With a bucket for a store the server
    /// answers it with a redirect to a presigned GET of a few minutes.
    pub fn url(&self, id: i64) -> String {
        url(id)
    }

    /// The lasting address of a kept file, for what anyone may see (an avatar, a picture in
    /// a post): `KUMI_FILES_PUBLIC_URL` serves it where that is set ([`public_url`]).
    pub fn public_url(&self, id: i64) -> String {
        public_url(id)
    }

    /// Forget a kept file: its row goes with the call's commit, and its bytes later, once
    /// no other row names the same bytes. Forgetting an id that is not there does nothing.
    pub fn forget(&mut self, id: i64) {
        self.forgotten.push(id);
    }
}

/// Write the rows of the files a call keeps and remove those it forgets. Part of the
/// caller's transaction.
pub fn flush(conn: &mut dyn Conn, now_ms: i64, kept: &[Kept], forgotten: &[i64]) -> Result<(), DbError> {
    for k in kept {
        conn.exec(
            &format!("INSERT INTO {TABLE} (id, hash, size, type, name, script, kept_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
            &[Val::Int(k.id), Val::from(&k.sha256), Val::Int(k.size), Val::from(&k.content_type), Val::from(&k.name), Val::from(k.script), Val::Int(now_ms)],
        )?;
    }
    for id in forgotten {
        conn.exec(&format!("DELETE FROM {TABLE} WHERE id = ?1"), &[Val::Int(*id)])?;
    }
    Ok(())
}

/// A file as a JSON caller sends it: `{"name": "a.png", "type": "image/png", "base64":
/// "..."}`. `type` may be left out. `Err` says what is wrong, before anything is decoded
/// that could not fit in `max_bytes`.
pub fn from_json(field: &str, j: &crate::json::Json, max_bytes: i64) -> Result<Upload, String> {
    from_json_with_raw(field, j, max_bytes, false)
}

pub(crate) fn from_json_with_raw(field: &str, j: &crate::json::Json, max_bytes: i64, allow_raw: bool) -> Result<Upload, String> {
    use crate::json::Json;
    let Json::Obj(fields) = j else { return Err("must be a file: an object with `name` and `base64`".to_string()) };
    let text = |key: &str| fields.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.as_str());
    let (Some(name), Some(encoded)) = (text("name"), text("base64")) else { return Err("must be a file: an object with `name` and `base64`".to_string()) };
    // Four characters hold three bytes: what cannot fit is not decoded.
    if encoded.len() as u64 / 4 * 3 > max_bytes.max(0) as u64 + 3 {
        return Err(format!("is larger than the {max_bytes} bytes that are taken"));
    }
    let bytes = base64_decode(encoded).ok_or_else(|| "has a `base64` that is not base64".to_string())?;
    let mut upload = Upload::from_bytes(field, name, text("type").unwrap_or(""), bytes);
    if allow_raw && fields.iter().any(|(k, v)| k == "raw" && matches!(v, Json::Bool(true))) {
        upload.raw = true;
    }
    Ok(upload)
}

/// Standard base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Standard base64, with or without its padding. `None` for anything else.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=').as_bytes();
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- what scripts take

/// A file field a script declares: the script, the field, the bytes one file may have, and
/// how many files the field takes.
pub type Declared = (&'static str, &'static str, i64, usize);

/// A file field as the connection layer asks for it: its name, the bytes one file may have,
/// and how many files it takes.
pub type Taken = (String, u64, usize);

static DECLARED: OnceLock<HashMap<&'static str, Vec<Taken>>> = OnceLock::new();
static KEEPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called by a generated `main` before the server starts, with every file field of the app.
pub fn declare(declared: &[Declared]) -> Result<(), String> {
    let mut by_script: HashMap<&'static str, Vec<Taken>> = HashMap::new();
    for (script, field, max_bytes, most) in declared {
        by_script.entry(script).or_default().push((field.to_string(), (*max_bytes).max(0) as u64, *most));
    }
    let _ = DECLARED.set(by_script);
    Ok(())
}

/// Called by a generated `main` when at least one script keeps files (`[effects] files = true`).
/// Apps that only take `file` inputs and read them without keeping them need no file store.
pub fn declare_keeps(keeps: bool) {
    KEEPS.store(keeps, std::sync::atomic::Ordering::Relaxed);
}

/// True when at least one script of the app keeps files (`[effects] files = true`).
pub fn keeps_files() -> bool {
    KEEPS.load(std::sync::atomic::Ordering::Relaxed)
}

static SIGN_IN: OnceLock<&'static str> = OnceLock::new();

/// Called by a generated `main` of an app that has a sign-in page (`login` in kumi.toml):
/// where a browser is sent that posts a form with files without being signed in.
pub fn sign_in_page(path: &'static str) {
    let _ = SIGN_IN.set(path);
}

/// The app's sign-in page, when it has one.
pub fn sign_in() -> Option<&'static str> {
    SIGN_IN.get().copied()
}

/// True when some script of the app takes or keeps files.
pub fn in_use() -> bool {
    DECLARED.get().is_some()
}

/// The file fields `script` takes: name, bytes per file, files per field. Empty for a
/// script that takes none.
pub fn fields_of(script: &str) -> Vec<Taken> {
    DECLARED.get().and_then(|d| d.get(script)).cloned().unwrap_or_default()
}

// ---------------------------------------------------------------- the store

/// Where the bytes of kept files live, by the hash of their bytes. Narrow on purpose: a
/// folder today, and whatever else can put, get, remove and list tomorrow.
pub trait Store: Send + Sync {
    /// Keep the bytes of `upload` under `hash`. Bytes that are there already are put again:
    /// they count as put now (the sweep's hour starts over), and keeping takes the same
    /// steps whether or not somebody kept the same bytes before.
    fn put(&self, hash: &str, upload: &Upload) -> std::io::Result<()>;
    /// The bytes kept under `hash`.
    fn get(&self, hash: &str) -> std::io::Result<Vec<u8>>;
    /// The bytes kept under `hash`, to be read piece by piece, and how many there are. A
    /// store that can only hand out the whole reads it here; one that can do better does.
    fn open(&self, hash: &str) -> std::io::Result<(Box<dyn std::io::Read + Send>, u64)> {
        let bytes = self.get(hash)?;
        let len = bytes.len() as u64;
        Ok((Box::new(std::io::Cursor::new(bytes)), len))
    }
    /// Remove the bytes under `hash` if they were put at least `older_than` ago, as seen at
    /// the moment of removing: `false` when they were put again meanwhile and stay.
    fn remove_older(&self, hash: &str, older_than: std::time::Duration) -> std::io::Result<bool>;
    /// Every hash that is kept, with how long ago its bytes were put there.
    fn list(&self) -> std::io::Result<Vec<(String, std::time::Duration)>>;
    /// The bytes that are free where the store writes. `None` when nobody can say (the
    /// floor of free space is then not held: `room`).
    fn free(&self) -> Option<u64> {
        None
    }
    /// A folder on the store's own disk for uploads while they arrive, where the store
    /// has one: what an upload holds then counts against the same free space, and keeping
    /// it is a second name for the file and no copy.
    fn temp(&self) -> Option<PathBuf> {
        None
    }
    /// Remove what a server that was killed left half-written, older than `age`.
    fn tidy(&self, _age: std::time::Duration) {}
    /// An address the bytes under `hash` can be read from directly for `seconds`, with the
    /// headers its answer is to carry. `None`: the server sends them itself.
    fn presign(&self, _hash: &str, _seconds: u64, _answer_headers: &[(&str, &str)]) -> Option<String> {
        None
    }
    /// A presigned PUT URL for a direct client upload (`hash` = `"u:<hex>"`), binding
    /// `content_type` for `seconds`. `None` for local-folder stores (served via `/_kumi/upload`).
    fn presign_put(&self, _hash: &str, _content_type: &str, _seconds: u64) -> Option<String> {
        None
    }
    /// Write raw bytes of a direct client upload (`hash` = `"u:<hex>"`) into a local store.
    fn put_upload(&self, _hash: &str, _bytes: &[u8]) -> std::io::Result<()> {
        Err(std::io::Error::other("direct upload to this store goes through its presigned PUT URL"))
    }
    /// Check whether `hash` exists in the store and return its byte size.
    fn head(&self, _hash: &str) -> std::io::Result<Option<u64>> {
        Ok(None)
    }
    /// The lasting public address of the bytes under `hash` (a CDN), where there is one.
    fn public_url(&self, _hash: &str) -> Option<String> {
        None
    }
    /// True for a store away from the server's disk (a bucket).
    fn remote(&self) -> bool {
        false
    }
}

/// The bytes free on the disk `path` is on, by `df -Pk` (POSIX), which is how a program
/// without a C library of its own asks. `None` where there is no `df` or it says nothing
/// that can be read.
pub fn disk_free(path: &Path) -> Option<u64> {
    // A folder that is not made yet is on the disk of the nearest folder that is there.
    let mut at = path;
    while !at.exists() {
        at = at.parent()?;
    }
    let at = if at.as_os_str().is_empty() { Path::new(".") } else { at };
    let out = std::process::Command::new("df")
        .arg("-Pk")
        .arg(at)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    df_free(&String::from_utf8_lossy(&out.stdout))
}

/// What `df -Pk` printed, as bytes available: `Filesystem 1024-blocks Used Available
/// Capacity Mounted on`, then one line. The first and the last column may hold spaces, so
/// the three numbers are found by the percentage that follows them.
fn df_free(printed: &str) -> Option<u64> {
    let fields: Vec<&str> = printed.lines().nth(1)?.split_whitespace().collect();
    let at = fields.iter().position(|f| f.len() > 1 && f.ends_with('%') && f[..f.len() - 1].bytes().all(|b| b.is_ascii_digit()))?;
    let number = |i: usize| fields.get(i)?.parse::<u64>().ok();
    let (_blocks, _used, available) = (number(at.checked_sub(3)?)?, number(at - 2)?, number(at - 1)?);
    available.checked_mul(1024)
}

/// A folder: `<dir>/<first two characters of the hash>/<hash>`. It is made when the first
/// file is kept: a server that keeps none leaves nothing on the disk.
pub struct Folder {
    dir: PathBuf,
}

impl Folder {
    /// `Err` when `dir` is there and is not a folder that can be used.
    pub fn open(dir: &Path) -> std::io::Result<Folder> {
        match std::fs::metadata(dir) {
            Ok(m) if !m.is_dir() => Err(std::io::Error::other("it is not a folder")),
            Ok(_) => std::fs::read_dir(dir).map(|_| Folder { dir: dir.to_path_buf() }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Folder { dir: dir.to_path_buf() }),
            Err(e) => Err(e),
        }
    }
    /// A hash is 64 lowercase hex digits, or a direct-upload key `"u:<32..=64 hex>"`.
    /// Nothing else is ever made into a path.
    fn path(&self, hash: &str) -> std::io::Result<PathBuf> {
        if let Some(tok) = upload_token(hash) {
            return Ok(self.dir.join("uploads").join(tok));
        }
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(std::io::Error::other("not the hash of a file"));
        }
        Ok(self.dir.join(&hash[..2]).join(hash))
    }
}

impl Store for Folder {
    fn put(&self, hash: &str, upload: &Upload) -> std::io::Result<()> {
        let to = self.path(hash)?;
        std::fs::create_dir_all(to.parent().expect("a file in a folder"))?;
        std::fs::create_dir_all(self.dir.join("tmp"))?;
        // Written under another name and moved into place: a reader never sees half a file.
        // Also when the bytes are there already. The file that is moved into place is a new
        // one, put now: a sweep that found the old one unnamed and old leaves this one
        // alone until its call had its hour to commit. And a caller who times the upload
        // learns nothing about what others have kept: the steps are the same either way.
        let part = self.dir.join("tmp").join(format!("{hash}.{}.{:x}", std::process::id(), crate::run::fresh_seed()));
        let written = upload.copy_to(&part).and_then(|()| {
            let file = std::fs::File::options().write(true).open(&part)?;
            file.set_modified(std::time::SystemTime::now())?;
            file.sync_all()
        });
        let done = written.and_then(|()| std::fs::rename(&part, &to));
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        done
    }
    fn get(&self, hash: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.path(hash)?)
    }
    fn open(&self, hash: &str) -> std::io::Result<(Box<dyn std::io::Read + Send>, u64)> {
        // The open file is the one that is sent, whatever is put or swept under the hash
        // while it is on its way.
        let file = std::fs::File::open(self.path(hash)?)?;
        let len = file.metadata()?.len();
        Ok((Box::new(file), len))
    }
    fn remove_older(&self, hash: &str, older_than: std::time::Duration) -> std::io::Result<bool> {
        let at = self.path(hash)?;
        // The file is moved aside first and looked at there: whatever is put under the hash
        // from now on is another file, which this removal cannot touch. If the one moved
        // aside turns out to be young, a call put it between the sweep's look and now: it
        // goes back.
        std::fs::create_dir_all(self.dir.join("tmp"))?;
        let aside = self.dir.join("tmp").join(format!("{hash}.swept.{}.{:x}", std::process::id(), crate::run::fresh_seed()));
        std::fs::rename(&at, &aside)?;
        let age = std::fs::metadata(&aside).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
        if age < older_than {
            // Unless the same bytes were put once more in this instant: then they are there.
            if at.exists() {
                std::fs::remove_file(&aside)?
            } else {
                std::fs::rename(&aside, &at)?
            }
            return Ok(false);
        }
        std::fs::remove_file(&aside).map(|()| true)
    }
    fn free(&self) -> Option<u64> {
        disk_free(&self.dir)
    }
    fn temp(&self) -> Option<PathBuf> {
        Some(self.dir.join("tmp"))
    }
    fn tidy(&self, age: std::time::Duration) {
        // Everything under `tmp` is this store's: half-written files and uploads that were
        // on their way when a server was killed.
        for e in std::fs::read_dir(self.dir.join("tmp")).into_iter().flatten().flatten() {
            if e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a >= age) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    fn put_upload(&self, hash: &str, bytes: &[u8]) -> std::io::Result<()> {
        let Some(tok) = upload_token(hash) else {
            return Err(std::io::Error::other("not a direct-upload key"));
        };
        let to = self.path(hash)?;
        std::fs::create_dir_all(to.parent().expect("a file in uploads"))?;
        std::fs::create_dir_all(self.dir.join("tmp"))?;
        let part = self.dir.join("tmp").join(format!("u_{tok}.{}.{:x}", std::process::id(), crate::run::fresh_seed()));
        let written = std::fs::File::create(&part).and_then(|mut f| {
            use std::io::Write;
            f.write_all(bytes)?;
            f.sync_all()
        });
        let done = written.and_then(|()| std::fs::rename(&part, &to));
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        done
    }
    fn head(&self, hash: &str) -> std::io::Result<Option<u64>> {
        let at = self.path(hash)?;
        match std::fs::metadata(&at) {
            Ok(m) => Ok(Some(m.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn list(&self) -> std::io::Result<Vec<(String, std::time::Duration)>> {
        let mut out = Vec::new();
        let shelves = match std::fs::read_dir(&self.dir) {
            Ok(shelves) => shelves,
            // Nothing was kept yet.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for shelf in shelves.flatten().filter(|e| e.file_name() != "tmp" && e.path().is_dir()) {
            let is_uploads = shelf.file_name() == "uploads";
            for file in std::fs::read_dir(shelf.path())?.flatten() {
                let age = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
                let name = file.file_name().to_string_lossy().into_owned();
                out.push((if is_uploads { format!("u:{name}") } else { name }, age));
            }
        }
        Ok(out)
    }
}

static STORE: OnceLock<Box<dyn Store>> = OnceLock::new();
static SECRET: OnceLock<String> = OnceLock::new();

/// True when `KUMI_FILES=s3`: kept files live in a bucket ([`s3`]).
pub fn s3_wanted() -> bool {
    crate::run::env_kumi("KUMI_FILES").is_some_and(|v| v.trim() == "s3")
}

/// The store the settings name: a bucket with `KUMI_FILES=s3`, the folder `dir`
/// otherwise. `Err` says what is wrong with the settings.
pub fn store_from_env(dir: &Path) -> Result<Box<dyn Store>, String> {
    if s3_wanted() {
        return s3::S3::from_env().map(|b| Box::new(b) as Box<dyn Store>);
    }
    Folder::open(dir).map(|f| Box::new(f) as Box<dyn Store>).map_err(|e| format!("the folder for kept files, {}, cannot be used: {e}", dir.display()))
}

/// Called once at start by a server whose app uses files: where they live, and the secret
/// file addresses are signed with. With `KUMI_FILES=s3` the folder a server made of the
/// setting is put aside for the bucket; settings that do not describe one stop the server.
pub fn configure(store: Box<dyn Store>, secret: &str) {
    let store = if s3_wanted() && !store.remote() {
        match s3::S3::from_env() {
            Ok(bucket) => Box::new(bucket) as Box<dyn Store>,
            Err(why) => {
                crate::log::error("server", &format!("kept files cannot be stored: {why}"));
                std::process::exit(2);
            }
        }
    } else {
        store
    };
    let _ = STORE.set(store);
    let _ = SECRET.set(secret.to_string());
}

/// Where the bytes of an upload lie while it arrives: the store's own folder for that when
/// there is a store that has one, the system's temp folder otherwise.
pub fn temp_dir() -> PathBuf {
    STORE.get().and_then(|s| s.temp()).unwrap_or_else(std::env::temp_dir)
}

/// Remove what a killed server left half-written, in the store and in the temp folder.
pub fn tidy(age: std::time::Duration) {
    if let Some(store) = STORE.get() {
        store.tidy(age);
    }
    crate::multipart::remove_stale(&std::env::temp_dir(), age);
}

/// The free space that uploads and kept files leave alone (`KUMI_FILES_MIN_FREE`). Zero:
/// no floor (and none without a server).
static MIN_FREE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The free space as last measured, and when: asked for at most once a second.
static FREE: std::sync::Mutex<Option<(std::time::Instant, Option<u64>)>> = std::sync::Mutex::new(None);

/// Called by a server at start. Returns what the disk has free now, `None` when that
/// cannot be measured here (the floor is then not held, and the server says so).
pub fn set_min_free(bytes: u64) -> Option<u64> {
    MIN_FREE.store(bytes, std::sync::atomic::Ordering::Relaxed);
    free()
}

/// The bytes free where kept files and uploads under way are written, measured at most
/// once a second.
pub fn free() -> Option<u64> {
    let mut last = FREE.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((at, free)) if at.elapsed() < std::time::Duration::from_secs(1) => free,
        _ => {
            let free = match STORE.get() {
                Some(store) => store.free(),
                None => disk_free(&std::env::temp_dir()),
            };
            *last = Some((std::time::Instant::now(), free));
            free
        }
    }
}

/// True when `more` bytes can be written and the disk still has the free space that is
/// left alone. A disk whose free space cannot be measured is not held to it.
pub fn room(more: u64) -> bool {
    let floor = MIN_FREE.load(std::sync::atomic::Ordering::Relaxed);
    floor == 0 || free().is_none_or(|free| free >= floor.saturating_add(more))
}

/// Bytes are removed only when they have been unnamed for this long: a call that has put
/// its bytes and not yet committed its row must not lose them.
const SWEEP_AFTER: std::time::Duration = std::time::Duration::from_secs(3600);

/// Remove from the store the bytes that no row of `kumi_files` names. Returns how many
/// files were removed.
pub fn sweep(conn: &mut dyn Conn, older_than: std::time::Duration) -> Result<usize, String> {
    let Some(store) = STORE.get() else { return Ok(0) };
    let kept = store.list().map_err(|e| e.to_string())?;
    let mut removed = 0;
    for (hash, age) in kept {
        if age < older_than {
            continue;
        }
        // The row is looked for file by file, just before its bytes would go, and the
        // store looks at the bytes' age once more as it removes them (`remove_older`).
        let named = conn.query(&format!("SELECT 1 FROM {TABLE} WHERE hash = ?1 LIMIT 1"), &[Val::from(&hash)]).map_err(|e| e.0)?;
        if named.is_empty() && store.remove_older(&hash, older_than).is_ok_and(|removed| removed) {
            removed += 1;
        }
    }
    Ok(removed)
}

/// `sweep` with the time a server waits.
pub fn sweep_old(conn: &mut dyn Conn) -> Result<usize, String> {
    sweep(conn, SWEEP_AFTER)
}

// ---------------------------------------------------------------- addresses

/// An address is good until the end of the hour after the one it was made in: between one
/// and two hours. Within an hour the same file has the same address, so a page that shows
/// one renders the same twice.
const HOUR: i64 = 3600;

/// What addresses are signed with. In a test there is no server and no secret, and addresses
/// are to come out the same every time; nothing is ever let in by such an address (`signed`).
fn signing_secret() -> &'static str {
    SECRET.get().map_or("kumi files, no server", String::as_str)
}

/// Whether `given` is the signature `ours`, made with a secret of this server's own. A server
/// that keeps no files has none, and an app whose scripts are all public may run without
/// `KUMI_SECRET`: what anyone can compute is no signature.
fn signed(given: &str, ours: &str) -> bool {
    signed_with(SECRET.get().map(String::as_str), given, ours)
}

fn signed_with(secret: Option<&str>, given: &str, ours: &str) -> bool {
    secret.is_some_and(|s| !s.is_empty()) && crate::sha::same(given.as_bytes(), ours.as_bytes())
}

fn signature(id: i64, until: i64) -> String {
    let secret = signing_secret();
    crate::sha::hex(&crate::sha::hmac(secret.as_bytes(), format!("file\n{id}\n{until}").as_bytes()))[..32].to_string()
}

/// The address of a kept file, for a view (`{{ file_url(id) }}`): signed by this server and
/// good for one to two hours. Whoever has it can read the file until then, signed in or
/// not, so it is given only where a script decided to show the file: in a page or an
/// output that a caller got past that script's checks.
pub fn url(id: i64) -> String {
    let until = (crate::run::now_ms() / 1000 / HOUR + 2) * HOUR;
    format!("/_kumi/files/{id}?e={until}&s={}", signature(id, until))
}

/// The signature of a local direct-upload URL (`PUT /_kumi/upload/<tok>`).
fn local_upload_signature(tok: &str, until: i64, content_type: &str, max_bytes: i64) -> String {
    let secret = signing_secret();
    crate::sha::hex(&crate::sha::hmac(secret.as_bytes(), format!("upload\n{tok}\n{until}\n{content_type}\n{max_bytes}").as_bytes()))[..32].to_string()
}

fn local_upload_url(tok: &str, content_type: &str, max_bytes: i64, ttl_secs: u64) -> String {
    let until = crate::run::now_ms() / 1000 + ttl_secs as i64;
    let sig = local_upload_signature(tok, until, content_type, max_bytes);
    format!("/_kumi/upload/{tok}?e={until}&m={max_bytes}&s={sig}")
}

/// Maximum size (128 MiB) accepted in-memory by the local-folder `/_kumi/upload/<tok>` target.
/// Larger uploads should use S3/R2 presigned direct uploads so bytes bypass the app server.
const MAX_LOCAL_UPLOAD_BYTES: usize = 128 << 20;

/// Verify the HMAC-signed head of `PUT /_kumi/upload/<tok>?e=<until>&m=<max_bytes>&s=<sig>`.
/// Returns `(key, max_bytes)` when the path, expiry, `content-type`, and signature are valid.
fn verify_local_upload_head(req: &Req) -> Result<(String, i64), Resp> {
    let Some(tok) = req.path.strip_prefix("/_kumi/upload/") else {
        return Err(Resp::json(404, r#"{"error":"not_found"}"#.into()));
    };
    let key = format!("u:{tok}");
    if upload_token(&key).is_none() {
        return Err(Resp::json(400, r#"{"error":"invalid_upload_key"}"#.into()));
    }
    let q = |name: &str| {
        req.query.split('&').find_map(|p| {
            let (k, v) = p.split_once('=')?;
            (k == name).then_some(v)
        })
    };
    let (Some(until), Some(max_bytes), Some(sig)) = (q("e").and_then(|v| v.parse::<i64>().ok()), q("m").and_then(|v| v.parse::<i64>().ok()), q("s")) else {
        return Err(Resp::json(403, r#"{"error":"invalid_upload_signature"}"#.into()));
    };
    if max_bytes <= 0 || until < crate::run::now_ms() / 1000 {
        return Err(Resp::json(403, r#"{"error":"upload_url_expired"}"#.into()));
    }
    let ct = req.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim();
    let expected = local_upload_signature(tok, until, ct, max_bytes);
    if !signed(sig, &expected) {
        return Err(Resp::json(403, r#"{"error":"invalid_upload_signature"}"#.into()));
    }
    Ok((key, max_bytes))
}

/// Signed byte cap for a valid `PUT /_kumi/upload/<tok>` request head, so the HTTP reader can
/// accept files larger than `KUMI_MAX_BODY` up to the server-signed `max_bytes`.
pub(crate) fn local_upload_limit(req: &Req) -> Option<usize> {
    if req.method != "PUT" || !req.path.starts_with("/_kumi/upload/") {
        return None;
    }
    let (_, max_bytes) = verify_local_upload_head(req).ok()?;
    usize::try_from(max_bytes).ok().map(|n| n.min(MAX_LOCAL_UPLOAD_BYTES))
}

/// Handle `PUT /_kumi/upload/<tok>?e=<until>&m=<max_bytes>&s=<sig>` for local-folder stores.
/// Production S3/R2 deployments upload directly to the bucket via SigV4 presigned PUT URLs.
pub fn serve_upload(req: &Req) -> Resp {
    let (key, max_bytes) = match verify_local_upload_head(req) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if req.body.is_empty() {
        return Resp::json(400, r#"{"error":"empty_upload"}"#.into());
    }
    if req.body.len() as i64 > max_bytes {
        return Resp::json(413, r#"{"error":"upload_too_large"}"#.into());
    }
    if !room(req.body.len() as u64) {
        return Resp::json(507, r#"{"error":"insufficient_storage"}"#.into());
    }
    let Some(store) = STORE.get() else {
        return Resp::json(500, r#"{"error":"file_store_unconfigured"}"#.into());
    };
    if let Err(e) = store.put_upload(&key, &req.body) {
        return Resp::json(500, format!(r#"{{"error":"upload_failed","message":{}}}"#, crate::json::Json::str(&e.to_string())));
    }
    Resp::json(200, r#"{"ok":true}"#.into())
}

/// The signature of a kept file's lasting address.
fn public_signature(id: i64) -> String {
    let secret = signing_secret();
    crate::sha::hex(&crate::sha::hmac(secret.as_bytes(), format!("public file\n{id}").as_bytes()))[..32].to_string()
}

/// The lasting address of a kept file (`cx.files.public_url(id)`): signed by this server and
/// good for as long as the file is kept. For what anyone may see. With
/// `KUMI_FILES_PUBLIC_URL` (a bucket behind a CDN, or a public bucket) the server answers
/// it with a redirect there, cached for a day; otherwise it sends the file itself, as it
/// does for [`url`].
pub fn public_url(id: i64) -> String {
    format!("/_kumi/files/{id}?p={}", public_signature(id))
}

/// How long a presigned GET a kept file's address redirects to is good for.
const PRESIGNED_SECONDS: u64 = 300;

/// The bytes of a kept file on their way to a caller: read from the store piece by piece
/// as the connection takes them, never all in memory. While it lives it holds one of the
/// places for files being sent (`KUMI_FILE_DOWNLOADS`).
pub struct Download {
    pub bytes: Box<dyn std::io::Read + Send>,
    pub len: u64,
    _place: Place,
}

/// How many kept files are being sent right now, and how many may be at once.
static SENDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static MAY_SEND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(64);

/// Called by a server at start: how many kept files may be on their way to callers at once.
pub fn set_downloads(most: usize) {
    MAY_SEND.store(most.max(1), std::sync::atomic::Ordering::Relaxed);
}

struct Place;

impl Place {
    fn take() -> Option<Place> {
        use std::sync::atomic::Ordering::{AcqRel, Relaxed};
        if SENDING.fetch_add(1, AcqRel) >= MAY_SEND.load(Relaxed) {
            SENDING.fetch_sub(1, AcqRel);
            return None;
        }
        Some(Place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        SENDING.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// What `serve` answers: the head of the answer (and its body when it is an error), and
/// for a file that is there the bytes to send after it.
pub struct Served {
    pub resp: Resp,
    pub file: Option<Download>,
}

impl From<Resp> for Served {
    fn from(resp: Resp) -> Served {
        Served { resp, file: None }
    }
}

/// Answer `GET /_kumi/files/<id>?e=<until>&s=<signature>`.
///
/// The file's bytes are not in the answer: `Served::file` reads them from the store while
/// they are sent, so a large file costs a buffer and not its size, however many callers
/// ask for it at once; and no more than `KUMI_FILE_DOWNLOADS` are sent at once (`503`
/// beyond).
///
/// A file is never served as something that runs in the app's origin. The few types in
/// `INLINE` (images a browser decodes, PDF) are shown in place under their own type; text
/// is a download under its own type; everything else, HTML and SVG among it, is a download
/// of `application/octet-stream`. Every answer forbids the browser to guess another type,
/// and carries a policy under which nothing in it could load or run anything.
/// Maximum file size (16 MiB) automatically streamed through Kumi on `KUMI_FILES=s3` when a
/// cross-origin CORS request (`Origin` header, no `Range` header) hits `/_kumi/files/<id>`,
/// avoiding the Fetch Standard's cross-origin `302` -> `Origin: null` downgrade.
const AUTO_PROXY_MAX_BYTES: i64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProxyMode {
    Auto,
    Always,
    Never,
}

fn proxy_mode() -> ProxyMode {
    match crate::run::env_kumi("KUMI_FILES_PROXY").as_deref().map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("1") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("always") => ProxyMode::Always,
        Some(v) if v.eq_ignore_ascii_case("0") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("never") => {
            ProxyMode::Never
        }
        _ => ProxyMode::Auto,
    }
}

pub fn serve(take: &mut dyn FnMut() -> Option<Box<dyn Conn>>, give: &mut dyn FnMut(Box<dyn Conn>), req: &Req) -> Served {
    let gone = || Served::from(Resp::error(404, "not_found", false));
    let Some(id) = req.path.strip_prefix("/_kumi/files/").and_then(|p| p.parse::<i64>().ok()) else { return gone() };
    let Ok(query) = crate::http::pairs(&req.query) else { return gone() };
    let part = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let public = match (part("p"), part("e").and_then(|e| e.parse::<i64>().ok()), part("s")) {
        (Some(sig), _, _) => {
            if !signed(sig, &public_signature(id)) {
                return Resp::error(403, "forbidden", false).into();
            }
            true
        }
        (None, Some(until), Some(sig)) => {
            if !signed(sig, &signature(id, until)) || until < crate::run::now_ms() / 1000 {
                return Resp::error(403, "forbidden", false).into();
            }
            false
        }
        _ => return gone(),
    };
    // A store that has addresses of its own (a bucket): normally the browser is sent there via
    // 302 so bytes never pass through the server. However, per the Fetch Standard, following a
    // cross-origin 302 from Origin B to Origin C strips `Origin` to `Origin: null`, breaking
    // cross-origin `fetch()` / XHR unless the bucket allows `Origin: *`. By default (`auto`),
    // cross-origin CORS fetches (`Origin` present, no `Range`, size <= 16 MiB) stream directly
    // through Kumi with Kumi's own `[cors]` headers. `KUMI_FILES_PROXY=1|0` overrides this.
    let mode = proxy_mode();
    let mut prefetched: Option<(String, String, String, i64)> = None;
    if let Some(store) = STORE.get().filter(|s| s.remote()) {
        let fetched = match row(take, give, id) {
            Ok(row) => row,
            Err(resp) => return resp.into(),
        };
        let (ref hash, ref kind, ref name, size) = fetched;
        let should_proxy = match mode {
            ProxyMode::Always => true,
            ProxyMode::Never => false,
            ProxyMode::Auto => req.header("origin").is_some() && req.header("range").is_none() && (0..=AUTO_PROXY_MAX_BYTES).contains(&size),
        };
        if !should_proxy {
            let (ctype, inline) = served_as(kind);
            let disposition = file_headers(name, inline).swap_remove(0).1;
            let (to, cache) = match store.public_url(hash).filter(|_| public) {
                Some(to) => (Some(to), "public, max-age=86400"),
                None => (
                    store.presign(
                        hash,
                        PRESIGNED_SECONDS,
                        &[("content-type", ctype), ("content-disposition", &disposition), ("cache-control", "private, max-age=300")],
                    ),
                    "private, no-store",
                ),
            };
            if let Some(to) = to {
                let mut resp = Resp { status: 302, ctype: "text/plain; charset=utf-8", body: Vec::new(), headers: Vec::new() };
                resp.headers.push(("location".to_string(), to));
                resp.headers.push(("cache-control".to_string(), cache.to_string()));
                if mode == ProxyMode::Auto {
                    resp.headers.push(("vary".to_string(), "Origin".to_string()));
                }
                return resp.into();
            }
        }
        prefetched = Some(fetched);
    }
    // A place among the files being sent, before anything is looked up or opened.
    let Some(place) = Place::take() else {
        let mut busy = Resp::error(503, "unavailable", false);
        busy.headers.push(("retry-after".to_string(), "1".to_string()));
        return busy.into();
    };
    let opened = match prefetched {
        Some((hash, kind, name, _)) => open_from_row(id, &hash, &kind, &name, None),
        None => open_kept(take, give, id, None),
    };
    match opened {
        Ok((mut resp, bytes, len)) => {
            if mode == ProxyMode::Auto && STORE.get().is_some_and(|s| s.remote()) {
                resp.headers.push(("vary".to_string(), "Origin".to_string()));
            }
            Served { resp, file: Some(Download { bytes, len, _place: place }) }
        }
        Err(resp) => resp.into(),
    }
}

/// The head of the answer for the kept file `id`, and its bytes to read. `only`: the content
/// types the asking script declares; a file of another type is not handed out (`500`: the
/// script answered what it said it never would).
#[allow(clippy::type_complexity)]
fn open_kept(
    take: &mut dyn FnMut() -> Option<Box<dyn Conn>>,
    give: &mut dyn FnMut(Box<dyn Conn>),
    id: i64,
    only: Option<(&str, &[String])>,
) -> Result<(Resp, Box<dyn std::io::Read + Send>, u64), Resp> {
    if STORE.get().is_none() {
        return Err(Resp::error(404, "not_found", false));
    }
    let (hash, kind, name, _) = row(take, give, id)?;
    open_from_row(id, &hash, &kind, &name, only)
}

#[allow(clippy::type_complexity)]
fn open_from_row(id: i64, hash: &str, kind: &str, name: &str, only: Option<(&str, &[String])>) -> Result<(Resp, Box<dyn std::io::Read + Send>, u64), Resp> {
    let Some(store) = STORE.get() else { return Err(Resp::error(404, "not_found", false)) };
    if let Some((script, types)) = only
        && !types.iter().any(|t| t == kind)
    {
        crate::log::script_error(
            "files",
            script,
            &format!("answered the kept file {id}, which is {kind}; the types under [output] file are {}. Nothing was sent", types.join(", ")),
        );
        return Err(Resp::error(500, "internal", false));
    }
    let Ok((bytes, len)) = store.open(hash) else { return Err(Resp::error(404, "not_found", false)) };
    let (ctype, inline) = served_as(kind);
    let mut headers = file_headers(name, inline);
    headers.push(("cache-control".to_string(), if only.is_some() { "private, no-cache" } else { "private, max-age=3600" }.to_string()));
    Ok((Resp { status: 200, ctype, body: Vec::new(), headers }, bytes, len))
}

/// The row of the kept file `id`: its hash, type, name, and byte size. `404` when there is none.
fn row(take: &mut dyn FnMut() -> Option<Box<dyn Conn>>, give: &mut dyn FnMut(Box<dyn Conn>), id: i64) -> Result<(String, String, String, i64), Resp> {
    let gone = || Resp::error(404, "not_found", false);
    let Some(mut conn) = take() else { return Err(gone()) };
    let rows = conn.query(&format!("SELECT hash, type, name, size FROM {TABLE} WHERE id = ?1"), &[Val::Int(id)]);
    give(conn);
    let Ok(rows) = rows else { return Err(Resp::error(500, "internal", false)) };
    let Some([Val::Text(hash), Val::Text(kind), Val::Text(name), Val::Int(size)]) = rows.first().map(Vec::as_slice) else { return Err(gone()) };
    Ok((hash.clone(), kind.clone(), name.clone(), *size))
}

/// The content type a file of the type `kind` is sent under, and whether a browser shows it
/// in place. A file is never served as something that runs in the app's origin: the few
/// types in `INLINE` (raster images a browser decodes, PDF) are shown in place under their own
/// type; `image/svg+xml` is sent under its own type as an `attachment` with
/// `Content-Security-Policy: default-src 'none'; sandbox` and `nosniff` (so `<img src>`
/// renders it with scripts disabled while direct navigation forces a download in a sandboxed
/// opaque origin); the text types below are a download under their own type; everything else,
/// HTML and scripts among it, is a download of `application/octet-stream`.
fn served_as(kind: &str) -> (&'static str, bool) {
    match (INLINE.iter().find(|t| **t == kind), kind) {
        (Some(t), _) => (t, true),
        (None, "image/svg+xml") => ("image/svg+xml", false),
        (None, "text/plain") => ("text/plain; charset=utf-8", false),
        (None, "text/csv") => ("text/csv; charset=utf-8", false),
        (None, "text/calendar") => ("text/calendar; charset=utf-8", false),
        (None, "application/xml") => ("application/xml; charset=utf-8", false),
        (None, "application/rss+xml") => ("application/rss+xml; charset=utf-8", false),
        (None, "application/atom+xml") => ("application/atom+xml; charset=utf-8", false),
        _ => ("application/octet-stream", false),
    }
}

/// The headers every file goes out with, whoever sends it: its name, as a download unless
/// `inline`; no guessing of another type; and a policy under which nothing in it could load
/// or run anything.
fn file_headers(name: &str, inline: bool) -> Vec<(String, String)> {
    // The name goes into a header: only plain characters in the quoted form, the rest in
    // the encoded form browsers read first.
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let mut encoded = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"._-".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    vec![
        ("content-disposition".to_string(), format!("{}; filename=\"{plain}\"; filename*=UTF-8''{encoded}", if inline { "inline" } else { "attachment" })),
        // `x-content-type-options: nosniff` is on every answer the server writes, this one too.
        ("content-security-policy".to_string(), "default-src 'none'; sandbox".to_string()),
    ]
}

// ---------------------------------------------------------------- a script answers a file

/// What a script that answers a file returns (`[output] file = { types = [..], max_bytes =
/// .. }` in its spec; the body ends in `Ok(Output { file: FileAnswer::.. })`).
#[derive(Debug, Clone, PartialEq)]
pub enum FileAnswer {
    /// Bytes the body built, with the name the caller's download gets and what they are.
    Made { name: String, content_type: String, bytes: Vec<u8>, inline: bool, headers: Vec<(String, String)> },
    /// A kept file, by the id `cx.files.keep` gave: sent from the store piece by piece, never
    /// held in memory, under the name and type it was kept with.
    Kept { id: i64, headers: Vec<(String, String)> },
}

impl FileAnswer {
    /// Text the body built: `FileAnswer::text("notes.txt", "text/plain", text)`.
    pub fn text(name: &str, content_type: &str, text: String) -> FileAnswer {
        FileAnswer::bytes(name, content_type, text.into_bytes())
    }
    /// Plain text shown inline in the browser (`Content-Disposition: inline`, e.g. `/llms.txt`).
    /// Only safe non-executable types (`text/plain` and `INLINE` types) are shown inline; other
    /// types still download as attachments.
    pub fn inline_text(name: &str, content_type: &str, text: String) -> FileAnswer {
        FileAnswer::Made { name: display_name(name), content_type: content_type.to_string(), bytes: text.into_bytes(), inline: true, headers: Vec::new() }
    }
    /// Bytes the body built.
    pub fn bytes(name: &str, content_type: &str, bytes: Vec<u8>) -> FileAnswer {
        FileAnswer::Made { name: display_name(name), content_type: content_type.to_string(), bytes, inline: false, headers: Vec::new() }
    }
    /// A CSV file (`text/csv`), with the mark in front that tells Excel it is UTF-8.
    pub fn csv(name: &str, csv: crate::csv::Csv) -> FileAnswer {
        FileAnswer::text(name, "text/csv", csv.into_text())
    }
    /// The kept file with this id.
    pub fn kept(id: i64) -> FileAnswer {
        FileAnswer::Kept { id, headers: Vec::new() }
    }
    /// Attach a dynamic `x-*` response header (e.g. `.header("x-row-count", &rows.to_string())`).
    /// Names are normalized to lower case and must start with `x-`; control characters are refused.
    pub fn header(mut self, name: &str, value: &str) -> FileAnswer {
        let pair = (name.to_ascii_lowercase(), value.to_string());
        match &mut self {
            FileAnswer::Made { headers, .. } | FileAnswer::Kept { headers, .. } => headers.push(pair),
        }
        self
    }
    /// Extra `x-*` response headers attached to this file answer.
    pub fn headers(&self) -> &[(String, String)] {
        match self {
            FileAnswer::Made { headers, .. } | FileAnswer::Kept { headers, .. } => headers,
        }
    }
    /// The name of a file the body built. `None` for a kept one: its name is in its row.
    pub fn name(&self) -> Option<&str> {
        match self {
            FileAnswer::Made { name, .. } => Some(name),
            FileAnswer::Kept { .. } => None,
        }
    }
    /// The content type of a file the body built.
    pub fn content_type(&self) -> Option<&str> {
        match self {
            FileAnswer::Made { content_type, .. } => Some(content_type),
            FileAnswer::Kept { .. } => None,
        }
    }
    /// The bytes of a file the body built.
    pub fn made(&self) -> Option<&[u8]> {
        match self {
            FileAnswer::Made { bytes, .. } => Some(bytes),
            FileAnswer::Kept { .. } => None,
        }
    }
    /// The id of a kept file.
    pub fn kept_id(&self) -> Option<i64> {
        match self {
            FileAnswer::Kept { id, .. } => Some(*id),
            FileAnswer::Made { .. } => None,
        }
    }
}

/// What a script's spec says about the file it answers: the content types it may be, and
/// the most bytes of one the body builds.
pub struct Answers {
    pub types: &'static [&'static str],
    pub max_bytes: i64,
}

/// Content types no script answers a file as: a browser runs them, or what is in them, in
/// the app's origin when it is shown one. (A download of one is still a file on someone's
/// disk that opens in a browser; a script that must hand one out keeps it and gives the
/// files route's address, where it is `application/octet-stream`.)
pub const NEVER_ANSWERED: &[&str] = &[
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "text/javascript",
    "application/javascript",
    "application/ecmascript",
    "text/ecmascript",
    "text/css",
    "application/x-shockwave-flash",
    "text/xsl",
    "application/xslt+xml",
    "multipart/x-mixed-replace",
];

/// Whether `t` is written as a content type is: `type/subtype` in lower case, no parameters.
pub fn is_content_type(t: &str) -> bool {
    let token = |s: &str| !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"!#$&^_.+-".contains(&b));
    t.split_once('/').is_some_and(|(a, b)| token(a) && token(b))
}

/// Why `file` is not an answer the rule allows, when it is not. A kept file is held to the
/// rule when it is sent, where its row is read.
pub fn check_answer(rule: &Answers, file: &FileAnswer) -> Result<(), String> {
    let custom = file.headers();
    if custom.len() > 16 {
        return Err(format!("FileAnswer::header accepts at most 16 custom headers (got {})", custom.len()));
    }
    for (k, v) in custom {
        let name_ok = k.starts_with("x-") && k.len() >= 3 && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !name_ok {
            return Err(format!(
                "FileAnswer::header `{k}` is not allowed: custom file headers must start with `x-` and use ASCII letters, digits, and hyphens (max 64 bytes)"
            ));
        }
        if v.len() > 1024 || v.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(format!("FileAnswer::header `{k}` value must be printable ASCII/UTF-8 without control characters (max 1024 bytes)"));
        }
    }
    let FileAnswer::Made { name: _, content_type, bytes, .. } = file else { return Ok(()) };
    if !rule.types.contains(&content_type.as_str()) {
        return Err(format!(
            "answered a file of the type `{content_type}`; the types under [output] file are {}. Add it there, or answer one of those",
            rule.types.join(", ")
        ));
    }
    if bytes.len() as i64 > rule.max_bytes {
        return Err(format!(
            "answered a file of {} bytes; max_bytes under [output] file is {}. Raise it, answer less, or have a job keep the file and answer it with FileAnswer::kept(id)",
            bytes.len(),
            rule.max_bytes
        ));
    }
    // The bytes are what the type says, where bytes say anything: the same rule an upload is
    // labelled by. A picture that is no picture and text that is no text are not sent.
    let is = label(content_type, &bytes[..bytes.len().min(4096)]);
    if is != *content_type {
        return Err(format!("answered a file as `{content_type}` whose bytes are not that (they read as {is})"));
    }
    Ok(())
}

/// The header a kept file's id travels in from a script's answer to the server, which opens
/// the file. Never sent: its name is no header's.
const KEPT_ANSWER: &str = "\0kumi-kept-file";

/// The answer of a script that answers a file. The same rules as for a kept file that is
/// served by its address (`serve`): a download unless it is a picture or a PDF, never a
/// type a browser runs, no guessing, nothing in it loads or runs anything. An answer the
/// script's own spec does not allow is the script's fault: `500`, with the reason in the log.
pub fn answer(script: &'static str, rule: &Answers, file: FileAnswer) -> Resp {
    if let Err(why) = check_answer(rule, &file) {
        crate::log::script_error("files", script, &format!("{why}. Nothing was sent"));
        return Resp::error(500, "internal", false);
    }
    match file {
        FileAnswer::Made { name, content_type, bytes, inline: want_inline, headers: extra } => {
            let (served, default_inline) = served_as(&content_type);
            let inline = default_inline
                || (want_inline
                    && matches!(content_type.as_str(), "text/plain" | "text/calendar" | "application/xml" | "application/rss+xml" | "application/atom+xml"));
            // A type of the script's own list that the table above does not know is sent
            // under its own name, as a download.
            let ctype = if served == "application/octet-stream" { rule.types.iter().find(|t| **t == content_type).copied().unwrap_or(served) } else { served };
            let mut headers = file_headers(&name, inline);
            headers.push(("cache-control".to_string(), "private, no-cache".to_string()));
            headers.extend(extra);
            Resp { status: 200, ctype, body: bytes, headers }
        }
        FileAnswer::Kept { id, headers: extra } => {
            let mut headers = vec![(KEPT_ANSWER.to_string(), format!("{id}\n{script}\n{}", rule.types.join(",")))];
            headers.extend(extra);
            Resp { status: 200, ctype: "application/octet-stream", body: Vec::new(), headers }
        }
    }
}

/// For the server, after a call: when the script answered a kept file, that file on its way
/// to the caller (`Ok`) or the answer that says why not. `None` for every other answer.
/// What the call itself added to the answer (a session's cookie) goes out with the file.
pub fn kept_answer(take: &mut dyn FnMut() -> Option<Box<dyn Conn>>, give: &mut dyn FnMut(Box<dyn Conn>), resp: &mut Resp) -> Option<Result<Download, Resp>> {
    let at = resp.headers.iter().position(|(k, _)| k == KEPT_ANSWER)?;
    let (_, value) = resp.headers.remove(at);
    let mut parts = value.splitn(3, '\n');
    let (id, script, types) = (parts.next().and_then(|i| i.parse::<i64>().ok())?, parts.next().unwrap_or("").to_string(), parts.next().unwrap_or(""));
    let types: Vec<String> = types.split(',').map(str::to_string).collect();
    let Some(place) = Place::take() else {
        let mut busy = Resp::error(503, "unavailable", false);
        busy.headers.push(("retry-after".to_string(), "1".to_string()));
        return Some(Err(busy));
    };
    Some(match open_kept(take, give, id, Some((&script, &types))) {
        Ok((head, bytes, len)) => {
            let own = std::mem::take(&mut resp.headers);
            *resp = head;
            resp.headers.extend(own);
            Ok(Download { bytes, len, _place: place })
        }
        Err(refused) => Err(refused),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ids of kept files were numbers of the call's generator: the same seed gave the
    /// same ids, and one id of a call gave away the next. In a server they are the
    /// operating system's.
    #[test]
    fn in_a_server_an_id_owes_nothing_to_the_calls_seed() {
        let file = File::test("a.txt", "text/plain", b"a");
        let ids = |served: bool| {
            let mut call = Files::with_ids(41, "docs/add", served);
            [call.keep(&file).unwrap(), call.keep(&file).unwrap()]
        };
        // A test's run is repeatable.
        assert_eq!(ids(false), ids(false));
        // A server's is not: the same seed, other ids, every time.
        let (a, b, c) = (ids(true), ids(true), ids(true));
        assert!(a != b && b != c && a != c && a != ids(false), "{a:?} {b:?} {c:?}");
        assert!(a.iter().chain(&b).chain(&c).all(|id| (1..1i64 << 53).contains(id)));
    }

    #[test]
    fn a_file_is_labelled_by_its_bytes_and_a_sender_who_lies_loses() {
        let png = b"\x89PNG\r\n\x1a\n rest";
        assert_eq!(label("image/png", png), "image/png");
        assert_eq!(label("text/plain", png), "image/png");
        assert_eq!(label("", b"\xff\xd8\xff\xe0"), "image/jpeg");
        assert_eq!(label("x", b"GIF89a..."), "image/gif");
        assert_eq!(label("x", b"RIFF\x10\0\0\0WEBPVP8 "), "image/webp");
        assert_eq!(label("x", b"\0\0\0\x1cftypavif\0\0\0\0avifmif1"), "image/avif");
        assert_eq!(label("x", b"\0\0\0\x1cftypmif1\0\0\0\0miafavif"), "image/avif");
        assert_eq!(label("image/avif", b"\0\0\0\x18ftypmp42\0\0\0\0isommp42"), "application/octet-stream");
        assert_eq!(label("x", b"%PDF-1.7"), "application/pdf");
        // Said to be a picture, and is a page: not a picture, and not a page either.
        assert_eq!(label("image/png", b"<html><script>alert(1)</script>"), "application/octet-stream");
        assert_eq!(label("image/avif", b"<html><script>alert(1)</script>"), "application/octet-stream");
        assert_eq!(label("application/pdf", b"MZ\x90\0"), "application/octet-stream");
        // Text is text when it reads as text.
        assert_eq!(label("text/csv; charset=utf-8", "a,b\n1,caf\u{e9}\n".as_bytes()), "text/csv");
        assert_eq!(label("TEXT/Plain", b"hello"), "text/plain");
        assert_eq!(label("text/plain", b"PK\x03\x04\0\0\0\0"), "application/octet-stream");
        assert_eq!(label("text/plain", &"\u{e9}".as_bytes()[..1]), "text/plain");
        // Anything else is the sender's word, as long as it is a content type at all.
        assert_eq!(label("application/zip", b"PK\x03\x04"), "application/zip");
        assert_eq!(label("image/svg+xml", b"<svg onload=alert(1)>"), "image/svg+xml");
        assert_eq!(
            label("image/svg+xml", b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- logo -->\n<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\">\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            "image/svg+xml"
        );
        assert_eq!(label("image/svg+xml", b"<html><script>alert(1)</script></html>"), "application/octet-stream");
        assert_eq!(label("image/svg+xml", b"<!DOCTYPE html><svg/>"), "application/octet-stream");
        assert_eq!(label("image/svg+xml", b"PK\x03\x04\0\0\0\0"), "application/octet-stream");
        for no in ["", "zip", "a/b/c", "text/pl ain\r\nx: y", "<script>/x"] {
            assert_eq!(label(no, b"PK"), "application/octet-stream", "{no:?}");
        }
    }

    #[test]
    fn a_name_is_a_label_and_never_a_path() {
        assert_eq!(display_name("../../etc/passwd"), "passwd");
        assert_eq!(display_name("C:\\Users\\ada\\cv.pdf"), "cv.pdf");
        assert_eq!(display_name("a\r\nb\0.png"), "ab.png");
        assert_eq!(display_name(".."), "file");
        assert_eq!(display_name("  "), "file");
        assert_eq!(display_name(&"x".repeat(500)).len(), 200);
        assert_eq!(display_name("r\u{e9}sum\u{e9}.pdf"), "r\u{e9}sum\u{e9}.pdf");
    }

    #[test]
    fn a_rule_holds_the_size_and_the_types() {
        let up = |name: &str, declared: &str, bytes: &[u8]| Arc::new(Upload::from_bytes("f", name, declared, bytes.to_vec()));
        let images = Rule { max_bytes: 20, accept: &["image/png", "image/jpeg"] };
        let f = File::of(&up("a/../b.png", "application/octet-stream", b"\x89PNG\r\n\x1a\n1234"), &images).unwrap();
        assert_eq!((f.name.as_str(), f.size, f.content_type.as_str()), ("b.png", 12, "image/png"));
        assert_eq!(f.bytes(12).unwrap().len(), 12);
        assert_eq!(f.bytes(11), None);
        assert_eq!(f.text(100), None, "not UTF-8");
        assert!(
            File::of(&up("a.png", "image/png", b"<svg/>"), &images)
                .unwrap_err()
                .contains("is application/octet-stream, and this field takes image/png, image/jpeg")
        );
        assert!(File::of(&up("a.png", "image/png", &[b'x'; 21]), &images).unwrap_err().contains("is 21 bytes, and at most 20 are taken"));
        let any = Rule { max_bytes: 100, accept: &[] };
        let csv = File::of(&up("upload", "text/csv", b"a,b\n"), &any).unwrap();
        assert_eq!(csv.text(10).as_deref(), Some("a,b\n"));
        assert!(!csv.raw);
        let raw = File::of(&Arc::new(Upload::from_raw_body("f", "text/csv", b"a,b\n".to_vec())), &any).unwrap();
        assert_eq!(raw.name, "upload");
        assert!(raw.raw);
        assert_ne!(csv, raw);
    }

    #[test]
    fn an_address_is_signed_and_runs_out() {
        let u = url(42);
        let (path, query) = u.split_once('?').unwrap();
        assert_eq!(path, "/_kumi/files/42");
        let until: i64 = query.split('&').next().unwrap().strip_prefix("e=").unwrap().parse().unwrap();
        let now = crate::run::now_ms() / 1000;
        assert!(until > now + 3500 && until <= now + 7200, "{until} against {now}");
        assert_eq!(url(42), u, "the same within the hour");
        assert_ne!(signature(42, until), signature(43, until));
        assert_ne!(signature(42, until), signature(42, until + HOUR));
    }

    #[test]
    fn free_space_is_read_from_what_df_prints() {
        let linux = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/nvme0n1p2   959786032 612345678 298613910      68% /\n";
        assert_eq!(df_free(linux), Some(298_613_910 * 1024));
        let mac =
            "Filesystem   1024-blocks      Used Available Capacity  Mounted on\n/dev/disk3s5   482797652 437000000  13000000    98%    /System/Volumes/Data\n";
        assert_eq!(df_free(mac), Some(13_000_000 * 1024));
        // A name and a mount point with spaces in them.
        let spaces = "Filesystem 1024-blocks Used Available Capacity Mounted on\n//user@host/My Share 1000 400 600 40% /Volumes/My Share\n";
        assert_eq!(df_free(spaces), Some(600 * 1024));
        for nothing in ["", "Filesystem 1024-blocks Used Available Capacity Mounted on\n", "a\nb c d\n", "h\nfs x y z 40% /\n", "h\n40% /\n"] {
            assert_eq!(df_free(nothing), None, "{nothing:?}");
        }
        // This machine has a disk under its temp folder, and a folder that is not there
        // yet is on the disk of the folder above it.
        if let Some(free) = disk_free(&std::env::temp_dir()) {
            assert!(free > 0);
            assert!(disk_free(&std::env::temp_dir().join("kumi-not-made-yet").join("deeper")).is_some());
        }
    }

    #[test]
    fn a_folder_keeps_bytes_by_their_hash_and_makes_no_other_path() {
        let dir = std::env::temp_dir().join(format!("kumi-files-test-{}-{:x}", std::process::id(), crate::run::fresh_seed()));
        let store = Folder::open(&dir).unwrap();
        let up = Upload::from_bytes("f", "../x", "a/b", b"hello".to_vec());
        store.put(&up.sha256, &up).unwrap();
        store.put(&up.sha256, &up).unwrap();
        assert_eq!(store.get(&up.sha256).unwrap(), b"hello");
        assert_eq!(store.list().unwrap().iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>(), [up.sha256.as_str()]);
        for no in ["../../etc/passwd", "", "ABCDEF", &"g".repeat(64), &format!("{}/..", &up.sha256[..61])] {
            assert!(store.get(no).is_err() && store.put(no, &up).is_err() && store.remove_older(no, std::time::Duration::ZERO).is_err(), "{no:?}");
        }
        // Put a moment ago: not older than an hour, and it stays; older than nothing, and it goes.
        assert!(!store.remove_older(&up.sha256, std::time::Duration::from_secs(3600)).unwrap());
        assert_eq!(store.get(&up.sha256).unwrap(), b"hello");
        assert!(store.remove_older(&up.sha256, std::time::Duration::ZERO).unwrap());
        assert!(store.get(&up.sha256).is_err());
        assert_eq!(std::fs::read_dir(dir.join("tmp")).unwrap().count(), 0, "nothing is left of the writing or the removing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_direct_upload_put_head_get_list_and_sweep_work() {
        let dir = std::env::temp_dir().join(format!("kumi-direct-upload-{}-{:x}", std::process::id(), crate::run::fresh_seed()));
        let store = Folder::open(&dir).unwrap();
        let key = "u:0123456789abcdef0123456789abcdef";
        assert_eq!(store.head(key).unwrap(), None);
        store.put_upload(key, b"%PDF-1.7 test bytes").unwrap();
        assert_eq!(store.head(key).unwrap(), Some(19));
        assert_eq!(store.get(key).unwrap(), b"%PDF-1.7 test bytes");
        assert!(store.list().unwrap().iter().any(|(h, _)| h == key));
        assert!(store.remove_older(key, std::time::Duration::ZERO).unwrap());
        assert_eq!(store.head(key).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn presign_and_confirm_upload_work_in_tests_without_store() {
        let mut files = Files::new(42, "docs/upload");
        let pre = files.presign_upload("application/pdf", 10_000_000, 900).unwrap();
        assert!(upload_token(&pre.key).is_some(), "key={}", pre.key);
        assert!(pre.url.starts_with("/_kumi/upload/"), "url={}", pre.url);
        assert_eq!(pre.content_type, "application/pdf");
        assert_eq!(pre.max_bytes, 10_000_000);
        assert_eq!(pre.expires_in, 900);

        let id = files.confirm_upload(&pre.key, "../invoice.pdf", "application/pdf", 10_000_000).unwrap();
        assert!(id > 0);
        assert_eq!(files.kept.len(), 1);
        assert_eq!(files.kept[0].sha256, pre.key);
        assert_eq!(files.kept[0].name, "invoice.pdf");
        assert!(files.confirm_upload("not-a-key", "a.pdf", "application/pdf", 100).is_err());
    }

    /// The name of the first element was cut out by bytes: an upload of a few letters ended
    /// the thread that labelled it.
    #[test]
    fn text_cut_inside_a_character_is_labelled_like_any_other() {
        for text in ["aaa\u{e9}", "<sv\u{e9}", "<!doctyp\u{e9} svg>", "<!doctype sv\u{e9}><svg>", "<!doctype \u{1f600}><svg>", "\u{1f600}"] {
            assert_eq!(label("image/svg+xml", text.as_bytes()), "application/octet-stream", "{text}");
        }
        for text in ["<svg>", "<SVG xmlns='x'/>", "<!DOCTYPE svg PUBLIC 'x'><svg/>", "<svg\u{2003}"] {
            assert_eq!(label("image/svg+xml", text.as_bytes()) == "image/svg+xml", text != "<svg\u{2003}", "{text}");
        }
    }

    /// Without a secret of the server's own the signature is one anyone can compute, and it
    /// raised the limit on a request's body to 128 MiB in every app that answers with a file.
    #[test]
    fn a_server_without_a_secret_takes_no_signature() {
        let tok = "0123456789abcdef0123456789abcdef";
        let until = crate::run::now_ms() / 1000 + 60;
        let sig = local_upload_signature(tok, until, "text/plain", 1 << 27);
        let mut put = Req::test("PUT", &format!("/_kumi/upload/{tok}?e={until}&m={}&s={sig}", 1 << 27), "");
        put.headers = vec![("content-type".into(), "text/plain".into())];
        assert_eq!(local_upload_limit(&put), None);
        assert_eq!(serve_upload(&put).status, 403);
        for address in [url(7), public_url(7)] {
            let served = serve(&mut || panic!("asked for the file"), &mut |_| {}, &Req::test("GET", &address, ""));
            assert_eq!(served.resp.status, 403, "{address}");
        }
    }
}
