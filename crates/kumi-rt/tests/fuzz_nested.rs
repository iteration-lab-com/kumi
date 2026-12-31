//! Fuzz target: the reader of nested input (`nested.rs`), and the tree a form's field names
//! are put together into (`Fields::tree` in `http.rs`).
//!
//! What must hold, for shapes made at random (objects in objects, lists of objects, every
//! rule a field can have):
//!
//! 1. A value within every bound is taken, and reads as exactly that value.
//! 2. A value with one bound broken is refused, and the refusal names the place of that bound.
//! 3. Nothing panics on any JSON, however it relates to the shape; and what is taken holds
//!    every rule of the shape: written out and read again, it is taken as the same value.
//! 4. Nothing panics on any form whose field names are made to look like paths, and what a
//!    form is read as holds every rule as well.
mod fuzzkit;

use fuzzkit::{below, mutate, one_in, pick};
use kumi_rt::http::{Fields, Req};
use kumi_rt::json;
use kumi_rt::nested::{self, Member, Shape, Val};
use kumi_rt::run::Rng;
use kumi_rt::test::Gen;

fn a_bound(rng: &mut Rng) -> Option<i64> {
    (!one_in(rng, 3)).then(|| below(rng, 9) as i64 - 3)
}

fn a_scalar(rng: &mut Rng) -> Shape {
    match below(rng, 6) {
        0 | 1 => {
            let (a, b) = (a_bound(rng), a_bound(rng));
            match (a, b) {
                (Some(a), Some(b)) => Shape::Int { min: Some(a.min(b)), max: Some(a.max(b)) },
                (min, max) => Shape::Int { min, max },
            }
        }
        2 | 3 => {
            let min = below(rng, 3) as i64;
            let one_of = if one_in(rng, 4) { vec!["red".to_string(), "green".to_string(), "blue".to_string()] } else { Vec::new() };
            // A list of words is the whole rule, as in a spec: no length beside it.
            if one_of.is_empty() {
                Shape::Text { min: (min > 0).then_some(min), max: Some(min + 1 + below(rng, 6) as i64), one_of, trim: one_in(rng, 2) }
            } else {
                Shape::Text { min: None, max: None, one_of, trim: false }
            }
        }
        4 => Shape::Bool,
        _ => pick(rng, &[&Shape::Date, &Shape::DateTime]).clone(),
    }
}

fn a_list(rng: &mut Rng, item: Shape) -> Shape {
    let min_items = below(rng, 3) as i64;
    Shape::List { item: Box::new(item), min_items, max_items: min_items + below(rng, 3) as i64 + (min_items == 0) as i64 }
}

/// An object `depth` objects deep at most.
fn an_object(rng: &mut Rng, depth: usize) -> Shape {
    let names = ["a", "b", "c", "d", "e"];
    let members = (0..1 + below(rng, 4))
        .map(|i| {
            let shape = match below(rng, 8) {
                0 | 1 if depth > 1 => an_object(rng, depth - 1),
                2 if depth > 1 => {
                    let item = an_object(rng, depth - 1);
                    a_list(rng, item)
                }
                3 => {
                    let item = a_scalar(rng);
                    a_list(rng, item)
                }
                _ => a_scalar(rng),
            };
            // A list is never optional, as in a spec (E030): not given, it is the empty list.
            let optional = one_in(rng, 3) && !matches!(shape, Shape::List { .. });
            Member::new(names[i], shape, optional)
        })
        .collect();
    Shape::Obj(members)
}

/// What a field of a spec may be: an object, or a list of objects.
fn a_shape(rng: &mut Rng) -> Shape {
    let object = an_object(rng, nested::MAX_DEPTH);
    if one_in(rng, 2) { a_list(rng, object) } else { object }
}

fn checked(text: &str, shape: &Shape) -> Result<Val, String> {
    nested::check(&json::parse(text).unwrap_or_else(|e| panic!("not JSON: {e}: {text}")), shape, "v", false)
}

#[test]
fn fuzz_a_value_within_its_bounds_is_taken_as_itself() {
    fuzzkit::run("fuzz_a_value_within_its_bounds_is_taken_as_itself", 20_000, |rng| {
        let shape = a_shape(rng);
        let mut g = Gen::new(rng.next(), below(rng, 40), &[1, 2, 3]);
        // The least value fits. A drawn one fits, or is one of the twelfth that is beyond a
        // bound: then it is refused, and the same way whether it is looked at as the
        // script's own value (`holds`) or as what a caller sent.
        let least = nested::least(&shape);
        fuzzkit::input(format!("{shape:?}\n{}", least.to_json()).as_bytes());
        assert_eq!(checked(&least.to_json(), &shape), Ok(least));
        for _ in 0..4 {
            let v = g.nested(&shape);
            let text = v.to_json();
            fuzzkit::input(format!("{shape:?}\n{text}").as_bytes());
            match nested::holds(&v, &shape, "v") {
                Ok(()) => assert_eq!(checked(&text, &shape), Ok(v)),
                Err(why) => {
                    assert!(why.starts_with('v') && why.contains(": must "), "{why}");
                    assert_eq!(checked(&text, &shape).err(), Some(why));
                }
            }
        }
    });
}

#[test]
fn fuzz_a_broken_bound_is_refused_at_its_place() {
    fuzzkit::run("fuzz_a_broken_bound_is_refused_at_its_place", 6_000, |rng| {
        let shape = a_shape(rng);
        assert!(nested::depth(&shape) <= nested::MAX_DEPTH);
        for (path, text) in nested::beyond(&shape) {
            fuzzkit::input(format!("{shape:?}\n{text}").as_bytes());
            let refused = checked(&text, &shape).err().unwrap_or_else(|| panic!("taken, and broken at v{path}"));
            assert!(refused.starts_with(&format!("v{path}: ")), "refused as `{refused}`, and broken at v{path}");
        }
    });
}

#[test]
fn fuzz_any_json_is_refused_or_holds_every_rule() {
    fuzzkit::run("fuzz_any_json_is_refused_or_holds_every_rule", 60_000, |rng| {
        let shape = a_shape(rng);
        // A value of this shape or of another, as it is or with bytes changed.
        let other = a_shape(rng);
        let mut g = Gen::new(rng.next(), below(rng, 40), &[1, 2, 3]);
        let mut bytes = g.nested(if one_in(rng, 3) { &other } else { &shape }).to_json().into_bytes();
        for _ in 0..below(rng, 3) {
            mutate(rng, &mut bytes);
        }
        fuzzkit::input(&bytes);
        let Ok(text) = String::from_utf8(bytes) else { return };
        let Ok(j) = json::parse(&text) else { return };
        if let Ok(v) = nested::check(&j, &shape, "v", false) {
            // What was taken is within the shape: it reads as itself, and no list in it is
            // longer than it may be.
            assert_eq!(checked(&v.to_json(), &shape), Ok(v), "{shape:?}");
        }
    });
}

/// A value as a form spells it: one pair per plain value, the place in the name.
fn spell(v: &Val, at: &str, out: &mut Vec<(String, String)>) {
    match v {
        Val::Null => {}
        Val::Obj(fields) => fields.iter().for_each(|(k, v)| spell(v, &format!("{at}.{k}"), out)),
        Val::List(items) if items.iter().all(|i| matches!(i, Val::Obj(_))) => items.iter().enumerate().for_each(|(i, v)| spell(v, &format!("{at}[{i}]"), out)),
        Val::List(items) => items.iter().for_each(|v| spell(v, at, out)),
        Val::Bool(b) => out.push((at.to_string(), if *b { "on" } else { "off" }.to_string())),
        Val::Text(s) => out.push((at.to_string(), s.clone())),
        other => out.push((at.to_string(), other.to_json().trim_matches('"').to_string())),
    }
}

fn form_req(pairs: &[(String, String)]) -> Req {
    let mut body = String::new();
    for (k, v) in pairs {
        if !body.is_empty() {
            body.push('&');
        }
        for (i, part) in [k, v].into_iter().enumerate() {
            if i == 1 {
                body.push('=');
            }
            for b in part.bytes() {
                if b.is_ascii_alphanumeric() { body.push(b as char) } else { body.push_str(&format!("%{b:02X}")) }
            }
        }
    }
    let mut req = Req::test("POST", "/x", "");
    req.headers = vec![("content-type".to_string(), "application/x-www-form-urlencoded".to_string())];
    req.body = body.into_bytes();
    req
}

#[test]
fn fuzz_a_form_spells_places_in_its_names_and_holds_every_rule() {
    fuzzkit::run("fuzz_a_form_spells_places_in_its_names_and_holds_every_rule", 30_000, |rng| {
        let shape = a_shape(rng);
        let mut g = Gen::new(rng.next(), below(rng, 40), &[1, 2, 3]);
        let v = g.nested(&shape);
        let mut pairs = Vec::new();
        spell(&v, "v", &mut pairs);
        // Now and then a name is changed into something that only looks like a place.
        for _ in 0..below(rng, 3) {
            if pairs.is_empty() {
                break;
            }
            let at = below(rng, pairs.len());
            let mut name = std::mem::take(&mut pairs[at].0).into_bytes();
            match below(rng, 4) {
                0 => mutate(rng, &mut name),
                1 => name.extend_from_slice(pick(rng, &[&b"[0]"[..], b".", b"[", b"]", b"[99999]", b"[123456]", b".x.y.z", b"..", b"[-1]"])),
                2 => name.truncate(below(rng, name.len() + 1)),
                _ => name = b"v".to_vec(),
            }
            pairs[at].0 = String::from_utf8_lossy(&name).into_owned();
        }
        fuzzkit::input(format!("{shape:?}\n{pairs:?}").as_bytes());
        let req = form_req(&pairs);
        let Ok(fields) = Fields::from_req(&req) else { return };
        if let Ok(Some(read)) = nested::read(&fields, "v", &shape) {
            assert_eq!(checked(&read.to_json(), &shape), Ok(read), "{shape:?}");
        }
    });
}

/// A value spelled in a form's names reads as the value it spells, where a form can say
/// it: no text that is empty (an empty field is one left out) and no list of plain values
/// that is empty.
#[test]
fn a_form_reads_as_the_value_it_spells() {
    let shape = Shape::List {
        item: Box::new(Shape::Obj(vec![
            Member::new("sku", Shape::Text { min: Some(1), max: Some(8), one_of: Vec::new(), trim: false }, false),
            Member::new("quantity", Shape::Int { min: Some(1), max: Some(9) }, false),
            Member::new("when", Shape::Date, true),
            Member::new("gift", Shape::Obj(vec![Member::new("wrapped", Shape::Bool, false), Member::new("tags", a_tags(), false)]), true),
        ])),
        min_items: 1,
        max_items: 3,
    };
    fn a_tags() -> Shape {
        Shape::List { item: Box::new(Shape::Text { min: Some(1), max: Some(4), one_of: Vec::new(), trim: false }), min_items: 1, max_items: 2 }
    }
    let json = r#"[{"sku":"P-1","quantity":2,"when":"2026-12-31","gift":{"wrapped":true,"tags":["a","b"]}},{"sku":"I 9","quantity":1}]"#;
    let v = checked(json, &shape).unwrap();
    let mut pairs = Vec::new();
    spell(&v, "v", &mut pairs);
    assert_eq!(pairs[0], ("v[0].sku".to_string(), "P-1".to_string()));
    let req = form_req(&pairs);
    assert_eq!(nested::read(&Fields::from_req(&req).unwrap(), "v", &shape), Ok(Some(v)));
}

/// What the property test draws for a nested input: mostly values within every bound, and
/// about one in twelve with one bound broken, which the rules must hold off.
#[test]
fn a_drawn_value_is_now_and_then_beyond_a_bound() {
    let shape = Shape::List {
        item: Box::new(Shape::Obj(vec![
            Member::new("sku", Shape::Text { min: Some(1), max: Some(8), one_of: Vec::new(), trim: true }, false),
            Member::new("quantity", Shape::Int { min: Some(1), max: Some(9) }, false),
            Member::new("kind", Shape::Text { min: None, max: None, one_of: vec!["a".into(), "b".into()], trim: false }, true),
        ])),
        min_items: 1,
        max_items: 3,
    };
    let (mut within, mut places) = (0, std::collections::BTreeSet::new());
    for seq in 0..1200 {
        let mut g = Gen::new(7, seq, &[1, 2, 3]);
        match nested::holds(&g.nested(&shape), &shape, "lines") {
            Ok(()) => within += 1,
            Err(why) => {
                // The place without its number, and the rule.
                places.insert(why.replace(|c: char| c.is_ascii_digit(), ""));
            }
        }
    }
    assert!((1000..1180).contains(&within), "{within} of 1200 within their bounds");
    for broken in [
        "lines: must have at most  items",
        "lines[].quantity: must be at least ",
        "lines[].quantity: must be at most ",
        "lines[].sku: must be at most  characters",
        "lines[].kind: must be one of a, b",
    ] {
        assert!(places.contains(broken), "never drawn: {broken}; drawn: {places:?}");
    }
}
