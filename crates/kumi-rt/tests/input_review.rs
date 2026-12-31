//! A script's input as it is read from a request (fourth review, 2026-12-05): one field has
//! one value, from one place. Where two readers of the same request could come to two
//! values (the first of two or the last, the query string or the body), the request is
//! refused instead of being read one way.
//!
//!   cargo test -p kumi-rt --test input_review
use kumi_rt::http::{Fields, Req};

fn json(path: &str, body: &str) -> Req {
    Req::test("POST", path, body)
}

fn form(path: &str, body: &str) -> Req {
    let mut r = Req::test("POST", path, body);
    r.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
    r
}

/// A JSON object that names a key twice has two readings: this reader took the first, and
/// most others (a browser's, Python's, Go's) take the last. Whatever checked or signed the
/// body before it came here may be one of those. It is refused, at any depth.
#[test]
fn a_json_body_that_names_a_key_twice_is_refused() {
    for body in [r#"{"role":"user","role":"admin"}"#, r#"{"n":1,"n":1}"#, r#"{"a":{"b":1,"b":2}}"#, r#"{"a":[{"b":1},{"c":1,"c":2}]}"#, r#"{"a":1,"a":2}"#] {
        let said = Fields::from_req(&json("/x", body)).err().unwrap_or_else(|| panic!("{body} was read"));
        assert!(said.contains("twice"), "{body}: {said}");
        assert!(Fields::from_json(body).is_err(), "{body} as a payload");
    }
    // The same key in two objects is two keys.
    let req = json("/x", r#"{"a":{"n":1},"b":{"n":2},"n":3,"list":[{"n":1},{"n":2}]}"#);
    let f = Fields::from_req(&req).unwrap();
    assert_eq!(f.int("n"), Ok(Some(3)));
    // A large object is checked in the time it takes to read it, not in the square of it.
    let many: String = (0..200_000).map(|i| format!("\"k{i}\":{i},")).collect();
    let started = std::time::Instant::now();
    assert!(Fields::from_req(&json("/x", &format!("{{{many}\"last\":1}}"))).is_ok());
    assert!(Fields::from_req(&json("/x", &format!("{{{many}\"k7\":1}}"))).is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
}

/// A field given in the query string and in the body, or twice in either, has two readings
/// too: this reader took the query string's, and the first of two. It is an invalid field
/// now. A path parameter still decides alone, and a list is what is given several times.
#[test]
fn a_field_given_in_two_places_or_twice_is_invalid() {
    let invalid = Err("n".to_string());
    // Twice in the query string, twice in a form, in the query string and in the body.
    assert_eq!(Fields::from_req(&json("/x?n=1&n=2", "")).unwrap().int("n"), invalid);
    assert_eq!(Fields::from_req(&form("/x", "n=1&n=2")).unwrap().int("n"), invalid);
    assert_eq!(Fields::from_req(&form("/x?n=1", "n=2")).unwrap().int("n"), invalid);
    assert_eq!(Fields::from_req(&json("/x?n=1", r#"{"n":2}"#)).unwrap().int("n"), invalid);
    // The same for every kind of single value, also when both say the same.
    let both_req = json("/x?n=1&t=a&b=true&d=2026-12-31", r#"{"n":1,"t":"a","b":true,"d":"2026-12-31"}"#);
    let both = Fields::from_req(&both_req).unwrap();
    assert_eq!(both.int("n"), invalid);
    assert_eq!(both.text("t"), Err("t".to_string()));
    assert_eq!(both.bool("b"), Err("b".to_string()));
    assert!(both.date("d").is_err());
    // Once, anywhere, is a value; other fields beside it change nothing; null in the body is no value.
    assert_eq!(Fields::from_req(&json("/x?n=1&m=2", r#"{"o":3}"#)).unwrap().int("n"), Ok(Some(1)));
    assert_eq!(Fields::from_req(&json("/x?m=2", r#"{"n":3}"#)).unwrap().int("n"), Ok(Some(3)));
    assert_eq!(Fields::from_req(&json("/x?n=1", r#"{"n":null}"#)).unwrap().int("n"), Ok(Some(1)));
    // A path parameter decides, whatever else names the field.
    let mut with_path = json("/x/7?n=1", r#"{"n":2}"#);
    with_path.params = vec![("n", "7".to_string())];
    assert_eq!(Fields::from_req(&with_path).unwrap().int("n"), Ok(Some(7)));
    // A list: given several times in a form or the query string, or as an array; not both.
    assert_eq!(Fields::from_req(&form("/x?ids=1", "ids=2&ids=3")).unwrap().ints("ids"), Ok(vec![1, 2, 3]));
    assert_eq!(Fields::from_req(&json("/x", r#"{"ids":[4,5]}"#)).unwrap().ints("ids"), Ok(vec![4, 5]));
    assert_eq!(Fields::from_req(&json("/x?ids=1", r#"{"ids":[4,5]}"#)).unwrap().ints("ids"), Err("ids".to_string()));
    assert_eq!(Fields::from_req(&json("/x?tags=a", r#"{"tags":["b"]}"#)).unwrap().texts("tags"), Err("tags".to_string()));
}

/// The name of a content type is not case-sensitive: `Application/JSON` is JSON. Read as a
/// form, such a body was one field with the whole body for its name, and every input was missing.
#[test]
fn a_json_body_is_json_however_its_type_is_written() {
    for ctype in ["application/json", "Application/JSON", "APPLICATION/JSON; charset=utf-8", "application/json;charset=UTF-8"] {
        let mut r = json("/x", r#"{"n":5}"#);
        r.headers = vec![("content-type".into(), ctype.into())];
        assert_eq!(Fields::from_req(&r).unwrap().int("n"), Ok(Some(5)), "{ctype}");
    }
    let mut r = json("/x", "n=5");
    r.headers = vec![("content-type".into(), "application/x-www-form-urlencoded".into())];
    assert_eq!(Fields::from_req(&r).unwrap().int("n"), Ok(Some(5)));
}
