//! Shared by the tests of the clients and of the mobile projects.

/// What can be said about a Kotlin file without a compiler: every bracket closes, every string
/// ends, and nothing of a template is left in it.
pub fn balanced(kotlin: &str) -> Result<(), String> {
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut chars = kotlin.char_indices().peekable();
    let line_of = |at: usize| kotlin[..at].lines().count();
    while let Some((at, c)) = chars.next() {
        match c {
            '/' if chars.peek().is_some_and(|(_, n)| *n == '/') => {
                while chars.peek().is_some_and(|(_, n)| *n != '\n') {
                    chars.next();
                }
            }
            '/' if chars.peek().is_some_and(|(_, n)| *n == '*') => {
                let mut last = ' ';
                for (_, n) in chars.by_ref() {
                    if last == '*' && n == '/' {
                        break;
                    }
                    last = n;
                }
            }
            // A raw string: nothing in it means anything, up to the next three quotes.
            '"' if kotlin[at..].starts_with("\"\"\"") => {
                let Some(end) = kotlin[at + 3..].find("\"\"\"") else {
                    return Err(format!("line {}: a raw string that does not end", line_of(at)));
                };
                while chars.peek().is_some_and(|(next, _)| *next < at + end + 6) {
                    chars.next();
                }
            }
            '"' | '\'' => loop {
                match chars.next() {
                    None => return Err(format!("line {}: a string that does not end", line_of(at))),
                    Some((_, '\\')) => drop(chars.next()),
                    Some((_, n)) if n == c => break,
                    Some((_, '\n')) => return Err(format!("line {}: a string that does not end on its line", line_of(at))),
                    // A template inside a string, as in "/invoices/${input.id}": skipped to its end.
                    Some((_, '$')) if c == '"' && chars.peek().is_some_and(|(_, n)| *n == '{') => {
                        let mut depth = 0;
                        for (_, n) in chars.by_ref() {
                            depth += match n {
                                '{' => 1,
                                '}' => -1,
                                _ => 0,
                            };
                            if depth == 0 {
                                break;
                            }
                        }
                    }
                    Some(_) => {}
                }
            },
            '(' | '[' | '{' => open.push((c, at)),
            ')' | ']' | '}' => {
                let want = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                match open.pop() {
                    Some((o, _)) if o == want => {}
                    Some((o, from)) => return Err(format!("line {}: `{c}` closes the `{o}` of line {}", line_of(at), line_of(from))),
                    None => return Err(format!("line {}: `{c}` closes nothing", line_of(at))),
                }
            }
            _ => {}
        }
    }
    match open.pop() {
        Some((o, from)) => Err(format!("line {}: `{o}` is never closed", line_of(from))),
        None => Ok(()),
    }
}
