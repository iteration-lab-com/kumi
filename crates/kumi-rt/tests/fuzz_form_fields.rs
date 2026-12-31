//! Fuzz target: a `multipart/form-data` body read by an app that takes no file
//! (`multipart::fields_of`), held to the reader an app with file fields has (`parse`).
//!
//! The two share the reader of the form and differ in where a file's bytes go, so that an
//! app without files links none of what keeping one needs. What must hold: for any bytes,
//! `fields_of` gives the fields, or refuses with the status and the words, that `parse`
//! does when it is told of no file field. A file is never taken; the empty file part a
//! browser posts for a file field nobody filled in is let through by both.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick};
use kumi_rt::multipart::{Limits, Refused, fields_of, parse};
use kumi_rt::run::Rng;

const BOUNDARY: &str = "----fuzz7MA4YWxkTrZu0gW";

type Read = Result<Vec<(String, String)>, Refused>;

fn both(body: &[u8]) -> (Read, Read) {
    let form = parse(BOUNDARY, body, Limits { fields: body.len(), files: Vec::new() }, &std::env::temp_dir());
    if let Ok(form) = &form {
        assert!(form.files.is_empty(), "a file was taken");
    }
    (fields_of(BOUNDARY, body), form.map(|f| f.fields))
}

fn a_body(rng: &mut Rng) -> Vec<u8> {
    let mut body = Vec::new();
    for _ in 0..below(rng, 6) {
        body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        let name = pick(rng, &["title", "note", "a b", "doc", ""]);
        match below(rng, 4) {
            // A file, a file field nobody filled in, and one named but empty.
            0 if one_in(rng, 4) => {
                body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"a.txt\"\r\n\r\nbytes\r\n").as_bytes())
            }
            0 => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"\"\r\nContent-Type: application/octet-stream\r\n\r\n\r\n").as_bytes(),
            ),
            1 if one_in(rng, 4) => {
                body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"empty\"\r\n\r\n\r\n").as_bytes())
            }
            _ => {
                body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
                body.extend_from_slice(String::from_utf8_lossy(&noise(rng, 80)).as_bytes());
                body.extend_from_slice(b"\r\n");
            }
        }
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    body
}

#[test]
fn fuzz_a_form_without_files_is_read_as_the_reader_with_files_reads_it() {
    let (taken, refused) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    fuzzkit::run("form fields", 6000, |rng| {
        let mut body = if one_in(rng, 8) { noise(rng, 400) } else { a_body(rng) };
        for _ in 0..below(rng, 3) {
            mutate(rng, &mut body);
        }
        fuzzkit::input(&body);
        let (fields, form) = both(&body);
        assert_eq!(fields, form);
        let count = if fields.is_ok() { &taken } else { &refused };
        count.set(count.get() + 1);
    });
    let (taken, refused) = (taken.get(), refused.get());
    assert!(taken > 500 && refused > 500, "both ends were met: {taken} taken, {refused} refused");
}

#[test]
fn a_file_is_refused_by_name_and_an_empty_file_field_is_not() {
    let part = |rest: &str| {
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"t\"\r\n\r\nhi\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"doc\"; {rest}\r\n--{BOUNDARY}--\r\n"
        )
    };
    let (fields, form) = both(part("filename=\"\"\r\n\r\n").as_bytes());
    assert_eq!(fields, Ok(vec![("t".to_string(), "hi".to_string())]));
    assert_eq!(fields, form);
    for rest in ["filename=\"a.txt\"\r\n\r\nbytes", "filename=\"a.txt\"\r\n\r\n", "filename=\"\"\r\n\r\nbytes"] {
        let (fields, form) = both(part(rest).as_bytes());
        assert_eq!(fields, form);
        assert!(fields.is_err_and(|r| r.0 == 400 && r.1.contains("a file under `doc`")), "{rest}");
    }
}
