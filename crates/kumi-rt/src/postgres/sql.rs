//! Parameter markers. The runtime and generated code write parameters as `?1`, `?2`;
//! PostgreSQL wants `$1`, `$2`.
use std::borrow::Cow;

pub(super) fn ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Rewrite `?N` to `$N` everywhere except inside string literals (`'..'`, `E'..'`, `$tag$..$tag$`),
/// quoted identifiers (`".."`) and comments (`-- ..`, `/* .. */`, which nest in PostgreSQL).
/// A `?` that is not followed by a digit is left alone, so the `?`, `?|` and `?&` operators survive.
pub fn rewrite(sql: &str) -> Cow<'_, str> {
    if !sql.contains('?') {
        return Cow::Borrowed(sql);
    }
    let b = sql.as_bytes();
    // `?` and `$` are both one byte, so the rewrite keeps every position: an error position the
    // server reports points at the same character of the SQL the caller wrote.
    let mut out = b.to_vec();
    let mut changed = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\'' => {
                // `E'..'` (and only that form) treats a backslash as an escape.
                let escapes = i > 0 && (b[i - 1] == b'E' || b[i - 1] == b'e') && (i < 2 || !ident_byte(b[i - 2]));
                i += 1;
                while i < b.len() {
                    if escapes && b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == b'\'' {
                        if b.get(i + 1) == Some(&b'\'') {
                            i += 2;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                i += 1;
            }
            b'"' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'"' {
                        if b.get(i + 1) == Some(&b'"') {
                            i += 2;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                i += 1;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'$' if i == 0 || !ident_byte(b[i - 1]) => {
                // `$tag$ ... $tag$`: the tag is empty or an identifier that does not start with a digit.
                let mut j = i + 1;
                while j < b.len() && ident_byte(b[j]) && !(j == i + 1 && b[j].is_ascii_digit()) {
                    j += 1;
                }
                if b.get(j) == Some(&b'$') {
                    let tag = &b[i..=j];
                    let body = j + 1;
                    i = match b[body..].windows(tag.len()).position(|w| w == tag) {
                        Some(at) => body + at + tag.len(),
                        None => b.len(),
                    };
                } else {
                    i += 1;
                }
            }
            b'?' if b.get(i + 1).is_some_and(|d| d.is_ascii_digit()) => {
                out[i] = b'$';
                changed = true;
                i += 2;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    if !changed {
        return Cow::Borrowed(sql);
    }
    // Only ASCII `?` bytes became ASCII `$` bytes, so the text is still valid UTF-8.
    Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| sql.to_string()))
}

#[cfg(test)]
mod tests {
    use super::rewrite;

    #[test]
    fn parameters_become_dollars() {
        assert_eq!(rewrite("SELECT a FROM t WHERE id = ?1 AND b = ?12"), "SELECT a FROM t WHERE id = $1 AND b = $12");
        assert_eq!(rewrite("INSERT INTO t VALUES (?1,?2,?1)"), "INSERT INTO t VALUES ($1,$2,$1)");
        assert_eq!(rewrite("SELECT ?1::int"), "SELECT $1::int");
    }

    #[test]
    fn strings_identifiers_and_comments_are_left_alone() {
        assert_eq!(rewrite("SELECT '?1', ?1"), "SELECT '?1', $1");
        assert_eq!(rewrite("SELECT 'it''s ?1', ?2"), "SELECT 'it''s ?1', $2");
        assert_eq!(rewrite(r"SELECT 'a\', ?1"), r"SELECT 'a\', $1");
        assert_eq!(rewrite(r"SELECT E'a\' ?1', ?2"), r"SELECT E'a\' ?1', $2");
        assert_eq!(rewrite(r"SELECT nameE'x', ?1"), r"SELECT nameE'x', $1");
        assert_eq!(rewrite("SELECT \"?1\", \"a\"\"?2\", ?3"), "SELECT \"?1\", \"a\"\"?2\", $3");
        assert_eq!(rewrite("SELECT 1 -- ?1\n, ?2"), "SELECT 1 -- ?1\n, $2");
        assert_eq!(rewrite("SELECT /* ?1 /* ?2 */ ?3 */ ?4"), "SELECT /* ?1 /* ?2 */ ?3 */ $4");
        assert_eq!(rewrite("SELECT $$ ?1 $$, $q$ ?2 $ $q$, ?3"), "SELECT $$ ?1 $$, $q$ ?2 $ $q$, $3");
        assert_eq!(rewrite("SELECT a$b$ FROM t WHERE x = ?1 AND y = '$b$'"), "SELECT a$b$ FROM t WHERE x = $1 AND y = '$b$'");
        assert_eq!(rewrite("SELECT 'é ?1 日', ?1"), "SELECT 'é ?1 日', $1");
    }

    #[test]
    fn other_question_marks_survive() {
        assert_eq!(rewrite("SELECT data ? 'key', data ?| ?1 FROM t"), "SELECT data ? 'key', data ?| $1 FROM t");
        assert_eq!(rewrite("SELECT $1, ?2"), "SELECT $1, $2");
        assert!(matches!(rewrite("SELECT '?1'"), std::borrow::Cow::Borrowed(_)));
        assert_eq!(rewrite("SELECT 'unterminated ?1"), "SELECT 'unterminated ?1");
    }
}
