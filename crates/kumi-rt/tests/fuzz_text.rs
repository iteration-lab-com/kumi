//! Fuzz target: readers that look for a word in text a stranger sent.
//!
//! The text is valid UTF-8, and its sender decides where its characters begin and end: a
//! reader that cuts it by a number of bytes panics when the cut lies inside a character. So
//! the inputs here are nearly right: the words the readers look for, with a character of
//! several bytes put in at any place.
//!
//! What must hold for every input:
//!
//! 1. **The reader comes back**, without a panic: the credential in a header
//!    (`apikey::extract`), a cookie (`Req::cookie`), a page (`html::Html::parse` and a
//!    selector), the type of an upload (`files::label`).
//! 2. **What it found is what was sent**: a key and a cookie are a stretch of their header, a
//!    file called a picture in SVG begins with ASCII that says so.
mod fuzzkit;

use fuzzkit::{below, input, mutate, one_in, pick};
use kumi_rt::html::Html;
use kumi_rt::http::Req;
use kumi_rt::run::Rng;
use kumi_rt::{apikey, files};

/// Characters of two, three and four bytes, some of them spaces to `char::is_whitespace`.
const WIDE: &[&str] = &["\u{e9}", "\u{a0}", "\u{2003}", "\u{20ac}", "\u{feff}", "\u{1f600}", "\u{130}"];

/// A few of `words` in a row, with wide characters put in or put in the place of a byte.
fn text(rng: &mut Rng, words: &[&str]) -> String {
    let mut out = String::new();
    for _ in 0..1 + below(rng, 6) {
        out.push_str(pick(rng, words));
    }
    for _ in 0..below(rng, 4) {
        let at = below(rng, out.len() + 1);
        if out.is_char_boundary(at) {
            let end = if one_in(rng, 2) && out.is_char_boundary(at + 1) { at + 1 } else { at };
            out.replace_range(at..end, pick(rng, WIDE));
        }
    }
    if one_in(rng, 4) {
        let mut bytes = out.into_bytes();
        mutate(rng, &mut bytes);
        out = String::from_utf8_lossy(&bytes).into_owned();
    }
    input(out.as_bytes());
    out
}

fn with(name: &str, value: &str) -> Req {
    let mut req = Req::test("GET", "/", "");
    req.headers = vec![(name.into(), value.into())];
    req
}

#[test]
fn fuzz_a_credential_is_a_stretch_of_its_header() {
    fuzzkit::run("credential in a header", 40_000, |rng| {
        let value = text(rng, &["Bearer", "bearer ", "BEARER\t", "Bearer ", "Basic ", " ", "ek_0123456789abcdef0123456789abcdef", "a.b.c", "0123456789"]);
        if let Some(Ok(key)) = apikey::extract(&with("authorization", &value)) {
            assert!(!key.is_empty() && value.contains(key), "{value:?} -> {key:?}");
        }
    });
}

#[test]
fn fuzz_a_cookie_has_the_name_that_was_asked_for() {
    fuzzkit::run("cookie by its name", 40_000, |rng| {
        let value = text(rng, &["__Host-kumi_session", "kumi_session", "=", "=", "; ", ";", "a", " ", "\t", "\""]);
        let named = |pair: &str| {
            pair.trim_matches([' ', '\t']).strip_prefix("__Host-kumi_session").is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with('='))
        };
        if let Some(found) = with("cookie", &value).cookie("__Host-kumi_session") {
            assert!(value.contains(found), "{value:?} -> {found:?}");
            assert!(value.split(';').any(named), "{value:?} holds no such cookie, and {found:?} was read");
        }
    });
}

#[test]
fn fuzz_a_page_is_read_wherever_its_characters_lie() {
    fuzzkit::run("page of html", 20_000, |rng| {
        let page = text(
            rng,
            &[
                "<script>",
                "</script>",
                "</scrip",
                "<style>",
                "</style",
                "<title>",
                "</TITLE>",
                "<textarea>",
                "</textarea >",
                "<p class=\"a",
                "\" id='",
                "'>",
                "<!--",
                "-->",
                "<!doctype html>",
                "</",
                "<",
                ">",
                "/>",
                "&",
                "&amp;",
                "&#x41;",
                "&#",
                ";",
                "x",
            ],
        );
        let doc = Html::parse(&page);
        let _ = (doc.title(), doc.text());
        for node in doc.select("*") {
            let _ = (node.text(), node.attrs().len());
        }
    });
}

#[test]
fn fuzz_an_upload_is_svg_only_when_it_says_so() {
    fuzzkit::run("type of a text upload", 40_000, |rng| {
        let body = text(rng, &["<svg", "<SVG", "<svg>", "<!doctype", "<!DOCTYPE svg", ">", "<?xml ?>", "<!--", "-->", " ", "\n", "\u{feff}", "x"]);
        if files::label("image/svg+xml", body.as_bytes()) == "image/svg+xml" {
            assert!(body.to_ascii_lowercase().contains("<svg"), "{body:?}");
        }
    });
}
