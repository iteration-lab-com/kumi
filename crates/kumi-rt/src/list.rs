//! Lists as one database value. A query argument that is a list (`ids = "list:int"`, used as
//! `IN (:ids)`) is bound as a single parameter whatever its length, so the statement is
//! prepared once: a JSON text read by `json_each` on SQLite, an array on PostgreSQL.
use crate::db::Val;

/// A list of whole numbers as the JSON text SQLite's `json_each` reads.
pub fn ints_json(list: &[i64]) -> Val {
    let mut s = String::with_capacity(2 + list.len() * 8);
    crate::json::ints_into(&mut s, list);
    Val::Text(s)
}

/// A list of texts as the JSON text SQLite's `json_each` reads.
pub fn texts_json(list: &[String]) -> Val {
    let mut s = String::with_capacity(2 + list.iter().map(|t| t.len() + 3).sum::<usize>());
    crate::json::strs_into(&mut s, list);
    Val::Text(s)
}

/// A list of whole numbers in PostgreSQL's array notation: `{1,2,3}`.
pub fn ints_array(list: &[i64]) -> Val {
    let mut s = String::with_capacity(2 + list.len() * 8);
    s.push('{');
    for (i, n) in list.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        crate::fmt::int_into(&mut s, *n);
    }
    s.push('}');
    Val::Text(s)
}

/// A list of texts in PostgreSQL's array notation, every item quoted: `{"a","it''s","say \"hi\""}`.
/// Quoted, an item is taken as it is: an empty text, the word NULL, a comma and a brace are
/// all plain text; only the quote and the backslash need an escape.
pub fn texts_array(list: &[String]) -> Val {
    let mut s = String::with_capacity(2 + list.iter().map(|t| t.len() + 3).sum::<usize>());
    s.push('{');
    for (i, t) in list.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('"');
        for c in t.chars() {
            if c == '"' || c == '\\' {
                s.push('\\');
            }
            s.push(c);
        }
        s.push('"');
    }
    s.push('}');
    Val::Text(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_one_text_in_each_notation() {
        let texts = vec!["a".to_string(), String::new(), "NULL".to_string(), "x,y {z}".to_string(), "say \"hi\" \\ bye".to_string(), "é".to_string()];
        assert_eq!(ints_json(&[1, -2, i64::MAX]), Val::Text("[1,-2,9223372036854775807]".into()));
        assert_eq!(ints_json(&[]), Val::Text("[]".into()));
        assert_eq!(ints_array(&[1, -2, i64::MIN]), Val::Text("{1,-2,-9223372036854775808}".into()));
        assert_eq!(ints_array(&[]), Val::Text("{}".into()));
        assert_eq!(texts_json(&texts), Val::Text(r#"["a","","NULL","x,y {z}","say \"hi\" \\ bye","é"]"#.into()));
        assert_eq!(texts_array(&texts), Val::Text(r#"{"a","","NULL","x,y {z}","say \"hi\" \\ bye","é"}"#.into()));
        assert_eq!(texts_array(&[]), Val::Text("{}".into()));
    }
}
