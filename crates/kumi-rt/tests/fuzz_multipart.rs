//! Fuzz target: the `multipart/form-data` reader (`multipart.rs`), the file names and content
//! types it hands on (`files.rs`), and a file as a JSON caller sends it.
//!
//! What must hold:
//!
//! 1. Nothing panics on any bytes, under any boundary, however the body is cut into pieces.
//! 2. A form that was written is read back as exactly what was written: every field and
//!    every file, its bytes, size and hash, whatever the pieces it arrives in. The same body
//!    gives the same answer for every way of cutting it.
//! 3. No bound is passed: what the reader hands on holds no more field text and no larger
//!    file than its limits say, and no file under a name that was not allowed.
//! 4. Whatever a sender calls a file, the name handed to a script is no path and the content
//!    type is one of a content type's shape: neither can carry a line end into a header.
//! 5. A temporary file is gone when its upload is, and when its reader is: whatever was
//!    wrong with the body, and wherever the sender stopped.
//! 6. The same bytes are read the same however they arrive: whole, a byte at a time, and
//!    cut in two at every place.
//!
//! The named tests at the end are inputs that are worth keeping by name.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick, pieces};
use kumi_rt::files;
use kumi_rt::multipart::{Bytes, Form, Limits, Parser, Refused, boundary_of, parse};
use kumi_rt::run::Rng;

const BOUNDARY: &str = "----fuzz7MA4YWxkTrZu0gW";

fn limits() -> Limits {
    Limits { fields: 2000, files: vec![("doc".to_string(), 200_000, 3), ("pic".to_string(), 500, 1)] }
}

fn tmp() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// Bytes for a part: sometimes text, sometimes anything, sometimes almost the boundary.
fn content(rng: &mut Rng, max: usize) -> Vec<u8> {
    let mut b = match below(rng, 5) {
        0 => Vec::new(),
        1 => format!("\r\n--{}", &BOUNDARY[..below(rng, BOUNDARY.len())]).into_bytes(),
        2 => noise(rng, max),
        3 => vec![b'a' + below(rng, 26) as u8; below(rng, max + 1)],
        _ => "line one\r\nline two \u{e9}\r\n--\r\n".as_bytes().to_vec(),
    };
    b.truncate(max);
    // The boundary itself never occurs in what a sender puts between boundaries.
    let needle = format!("\r\n--{BOUNDARY}").into_bytes();
    while let Some(at) = b.windows(needle.len()).position(|w| w == needle) {
        b[at + 2] = b'_';
    }
    b
}

type Written = (Vec<(String, String)>, Vec<(String, String, String, Vec<u8>)>);

/// A form within the limits, and what it holds.
fn a_form(rng: &mut Rng) -> (Vec<u8>, Written) {
    let (mut body, mut fields, mut files) = (Vec::new(), Vec::new(), Vec::new());
    if one_in(rng, 4) {
        body.extend_from_slice(b"what comes before the first boundary is nobody's\r\n");
    }
    let (mut docs, mut pics, mut text) = (0, 0, 0);
    for _ in 0..below(rng, 6) {
        body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        match below(rng, 3) {
            0 if text < 1500 => {
                let name = pick(rng, &["title", "note", "a b", "q\u{e9}"]);
                let value = String::from_utf8_lossy(&content(rng, 100)).into_owned();
                text += name.len() + value.len();
                body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
                fields.push((name.to_string(), value));
            }
            1 if docs < 3 => {
                docs += 1;
                let file_name = pick(rng, &["a.png", "../../etc/passwd", "C:\\x\\y.pdf", "sp ace.txt", "semi;colon.bin", "\u{e9}.csv"]);
                let ctype = pick(rng, &["image/png", "text/plain", "application/octet-stream", "TEXT/HTML; charset=x"]);
                let most = if one_in(rng, 3) { 150_000 } else { 300 };
                let bytes = content(rng, most);
                let order = one_in(rng, 2);
                let disposition = if order {
                    format!("content-disposition: form-data; filename=\"{file_name}\"; name=\"doc\"")
                } else {
                    format!("Content-Disposition: form-data; name=\"doc\"; filename=\"{file_name}\"")
                };
                body.extend_from_slice(format!("{disposition}\r\nContent-Type: {ctype}\r\n\r\n").as_bytes());
                body.extend_from_slice(&bytes);
                body.extend_from_slice(b"\r\n");
                files.push(("doc".to_string(), file_name.to_string(), ctype.to_string(), bytes));
            }
            _ if pics < 1 => {
                pics += 1;
                let bytes = content(rng, 500);
                body.extend_from_slice(b"Content-Type: image/gif\r\nContent-Disposition: form-data; name=\"pic\"; filename=\"p.gif\"\r\n\r\n");
                body.extend_from_slice(&bytes);
                body.extend_from_slice(b"\r\n");
                // A file part with no bytes and a name is a file of no bytes.
                files.push(("pic".to_string(), "p.gif".to_string(), "image/gif".to_string(), bytes));
            }
            _ => {
                body.extend_from_slice(b"Content-Disposition: form-data; name=\"flag\"\r\n\r\non\r\n");
                fields.push(("flag".to_string(), "on".to_string()));
                text += 6;
            }
        }
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    if one_in(rng, 4) {
        body.extend_from_slice(b"and what comes after the last one too");
    }
    (body, (fields, files))
}

fn read_in_pieces(rng: &mut Rng, body: &[u8]) -> Result<Form, Refused> {
    let mut p = Parser::new(BOUNDARY, limits(), &tmp());
    for piece in pieces(rng, body) {
        p.feed(piece)?;
    }
    p.finish()
}

fn bytes_of(b: &Bytes) -> Vec<u8> {
    match b {
        Bytes::Mem(m) => m.clone(),
        Bytes::Temp(t) => std::fs::read(&t.path).expect("the temporary file of a live upload"),
    }
}

/// What a form holds, in a shape two readings can be compared in.
fn held(form: &Form) -> Written {
    (form.fields.clone(), form.files.iter().map(|f| (f.field.clone(), f.name.clone(), f.declared.clone(), bytes_of(&f.bytes))).collect())
}

#[test]
fn fuzz_a_written_form_is_read_back_however_it_is_cut() {
    fuzzkit::run("multipart round trip", 1500, |rng| {
        let (body, written) = a_form(rng);
        fuzzkit::input(&body);
        let form = read_in_pieces(rng, &body).unwrap_or_else(|r| panic!("a form within its limits was refused: {r:?}"));
        let got = held(&form);
        assert_eq!(got.0, written.0);
        assert_eq!(got.1.len(), written.1.len(), "how many files");
        for (a, b) in got.1.iter().zip(&written.1) {
            assert_eq!((&a.0, &a.1, &a.2), (&b.0, &b.1, &b.2));
            let at = a.3.iter().zip(&b.3).position(|(x, y)| x != y);
            assert!(a.3 == b.3, "a file of {} bytes was read as {} bytes; they part at {at:?}", b.3.len(), a.3.len());
        }
        for f in &form.files {
            assert_eq!(f.size as usize, bytes_of(&f.bytes).len());
            assert_eq!(f.sha256, kumi_rt::sha::hex(&kumi_rt::sha::sha256(&bytes_of(&f.bytes))));
            // A large file is on the disk, a small one is not.
            assert_eq!(matches!(f.bytes, Bytes::Temp(_)), f.size as usize > kumi_rt::multipart::SPILL);
        }
        // The temporary files go with the form.
        let paths: Vec<_> = form.files.iter().filter_map(|f| if let Bytes::Temp(t) = &f.bytes { Some(t.path.clone()) } else { None }).collect();
        drop(form);
        assert!(paths.iter().all(|p| !p.exists()), "{paths:?}");
    });
}

#[test]
fn fuzz_any_bytes_are_read_or_refused_within_the_limits_and_alike_for_every_cut() {
    fuzzkit::run("multipart mutated", 3000, |rng| {
        let mut body = if one_in(rng, 5) { noise(rng, 600) } else { a_form(rng).0 };
        for _ in 0..below(rng, 4) {
            mutate(rng, &mut body);
        }
        fuzzkit::input(&body);
        let whole = parse(BOUNDARY, &body, limits(), &tmp());
        let cut = read_in_pieces(rng, &body);
        match (&whole, &cut) {
            (Ok(a), Ok(b)) => assert_eq!(held(a), held(b)),
            (Err(a), Err(b)) => assert_eq!(a.0, b.0, "{a:?} against {b:?}"),
            (a, b) => panic!("one reading took the body and the other refused it: {:?} against {:?}", a.as_ref().map(held), b.as_ref().map(held)),
        }
        if let Ok(form) = whole {
            let text: usize = form.fields.iter().map(|(k, v)| k.len() + v.len()).sum();
            assert!(text <= 2000, "{text} bytes of fields");
            for f in &form.files {
                let most = if f.field == "doc" { 200_000 } else { 500 };
                assert!((f.field == "doc" || f.field == "pic") && f.size <= most, "{} of {} bytes", f.field, f.size);
            }
            assert!(form.files.iter().filter(|f| f.field == "doc").count() <= 3 && form.files.iter().filter(|f| f.field == "pic").count() <= 1);
        }
        // A refusal is one of the statuses the connection layer answers with.
        if let Err(r) = cut {
            assert!([400, 413, 431].contains(&r.0), "{r:?}");
        }
    });
}

/// Whatever is wrong with a body, and wherever in it: when its reader is gone, so is every
/// temporary file it made. Large files, so that there are some, cut off and changed at
/// random places, and limits small enough to be passed in the middle of a file.
#[test]
fn fuzz_no_error_leaves_a_temporary_file() {
    let dir = own_tmp("errors");
    fuzzkit::run("multipart temporary files", 300, |rng| {
        let mut body = Vec::new();
        for i in 0..1 + below(rng, 4) {
            let field = pick(rng, &["doc", "doc", "pic", "nobody"]);
            body.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"f{i}\"\r\n\r\n").as_bytes());
            body.extend(std::iter::repeat_n(b'a' + i as u8, below(rng, 260_000)));
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        match below(rng, 4) {
            0 => body.truncate(below(rng, body.len() + 1)),
            1 => mutate(rng, &mut body),
            _ => {}
        }
        fuzzkit::input(&body[..body.len().min(300)]);
        let mut p = Parser::new(BOUNDARY, limits(), &dir);
        let mut refused = false;
        for piece in body.chunks(1 + below(rng, 90_000)) {
            if p.feed(piece).is_err() {
                refused = true;
                break;
            }
            // Sometimes the sender goes away in the middle.
            if one_in(rng, 40) {
                break;
            }
        }
        // Refused, the reader is let go as the connection does; otherwise the form is, after it.
        let form = if refused {
            drop(p);
            None
        } else {
            p.finish().ok()
        };
        drop(form);
        let left = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
        assert_eq!(left, 0, "temporary files were left behind");
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder of one target's own for temporary files, so that what is left in it can be counted.
fn own_tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi-fuzz-multipart-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder for temporary files");
    dir
}

/// What a reading came to: what the form holds, or the status it was refused with.
fn outcome(r: Result<Form, Refused>) -> Result<Written, u16> {
    r.as_ref().map(held).map_err(|r| r.0)
}

/// The second opinion on the reader is the reader itself, given the same bytes another way:
/// a body read whole, a byte at a time, and cut in two at every place there is must come to
/// the same fields, the same files and the same refusal. A reader that looks at "what is
/// in the buffer" where it should look at "what the body says" fails here (the limit on a
/// part's header lines did: `multipart_review.rs`). And whatever became of the body, no
/// temporary file is left once its reader is gone.
#[test]
fn fuzz_every_cut_of_a_body_reads_alike_and_leaves_no_file() {
    let dir = own_tmp("cuts");
    fuzzkit::run("multipart every cut", 60, |rng| {
        // A form small enough to try every cut of, as written or as a broken sender would send it.
        let mut body = a_form(rng).0;
        for _ in 0..40 {
            if body.len() <= 1800 {
                break;
            }
            body = a_form(rng).0;
        }
        body.truncate(1800);
        for _ in 0..below(rng, 3) {
            mutate(rng, &mut body);
        }
        // Sometimes header lines around the length they may have, or a file around the size
        // at which it goes to the disk: the places where "how much is in the buffer" matters.
        let mut near = Vec::new();
        match below(rng, 12) {
            0 => {
                let pad = 8192 - 60 + below(rng, 80);
                let part = format!("--{BOUNDARY}\r\nX-Pad: {}\r\nContent-Disposition: form-data; name=\"padded\"\r\n\r\nv\r\n", "y".repeat(pad));
                near.push(part.len() - 5);
                body.splice(0..0, part.into_bytes());
            }
            1 => {
                let size = kumi_rt::multipart::SPILL - 3 + below(rng, 6);
                let head = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"spill\"\r\n\r\n");
                near.push(head.len() + size);
                let part = [head.into_bytes(), vec![b'z'; size], b"\r\n".to_vec()].concat();
                body.splice(0..0, part);
            }
            2 => {
                let pad = 8192 - 40 + below(rng, 60);
                near.push(pad);
                body.splice(0..0, [vec![b'p'; pad], b"\r\n".to_vec()].concat());
            }
            _ => {}
        }
        fuzzkit::input(&body);
        let read = |cuts: &[usize]| {
            let mut p = Parser::new(BOUNDARY, limits(), &dir);
            let mut from = 0;
            for &to in cuts.iter().chain([&body.len()]) {
                if let Err(r) = p.feed(&body[from..to]) {
                    return Err(r.0);
                }
                from = to;
            }
            outcome(p.finish())
        };
        let whole = outcome(parse(BOUNDARY, &body, limits(), &dir));
        assert_eq!(read(&[]), whole, "fed as one piece");
        // A byte at a time (a long body: its first and last stretch). The reader is let go
        // before the files are counted, also when it refused.
        let slow = if body.len() <= 4000 { body.len() } else { 300 };
        let bytewise = {
            let mut p = Parser::new(BOUNDARY, limits(), &dir);
            match body[..slow].chunks(1).chain(body[slow..].chunks(977)).try_for_each(|piece| p.feed(piece)) {
                Ok(()) => outcome(p.finish()),
                Err(r) => Err(r.0),
            }
        };
        assert_eq!(bytewise, whole, "a byte at a time");
        // In two, at every place; for a long body at some forty places spread over it, and
        // at every place around its edges and its end.
        let stride = (body.len() / 40).max(53);
        for at in 0..=body.len() {
            let close = near.iter().any(|n| at + 12 >= *n && at <= *n + 12);
            if body.len() <= 4000 || at % stride == 0 || close || at + 80 >= body.len() {
                assert_eq!(read(&[at]), whole, "cut in two at {at} of {}", body.len());
            }
        }
        let left = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
        assert_eq!(left, 0, "temporary files were left behind");
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fuzz_a_name_and_a_type_are_labels_whatever_a_sender_writes() {
    fuzzkit::run("file labels", 4000, |rng| {
        let sent = String::from_utf8_lossy(&noise(rng, 60)).into_owned();
        let name = files::display_name(&sent);
        assert!(!name.is_empty() && !name.contains(['/', '\\']) && !name.chars().any(char::is_control) && name != "." && name != "..", "{sent:?} -> {name:?}");
        assert!(name.chars().count() <= 200);
        let head = noise(rng, 40);
        let label = files::label(&sent, &head);
        let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b));
        assert!(label.split_once('/').is_some_and(|(a, b)| token(a) && token(b)), "{sent:?} -> {label:?}");
        // A boundary out of a header is usable or absent, never a panic.
        let _ = boundary_of(&sent);
        let _ = files::base64_decode(&sent);
        let bytes = noise(rng, 50);
        assert_eq!(files::base64_decode(&files::base64_encode(&bytes)).as_deref(), Some(bytes.as_slice()));
    });
}

#[test]
fn a_boundary_that_occurs_in_a_file_ends_the_file_there() {
    // A sender picks a boundary its content does not hold. One that did not gets what it
    // wrote: the file ends at the boundary, and what follows is not a part.
    let body =
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"a\"\r\n\r\nfirst\r\n--{BOUNDARY}\r\nsecond\r\n--{BOUNDARY}--\r\n");
    let refused = parse(BOUNDARY, body.as_bytes(), limits(), &tmp()).err().expect("refused");
    assert_eq!(refused.0, 400);
}

#[test]
fn header_lines_without_end_and_parts_without_number_are_refused() {
    let mut body = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"a\"; x=\"").into_bytes();
    body.extend(std::iter::repeat_n(b'y', 20_000));
    assert_eq!(parse(BOUNDARY, &body, limits(), &tmp()).err().map(|r| r.0), Some(431));
    let part = format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"\"\r\n\r\n\r\n");
    let many = format!("{}--{BOUNDARY}--\r\n", part.repeat(1001));
    assert_eq!(parse(BOUNDARY, many.as_bytes(), limits(), &tmp()).err().map(|r| r.0), Some(413));
}
