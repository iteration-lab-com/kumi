//! The `multipart/form-data` reader, read as a parser (review of 2026-12-05): what it does
//! at the edges a sender, a proxy or someone who means harm can reach, each as a named
//! input. `fuzz_multipart.rs` holds the same reader to its properties on generated bodies.
//!
//!   cargo test -p kumi-rt --test multipart_review -- --nocapture
use kumi_rt::multipart::{Bytes, Form, Limits, Parser, Refused, boundary_of, parse};
use std::path::{Path, PathBuf};

fn limits() -> Limits {
    Limits { fields: 1 << 20, files: vec![("doc".to_string(), 1 << 20, 2), ("pic".to_string(), 500, 1)] }
}

/// A folder of this test's own for temporary files, so that what is left in it can be counted.
fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi-multipart-review-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn left_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

type Held = (Vec<(String, String)>, Vec<(String, String, String, Vec<u8>)>);

/// What a reading came to: the fields and files, or the status it was refused with.
fn outcome(r: Result<Form, Refused>) -> Result<Held, u16> {
    r.map(|form| {
        let files = form.files.iter().map(|f| {
            let bytes = match &f.bytes {
                Bytes::Mem(m) => m.clone(),
                Bytes::Temp(t) => std::fs::read(&t.path).unwrap(),
            };
            (f.field.clone(), f.name.clone(), f.declared.clone(), bytes)
        });
        (form.fields.clone(), files.collect())
    })
    .map_err(|r| r.0)
}

/// The body in pieces of `size` bytes.
fn in_pieces(boundary: &str, body: &[u8], size: usize, dir: &Path) -> Result<Held, u16> {
    let mut p = Parser::new(boundary, limits(), dir);
    for piece in body.chunks(size) {
        if let Err(r) = p.feed(piece) {
            return Err(r.0);
        }
    }
    outcome(p.finish())
}

fn field(name: &str, value: &str) -> String {
    format!("--XX\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
}

/// The head of a part may be 8 KB, and what comes before the first boundary too. Both held
/// only for a body that arrived in pieces: with the end of the head already in the buffer
/// (a body read in one piece, a large read from the socket) a head of any length was taken.
/// The same bytes are now read the same however they arrive, to the byte.
#[test]
fn the_head_of_a_part_and_the_preamble_have_one_limit_however_the_bytes_arrive() {
    let dir = tmp("head");
    let head = |extra: usize| format!("--XX\r\nContent-Disposition: form-data; name=\"a\"; x=\"{}\"\r\n\r\nv\r\n--XX--\r\n", "y".repeat(extra)).into_bytes();
    let preamble = |n: usize| [vec![b'p'; n], b"\r\n".to_vec(), field("a", "v").into_bytes(), b"--XX--\r\n".to_vec()].concat();
    // The lengths around the limit, and far beyond it.
    let fixed = "Content-Disposition: form-data; name=\"a\"; x=\"\"".len();
    for extra in [0, 8192 - fixed - 1, 8192 - fixed, 8192 - fixed + 1, 8192 - fixed + 4, 9_000, 30_000, 200_000] {
        let body = head(extra);
        let whole = outcome(parse("XX", &body, limits(), &dir));
        assert_eq!(whole.is_ok(), fixed + extra <= 8192, "a head of {} bytes, read whole: {whole:?}", fixed + extra);
        for size in [1, 2, 3, 5, 1000, 4096, 8192, 65_536] {
            assert_eq!(in_pieces("XX", &body, size, &dir), whole, "a head of {} bytes in pieces of {size}", fixed + extra);
        }
    }
    for n in [0, 8190, 8191, 8192, 8193, 8200, 30_000, 200_000] {
        let body = preamble(n);
        let whole = outcome(parse("XX", &body, limits(), &dir));
        assert_eq!(whole.is_ok(), n <= 8191, "a preamble of {n} bytes, read whole: {whole:?}");
        for size in [1, 2, 3, 5, 1000, 4096, 8192, 65_536] {
            assert_eq!(in_pieces("XX", &body, size, &dir), whole, "a preamble of {n} bytes in pieces of {size}");
        }
    }
    assert_eq!(left_in(&dir), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

fn file(field: &str, name: &str, bytes: &[u8]) -> Vec<u8> {
    [format!("--XX\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\n\r\n").into_bytes(), bytes.to_vec(), b"\r\n".to_vec()].concat()
}

/// A field takes so many files. One more used to be read to its end, onto the disk when it
/// was large, and refused only then. It is refused at its first byte: nothing of a file
/// that will not be taken is written anywhere.
#[test]
fn a_file_too_many_is_refused_at_its_first_byte_and_nothing_of_it_is_written() {
    let dir = tmp("extra");
    // `pic` takes one file.
    let mut p = Parser::new("XX", limits(), &dir);
    p.feed(&file("pic", "a.gif", b"one")).unwrap();
    let second = file("pic", "b.gif", &[7u8; 400]);
    let head = second.len() - 400 - 2;
    assert_eq!(
        p.feed(&second[..head]).map_err(|r| r.0),
        Ok(()),
        "the header lines of a second file say nothing yet: a form sends an empty part for an input nobody filled in"
    );
    assert_eq!(p.feed(&second[head..head + 50]).map_err(|r| r.0), Err(413), "the first bytes of a file too many");
    drop(p);

    // `doc` takes two, and a third of 300 KB would go to a temporary file.
    let mut p = Parser::new("XX", limits(), &dir);
    p.feed(&file("doc", "1", b"one")).unwrap();
    p.feed(&file("doc", "2", b"two")).unwrap();
    let third = file("doc", "3", &vec![9u8; 300_000]);
    let mut fed = 0;
    let refused = third.chunks(4096).find_map(|piece| {
        fed += piece.len();
        p.feed(piece).err()
    });
    assert_eq!(refused.map(|r| r.0), Some(413));
    assert!(fed <= 4096, "{fed} bytes of a third file were read before it was refused");
    assert_eq!(left_in(&dir), 0, "a temporary file was made for a file that is not taken");
    drop(p);

    // Read whole it is the same answer, and so is a file too many that has a name and no bytes.
    let all = [file("doc", "1", b"one"), file("doc", "2", b"two"), third, b"--XX--\r\n".to_vec()].concat();
    assert_eq!(outcome(parse("XX", &all, limits(), &dir)), Err(413));
    let empty_third = [file("doc", "1", b"one"), file("doc", "2", b"two"), file("doc", "3", b""), b"--XX--\r\n".to_vec()].concat();
    assert_eq!(outcome(parse("XX", &empty_third, limits(), &dir)), Err(413));
    for size in [1, 7, 64] {
        assert_eq!(in_pieces("XX", &empty_third, size, &dir), Err(413));
    }
    // An input nobody filled in (no name, no bytes) is not a file, also after the last one that is taken.
    let unfilled = [file("doc", "1", b"one"), file("doc", "2", b"two"), file("doc", "", b""), file("pic", "", b""), b"--XX--\r\n".to_vec()].concat();
    let taken = outcome(parse("XX", &unfilled, limits(), &dir)).unwrap();
    assert_eq!(taken.1.len(), 2);
    assert_eq!(left_in(&dir), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// How long reading takes must follow how many bytes there are, not how they are grouped.
/// Two ways it did not: a body that is in memory already (one sent in chunks is) was read
/// as one piece, and every part moved the whole rest of it, so a thousand small parts in
/// front of a large one cost a thousand copies of it; and header lines that arrive a byte
/// at a time were searched from their beginning for every byte.
///
/// Both are held as ratios against the same work done the plain way, on this machine in
/// this run, with room to spare: not as times.
#[test]
fn the_time_follows_the_bytes_not_the_number_of_parts_or_of_pieces() {
    let dir = tmp("time");
    let big = || Limits { fields: 64 << 20, files: Vec::new() };
    let best = |run: &dyn Fn()| {
        (0..5)
            .map(|_| {
                let t = std::time::Instant::now();
                run();
                t.elapsed()
            })
            .min()
            .unwrap()
    };

    // 999 empty fields in front of one of 8 MB.
    let mut body = "--XX\r\nContent-Disposition: form-data; name=\"\"\r\n\r\n\r\n".repeat(999).into_bytes();
    body.extend_from_slice(b"--XX\r\nContent-Disposition: form-data; name=\"t\"\r\n\r\n");
    body.extend(std::iter::repeat_n(b'a', 8 << 20));
    body.extend_from_slice(b"\r\n--XX--\r\n");
    let whole = best(&|| assert!(parse("XX", &body, big(), &dir).is_ok()));
    let pieces = best(&|| {
        let mut p = Parser::new("XX", big(), &dir);
        body.chunks(64 * 1024).for_each(|piece| p.feed(piece).unwrap());
        assert!(p.finish().is_ok());
    });
    assert!(whole < pieces * 3 + std::time::Duration::from_millis(30), "read whole: {whole:?}; the same body in 64 KB pieces: {pieces:?}");

    // Header lines of 8 KB a byte at a time, against 8 KB of a field's text a byte at a time.
    let head = format!("--XX\r\nContent-Disposition: form-data; name=\"a\"; x=\"{}\"\r\n\r\nv\r\n--XX--\r\n", "y".repeat(8000)).into_bytes();
    let text = field("a", &"y".repeat(8000)).into_bytes();
    let bytewise = |body: &[u8]| {
        let mut p = Parser::new("XX", big(), &dir);
        body.chunks(1).for_each(|piece| p.feed(piece).unwrap());
    };
    let (in_head, in_text) = (best(&|| bytewise(&head)), best(&|| bytewise(&text)));
    assert!(
        in_head < in_text * 4 + std::time::Duration::from_millis(10),
        "8 KB of header lines a byte at a time: {in_head:?}; 8 KB of text a byte at a time: {in_text:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn whole(body: &[u8]) -> Result<Held, u16> {
    let dir = std::env::temp_dir();
    outcome(parse("XX", body, limits(), &dir))
}

/// Header lines of a part that two readers could read differently are refused instead of
/// being read one way: a line folded over two (the old way of continuing a header), and a
/// field name with a control character in it, which is also what a head written with bare
/// line feeds comes to.
#[test]
fn header_lines_that_could_be_read_two_ways_are_refused() {
    let part = |head: &str| format!("--XX\r\n{head}\r\n\r\nvalue\r\n--XX--\r\n").into_bytes();
    // As it should be.
    assert_eq!(whole(&part("Content-Disposition: form-data; name=\"a\"")), Ok((vec![("a".to_string(), "value".to_string())], vec![])));
    // Folded: the second line used to be a header of its own without a colon (400) or, with
    // a colon in it, a header nobody knows, which made a file part a field.
    for folded in [
        "Content-Disposition: form-data;\r\n name=\"a\"",
        "Content-Disposition: form-data; name=\"doc\";\r\n filename=\"x:y.png\"",
        "Content-Disposition: form-data; name=\"doc\";\r\n\tfilename=\"x:y.png\"",
        "X-Other: 1\r\n more: of it\r\nContent-Disposition: form-data; name=\"a\"",
    ] {
        assert_eq!(whole(&part(folded)), Err(400), "{folded:?}");
    }
    // A name with a control character: a NUL, a bare line feed, a tab, a delete.
    for name in ["a\0b", "a\nb", "a\tb", "\u{7f}", "a\u{85}b"] {
        assert_eq!(whole(&part(&format!("Content-Disposition: form-data; name=\"{name}\""))), Err(400), "{name:?}");
    }
    // Header lines ended with bare line feeds: there is no end of the head where the sender
    // meant one. With a later empty line in the content the "head" ran on into it, and the
    // field's name came out as the rest of the line and the content after it.
    let bare = b"--XX\r\nContent-Disposition: form-data; name=\"a\"\n\nvalue one\r\n\r\nvalue two\r\n--XX--\r\n";
    assert_eq!(whole(bare), Err(400));
    // Bytes that are not UTF-8 in the header lines, and a part that names no field.
    assert_eq!(whole(b"--XX\r\nContent-Disposition: form-data; name=\"\xff\xfe\"\r\n\r\nv\r\n--XX--\r\n"), Err(400));
    assert_eq!(whole(&part("Content-Disposition: form-data")), Err(400));
    assert_eq!(whole(&part("Content-Type: text/plain")), Err(400));
}

/// A file's name may come as `filename*=UTF-8''...` (RFC 5987), and from some clients only
/// so. Such a part was not a file to the reader: its bytes were kept as a field's text,
/// under the bound of all fields together instead of the file's own, and had to be UTF-8.
/// It is a file. Where both forms are sent, the plain one is the name, as browsers mean it.
#[test]
fn a_file_named_only_in_the_extended_form_is_a_file() {
    let part = |disposition: &str, bytes: &[u8]| {
        [format!("--XX\r\nContent-Disposition: {disposition}\r\n\r\n").into_bytes(), bytes.to_vec(), b"\r\n--XX--\r\n".to_vec()].concat()
    };
    let named = |disposition: &str| {
        whole(&part(disposition, b"\xff\xfe not text")).map(|(fields, files)| (fields.len(), files.into_iter().map(|f| (f.0, f.1, f.3)).collect::<Vec<_>>()))
    };
    let file = |name: &str| Ok((0, vec![("doc".to_string(), name.to_string(), b"\xff\xfe not text".to_vec())]));
    assert_eq!(named("form-data; name=\"doc\"; filename*=UTF-8''na%C3%AFve%20file.txt"), file("na\u{ef}ve file.txt"));
    assert_eq!(named("form-data; name=\"doc\"; filename*=utf-8'en'%e2%82%ac.txt"), file("\u{20ac}.txt"));
    // Both: the plain one, in either order.
    assert_eq!(named("form-data; name=\"doc\"; filename=\"plain.txt\"; filename*=UTF-8''other.txt"), file("plain.txt"));
    assert_eq!(named("form-data; filename*=UTF-8''other.txt; name=\"doc\"; filename=\"plain.txt\""), file("plain.txt"));
    // Another character set, a broken escape, bytes that are not UTF-8: a file all the same,
    // and its name a label made of what was sent (it is never a path: `files::display_name`).
    assert_eq!(named("form-data; name=\"doc\"; filename*=iso-8859-1''%A3.txt"), file("%A3.txt"));
    assert_eq!(named("form-data; name=\"doc\"; filename*=UTF-8''100%zz.txt"), file("100%zz.txt"));
    assert_eq!(named("form-data; name=\"doc\"; filename*=UTF-8''%ff%fe.txt"), file("\u{fffd}\u{fffd}.txt"));
    assert_eq!(named("form-data; name=\"doc\"; filename*=no-quotes.txt"), file("no-quotes.txt"));
    // Under a field that takes no file it is refused as any file is, not kept as text.
    assert_eq!(named("form-data; name=\"note\"; filename*=UTF-8''x.txt"), Err(400));
    // And held to the file's own size: `pic` takes 500 bytes.
    assert_eq!(whole(&part("form-data; name=\"pic\"; filename*=UTF-8''x.gif", &[1u8; 501])), Err(413));
}

/// What is said twice is refused. A reader that takes the first of two and one that takes
/// the last read different forms out of the same bytes, and whatever stands in front of
/// the server (a proxy, a filter) may be the other kind: two `boundary` parameters, two
/// names of the field, two file names, two `Content-Disposition` lines.
#[test]
fn what_is_said_twice_is_refused() {
    let part = |head: &str| format!("--XX\r\n{head}\r\n\r\nvalue\r\n--XX--\r\n").into_bytes();
    for twice in [
        "Content-Disposition: form-data; name=\"a\"; name=\"b\"",
        "Content-Disposition: form-data; name=\"doc\"; filename=\"a.png\"; filename=\"b.php\"",
        "Content-Disposition: form-data; name=\"doc\"; filename*=UTF-8''a.png; filename*=UTF-8''b.php",
        "Content-Disposition: form-data; name=\"a\"\r\nContent-Disposition: form-data; name=\"b\"",
        "Content-Disposition: form-data; name=\"a\"\r\ncontent-disposition: form-data; name=\"a\"",
        "Content-Type: text/plain\r\nContent-Disposition: form-data; name=\"a\"\r\nContent-Type: text/html",
    ] {
        assert_eq!(whole(&part(twice)), Err(400), "{twice:?}");
    }
    // Once each, in any order and any case, is a part.
    assert!(whole(&part("content-type: text/plain\r\nCONTENT-DISPOSITION: form-data; filename=\"a.png\"; name=\"doc\"")).is_ok());
    for twice in [
        "multipart/form-data; boundary=XX; boundary=YY",
        "multipart/form-data; boundary=XX; charset=utf-8; BOUNDARY=\"XX\"",
        "multipart/form-data; boundary=\"XX\"; boundary=",
    ] {
        assert_eq!(boundary_of(twice), None, "{twice:?}");
    }
}

/// A part may have header lines and nothing after them: the next boundary line follows the
/// empty line at once (RFC 2046: the line end before a boundary belongs to the boundary,
/// and a part's content is optional). The reader took the boundary for the part's content
/// there, and with it everything up to the boundary after: two parts read as one field,
/// where another reader of the same bytes (a proxy, a filter) sees two.
#[test]
fn a_boundary_line_right_after_the_header_lines_is_a_boundary_line() {
    let dir = tmp("empty-part");
    let body = b"--XX\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n--XX\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"x.bin\"\r\n\r\nbytes\r\n--XX--\r\n";
    let read = Ok((vec![("a".to_string(), String::new())], vec![("doc".to_string(), "x.bin".to_string(), String::new(), b"bytes".to_vec())]));
    assert_eq!(whole(body), read);
    for size in [1, 2, 3, 4, 5, 6, 7, 50] {
        assert_eq!(in_pieces("XX", body, size, &dir), read, "in pieces of {size}");
    }
    // The last part too, closed at once.
    assert_eq!(whole(b"--XX\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n--XX--\r\n"), Ok((vec![("a".to_string(), String::new())], vec![])));
    // Content that only begins like the boundary is content, however it is cut.
    for value in ["-", "--", "--X", "--Xx", "-\r\n--", "--X\r\n--XY"] {
        let body = format!("{}--XX--\r\n", field("a", value)).into_bytes();
        let read = Ok((vec![("a".to_string(), value.to_string())], vec![]));
        assert_eq!(whole(&body), read, "{value:?}");
        for size in [1, 2, 3, 5] {
            assert_eq!(in_pieces("XX", &body, size, &dir), read, "{value:?} in pieces of {size}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn fields_of(body: &[u8]) -> Result<Vec<(String, String)>, u16> {
    whole(body).map(|(fields, _)| fields)
}

fn f(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// A body is cut at its boundary lines and nowhere else, and every other shape of a
/// boundary line is refused, not guessed at. Nothing here was changed by the review: it is
/// what the reader does, written down so that it stays so.
#[test]
fn a_body_is_cut_at_its_boundary_lines_and_nowhere_else() {
    let closed = |parts: &str| format!("{parts}--XX--\r\n").into_bytes();
    // Content that looks like the boundary and is not: a prefix of it, another case, the
    // boundary in the middle of a line, after a bare line feed, after a bare carriage return.
    let tricky = "a --XX in the middle\r\n--X\r\n--XY\r\nXX--\r\n -- XX\r\n--xx\r\n\n--XX\r\n\r--XX\r\n-";
    assert_eq!(fields_of(&closed(&field("a", tricky))), Ok(vec![f("a", tricky)]));
    // A line that begins with the boundary and goes on is a boundary line that is wrong.
    // A sender picks a boundary no line of its content begins with (RFC 2046); the reader
    // does not guess that this one is content. Content that begins with it, the same.
    assert_eq!(fields_of(&closed(&field("a", "one\r\n--XXmore"))), Err(400));
    assert_eq!(fields_of(&closed(&field("a", "--XX at the very start"))), Err(400));
    // Spaces after the boundary (the RFC lets a gateway add them; no browser sends them)
    // and a bare line feed after it: refused.
    assert_eq!(whole(b"--XX \r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n--XX--\r\n"), Err(400));
    assert_eq!(whole(b"--XX\nContent-Disposition: form-data; name=\"a\"\n\n1\n--XX--\n"), Err(400));
    assert_eq!(
        whole(b"--XX\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\n--XX--\r\n"),
        Err(400),
        "a bare line feed before the closing line is content, and the body has no end"
    );

    // The closing line: with or without a line end after it. What follows it is nobody's,
    // also when it looks like more parts; and a content line that is the closing line ends
    // the body there (the sender's boundary occurred in its content).
    assert_eq!(fields_of(format!("{}--XX--", field("a", "1")).as_bytes()), Ok(vec![f("a", "1")]));
    assert_eq!(fields_of(format!("{}--XX--\r\nafter\r\n{}--XX--\r\n", field("a", "1"), field("b", "2")).as_bytes()), Ok(vec![f("a", "1")]));
    assert_eq!(fields_of(&closed(&field("a", "one\r\n--XX--\r\ntwo"))), Ok(vec![f("a", "one")]));
    // What comes before the first boundary line is nobody's either, and a boundary begins a line.
    assert_eq!(fields_of(format!("before\r\n{}", String::from_utf8(closed(&field("a", "1"))).unwrap()).as_bytes()), Ok(vec![f("a", "1")]));
    assert_eq!(fields_of(format!("\r\n{}", String::from_utf8(closed(&field("a", "1"))).unwrap()).as_bytes()), Ok(vec![f("a", "1")]));
    // Not at the beginning of a line it is no boundary line: the first one here is the
    // closing line, and everything before it came before the first boundary.
    assert_eq!(fields_of(format!("before{}", String::from_utf8(closed(&field("a", "1"))).unwrap()).as_bytes()), Ok(vec![]));
    // Only a closing line is a form with nothing in it. Nothing at all, or a body that stops, is refused.
    assert_eq!(fields_of(b"--XX--\r\n"), Ok(vec![]));
    assert_eq!(fields_of(b""), Err(400));
    assert_eq!(fields_of(field("a", "1").as_bytes()), Err(400));
    assert_eq!(fields_of(b"--XX"), Err(400));
    assert_eq!(fields_of(b"--XX-"), Err(400));

    // A part that is itself multipart is a field's text. Nothing is unpacked, so nothing
    // nests: the file in it is not a file, and its name is nobody's.
    let inner = "--IN\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"evil.php\"\r\n\r\n<?php ?>\r\n--IN--";
    let nested = format!("--XX\r\nContent-Disposition: form-data; name=\"a\"\r\nContent-Type: multipart/mixed; boundary=IN\r\n\r\n{inner}\r\n--XX--\r\n");
    assert_eq!(whole(nested.as_bytes()), Ok((vec![f("a", inner)], vec![])));

    // Many header lines are fine as long as they fit in the head; empty values, the same
    // field twice and a field with no name are the form's business, in the order sent.
    let many: String = (0..700).map(|i| format!("X-{i}: y\r\n")).collect();
    assert_eq!(fields_of(format!("--XX\r\n{many}Content-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n--XX--\r\n").as_bytes()), Ok(vec![f("a", "1")]));
    assert_eq!(fields_of(&closed(&[field("a", ""), field("a", "2"), field("", "3")].concat())), Ok(vec![f("a", ""), f("a", "2"), f("", "3")]));
    // A quote and a backslash in a name, as browsers write them (%22) and as other clients do (\").
    assert_eq!(fields_of(&closed(&field("a%22b", "1"))), Ok(vec![f("a\"b", "1")]));
    assert_eq!(fields_of(&closed(&field("a\\\"; filename=\\\"x", "1"))), Ok(vec![f("a\"; filename=\"x", "1")]));
}

/// The boundary a content type names is one RFC 2046 allows, or there is none and the body
/// is not read as a form.
#[test]
fn the_boundary_parameter_is_the_rfcs_or_none() {
    let of = |v: &str| boundary_of(&format!("multipart/form-data; {v}"));
    let seventy = "b".repeat(70);
    for (param, boundary) in [
        ("boundary=XX", "XX"),
        ("boundary=\"XX\"", "XX"),
        ("boundary=\"a b\"", "a b"),
        ("BOUNDARY=XX", "XX"),
        ("charset=utf-8; boundary=XX", "XX"),
        ("boundary=XX; charset=utf-8", "XX"),
        ("boundary=----WebKitFormBoundary7MA4YWxkTrZu0gW", "----WebKitFormBoundary7MA4YWxkTrZu0gW"),
        ("boundary=\"'()+_,-./:=?\"", "'()+_,-./:=?"),
        (&format!("boundary={seventy}"), seventy.as_str()),
    ] {
        assert_eq!(of(param).as_deref(), Some(boundary), "{param:?}");
    }
    for none in [
        "boundary=",
        "boundary=\"\"",
        "boundary=\"a b \"",
        "boundary=\"XX",
        "boundary=XX\"",
        "boundary=a\"b",
        "boundary=a<b",
        "boundary=a\u{e9}b",
        "boundary=a\\b",
        "boundary=a*b",
        "boundary=a\tb",
        "boundary=\"a;b\"",
        "charset=utf-8",
        "",
    ] {
        assert_eq!(of(none), None, "{none:?}");
    }
    assert_eq!(of(&format!("boundary={}", "b".repeat(71))), None);
    for other in ["multipart/mixed; boundary=XX", "multipart/form-datax; boundary=XX", "text/plain; boundary=XX", "multipart/form-data"] {
        assert_eq!(boundary_of(other), None, "{other:?}");
    }
}
