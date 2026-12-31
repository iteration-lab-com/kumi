//! `multipart/form-data`, read as it arrives.
//!
//! A browser sends a form with a file in it as parts between lines that hold a boundary.
//! The parser is fed the body in whatever pieces the socket gives. A part without a file
//! name is a field and is kept as text. A part with one is a file: its bytes are hashed as
//! they come and held in memory up to `SPILL` bytes, beyond that in a temporary file, so a
//! large upload costs the process a buffer, not its size.
//!
//! Everything has a bound, and a body that passes one is refused while it arrives: the
//! fields together (`Limits::fields`), each file by the name of its field (`Limits::files`),
//! the number of parts, and the head of a part. A file under a field name the caller did
//! not allow is refused at its first header: nothing of it is read into anything.
//!
//! Nothing here interprets what a file holds, and a file name is only ever a label: the
//! temporary file has a name of the server's own making.
use crate::sha::Sha256;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A file part is held in memory up to this many bytes.
pub const SPILL: usize = 64 * 1024;
/// The head of one part (its header lines) is at most this long.
const PART_HEAD: usize = 8 * 1024;
/// A body has at most this many parts.
const MAX_PARTS: usize = 1000;

/// What a body may hold.
pub struct Limits {
    /// Bytes of all fields that are not files, names included.
    pub fields: usize,
    /// The file fields that are taken: the field's name, the bytes one file may have, and
    /// how many files may come under that name.
    pub files: Vec<(String, u64, usize)>,
}

/// Why a body was refused: the status to answer with, and a sentence for whoever reads the log.
#[derive(Debug, PartialEq)]
pub struct Refused(pub u16, pub String);

fn bad(why: &str) -> Refused {
    Refused(400, why.to_string())
}

/// The bytes of an uploaded file: in memory, or in a temporary file that is removed when
/// the last holder lets go.
pub enum Bytes {
    Mem(Vec<u8>),
    Temp(TempFile),
}

/// A file in the temp folder that is removed when this is dropped: when its request is
/// over, and when its connection ends in the middle of the upload.
pub struct TempFile {
    pub path: PathBuf,
    /// The bytes written to it, counted among the uploads under way until it is removed.
    counted: u64,
    /// Sent by a caller who is not signed in.
    anonymous: bool,
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let mut under_way = UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner());
        under_way.0 = under_way.0.saturating_sub(self.counted);
        if self.anonymous {
            under_way.1 = under_way.1.saturating_sub(self.counted);
        }
    }
}

/// The bytes of uploads that lie in temporary files right now: all of them, and those of
/// callers who are not signed in.
static UNDER_WAY: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));
/// What they may come to together, and what the ones of callers who are not signed in may
/// come to. Without a server (a test of the reader) there is no bound.
static SPACE: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((u64::MAX, u64::MAX));

/// Called by a server at start: the most bytes that uploads under way may hold on the disk
/// together, and the most that those of callers who are not signed in may hold.
pub fn set_space(all: u64, anonymous: u64) {
    *SPACE.lock().unwrap_or_else(|e| e.into_inner()) = (all, anonymous);
}

/// The bytes uploads under way hold on the disk right now: all, and those of callers who
/// are not signed in.
pub fn under_way() -> (u64, u64) {
    *UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when `more` bytes of an upload still fit beside the uploads under way.
pub fn space_for(more: u64, anonymous: bool) -> bool {
    let (space, held) = (*SPACE.lock().unwrap_or_else(|e| e.into_inner()), under_way());
    held.0.saturating_add(more) <= space.0 && (!anonymous || held.1.saturating_add(more) <= space.1)
}

impl TempFile {
    /// Count `more` bytes that are about to be written. `false` when the uploads under way
    /// would then hold more than they may: nothing is counted and nothing must be written.
    fn count(&mut self, more: u64) -> bool {
        let space = *SPACE.lock().unwrap_or_else(|e| e.into_inner());
        let mut under_way = UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner());
        if under_way.0.saturating_add(more) > space.0 || (self.anonymous && under_way.1.saturating_add(more) > space.1) {
            return false;
        }
        under_way.0 += more;
        if self.anonymous {
            under_way.1 += more;
        }
        self.counted += more;
        true
    }
}

/// One file of a request, as it was sent. `name` and `declared` are the sender's words.
pub struct Upload {
    /// The form field it came under.
    pub field: String,
    /// The file name as sent. A label: never a path.
    pub name: String,
    /// The content type the sender gave it.
    pub declared: String,
    pub size: u64,
    /// SHA-256 of the bytes, in hex.
    pub sha256: String,
    pub bytes: Bytes,
    /// True when the bytes arrived as a raw HTTP request body rather than a multipart upload.
    pub raw: bool,
}

impl Upload {
    /// An upload from bytes in memory (a JSON caller's file, a test's).
    pub fn from_bytes(field: &str, name: &str, declared: &str, bytes: Vec<u8>) -> Upload {
        Upload {
            field: field.to_string(),
            name: name.to_string(),
            declared: declared.to_string(),
            size: bytes.len() as u64,
            sha256: crate::sha::hex(&crate::sha::sha256(&bytes)),
            bytes: Bytes::Mem(bytes),
            raw: false,
        }
    }
    /// A raw HTTP request body promoted to a single `file` / `file?` input.
    pub fn from_raw_body(field: &str, declared: &str, bytes: Vec<u8>) -> Upload {
        Upload {
            field: field.to_string(),
            name: "upload".to_string(),
            declared: declared.to_string(),
            size: bytes.len() as u64,
            sha256: crate::sha::hex(&crate::sha::sha256(&bytes)),
            bytes: Bytes::Mem(bytes),
            raw: true,
        }
    }
    /// The first `n` bytes at most.
    pub fn head(&self, n: usize) -> std::io::Result<Vec<u8>> {
        match &self.bytes {
            Bytes::Mem(b) => Ok(b[..b.len().min(n)].to_vec()),
            Bytes::Temp(t) => {
                use std::io::Read;
                let mut out = Vec::new();
                std::fs::File::open(&t.path)?.take(n as u64).read_to_end(&mut out)?;
                Ok(out)
            }
        }
    }
    /// The bytes under the name `to`, a new file. An upload that is a file on the same disk
    /// is given the second name without being copied (it is never written to again).
    pub fn copy_to(&self, to: &Path) -> std::io::Result<()> {
        match &self.bytes {
            Bytes::Mem(b) => std::fs::write(to, b),
            Bytes::Temp(t) => std::fs::hard_link(&t.path, to).or_else(|_| std::fs::copy(&t.path, to).map(|_| ())),
        }
    }
}

/// What a body held.
#[derive(Default)]
pub struct Form {
    pub fields: Vec<(String, String)>,
    pub files: Vec<Arc<Upload>>,
}

/// The boundary of a `Content-Type: multipart/form-data; boundary=...` header, or `None`
/// when the header names another type or no usable boundary.
pub fn boundary_of(content_type: &str) -> Option<String> {
    let (kind, rest) = content_type.split_once(';')?;
    if !kind.trim().eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let mut found = None;
    for param in rest.split(';') {
        let Some((k, v)) = param.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case("boundary") {
            // `boundary = XX`: the RFC has no such form, and a filter in front of the
            // server may see no boundary there. Then there is none here either.
            if k.ends_with([' ', '\t']) || v.starts_with([' ', '\t']) {
                return None;
            }
            // Named twice, a reader that takes the first and one that takes the last would
            // cut the same body at different lines: no boundary at all.
            if found.is_some() {
                return None;
            }
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
            // RFC 2046: 1 to 70 characters of a small alphabet.
            let ok = |c: char| c.is_ascii_alphanumeric() || "'()+_,-./:=? ".contains(c);
            if v.is_empty() || v.len() > 70 || !v.chars().all(ok) || v.ends_with(' ') {
                return None;
            }
            found = Some(v.to_string());
        }
    }
    found
}

enum State {
    /// Before the first boundary line.
    Preamble,
    /// Right after a boundary: `--` ends the body, a line end begins a part.
    AfterBoundary,
    /// In the header lines of a part.
    Head,
    /// In the bytes of a part.
    Body,
    /// After the closing boundary: whatever follows is ignored.
    Done,
}

/// The part that is open: a field with its text so far, or a file, whose bytes go to `Files`.
enum Part {
    Field { name: String, text: Vec<u8> },
    File,
}

/// Where the files of a form go. The reader of the form knows no more of them than this, so
/// that an app no script of which takes a file links nothing of what keeping one needs: a
/// temporary file, its hash, the room on the disk.
trait Files: Send {
    /// Whether the body comes from a caller who is not signed in.
    fn anonymous(&mut self, _anonymous: bool) {}
    /// A part that is a file begins.
    fn begin(&mut self, field: String, name: String, declared: String);
    /// More of its bytes, at least one.
    fn take(&mut self, bytes: &[u8]) -> Result<(), Refused>;
    /// It is complete. `None` for the file field of a form that nobody filled in.
    fn end(&mut self) -> Result<Option<Upload>, Refused>;
}

fn not_taken(field: &str) -> Refused {
    Refused(400, format!("the form holds a file under `{field}`, and this address takes no file of that name"))
}

/// No file is taken. A form posts an empty file part for a file field nobody filled in,
/// which is let through as far as that: its first byte is refused.
#[derive(Default)]
struct NoFiles {
    field: String,
    name: String,
}

impl Files for NoFiles {
    fn begin(&mut self, field: String, name: String, _declared: String) {
        (self.field, self.name) = (field, name);
    }
    fn take(&mut self, _bytes: &[u8]) -> Result<(), Refused> {
        Err(not_taken(&self.field))
    }
    fn end(&mut self) -> Result<Option<Upload>, Refused> {
        if self.name.is_empty() { Ok(None) } else { Err(not_taken(&self.field)) }
    }
}

/// The files `Limits::files` names are taken: held in memory, and past `SPILL` bytes in `tmp`.
struct Kept {
    taking: Vec<(String, u64, usize)>,
    /// How many files came under each name of `taking`.
    taken: Vec<usize>,
    tmp: PathBuf,
    /// The body is sent by a caller who is not signed in.
    anonymous: bool,
    open: Option<Open>,
}

/// The file that is being read.
struct Open {
    field: String,
    name: String,
    declared: String,
    /// Where its field is in `taking`, when it is there at all.
    at: Option<usize>,
    size: u64,
    hash: Sha256,
    mem: Vec<u8>,
    file: Option<(std::fs::File, TempFile)>,
}

impl Files for Kept {
    fn anonymous(&mut self, anonymous: bool) {
        self.anonymous = anonymous;
    }

    fn begin(&mut self, field: String, name: String, declared: String) {
        let at = self.taking.iter().position(|(n, _, _)| *n == field);
        self.open = Some(Open { field, name, declared, at, size: 0, hash: Sha256::new(), mem: Vec::new(), file: None });
    }

    fn take(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        let Some(Open { field, at, size, hash, mem, file, .. }) = self.open.as_mut() else { return Ok(()) };
        let Some(at) = *at else { return Err(not_taken(field)) };
        let (_, max, most) = &self.taking[at];
        // One file more than the field takes is refused at its first byte, before
        // any of it is hashed, kept or written: not when it ends.
        if *size == 0 && self.taken[at] >= *most {
            return Err(Refused(413, format!("the form holds more than {most} files under `{field}`")));
        }
        *size += bytes.len() as u64;
        if *size > *max {
            return Err(Refused(413, format!("the file under `{field}` is larger than the {max} bytes it may have")));
        }
        hash.update(bytes);
        let full = || Refused(503, "the uploads under way hold as much of the disk as they may (KUMI_UPLOAD_SPACE)".to_string());
        if file.is_none() && mem.len() + bytes.len() > SPILL {
            let _ = std::fs::create_dir_all(&self.tmp);
            let (mut f, mut t) = temp_file(&self.tmp).map_err(|e| Refused(500, format!("a temporary file for an upload could not be made: {e}")))?;
            t.anonymous = self.anonymous;
            if !t.count(mem.len() as u64) {
                return Err(full());
            }
            f.write_all(mem).map_err(|e| Refused(500, format!("an upload could not be written to its temporary file: {e}")))?;
            *mem = Vec::new();
            *file = Some((f, t));
        }
        match file {
            Some((f, t)) => {
                // The disk is looked at as the file grows, not only before it began.
                let before = *size - bytes.len() as u64;
                if before / LOOK_EVERY != *size / LOOK_EVERY && !crate::files::room(0) {
                    return Err(Refused(507, "the disk kept files live on has less free space than KUMI_FILES_MIN_FREE".to_string()));
                }
                if !t.count(bytes.len() as u64) {
                    return Err(full());
                }
                f.write_all(bytes).map_err(|e| Refused(500, format!("an upload could not be written to its temporary file: {e}")))
            }
            None => {
                mem.extend_from_slice(bytes);
                Ok(())
            }
        }
    }

    fn end(&mut self) -> Result<Option<Upload>, Refused> {
        let Some(Open { field, name, declared, at, size, hash, mem, file }) = self.open.take() else { return Ok(None) };
        // The file field of a form that nobody filled in: no name, no bytes.
        if size == 0 && name.is_empty() {
            return Ok(None);
        }
        let Some(at) = at else { return Err(not_taken(&field)) };
        self.taken[at] += 1;
        if self.taken[at] > self.taking[at].2 {
            return Err(Refused(413, format!("the form holds more than {} files under `{field}`", self.taking[at].2)));
        }
        let bytes = match file {
            // The file is closed and not flushed to the disk: a temporary file is owed
            // no promise about a power failure, and the store flushes what it keeps
            // (`files::Folder::put`). A flush per uploaded file bought nothing.
            Some((_, t)) => Bytes::Temp(t),
            None => Bytes::Mem(mem),
        };
        Ok(Some(Upload { field, name, declared, size, sha256: crate::sha::hex(&hash.finish()), bytes, raw: false }))
    }
}

pub struct Parser {
    /// `\r\n--<boundary>`: what ends a part's bytes.
    delimiter: Vec<u8>,
    /// The bytes all fields that are not files may have together (`Limits::fields`).
    most: usize,
    files: Box<dyn Files>,
    state: State,
    buf: Vec<u8>,
    part: Option<Part>,
    form: Form,
    parts: usize,
    field_bytes: usize,
    /// True from the end of a part's header lines until the first of its bytes was looked at.
    fresh: bool,
    /// How much of `buf` has been searched already for what the state waits for (the first
    /// boundary, the end of the header lines) and does not hold its beginning. Without it
    /// every byte that arrives would have the whole wait searched again.
    scanned: usize,
}

/// Every this many bytes of a file, the room on the disk is looked at again.
const LOOK_EVERY: u64 = 1 << 20;

impl Parser {
    /// `tmp` is the folder temporary files are made in.
    pub fn new(boundary: &str, limits: Limits, tmp: &Path) -> Parser {
        let taken = vec![0; limits.files.len()];
        Parser::with(boundary, limits.fields, Box::new(Kept { taking: limits.files, taken, tmp: tmp.to_path_buf(), anonymous: false, open: None }))
    }

    fn with(boundary: &str, most: usize, files: Box<dyn Files>) -> Parser {
        Parser {
            delimiter: format!("\r\n--{boundary}").into_bytes(),
            most,
            files,
            state: State::Preamble,
            // The first boundary line has no line end before it: one is put there.
            buf: b"\r\n".to_vec(),
            part: None,
            form: Form::default(),
            parts: 0,
            field_bytes: 0,
            fresh: false,
            scanned: 0,
        }
    }

    /// The body comes from a caller who is not signed in: what it puts on the disk counts
    /// towards the share such callers have of the room for uploads.
    pub fn anonymous(mut self, anonymous: bool) -> Parser {
        self.files.anonymous(anonymous);
        self
    }

    /// The next bytes of the body.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), Refused> {
        self.buf.extend_from_slice(data);
        loop {
            match self.state {
                State::Done => {
                    self.buf.clear();
                    return Ok(());
                }
                // What comes before the first boundary may be `PART_HEAD` bytes. The limit is
                // on where the boundary is found, not on how much of the body happens to be
                // in the buffer: the same bytes are read the same however they arrive.
                State::Preamble => match self.find_from_scanned(self.delimiter.len(), true) {
                    Some(at) if at > PART_HEAD + 1 => return Err(bad("the body does not begin with its boundary")),
                    Some(at) => {
                        self.buf.drain(..at + self.delimiter.len());
                        self.state = State::AfterBoundary;
                    }
                    None => {
                        // Refused once no boundary can begin within the limit any more.
                        let keep = self.delimiter.len().min(self.buf.len());
                        if self.buf.len() - keep > PART_HEAD {
                            return Err(bad("the body does not begin with its boundary"));
                        }
                        return Ok(());
                    }
                },
                State::AfterBoundary => {
                    if self.buf.len() < 2 {
                        return Ok(());
                    }
                    if self.buf.starts_with(b"--") {
                        self.state = State::Done;
                    } else if self.buf.starts_with(b"\r\n") {
                        self.buf.drain(..2);
                        self.parts += 1;
                        if self.parts > MAX_PARTS {
                            return Err(Refused(413, format!("the form has more than {MAX_PARTS} parts")));
                        }
                        self.state = State::Head;
                    } else {
                        return Err(bad("a boundary line is followed by something else than a line end"));
                    }
                }
                // The header lines of a part may be `PART_HEAD` bytes, wherever their end is
                // found: with the end already in the buffer (a body read in one piece, a
                // large read) a head of any length used to be taken, and the same head in
                // small pieces refused.
                State::Head => match self.find_from_scanned(4, false) {
                    Some(at) if at > PART_HEAD => return Err(Refused(431, "the header lines of a part are too long".into())),
                    Some(at) => {
                        let head: Vec<u8> = self.buf.drain(..at + 4).collect();
                        self.part = Some(self.begin(&head[..at])?);
                        self.state = State::Body;
                        self.fresh = true;
                    }
                    // Up to three bytes of the head's end may be here and the fourth not yet.
                    None if self.buf.len() > PART_HEAD + 3 => return Err(Refused(431, "the header lines of a part are too long".into())),
                    None => return Ok(()),
                },
                // A part may have no content at all: the boundary line then follows the empty
                // line at once, and the line end before it is the empty line's own (RFC 2046).
                // Read as content it would take the next part with it. Until enough bytes
                // are here to tell, nothing is decided, so that it does not depend on how
                // the bytes arrive.
                State::Body if self.fresh => {
                    let dashes = self.delimiter.len() - 2;
                    if self.buf.len() < dashes && self.delimiter[2..].starts_with(&self.buf) {
                        return Ok(());
                    }
                    self.fresh = false;
                    if self.buf.starts_with(&self.delimiter[2..]) {
                        self.buf.drain(..dashes);
                        self.end()?;
                        self.state = State::AfterBoundary;
                    }
                }
                State::Body => match find(&self.buf, &self.delimiter) {
                    Some(at) => {
                        let bytes: Vec<u8> = self.buf.drain(..at).collect();
                        self.buf.drain(..self.delimiter.len());
                        self.take(&bytes)?;
                        self.end()?;
                        self.state = State::AfterBoundary;
                    }
                    None => {
                        // The end of the buffer may be the beginning of the delimiter: it stays.
                        let keep = (self.delimiter.len() - 1).min(self.buf.len());
                        let bytes: Vec<u8> = self.buf.drain(..self.buf.len() - keep).collect();
                        self.take(&bytes)?;
                        return Ok(());
                    }
                },
            }
        }
    }

    /// Where what the state waits for begins in `buf`: the first boundary (`boundary`) or
    /// the empty line that ends a part's header lines, each `len` bytes long. What was
    /// searched before is not searched again.
    fn find_from_scanned(&mut self, len: usize, boundary: bool) -> Option<usize> {
        let from = self.scanned.min(self.buf.len());
        let found = if boundary { find(&self.buf[from..], &self.delimiter) } else { find(&self.buf[from..], b"\r\n\r\n") };
        match found {
            Some(at) => {
                self.scanned = 0;
                Some(from + at)
            }
            None => {
                // The last `len - 1` bytes may be the beginning of it.
                self.scanned = self.buf.len().saturating_sub(len - 1);
                None
            }
        }
    }

    /// The body is over. `Err` when it stopped before its closing boundary.
    pub fn finish(self) -> Result<Form, Refused> {
        match self.state {
            State::Done => Ok(self.form),
            _ => Err(bad("the body ended before its closing boundary")),
        }
    }

    /// A part begins: what its header lines say it is.
    fn begin(&mut self, head: &[u8]) -> Result<Part, Refused> {
        let head = std::str::from_utf8(head).map_err(|_| bad("the header lines of a part are not UTF-8"))?;
        let (mut name, mut file_name, mut extended, mut declared) = (None, None, None, None);
        // What a part says twice (its field, its file name, a whole line) is refused: the
        // first and the last are both someone's way of reading it.
        let mut disposed = false;
        let twice = || bad("a part says the same thing twice in its header lines");
        for line in head.split("\r\n") {
            // A line that begins with a space or a tab continues the line before it, in the
            // old way of writing headers. Read as a line of its own it was a header nobody
            // knows whenever it held a colon (`filename="a:b"`), and the file it named a
            // field. No browser folds these lines: it is refused, not read either way.
            if line.starts_with([' ', '\t']) {
                return Err(bad("a header line of a part is folded over two lines"));
            }
            let Some((k, v)) = line.split_once(':') else { return Err(bad("a header line of a part has no colon")) };
            if k.eq_ignore_ascii_case("content-disposition") {
                if std::mem::replace(&mut disposed, true) {
                    return Err(twice());
                }
                let mut params = split_params(v);
                if !params.next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("form-data")) {
                    return Err(bad("a part is not form-data"));
                }
                for p in params {
                    let unquote = |v: &str| unquote(v).ok_or_else(|| bad("a quoted value of a part's header lines does not end where its quote does"));
                    let said = match p.split_once('=') {
                        Some((k, v)) if k.trim().eq_ignore_ascii_case("name") => name.replace(unquote(v)?),
                        Some((k, v)) if k.trim().eq_ignore_ascii_case("filename") => file_name.replace(unquote(v)?),
                        Some((k, v)) if k.trim().eq_ignore_ascii_case("filename*") => extended.replace(extended_value(v)),
                        _ => None,
                    };
                    if said.is_some() {
                        return Err(twice());
                    }
                }
            } else if k.eq_ignore_ascii_case("content-type") && declared.replace(v.trim().to_string()).is_some() {
                return Err(twice());
            }
        }
        let declared = declared.unwrap_or_default();
        let Some(name) = name else { return Err(bad("a part does not say which field it is")) };
        // No field has such a name. It is also what header lines ended with bare line feeds
        // come to: the "name" then runs on over the lines the sender meant to end.
        if name.chars().any(char::is_control) {
            return Err(bad("the name of a field holds a control character"));
        }
        self.count(name.len())?;
        // A part with a file name in either form is a file. The plain form is the name
        // when both are there: it is the one browsers write.
        let Some(file_name) = file_name.or(extended) else { return Ok(Part::Field { name, text: Vec::new() }) };
        self.files.begin(name, file_name, declared);
        Ok(Part::File)
    }

    fn count(&mut self, n: usize) -> Result<(), Refused> {
        self.field_bytes += n;
        if self.field_bytes > self.most {
            return Err(Refused(413, format!("the fields of the form are larger than {} bytes together", self.most)));
        }
        Ok(())
    }

    /// More bytes of the part that is open.
    fn take(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        if bytes.is_empty() {
            return Ok(());
        }
        match self.part.as_mut() {
            None => Ok(()),
            Some(Part::Field { text, .. }) => {
                text.extend_from_slice(bytes);
                self.count(bytes.len())
            }
            Some(Part::File) => self.files.take(bytes),
        }
    }

    /// The part that is open is complete.
    fn end(&mut self) -> Result<(), Refused> {
        match self.part.take() {
            None => {}
            Some(Part::Field { name, text }) => {
                let text = String::from_utf8(text).map_err(|_| bad("the text of a field is not UTF-8"))?;
                self.form.fields.push((name, text));
            }
            Some(Part::File) => self.form.files.extend(self.files.end()?.map(Arc::new)),
        }
        Ok(())
    }
}

/// A whole body that is in memory already. It is fed in pieces all the same: each part
/// moves what is left in the buffer, so with the whole body in it a thousand small parts
/// in front of a large one would cost a thousand copies of the large one.
pub fn parse(boundary: &str, body: &[u8], limits: Limits, tmp: &Path) -> Result<Form, Refused> {
    read_whole(Parser::new(boundary, limits, tmp), body)
}

/// The fields of a form that is in memory already and may hold no file, as `parse` reads it.
pub fn fields_of(boundary: &str, body: &[u8]) -> Result<Vec<(String, String)>, Refused> {
    read_whole(Parser::with(boundary, body.len(), Box::new(NoFiles::default())), body).map(|form| form.fields)
}

fn read_whole(mut p: Parser, body: &[u8]) -> Result<Form, Refused> {
    for piece in body.chunks(64 * 1024) {
        p.feed(piece)?;
    }
    p.finish()
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let last = hay.len() - needle.len();
    let mut at = 0;
    while at <= last {
        at += hay[at..=last].iter().position(|b| *b == first)?;
        if &hay[at..at + needle.len()] == needle {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// The parameters of a header value, split at semicolons that are not inside quotes.
fn split_params(v: &str) -> impl Iterator<Item = &str> {
    let mut out = Vec::new();
    let (mut from, mut quoted, mut escaped) = (0, false, false);
    for (i, c) in v.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&v[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&v[from..]);
    out.into_iter()
}

/// The value of a parameter: without its quotes, `\"` and `\\` read as the character (as
/// some clients write them), and the `%22` a browser writes for a quote in a file name
/// read as one.
///
/// `None` for a value that begins with a quote and does not end with the quote that closes
/// it (`"a"junk`, `"a`): it used to be taken as written, quotes included, where another
/// reader takes `a`, and one name for two readers is what a body must never have.
fn unquote(v: &str) -> Option<String> {
    let v = v.trim();
    let Some(inner) = v.strip_prefix('"') else { return Some(v.to_string()) };
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    let mut closed = false;
    while let Some(c) = chars.next() {
        match c {
            // A backslash before a quote or a backslash is an escape. Any other is itself:
            // a file name sent as a Windows path keeps its backslashes.
            '\\' if matches!(chars.peek(), Some('"' | '\\')) => out.extend(chars.next()),
            '"' => {
                closed = chars.peek().is_none();
                break;
            }
            c => out.push(c),
        }
    }
    closed.then(|| out.replace("%22", "\""))
}

/// The value of a parameter in the extended form (`filename*=UTF-8''na%C3%AFve.txt`, RFC
/// 5987): the text after the character set and the language, with its percent escapes read
/// when the set is UTF-8 and every escape is whole. Anything else is kept as it was sent:
/// the result is a label for a file, never a path, and saying "this part is a file" matters
/// more than its name.
fn extended_value(v: &str) -> String {
    let v = v.trim();
    let mut parts = v.splitn(3, '\'');
    let (Some(charset), Some(_language), Some(value)) = (parts.next(), parts.next(), parts.next()) else { return v.to_string() };
    if !charset.eq_ignore_ascii_case("utf-8") {
        return value.to_string();
    }
    let (b, mut out, mut i) = (value.as_bytes(), Vec::with_capacity(value.len()), 0);
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        match (b[i], b.get(i + 1).copied().and_then(digit), b.get(i + 2).copied().and_then(digit)) {
            (b'%', Some(high), Some(low)) => {
                out.push(high << 4 | low);
                i += 3;
            }
            (b'%', _, _) => return value.to_string(),
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// How the temporary files of uploads are named.
const TEMP_PREFIX: &str = "kumi-upload-";

/// Remove the temporary files of uploads in `dir` that are older than `age`: what a server
/// that was killed in the middle of an upload left behind. A file of an upload under way is
/// younger than any request may last.
pub fn remove_stale(dir: &Path, age: std::time::Duration) -> usize {
    let mut removed = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a >= age);
        if old && e.file_name().to_string_lossy().starts_with(TEMP_PREFIX) && std::fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// A new, empty file in `dir` that only this user can read, with a name nobody chose.
pub fn temp_file(dir: &Path) -> std::io::Result<(std::fs::File, TempFile)> {
    for _ in 0..8 {
        let path = dir.join(format!("{TEMP_PREFIX}{}-{:016x}", std::process::id(), crate::run::fresh_seed()));
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        match open.open(&path) {
            Ok(f) => return Ok((f, TempFile { path, counted: 0, anonymous: false })),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free name for a temporary file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_part(disposition: &str) -> Result<Form, Refused> {
        let body = format!("--XX\r\nContent-Disposition: {disposition}\r\n\r\nvalue\r\n--XX--\r\n");
        parse("XX", body.as_bytes(), Limits { fields: 1000, files: vec![("doc".to_string(), 1000, 1)] }, &std::env::temp_dir())
    }

    /// A quoted value with something after its closing quote, or with no closing quote,
    /// was taken as written with its quotes: a field named `"a"junk` here and `a` to a
    /// reader in front. It is refused.
    #[test]
    fn a_quoted_value_ends_where_its_quote_does_or_the_part_is_refused() {
        for (wrong, what) in [
            ("form-data; name=\"a\"junk", "junk after the quote"),
            ("form-data; name=\"a", "no closing quote"),
            ("form-data; name=\"doc\"; filename=\"a.png\".exe", "a file name that goes on"),
            ("form-data; name=\"a\" \"b\"", "two quoted values"),
        ] {
            let refused = one_part(wrong).err().unwrap_or_else(|| panic!("{what} was taken: {wrong}"));
            assert_eq!(refused.0, 400, "{what}: {}", refused.1);
        }
        // What is written properly reads as before: quotes, escapes, a browser's %22, a
        // value without quotes, a Windows path.
        let names = |d: &str| {
            let form = one_part(d).unwrap_or_else(|e| panic!("{d}: {}", e.1));
            (form.fields.first().map(|(n, _)| n.clone()), form.files.first().map(|f| f.name.clone()))
        };
        assert_eq!(names("form-data; name=\"a\""), (Some("a".to_string()), None));
        assert_eq!(names("form-data; name=a"), (Some("a".to_string()), None));
        assert_eq!(names("form-data; name=\"a\\\"b\""), (Some("a\"b".to_string()), None));
        assert_eq!(names("form-data; name=\"doc\"; filename=\"a%22b.png\""), (None, Some("a\"b.png".to_string())));
        assert_eq!(names("form-data; name=\"doc\"; filename=\"C:\\dir\\a.png\""), (None, Some("C:\\dir\\a.png".to_string())));
    }

    /// `boundary = XX`, with spaces around the equals sign, was taken as the boundary `XX`.
    /// The RFC has no such form and a filter in front may see no boundary: none here.
    #[test]
    fn a_boundary_parameter_with_spaces_around_its_equals_sign_is_no_boundary() {
        for spaced in ["boundary = XX", "boundary =XX", "boundary= XX", "boundary\t=XX", "boundary = \"XX\""] {
            assert_eq!(boundary_of(&format!("multipart/form-data; {spaced}")), None, "{spaced:?}");
        }
        // The space after the semicolon is not around the equals sign.
        assert_eq!(boundary_of("multipart/form-data;boundary=XX").as_deref(), Some("XX"));
        assert_eq!(boundary_of("multipart/form-data;  boundary=XX ").as_deref(), Some("XX"));
    }

    fn limits(files: &[(&str, u64, usize)]) -> Limits {
        Limits { fields: 4096, files: files.iter().map(|(n, b, c)| (n.to_string(), *b, *c)).collect() }
    }

    /// A part as a test writes it: the field, for a file its name and type, and the bytes.
    type Written<'a> = (&'a str, Option<(&'a str, &'a str)>, &'a [u8]);

    fn body(parts: &[Written]) -> Vec<u8> {
        let mut b = Vec::new();
        for (name, file, bytes) in parts {
            b.extend_from_slice(b"--XX\r\n");
            match file {
                Some((file_name, ctype)) => b.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {ctype}\r\n\r\n").as_bytes(),
                ),
                None => b.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes()),
            }
            b.extend_from_slice(bytes);
            b.extend_from_slice(b"\r\n");
        }
        b.extend_from_slice(b"--XX--\r\n");
        b
    }

    #[test]
    fn a_form_is_read_the_same_however_it_is_cut() {
        let big: Vec<u8> = (0..200_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let b = body(&[
            ("title", None, "caf\u{e9} \r\n--XY is not the boundary\r\n-".as_bytes()),
            // A quote in a name is written with a backslash before it (or as %22).
            ("photo", Some(("a \\\"b\\\".png", "image/png")), b"\x89PNG\r\n\x1a\n\r\n--X"),
            ("doc", Some(("big.bin", "application/octet-stream")), &big),
            ("empty", Some(("", "application/octet-stream")), b""),
            ("note", None, b""),
        ]);
        let tmp = std::env::temp_dir();
        for cut in [b.len(), 1, 2, 3, 7, 64, 4096, 65_537] {
            let mut p = Parser::new("XX", limits(&[("photo", 100, 1), ("doc", 300_000, 2)]), &tmp);
            for piece in b.chunks(cut) {
                p.feed(piece).unwrap();
            }
            let form = p.finish().unwrap();
            assert_eq!(
                form.fields,
                [("title".to_string(), "caf\u{e9} \r\n--XY is not the boundary\r\n-".to_string()), ("note".to_string(), String::new())],
                "cut {cut}"
            );
            assert_eq!(form.files.len(), 2, "cut {cut}");
            let photo = &form.files[0];
            assert_eq!((photo.field.as_str(), photo.name.as_str(), photo.declared.as_str(), photo.size), ("photo", "a \"b\".png", "image/png", 13));
            assert!(matches!(&photo.bytes, Bytes::Mem(m) if m == b"\x89PNG\r\n\x1a\n\r\n--X"));
            let doc = &form.files[1];
            assert_eq!((doc.size, doc.sha256.as_str()), (200_000, crate::sha::hex(&crate::sha::sha256(&big)).as_str()));
            let Bytes::Temp(t) = &doc.bytes else { panic!("a file past the spill size is on disk") };
            assert_eq!(std::fs::read(&t.path).unwrap(), big);
            let path = t.path.clone();
            drop(form);
            assert!(!path.exists(), "the temporary file goes with the upload");
        }
    }

    #[test]
    fn what_passes_a_bound_is_refused_while_it_arrives() {
        let tmp = std::env::temp_dir();
        let refused = |b: &[u8], l: Limits| parse("XX", b, l, &tmp).err().map(|r| r.0);
        let photo = body(&[("photo", Some(("a.png", "image/png")), &[7u8; 101])]);
        assert_eq!(refused(&photo, limits(&[("photo", 100, 1)])), Some(413));
        assert_eq!(refused(&photo, limits(&[("photo", 101, 1)])), None);
        // Refused at the first bytes, long before the whole file is there.
        let large = body(&[("photo", Some(("a.png", "image/png")), &[7u8; 5000])]);
        let mut p = Parser::new("XX", limits(&[("photo", 100, 1)]), &tmp);
        assert_eq!(p.feed(&large[..300]).err().map(|r| r.0), Some(413));
        // A file nobody asked for, a second file where one is taken, too much text.
        assert_eq!(refused(&photo, limits(&[])), Some(400));
        let two = body(&[("photo", Some(("a", "x/y")), b"1"), ("photo", Some(("b", "x/y")), b"2")]);
        assert_eq!(refused(&two, limits(&[("photo", 100, 1)])), Some(413));
        assert_eq!(refused(&two, limits(&[("photo", 100, 2)])), None);
        assert_eq!(refused(&body(&[("t", None, &[b'a'; 5000])]), limits(&[])), Some(413));
        // Cut off, or not multipart at all.
        assert_eq!(refused(&photo[..photo.len() - 4], limits(&[("photo", 200, 1)])), Some(400));
        assert_eq!(refused(b"a=1&b=2", limits(&[])), Some(400));
        assert_eq!(refused(b"--XX\r\nContent-Disposition: attachment\r\n\r\nx\r\n--XX--", limits(&[])), Some(400));
        assert_eq!(refused(b"--XX\r\nX: y\r\n\r\nx\r\n--XX--", limits(&[])), Some(400));
    }

    #[test]
    fn what_a_killed_server_left_is_removed_and_an_upload_under_way_is_not() {
        let dir = std::env::temp_dir().join(format!("kumi-stale-{}-{:x}", std::process::id(), crate::run::fresh_seed()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_, kept) = temp_file(&dir).unwrap();
        std::fs::write(dir.join("something-else"), b"x").unwrap();
        assert_eq!(remove_stale(&dir, std::time::Duration::from_secs(3600)), 0);
        assert!(kept.path.exists());
        assert_eq!(remove_stale(&dir, std::time::Duration::ZERO), 1);
        assert!(!kept.path.exists() && dir.join("something-else").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_boundary_comes_from_the_content_type() {
        assert_eq!(boundary_of("multipart/form-data; boundary=----WebKitFormBoundaryAbC123").as_deref(), Some("----WebKitFormBoundaryAbC123"));
        assert_eq!(boundary_of("Multipart/Form-Data; charset=utf-8; boundary=\"a b\"").as_deref(), Some("a b"));
        for no in
            ["multipart/form-data", "multipart/mixed; boundary=x", "application/json", "multipart/form-data; boundary=", "multipart/form-data; boundary=a\r\nb"]
        {
            assert_eq!(boundary_of(no), None, "{no}");
        }
        assert_eq!(boundary_of(&format!("multipart/form-data; boundary={}", "x".repeat(71))), None);
    }
}
