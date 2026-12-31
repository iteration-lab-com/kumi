//! Nested input: an object with named, typed fields, and a list of such objects, inside
//! one another to a small fixed depth (`[types.<Name>]` in a spec).
//!
//! One reader for every script and for both engines. A script's types are written out as a
//! `Shape`; `read` holds what a caller sent to it, rule by rule, and gives back a `Val`
//! that generated code turns into the script's own structs. An error names the place:
//! `lines[2].quantity: must be at least 1`.
//!
//! What arrives is JSON, or a form whose field names spell the same paths
//! (`lines[2].quantity=3`, `address.zip=8000`); either way the path in an error and the
//! name in the form are the same text.

use crate::http::Fields;
use crate::json::Json;
use crate::time::{Date, DateTime};

/// How deep objects may lie inside one another: an object in an object in an object.
pub const MAX_DEPTH: usize = 3;

/// What a value may be.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Int { min: Option<i64>, max: Option<i64> },
    Float { min: Option<f64>, max: Option<f64> },
    Text { min: Option<i64>, max: Option<i64>, one_of: Vec<String>, trim: bool },
    Bool,
    Date,
    DateTime,
    Uuid,
    Json,
    Obj(Vec<Member>),
    List { item: Box<Shape>, min_items: i64, max_items: i64 },
}

/// One field of an object. A list is never optional (a spec cannot say so, E030): one that
/// is not given is the empty list, and is held to its `min_items`.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub name: String,
    pub shape: Shape,
    pub optional: bool,
}

impl Member {
    pub fn new(name: &str, shape: Shape, optional: bool) -> Member {
        Member { name: name.to_string(), shape, optional }
    }
}

/// A value that was held to its `Shape`.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    /// An optional field that was not given.
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
    Date(Date),
    DateTime(DateTime),
    Uuid(String),
    Json(String),
    List(Vec<Val>),
    Obj(Vec<(String, Val)>),
}

static NULL: Val = Val::Null;

/// What generated code reads a `Val` with. A value that was read against the shape the
/// code was generated from always has what is asked for; anything else is a default, never
/// a panic.
impl Val {
    /// The field `name` of an object; `Null` when it is not there.
    pub fn get(&self, name: &str) -> &Val {
        match self {
            Val::Obj(fields) => fields.iter().find(|(k, _)| k == name).map_or(&NULL, |(_, v)| v),
            _ => &NULL,
        }
    }
    /// `None` for a field that was not given.
    pub fn opt(&self) -> Option<&Val> {
        (!matches!(self, Val::Null)).then_some(self)
    }
    pub fn int(&self) -> i64 {
        if let Val::Int(n) = self { *n } else { 0 }
    }
    pub fn float(&self) -> f64 {
        if let Val::Float(f) = self { *f } else { 0.0 }
    }
    pub fn text(&self) -> String {
        if let Val::Text(s) = self { s.clone() } else { String::new() }
    }
    pub fn uuid(&self) -> String {
        if let Val::Uuid(s) = self { s.clone() } else { String::new() }
    }
    pub fn json(&self) -> String {
        if let Val::Json(s) = self { s.clone() } else { "null".to_string() }
    }
    pub fn bool(&self) -> bool {
        matches!(self, Val::Bool(true))
    }
    pub fn date(&self) -> Date {
        if let Val::Date(d) = self { *d } else { Date::from_ms(0) }
    }
    pub fn datetime(&self) -> DateTime {
        if let Val::DateTime(t) = self { *t } else { DateTime::from_ms(0) }
    }
    pub fn items(&self) -> &[Val] {
        if let Val::List(items) = self { items } else { &[] }
    }
    /// A text that trimming left shorter than `min` characters, filled up again: what a
    /// generator hands out must fit the rule it was drawn for.
    pub fn or_text(self, min: i64) -> Val {
        match self {
            Val::Text(s) if (s.chars().count() as i64) < min => Val::Text(format!("{s}{}", "a".repeat((min - s.chars().count() as i64) as usize))),
            other => other,
        }
    }
    /// As JSON, the way a caller would send it.
    pub fn json_into(&self, out: &mut String) {
        match self {
            Val::Null => out.push_str("null"),
            Val::Int(n) => crate::json::int_into(out, *n),
            Val::Float(f) => crate::json::float_into(out, *f),
            Val::Text(s) | Val::Uuid(s) => crate::json::str_into(out, s),
            Val::Json(s) => crate::json::raw_into(out, s),
            Val::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Val::Date(d) => crate::time::json_into(out, d),
            Val::DateTime(t) => crate::time::json_into(out, t),
            Val::List(items) => {
                out.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.json_into(out);
                }
                out.push(']');
            }
            Val::Obj(fields) => {
                out.push('{');
                let mut first = true;
                for (k, v) in fields.iter().filter(|(_, v)| !matches!(v, Val::Null)) {
                    if !std::mem::take(&mut first) {
                        out.push(',');
                    }
                    crate::json::str_into(out, k);
                    out.push(':');
                    v.json_into(out);
                }
                out.push('}');
            }
        }
    }
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.json_into(&mut out);
        out
    }
}

/// The nested value a caller sent under `name`, held to `shape`. `Ok(None)` when nothing
/// was sent under that name. `Err` is the whole message: the path of the value that broke
/// a rule, and the rule.
pub fn read(f: &Fields<'_>, name: &str, shape: &Shape) -> Result<Option<Val>, String> {
    let v = match f.tree(name) {
        Err(()) => Err(format!("{name}: is given twice, or as a value and as its parts")),
        Ok(None) => Ok(None),
        Ok(Some((json, form))) => check(&json, shape, name, form).map(Some),
    };
    f.note_nested(name, &v);
    v
}

/// Hold `j` to `shape`. `path` is where it lies in the input; `form` is true when it came
/// from a form, where every value is text.
pub fn check(j: &Json, shape: &Shape, path: &str, form: bool) -> Result<Val, String> {
    let bad = |what: &str| Err(format!("{path}: {what}"));
    match shape {
        Shape::Int { min, max } => {
            let n = match j {
                Json::Int(n) => *n,
                Json::Str(s) if form => match s.trim().parse::<i64>() {
                    Ok(n) => n,
                    Err(_) => return bad("must be a whole number"),
                },
                _ => return bad("must be a whole number"),
            };
            if let Some(lo) = min.filter(|lo| n < *lo) {
                return bad(&format!("must be at least {lo}"));
            }
            if let Some(hi) = max.filter(|hi| n > *hi) {
                return bad(&format!("must be at most {hi}"));
            }
            Ok(Val::Int(n))
        }
        Shape::Float { min, max } => {
            let f = match j {
                Json::Float(f) if f.is_finite() => *f,
                Json::Int(n) => *n as f64,
                Json::Str(s) if form => match s.trim().parse::<f64>().ok().filter(|f| f.is_finite()) {
                    Some(f) => f,
                    None => return bad("must be a number"),
                },
                _ => return bad("must be a number"),
            };
            if let Some(lo) = min.filter(|lo| f < *lo) {
                return bad(&format!("must be at least {lo}"));
            }
            if let Some(hi) = max.filter(|hi| f > *hi) {
                return bad(&format!("must be at most {hi}"));
            }
            Ok(Val::Float(f))
        }
        Shape::Text { min, max, one_of, trim } => {
            let Json::Str(s) = j else { return bad("must be text") };
            if !crate::http::clean_text(s) {
                return bad("must be text");
            }
            let s = if *trim { s.trim() } else { s.as_str() };
            let len = s.chars().count() as i64;
            if let Some(lo) = min.filter(|lo| len < *lo) {
                return bad(&if lo == 1 { "must not be empty".to_string() } else { format!("must be at least {lo} characters") });
            }
            if let Some(hi) = max.filter(|hi| len > *hi) {
                return bad(&format!("must be at most {hi} characters"));
            }
            if !one_of.is_empty() && !one_of.iter().any(|o| o == s) {
                return bad(&format!("must be one of {}", one_of.join(", ")));
            }
            Ok(Val::Text(s.to_string()))
        }
        Shape::Bool => match j {
            Json::Bool(b) => Ok(Val::Bool(*b)),
            Json::Str(s) if form && matches!(s.as_str(), "true" | "on" | "1") => Ok(Val::Bool(true)),
            Json::Str(s) if form && matches!(s.as_str(), "false" | "off" | "0" | "") => Ok(Val::Bool(false)),
            _ => bad("must be true or false"),
        },
        Shape::Date => match j {
            Json::Str(s) => Date::parse(s.trim()).map(Val::Date).map_or_else(|| bad("must be a date like 2026-12-31"), Ok),
            _ => bad("must be a date like 2026-12-31"),
        },
        Shape::DateTime => match j {
            Json::Str(s) => DateTime::parse(s.trim()).map(Val::DateTime).map_or_else(|| bad("must be a time like 2026-12-31T09:30:00Z"), Ok),
            _ => bad("must be a time like 2026-12-31T09:30:00Z"),
        },
        Shape::Uuid => match j {
            Json::Str(s) => crate::fmt::parse_uuid(s.trim()).map(Val::Uuid).map_or_else(|| bad("must be a UUID like 550e8400-e29b-41d4-a716-446655440000"), Ok),
            _ => bad("must be a UUID like 550e8400-e29b-41d4-a716-446655440000"),
        },
        Shape::Json => {
            if form {
                match j {
                    Json::Str(s) => crate::json::parse(s.trim()).map(|v| Val::Json(v.to_text())).map_err(|_| format!("{path}: must be valid JSON")),
                    _ => bad("must be valid JSON"),
                }
            } else {
                Ok(Val::Json(j.to_text()))
            }
        }
        Shape::Obj(members) => {
            let Json::Obj(_) = j else { return bad("must be an object") };
            let mut out = Vec::with_capacity(members.len());
            for m in members {
                let at = format!("{path}.{}", m.name);
                // Not given: no key, `null`, or in a form a field left empty.
                let given = j.get(&m.name).filter(|v| !matches!(v, Json::Null)).filter(|v| !(form && matches!(v, Json::Str(s) if s.trim().is_empty())));
                let v = match (given, &m.shape) {
                    (Some(v), shape) => check(v, shape, &at, form)?,
                    // A list that is not given is an empty list, and is held to `min_items`.
                    (None, shape @ Shape::List { .. }) => check(&Json::Arr(Vec::new()), shape, &at, form)?,
                    (None, _) if m.optional => Val::Null,
                    // A flag that is not given is not set, as a checkbox left empty sends nothing.
                    (None, Shape::Bool) => Val::Bool(false),
                    (None, _) => return Err(format!("{at}: is required")),
                };
                out.push((m.name.clone(), v));
            }
            Ok(Val::Obj(out))
        }
        Shape::List { item, min_items, max_items } => {
            // In a form a list of plain values is one name given once per item, and given
            // once it is a list of one.
            let one;
            let items = match j {
                Json::Arr(items) => items,
                Json::Str(s) if form && !matches!(**item, Shape::Obj(_) | Shape::List { .. }) => {
                    one = if s.trim().is_empty() { Vec::new() } else { vec![j.clone()] };
                    &one
                }
                _ => return bad("must be a list"),
            };
            let n = items.len() as i64;
            if n < *min_items {
                return bad(&if *min_items == 1 { "must have at least one item".to_string() } else { format!("must have at least {min_items} items") });
            }
            if n > *max_items {
                return bad(&format!("must have at most {max_items} items"));
            }
            items.iter().enumerate().map(|(i, v)| check(v, item, &format!("{path}[{i}]"), form)).collect::<Result<Vec<_>, _>>().map(Val::List)
        }
    }
}

/// Does `v` hold every rule of `shape`? For a value that did not come through `read`: one
/// a job, a test or other code made as the script's own structs. The answer is `check`'s,
/// word for word: the value is looked at as the JSON it would travel as.
pub fn holds(v: &Val, shape: &Shape, path: &str) -> Result<(), String> {
    fn tree(v: &Val) -> Json {
        match v {
            Val::Null => Json::Null,
            Val::Int(n) => Json::Int(*n),
            Val::Float(f) => Json::Float(*f),
            Val::Text(s) | Val::Uuid(s) => Json::Str(s.clone()),
            Val::Json(s) => crate::json::parse(s).unwrap_or(Json::Null),
            Val::Bool(b) => Json::Bool(*b),
            Val::Date(d) => Json::Str(d.to_string()),
            Val::DateTime(t) => Json::Str(t.to_string()),
            Val::List(items) => Json::Arr(items.iter().map(tree).collect()),
            Val::Obj(fields) => Json::Obj(fields.iter().map(|(k, v)| (k.clone(), tree(v))).collect()),
        }
    }
    check(&tree(v), shape, path, false).map(|_| ())
}

/// The smallest value that fits `shape`: every number at its lower bound, every text as
/// short as it may be, every list with as few items as it may have, nothing optional given.
pub fn least(shape: &Shape) -> Val {
    match shape {
        Shape::Int { min, max } => Val::Int(min.unwrap_or_else(|| max.map_or(0, |hi| hi.min(0)))),
        Shape::Float { min, max } => Val::Float(min.unwrap_or_else(|| max.map_or(0.0, |hi| hi.min(0.0)))),
        Shape::Text { min, one_of, .. } => match one_of.first() {
            Some(first) => Val::Text(first.clone()),
            None => Val::Text("a".repeat(min.unwrap_or(0).max(0) as usize)),
        },
        Shape::Bool => Val::Bool(false),
        Shape::Date => Val::Date(Date::from_ms(0)),
        Shape::DateTime => Val::DateTime(DateTime::from_ms(0)),
        Shape::Uuid => Val::Uuid("550e8400-e29b-41d4-a716-446655440000".to_string()),
        Shape::Json => Val::Json("{}".to_string()),
        Shape::Obj(members) => Val::Obj(members.iter().map(|m| (m.name.clone(), if m.optional { Val::Null } else { least(&m.shape) })).collect()),
        Shape::List { item, min_items, .. } => Val::List((0..*min_items.max(&0)).map(|_| least(item)).collect()),
    }
}

/// For every bound of `shape`, a value that breaks that bound and no other, with the path
/// its refusal must name (relative to the value: empty for the value itself, `[0].quantity`
/// below it) and the JSON to send. `shape` is as it is declared; the values are JSON
/// because some of them (a number where text belongs) are no `Val`.
pub fn beyond(shape: &Shape) -> Vec<(String, String)> {
    let mut out = Vec::new();
    break_at(shape, shape, &mut Vec::new(), &mut out);
    out
}

#[derive(Clone)]
enum Step {
    Field(String),
    Item,
}

/// `whole` with the value at `steps` replaced by `json` (already JSON text), as JSON.
fn with(whole: &Shape, steps: &[Step], json: &str) -> String {
    match (steps.split_first(), whole) {
        (None, _) => json.to_string(),
        (Some((Step::Field(name), rest)), Shape::Obj(members)) => {
            let mut out = String::from("{");
            for m in members.iter().filter(|m| !m.optional || m.name == *name) {
                if out.len() > 1 {
                    out.push(',');
                }
                crate::json::str_into(&mut out, &m.name);
                out.push(':');
                if m.name == *name { out.push_str(&with(&m.shape, rest, json)) } else { least(&m.shape).json_into(&mut out) }
            }
            out.push('}');
            out
        }
        (Some((Step::Item, rest)), Shape::List { item, min_items, .. }) => {
            let n = (*min_items).max(1);
            let mut out = String::from("[");
            out.push_str(&with(item, rest, json));
            for _ in 1..n {
                out.push(',');
                least(item).json_into(&mut out);
            }
            out.push(']');
            out
        }
        _ => json.to_string(),
    }
}

fn path_of(steps: &[Step]) -> String {
    steps.iter().map(|s| if let Step::Field(n) = s { format!(".{n}") } else { "[0]".to_string() }).collect()
}

fn break_at(whole: &Shape, here: &Shape, steps: &mut Vec<Step>, out: &mut Vec<(String, String)>) {
    fn add(whole: &Shape, out: &mut Vec<(String, String)>, steps: &[Step], json: String) {
        out.push((path_of(steps), with(whole, steps, &json)));
    }
    match here {
        Shape::Int { min, max } => {
            if let Some(lo) = min.filter(|lo| *lo > i64::MIN) {
                add(whole, out, steps, (lo - 1).to_string());
            }
            if let Some(hi) = max.filter(|hi| *hi < i64::MAX) {
                add(whole, out, steps, (hi + 1).to_string());
            }
            add(whole, out, steps, "\"one\"".to_string());
        }
        Shape::Float { min, max } => {
            if let Some(lo) = min.filter(|lo| lo.is_finite()) {
                add(whole, out, steps, format!("{:?}", lo - 1.0));
            }
            if let Some(hi) = max.filter(|hi| hi.is_finite()) {
                add(whole, out, steps, format!("{:?}", hi + 1.0));
            }
            add(whole, out, steps, "\"one\"".to_string());
        }
        Shape::Text { min, max, one_of, .. } => {
            let quoted = |s: &str| {
                let mut q = String::new();
                crate::json::str_into(&mut q, s);
                q
            };
            if let Some(lo) = min.filter(|lo| *lo > 0) {
                add(whole, out, steps, quoted(&"a".repeat(lo as usize - 1)));
            }
            if let Some(hi) = max.filter(|hi| *hi < 100_000) {
                add(whole, out, steps, quoted(&"a".repeat(hi as usize + 1)));
            }
            if !one_of.is_empty() {
                add(whole, out, steps, quoted(&format!("{} and not one of them", one_of[0])));
            }
            add(whole, out, steps, "7".to_string());
        }
        Shape::Bool => add(whole, out, steps, "\"yes\"".to_string()),
        Shape::Date | Shape::DateTime => add(whole, out, steps, "\"tomorrow\"".to_string()),
        Shape::Uuid => add(whole, out, steps, "\"not-a-uuid\"".to_string()),
        Shape::Json => {}
        Shape::Obj(members) => {
            add(whole, out, steps, "[]".to_string());
            for m in members {
                steps.push(Step::Field(m.name.clone()));
                // A required field left out: the refusal names the field.
                if !m.optional && !matches!(m.shape, Shape::Bool | Shape::List { .. }) {
                    add(whole, out, steps, "null".to_string());
                }
                break_at(whole, &m.shape, steps, out);
                steps.pop();
            }
        }
        Shape::List { item, min_items, max_items } => {
            let list = |n: i64| {
                let mut s = String::from("[");
                for i in 0..n {
                    if i > 0 {
                        s.push(',');
                    }
                    least(item).json_into(&mut s);
                }
                s.push(']');
                s
            };
            if *min_items > 0 {
                add(whole, out, steps, list(min_items - 1));
            }
            if *max_items < 10_000 {
                add(whole, out, steps, list(max_items + 1));
            }
            add(whole, out, steps, "{}".to_string());
            steps.push(Step::Item);
            break_at(whole, item, steps, out);
            steps.pop();
        }
    }
}

/// How deep objects lie inside one another in `shape`: 1 for an object of plain fields.
pub fn depth(shape: &Shape) -> usize {
    match shape {
        Shape::Obj(members) => 1 + members.iter().map(|m| depth(&m.shape)).max().unwrap_or(0),
        Shape::List { item, .. } => depth(item),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Shape {
        Shape::Obj(vec![
            Member::new("description", Shape::Text { min: Some(1), max: Some(20), one_of: Vec::new(), trim: true }, false),
            Member::new("quantity", Shape::Int { min: Some(1), max: Some(100) }, false),
            Member::new("note", Shape::Text { min: None, max: Some(10), one_of: Vec::new(), trim: false }, true),
            Member::new("taxed", Shape::Bool, false),
            Member::new(
                "tags",
                Shape::List { item: Box::new(Shape::Text { min: Some(1), max: Some(5), one_of: Vec::new(), trim: false }), min_items: 0, max_items: 2 },
                false,
            ),
            Member::new(
                "discount",
                Shape::Obj(vec![
                    Member::new("kind", Shape::Text { min: None, max: None, one_of: vec!["percent".into(), "amount".into()], trim: false }, false),
                    Member::new("value", Shape::Int { min: Some(0), max: Some(100) }, false),
                    Member::new("until", Shape::Date, true),
                ]),
                true,
            ),
        ])
    }

    fn lines() -> Shape {
        Shape::List { item: Box::new(line()), min_items: 1, max_items: 3 }
    }

    fn read_json(body: &str, shape: &Shape) -> Result<Option<Val>, String> {
        read(&Fields::from_json(body).unwrap(), "lines", shape)
    }

    #[test]
    fn a_nested_value_is_read_and_every_rule_names_its_place() {
        let ok = r#"{"lines":[{"description":" Paper ","quantity":2,"tags":["a4"],"discount":{"kind":"percent","value":10,"until":"2026-12-31"}},{"description":"Ink","quantity":1,"taxed":true,"note":null}]}"#;
        let v = read_json(ok, &lines()).unwrap().unwrap();
        let first = &v.items()[0];
        assert_eq!((first.get("description").text(), first.get("quantity").int(), first.get("taxed").bool()), ("Paper".to_string(), 2, false));
        assert_eq!(first.get("tags").items(), [Val::Text("a4".into())]);
        assert_eq!(
            first.get("discount").opt().map(|d| (d.get("kind").text(), d.get("value").int(), d.get("until").opt().is_some())),
            Some(("percent".to_string(), 10, true))
        );
        let second = &v.items()[1];
        assert!(
            second.get("note").opt().is_none() && second.get("discount").opt().is_none() && second.get("taxed").bool() && second.get("tags").items().is_empty()
        );
        // What was read is written as a caller would send it, and reads the same again.
        assert_eq!(read_json(&format!("{{\"lines\":{}}}", v.to_json()), &lines()).unwrap().unwrap(), v);
        // Nothing sent is nothing read: whether that is allowed is the caller's to say.
        assert_eq!(read_json("{}", &lines()), Ok(None));
        assert_eq!(read_json(r#"{"lines":null}"#, &lines()), Ok(None));

        for (body, why) in [
            (r#"{"lines":[]}"#, "lines: must have at least one item"),
            (r#"{"lines":{}}"#, "lines: must be a list"),
            (r#"{"lines":[1]}"#, "lines[0]: must be an object"),
            (r#"{"lines":[{"quantity":1}]}"#, "lines[0].description: is required"),
            (r#"{"lines":[{"description":"   ","quantity":1}]}"#, "lines[0].description: must not be empty"),
            (r#"{"lines":[{"description":"a","quantity":1},{"description":"b","quantity":0}]}"#, "lines[1].quantity: must be at least 1"),
            (r#"{"lines":[{"description":"a","quantity":"1"}]}"#, "lines[0].quantity: must be a whole number"),
            (r#"{"lines":[{"description":"a","quantity":1,"taxed":"on"}]}"#, "lines[0].taxed: must be true or false"),
            (r#"{"lines":[{"description":"a","quantity":1,"tags":["a","b","c"]}]}"#, "lines[0].tags: must have at most 2 items"),
            (r#"{"lines":[{"description":"a","quantity":1,"tags":["a","toolong"]}]}"#, "lines[0].tags[1]: must be at most 5 characters"),
            (r#"{"lines":[{"description":"a","quantity":1,"discount":{"kind":"half","value":1}}]}"#, "lines[0].discount.kind: must be one of percent, amount"),
            (
                r#"{"lines":[{"description":"a","quantity":1,"discount":{"kind":"amount","value":1,"until":"soon"}}]}"#,
                "lines[0].discount.until: must be a date like 2026-12-31",
            ),
            (r#"{"lines":[{"description":"a\u0000","quantity":1}]}"#, "lines[0].description: must be text"),
        ] {
            assert_eq!(read_json(body, &lines()), Err(why.to_string()), "{body}");
        }
    }

    #[test]
    fn a_form_spells_the_same_paths_in_its_field_names() {
        let form = |body: &str| {
            let mut req = crate::http::Req::test("POST", "/x", "");
            req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            req.headers.push(("content-type".into(), "application/x-www-form-urlencoded".into()));
            req.body = body.as_bytes().to_vec();
            read(&Fields::from_req(&req).unwrap(), "lines", &lines())
        };
        let v = form("lines[0].description=Paper&lines[0].quantity=2&lines[0].taxed=on&lines[0].tags=a4&lines[0].note=&lines[2].description=Ink&lines[2].quantity=1&lines[0].discount.kind=amount&lines[0].discount.value=5").unwrap().unwrap();
        assert_eq!(v.items().len(), 2, "the numbers in the names give the order, and need not be without gaps");
        let first = &v.items()[0];
        assert_eq!((first.get("quantity").int(), first.get("taxed").bool(), first.get("note").opt()), (2, true, None));
        assert_eq!(first.get("tags").items(), [Val::Text("a4".into())]);
        assert_eq!(first.get("discount").get("value").int(), 5);
        assert_eq!(v.items()[1].get("description").text(), "Ink");
        assert_eq!(form("lines[0].description=Paper&lines[0].quantity=two"), Err("lines[0].quantity: must be a whole number".to_string()));
        assert_eq!(form("lines[1].description=Paper&lines[1].quantity=0"), Err("lines[0].quantity: must be at least 1".to_string()));
        assert_eq!(form("other=1"), Ok(None));
        // A name that is a value and has parts, or a part with no name, is nobody's field.
        assert!(form("lines=1&lines[0].quantity=2").is_err());
        assert!(form("lines[0]..quantity=2").is_err());
        assert!(form("lines[x].quantity=2").is_err());
    }

    /// The record of what a script read (`http::reading_input`, which decides whether two
    /// watchers of a live page are shown one render) holds a nested value as it was read:
    /// the same value sent as JSON and as a form, with its keys in another order and a key
    /// nobody asked for, is the same record; another value is another.
    #[test]
    fn the_record_of_what_was_read_is_the_same_for_the_same_nested_value() {
        let record = |ctype: &str, body: &str| {
            let mut req = crate::http::Req::test("POST", "/x", "");
            req.headers = vec![("content-type".into(), ctype.into())];
            req.body = body.as_bytes().to_vec();
            crate::http::reading_input(|| read(&Fields::from_req(&req).unwrap(), "lines", &lines()).map(|v| v.is_some())).1.unwrap()
        };
        let json = record("application/json", r#"{"lines":[{"description":"Paper","quantity":2,"taxed":true,"tags":["a4"]}]}"#);
        assert!(json.contains("Paper") && json.starts_with("5:lines=N"), "{json}");
        assert_eq!(json, record("application/json", r#"{"other":1,"lines":[{"tags":["a4"],"taxed":true,"quantity":2,"description":"Paper","extra":null}]}"#));
        assert_eq!(
            json,
            record("application/x-www-form-urlencoded", "lines%5B0%5D.description=Paper&lines%5B0%5D.quantity=2&lines%5B0%5D.taxed=on&lines%5B0%5D.tags=a4")
        );
        assert_ne!(json, record("application/json", r#"{"lines":[{"description":"Paper","quantity":3,"taxed":true,"tags":["a4"]}]}"#));
    }

    #[test]
    fn the_least_value_fits_and_every_bound_broken_is_refused_at_its_place() {
        for shape in [lines(), line(), Shape::List { item: Box::new(Shape::Int { min: Some(-5), max: Some(5) }), min_items: 2, max_items: 4 }] {
            let least = least(&shape);
            assert_eq!(check(&crate::json::parse(&least.to_json()).unwrap(), &shape, "v", false), Ok(least));
            let broken = beyond(&shape);
            assert!(broken.len() > 3, "{broken:?}");
            for (path, json) in broken {
                let refused =
                    check(&crate::json::parse(&json).unwrap(), &shape, "v", false).err().unwrap_or_else(|| panic!("taken: {json} (broken at v{path})"));
                assert!(refused.starts_with(&format!("v{path}: ")), "{json} was refused as `{refused}`, and is broken at v{path}");
            }
        }
        assert_eq!((depth(&lines()), depth(&Shape::Bool)), (2, 0));
    }
}
