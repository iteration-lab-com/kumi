//! A parser for the subset of Rust that script bodies are written in, on the tokens of the
//! body checker's own lexer (`spec::body::lex`). It is the smallest one that reads the bodies
//! in this repository plus the constructs an agent is likely to reach for; whatever it does
//! not know is an error that names the construct, never a guess.
use super::ast::*;
use crate::spec::body::{Kind, Tok, lex};

#[derive(Debug)]
pub struct PErr {
    pub line: usize,
    pub msg: String,
}

type R<T> = Result<T, PErr>;

struct P<'a> {
    t: Vec<Tok<'a>>,
    i: usize,
    /// How many expressions, blocks, patterns and types are open around the place being read.
    depth: usize,
    /// The items found inside functions so far, and the constants written there.
    inner: File,
    inner_consts: Vec<String>,
}

/// How deep a body may nest, and how long one chain of operators or of calls may be, for the
/// interpreter to take it on. The parser and the evaluator walk the tree by recursion, so a
/// body beyond these is "not run" instead of a stack that runs out (a body of sixty thousand
/// nested parentheses once ended the whole command).
const MAX_DEPTH: usize = 300;
const MAX_LINKS: usize = 200;

pub fn parse_file(src: &str) -> R<File> {
    let t = lex(src).map_err(|e| PErr { line: e.line, msg: e.msg })?;
    let mut p = P { t, i: 0, depth: 0, inner: File::default(), inner_consts: Vec::new() };
    let mut f = File::default();
    while p.i < p.t.len() {
        p.item(&mut f, None)?;
    }
    let (inner, consts) = (std::mem::take(&mut p.inner), std::mem::take(&mut p.inner_consts));
    if !inner.nested.is_empty() {
        hoist(&mut f, inner, &consts)?;
    }
    Ok(f)
}

/// Put the items written inside functions with the file's own. A name that then means two
/// things, or one that a function elsewhere in the file may use for something else, is refused.
fn hoist(f: &mut File, inner: File, consts: &[String]) -> R<()> {
    let refused = |name: &str, line: usize| PErr { line, msg: format!("unsupported: an item inside a function whose name is used elsewhere (`{name}`)") };
    let mut seen: Vec<&str> = Vec::new();
    for (name, line) in &inner.nested {
        let own = f.funcs.iter().any(|x| x.name == *name)
            || f.structs.iter().any(|(n, _)| n == name)
            || f.enums.iter().any(|(n, _)| n == name)
            || f.type_aliases.iter().any(|(n, _)| n == name)
            || f.consts.iter().any(|(n, _, _)| n == name);
        let imported = f.imports.iter().any(|(local, _, _)| local == name || local == "*");
        if own || imported || seen.contains(&name.as_str()) || super::infer::means_something(name) {
            return Err(refused(name, *line));
        }
        seen.push(name);
    }
    // A constant of the function around an item is in reach of it and hides the file's own.
    if let Some(name) = consts.iter().find(|c| f.consts.iter().any(|(n, _, _)| n == *c) || f.imports.iter().any(|(local, _, _)| local == *c)) {
        return Err(refused(name, inner.nested.first().map_or(0, |(_, line)| *line)));
    }
    f.funcs.extend(inner.funcs);
    f.consts.extend(inner.consts);
    f.field_tys.extend(inner.field_tys);
    f.structs.extend(inner.structs);
    f.enums.extend(inner.enums);
    f.methods.extend(inner.methods);
    f.nested = inner.nested;
    Ok(())
}

fn unescape_bytes(body: &str, line: usize) -> R<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len());
    let mut it = body.bytes().peekable();
    while let Some(b) = it.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match it.next() {
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'r') => out.push(b'\r'),
            Some(b'0') => out.push(0),
            Some(b'\\') => out.push(b'\\'),
            Some(b'"') => out.push(b'"'),
            Some(b'\'') => out.push(b'\''),
            Some(b'x') => {
                let Some(h1) = it.next() else { return Err(PErr { line, msg: "bad escape \\x".into() }) };
                let Some(h2) = it.next() else { return Err(PErr { line, msg: "bad escape \\x".into() }) };
                let hs = [h1, h2];
                let s = std::str::from_utf8(&hs).map_err(|_| PErr { line, msg: "bad escape \\x".into() })?;
                let n = u8::from_str_radix(s, 16).map_err(|_| PErr { line, msg: format!("bad escape \\x{s}") })?;
                out.push(n);
            }
            Some(b'\n') | Some(b'\r') => {
                while it.peek().is_some_and(|w| matches!(w, b' ' | b'\t' | b'\r' | b'\n')) {
                    it.next();
                }
            }
            other => return Err(PErr { line, msg: format!("unsupported: escape \\{other:?} in byte string") }),
        }
    }
    Ok(out)
}

fn unescape(body: &str, line: usize) -> R<String> {
    let mut out = String::with_capacity(body.len());
    let mut it = body.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('x') => {
                let h: String = [it.next(), it.next()].into_iter().flatten().collect();
                let n = u8::from_str_radix(&h, 16).map_err(|_| PErr { line, msg: format!("bad escape \\x{h}") })?;
                out.push(n as char);
            }
            Some('u') => {
                let mut h = String::new();
                it.next();
                for c in it.by_ref() {
                    if c == '}' {
                        break;
                    }
                    if c != '_' {
                        h.push(c);
                    }
                }
                let n = u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).ok_or(PErr { line, msg: format!("bad escape \\u{{{h}}}") })?;
                out.push(n);
            }
            // A backslash at the end of a line: the line break and the next line's indent are skipped.
            Some('\n') => {
                while it.peek().is_some_and(|c| c.is_whitespace()) {
                    it.next();
                }
            }
            Some('\r') => {
                while it.peek().is_some_and(|c| c.is_whitespace()) {
                    it.next();
                }
            }
            other => return Err(PErr { line, msg: format!("unknown escape \\{}", other.map(String::from).unwrap_or_default()) }),
        }
    }
    Ok(out)
}

fn lit_of(tok: &Tok) -> R<Lit> {
    let (s, line) = (tok.s, tok.line);
    let un = |msg: &str| PErr { line, msg: format!("unsupported: {msg} `{s}`") };
    if tok.kind == Kind::Num {
        let clean: String = s.chars().filter(|c| *c != '_').collect();
        let (digits, radix) = match clean.get(..2) {
            Some("0x") => (&clean[2..], 16),
            Some("0b") => (&clean[2..], 2),
            Some("0o") => (&clean[2..], 8),
            _ => (clean.as_str(), 10),
        };
        const SUFFIXES: &[&str] = &["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"];
        let suffix = SUFFIXES.iter().find(|x| digits.ends_with(**x) && (radix != 16 || !digits.ends_with("f32"))).copied();
        let body = &digits[..digits.len() - suffix.map_or(0, str::len)];
        if radix == 10 && !body.bytes().all(|b| b.is_ascii_digit()) {
            let fbody = digits.strip_suffix("f64").unwrap_or(digits);
            if !fbody.ends_with("f32")
                && (fbody.contains('.') || fbody.contains('e') || fbody.contains('E') || digits.ends_with("f64"))
                && let Ok(f) = fbody.parse::<f64>()
                && f.is_finite()
            {
                return Ok(Lit::Float(f));
            }
            return Err(un("a float or a number in a form the interpreter does not read"));
        }
        let n = i128::from_str_radix(body, radix).map_err(|_| un("a number"))?;
        return Ok(Lit::Int(n, suffix.map(str::to_string)));
    }
    if let Some(r) = s.strip_prefix('r') {
        let hashes = r.bytes().take_while(|b| *b == b'#').count();
        return Ok(Lit::Str(r[hashes + 1..r.len() - hashes - 1].to_string()));
    }
    if s.starts_with('"') {
        return Ok(Lit::Str(unescape(&s[1..s.len() - 1], line)?));
    }
    if s.starts_with('\'') {
        let c = unescape(&s[1..s.len() - 1], line)?;
        let mut it = c.chars();
        return match (it.next(), it.next()) {
            (Some(c), None) => Ok(Lit::Char(c)),
            _ => Err(un("a char literal")),
        };
    }
    // A byte: `b'a'`, a `u8`. One ASCII character, or `\x` and two digits for any value.
    if let Some(body) = s.strip_prefix("b'").and_then(|r| r.strip_suffix('\'')) {
        let c = unescape(body, line)?;
        let mut it = c.chars();
        return match (it.next(), it.next()) {
            (Some(c), None) if c.is_ascii() || (body.starts_with("\\x") && c as u32 <= 0xff) => Ok(Lit::Int(c as i128, Some("u8".to_string()))),
            _ => Err(un("this byte literal")),
        };
    }
    if let Some(r) = s.strip_prefix("br") {
        let hashes = r.bytes().take_while(|b| *b == b'#').count();
        return Ok(Lit::Bytes(r.as_bytes()[hashes + 1..r.len() - hashes - 1].to_vec()));
    }
    if let Some(body) = s.strip_prefix("b\"").and_then(|r| r.strip_suffix('"')) {
        return Ok(Lit::Bytes(unescape_bytes(body, line)?));
    }
    Err(un("a C string literal"))
}

pub fn parse_format(s: &str, line: usize) -> R<Vec<FmtPiece>> {
    let un = |m: &str| PErr { line, msg: format!("unsupported: {m} in format string {s:?}") };
    let mut out = Vec::new();
    let mut text = String::new();
    let mut next_pos = 0usize;
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '{' if c.get(i + 1) == Some(&'{') => {
                text.push('{');
                i += 2;
            }
            '}' if c.get(i + 1) == Some(&'}') => {
                text.push('}');
                i += 2;
            }
            '{' => {
                let end = (i..c.len()).find(|j| c[*j] == '}').ok_or(un("an unclosed `{`"))?;
                let inner: String = c[i + 1..end].iter().collect();
                i = end + 1;
                let (arg, spec) = match inner.split_once(':') {
                    Some((a, s)) => (a.trim(), s),
                    None => (inner.trim(), ""),
                };
                // `{:.*}` takes its precision from the arguments first, and then what it prints.
                let starred = spec.contains(".*").then(|| {
                    next_pos += 1;
                    FmtArg::Pos(next_pos - 1)
                });
                let arg = if arg.is_empty() {
                    next_pos += 1;
                    FmtArg::Pos(next_pos - 1)
                } else if let Ok(n) = arg.parse::<usize>() {
                    FmtArg::Pos(n)
                } else {
                    FmtArg::Name(arg.to_string())
                };
                let sc: Vec<char> = spec.chars().collect();
                let mut f = FmtSpec::default();
                let mut k = 0;
                if sc.len() >= 2 && matches!(sc[1], '<' | '>' | '^') {
                    f.fill = Some(sc[0]);
                    f.align = Some(sc[1]);
                    k = 2;
                } else if !sc.is_empty() && matches!(sc[0], '<' | '>' | '^') {
                    f.align = Some(sc[0]);
                    k = 1;
                }
                if sc.get(k) == Some(&'+') {
                    f.plus = true;
                    k += 1;
                } else if sc.get(k) == Some(&'-') {
                    return Err(un("the `-` flag"));
                }
                if sc.get(k) == Some(&'#') {
                    f.alt = true;
                    k += 1;
                }
                // `{:0$}` is a width from the first argument, `{:08}` a zero that fills.
                if sc.get(k) == Some(&'0') && sc.get(k + 1) != Some(&'$') {
                    f.zero = true;
                    k += 1;
                }
                // `3$` or `w$`: the argument a width or a precision is taken from.
                let from = |k: &mut usize| {
                    let len = sc[*k..].iter().take_while(|c| c.is_alphanumeric() || **c == '_').count();
                    if len == 0 || sc.get(*k + len) != Some(&'$') {
                        return None;
                    }
                    let name: String = sc[*k..*k + len].iter().collect();
                    *k += len + 1;
                    Some(name.parse().map_or(FmtArg::Name(name), FmtArg::Pos))
                };
                let digits = |k: &mut usize| {
                    let start = *k;
                    while sc.get(*k).is_some_and(|c| c.is_ascii_digit()) {
                        *k += 1;
                    }
                    sc[start..*k].iter().collect::<String>().parse::<usize>().ok()
                };
                f.width_from = from(&mut k);
                if f.width_from.is_none() {
                    f.width = digits(&mut k);
                }
                if sc.get(k) == Some(&'.') {
                    k += 1;
                    if starred.is_some() && sc.get(k) == Some(&'*') {
                        k += 1;
                        f.precision_from = starred;
                    } else {
                        f.precision_from = from(&mut k);
                    }
                    if f.precision_from.is_none() {
                        f.precision = digits(&mut k);
                        if f.precision.is_none() {
                            return Err(un("this precision"));
                        }
                    }
                }
                f.kind = sc[k..].iter().collect();
                if !matches!(f.kind.as_str(), "" | "?" | "x" | "X" | "b" | "o") {
                    return Err(un("this format type"));
                }
                if f.kind == "?" && f.alt {
                    return Err(un("pretty debug `{:#?}`"));
                }
                if !text.is_empty() {
                    out.push(FmtPiece::Text(std::mem::take(&mut text)));
                }
                out.push(FmtPiece::Arg(arg, f));
            }
            '}' => return Err(un("a lone `}`")),
            ch => {
                text.push(ch);
                i += 1;
            }
        }
    }
    if !text.is_empty() {
        out.push(FmtPiece::Text(text));
    }
    Ok(out)
}

/// A `&mut` in what a function returns: what is changed through it is somewhere else, and the
/// interpreter hands out values.
fn hands_out_a_reference(ty: &Ty) -> bool {
    match ty {
        Ty::RefMut(_) => true,
        Ty::Ref(t) | Ty::Slice(t) | Ty::Array(t) => hands_out_a_reference(t),
        Ty::Path(_, ts) | Ty::Tuple(ts) => ts.iter().any(hands_out_a_reference),
        Ty::Infer | Ty::Other => false,
    }
}

fn is_keyword_start(s: &str) -> bool {
    matches!(s, "if" | "match" | "for" | "return" | "break" | "continue" | "let" | "true" | "false" | "move")
}

impl<'a> P<'a> {
    fn line(&self) -> usize {
        self.t.get(self.i).or(self.t.last()).map_or(0, |t| t.line)
    }
    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(PErr { line: self.line(), msg: msg.into() })
    }
    fn un<T>(&self, what: &str) -> R<T> {
        Err(PErr { line: self.line(), msg: format!("unsupported: {what}") })
    }
    fn peek(&self) -> Option<&Tok<'a>> {
        self.t.get(self.i)
    }
    fn at(&self, k: usize) -> Option<&Tok<'a>> {
        self.t.get(self.i + k)
    }
    fn is_p_at(&self, k: usize, s: &str) -> bool {
        self.at(k).is_some_and(|t| t.kind == Kind::Punct && t.s == s)
    }
    fn is_p(&self, s: &str) -> bool {
        self.is_p_at(0, s)
    }
    fn is_id_at(&self, k: usize, s: &str) -> bool {
        self.at(k).is_some_and(|t| t.kind == Kind::Ident && t.s == s)
    }
    fn is_id(&self, s: &str) -> bool {
        self.is_id_at(0, s)
    }
    /// Tokens `k` and `k + 1` from here touch: no space between them.
    fn glued(&self, k: usize) -> bool {
        match (self.at(k), self.at(k + 1)) {
            (Some(a), Some(b)) => a.at + a.s.len() == b.at,
            _ => false,
        }
    }
    /// Two punctuation tokens written as one operator, such as `==` or `&&`.
    fn is_pp(&self, a: &str, b: &str) -> bool {
        self.is_p(a) && self.is_p_at(1, b) && self.glued(0)
    }
    fn eat_p(&mut self, s: &str) -> bool {
        if self.is_p(s) {
            self.i += 1;
            return true;
        }
        false
    }
    fn eat_id(&mut self, s: &str) -> bool {
        if self.is_id(s) {
            self.i += 1;
            return true;
        }
        false
    }
    fn expect_p(&mut self, s: &str) -> R<()> {
        if self.eat_p(s) {
            return Ok(());
        }
        let found = self.peek().map_or("the end of the file".to_string(), |t| format!("`{}`", t.s));
        self.err(format!("expected `{s}`, found {found}"))
    }
    fn ident(&mut self) -> R<String> {
        match self.peek() {
            Some(t) if t.kind == Kind::Ident => {
                let s = t.s.to_string();
                self.i += 1;
                Ok(s)
            }
            other => {
                let found = other.map_or("the end of the file".to_string(), |t| format!("`{}`", t.s));
                self.err(format!("expected a name, found {found}"))
            }
        }
    }

    fn skip_attrs(&mut self) -> R<()> {
        while self.is_p("#") {
            self.i += 1;
            self.eat_p("!");
            self.expect_p("[")?;
            let mut depth = 1;
            while depth > 0 {
                match self.peek() {
                    Some(t) if t.kind == Kind::Punct && t.s == "[" => depth += 1,
                    Some(t) if t.kind == Kind::Punct && t.s == "]" => depth -= 1,
                    Some(_) => {}
                    None => return self.err("unclosed attribute"),
                }
                self.i += 1;
            }
        }
        Ok(())
    }

    fn skip_angles(&mut self) -> R<()> {
        self.expect_p("<")?;
        let mut depth = 1usize;
        while depth > 0 {
            match self.peek() {
                None => return self.err("unclosed generic parameter list"),
                Some(t) if t.kind == Kind::Punct && t.s == "<" => {
                    depth += 1;
                    self.i += 1;
                }
                Some(t) if t.kind == Kind::Punct && t.s == ">" => {
                    depth -= 1;
                    self.i += 1;
                }
                Some(t) if t.kind == Kind::Punct && t.s == ">>" => {
                    depth = depth.saturating_sub(2);
                    self.i += 1;
                }
                Some(t) if t.kind == Kind::Punct && t.s == "(" => self.skip_delim("(", ")")?,
                Some(t) if t.kind == Kind::Punct && t.s == "[" => self.skip_delim("[", "]")?,
                Some(t) if t.kind == Kind::Punct && t.s == "{" => self.skip_delim("{", "}")?,
                Some(_) => self.i += 1,
            }
        }
        Ok(())
    }

    fn skip_delim(&mut self, open: &str, close: &str) -> R<()> {
        self.expect_p(open)?;
        let mut depth = 1usize;
        while depth > 0 {
            match self.peek() {
                None => return self.err(format!("unclosed `{open}`")),
                Some(t) if t.kind == Kind::Punct && t.s == open => {
                    depth += 1;
                    self.i += 1;
                }
                Some(t) if t.kind == Kind::Punct && t.s == close => {
                    depth -= 1;
                    self.i += 1;
                }
                Some(_) => self.i += 1,
            }
        }
        Ok(())
    }

    /// The type parameters of a function, and why the interpreter does not run it, if so.
    fn generics(&mut self) -> R<(Vec<String>, Option<&'static str>)> {
        let (mut names, mut why) = (Vec::new(), None);
        let start = self.i;
        self.skip_angles()?;
        let end = self.i;
        self.i = start + 1;
        // A name at the start of each part: what follows its `:` is what the type can do.
        let mut depth = 0usize;
        let mut first = true;
        while self.i < end - 1 {
            let t = self.t[self.i];
            match (t.kind, t.s) {
                (Kind::Punct, "<" | "(" | "[") => depth += 1,
                (Kind::Punct, ">" | ")" | "]") => depth = depth.saturating_sub(1),
                (Kind::Punct, ",") if depth == 0 => {
                    first = true;
                    self.i += 1;
                    continue;
                }
                (Kind::Ident, "const") if first => why = Some("a `const` parameter of a function"),
                (Kind::Ident, name) if first => names.push(name.to_string()),
                _ => {}
            }
            first = false;
            self.i += 1;
        }
        self.i = end;
        Ok((names, why))
    }

    /// Lifetimes in angle brackets (`<'a>`, `<'a, 'b>`) and nothing else: they say nothing the
    /// interpreter needs.
    fn eat_lifetimes(&mut self) {
        let mut k = 1;
        if !self.is_p("<") {
            return;
        }
        while self.at(k).is_some_and(|t| t.kind == Kind::Life) {
            k += 1;
            if self.is_p_at(k, ",") {
                k += 1;
            }
        }
        if k > 1 && self.is_p_at(k, ">") {
            self.i += k + 1;
        }
    }

    fn skip_to_and_over_block(&mut self) -> R<()> {
        self.skip_to_block()?;
        self.skip_delim("{", "}")
    }

    fn skip_to_block(&mut self) -> R<()> {
        loop {
            match self.peek() {
                None => return self.err("expected `{`"),
                Some(t) if t.kind == Kind::Punct && t.s == "{" => return Ok(()),
                Some(t) if t.kind == Kind::Punct && t.s == "(" => self.skip_delim("(", ")")?,
                Some(t) if t.kind == Kind::Punct && t.s == "[" => self.skip_delim("[", "]")?,
                Some(_) => self.i += 1,
            }
        }
    }

    fn skip_to_semi_or_block(&mut self) -> R<()> {
        loop {
            match self.peek() {
                None => return self.err("expected `;` or `{`"),
                Some(t) if t.kind == Kind::Punct && t.s == ";" => {
                    self.i += 1;
                    return Ok(());
                }
                Some(t) if t.kind == Kind::Punct && t.s == "{" => return self.skip_delim("{", "}"),
                Some(t) if t.kind == Kind::Punct && t.s == "(" => self.skip_delim("(", ")")?,
                Some(t) if t.kind == Kind::Punct && t.s == "[" => self.skip_delim("[", "]")?,
                Some(_) => self.i += 1,
            }
        }
    }

    fn eat_pub(&mut self) {
        if self.eat_id("pub") && self.eat_p("(") {
            let mut depth = 1usize;
            while depth > 0 && self.i < self.t.len() {
                if self.eat_p("(") {
                    depth += 1;
                } else if self.eat_p(")") {
                    depth -= 1;
                } else {
                    self.i += 1;
                }
            }
        }
    }

    fn item(&mut self, f: &mut File, owner: Option<&str>) -> R<()> {
        self.skip_attrs()?;
        self.eat_pub();
        let line = self.line();
        if self.eat_id("fn") {
            let name = self.ident()?;
            let mut unsupported = None;
            let mut generics = Vec::new();
            if self.is_p("<") {
                (generics, unsupported) = self.generics()?;
            }
            self.expect_p("(")?;
            let mut params = Vec::new();
            while !self.is_p(")") {
                // `self`, `&self`, `&mut self`, `mut self`
                let save = self.i;
                let by_ref = self.eat_p("&");
                if by_ref && self.peek().is_some_and(|t| t.kind == Kind::Life) {
                    self.i += 1;
                }
                let changes = self.eat_id("mut");
                if self.eat_id("self") {
                    let ty = match (by_ref, changes) {
                        (true, true) => Ty::RefMut(Box::new(Ty::Other)),
                        (true, false) => Ty::Ref(Box::new(Ty::Other)),
                        _ => Ty::Other,
                    };
                    params.push((Pat::Bind("self".into(), None), ty));
                } else {
                    self.i = save;
                    let changes = self.is_id("mut");
                    let pat = self.pat()?;
                    self.expect_p(":")?;
                    let ty = self.ty()?;
                    if changes && matches!(ty, Ty::RefMut(_)) {
                        unsupported = Some("a `mut` parameter that is a `&mut`: it can be made to point elsewhere");
                    }
                    params.push((pat, ty));
                }
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(")")?;
            let ret = if self.eat_p("->") { Some(self.ty()?) } else { None };
            if self.is_id("where") {
                self.skip_to_block()?;
            }
            if ret.as_ref().is_some_and(hands_out_a_reference) {
                unsupported = Some("a function that returns a `&mut`");
            }
            let body = self.block()?;
            let func = Func { name, generics, params, ret, body, line, unsupported };
            match owner {
                Some(o) => f.methods.push((o.to_string(), func)),
                None => f.funcs.push(func),
            }
            return Ok(());
        }
        if self.eat_id("const") {
            let name = self.ident()?;
            self.expect_p(":")?;
            let ty = self.ty()?;
            self.expect_p("=")?;
            let e = self.expr(false)?;
            self.expect_p(";")?;
            // An associated constant is found as `Type::NAME`.
            f.consts.push((owner.map_or(name.clone(), |o| format!("{o}::{name}")), ty, e));
            return Ok(());
        }
        if owner.is_none() && self.eat_id("type") {
            let name = self.ident()?;
            if self.is_p("<") {
                self.skip_angles()?;
                self.skip_to_semi_or_block()?;
                return Ok(());
            }
            self.expect_p("=")?;
            let ty = self.ty()?;
            self.expect_p(";")?;
            f.type_aliases.push((name, ty));
            return Ok(());
        }
        if owner.is_some() {
            return self.un("this item inside an impl block");
        }
        if self.eat_id("struct") {
            let name = self.ident()?;
            self.eat_lifetimes();
            if self.is_p("<") {
                self.skip_angles()?;
            }
            if self.eat_id("where") {
                while !self.is_p("{") && !self.is_p(";") && !self.is_p("(") && self.i < self.t.len() {
                    self.i += 1;
                }
            }
            if self.eat_p(";") {
                f.structs.push((name, Some(Vec::new())));
            } else if self.eat_p("(") {
                let mut tys = Vec::new();
                while !self.is_p(")") {
                    self.eat_pub();
                    tys.push(self.ty()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_p(")")?;
                self.expect_p(";")?;
                f.field_tys.push((name.clone(), tys));
                f.structs.push((name, None));
            } else {
                self.expect_p("{")?;
                let (mut fields, mut tys) = (Vec::new(), Vec::new());
                while !self.is_p("}") {
                    self.skip_attrs()?;
                    self.eat_pub();
                    fields.push(self.ident()?);
                    self.expect_p(":")?;
                    tys.push(self.ty()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_p("}")?;
                f.field_tys.push((name.clone(), tys));
                f.structs.push((name, Some(fields)));
            }
            return Ok(());
        }
        if self.eat_id("enum") {
            let name = self.ident()?;
            self.eat_lifetimes();
            if self.is_p("<") {
                self.skip_angles()?;
            }
            if self.eat_id("where") {
                while !self.is_p("{") && self.i < self.t.len() {
                    self.i += 1;
                }
            }
            self.expect_p("{")?;
            let mut variants = Vec::new();
            while !self.is_p("}") {
                self.skip_attrs()?;
                let v = self.ident()?;
                let kind = if self.eat_p("(") {
                    let mut tys = Vec::new();
                    while !self.is_p(")") {
                        tys.push(self.ty()?);
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p(")")?;
                    let n = tys.len();
                    f.field_tys.push((format!("{name}::{v}"), tys));
                    VariantKind::Tuple(n)
                } else if self.eat_p("{") {
                    let (mut names, mut tys) = (Vec::new(), Vec::new());
                    while !self.is_p("}") {
                        names.push(self.ident()?);
                        self.expect_p(":")?;
                        tys.push(self.ty()?);
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p("}")?;
                    f.field_tys.push((format!("{name}::{v}"), tys));
                    VariantKind::Named(names)
                } else {
                    VariantKind::Unit
                };
                if self.is_p("=") {
                    return self.un("an enum variant with a number");
                }
                variants.push((v, kind));
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("}")?;
            f.enums.push((name, variants));
            return Ok(());
        }
        if self.eat_id("type") {
            return self.un("a type alias");
        }
        if self.eat_id("impl") {
            self.eat_lifetimes();
            if self.is_p("<") {
                self.skip_angles()?;
                self.skip_to_and_over_block()?;
                return Ok(());
            }
            let name = self.ident()?;
            self.eat_lifetimes();
            if self.is_p("<") {
                self.skip_angles()?;
                self.skip_to_and_over_block()?;
                return Ok(());
            }
            self.expect_p("{")?;
            while !self.is_p("}") {
                self.item(f, Some(&name))?;
            }
            self.expect_p("}")?;
            return Ok(());
        }
        if owner.is_none() && self.eat_id("use") {
            let root = self.ident()?;
            if root == "types" {
                self.expect_p("::")?;
                if self.eat_p("{") {
                    while !self.is_p("}") {
                        let _ = self.ident()?;
                        if self.eat_id("as") {
                            let _ = self.ident()?;
                        }
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p("}")?;
                } else if !self.eat_p("*") {
                    let _ = self.ident()?;
                    if self.eat_id("as") {
                        let _ = self.ident()?;
                    }
                }
                self.expect_p(";")?;
                return Ok(());
            }
            if root != "helpers" && root != "super" {
                return self.un("a `use` item outside `helpers::`");
            }
            self.expect_p("::")?;
            let stem = self.ident()?;
            self.expect_p("::")?;
            if self.eat_p("{") {
                while !self.is_p("}") {
                    let item = self.ident()?;
                    let local = if self.eat_id("as") { self.ident()? } else { item.clone() };
                    f.imports.push((local, stem.clone(), item));
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect_p("}")?;
            } else if self.eat_p("*") {
                f.imports.push(("*".to_string(), stem, "*".to_string()));
            } else {
                let item = self.ident()?;
                let local = if self.eat_id("as") { self.ident()? } else { item.clone() };
                f.imports.push((local, stem, item));
            }
            self.expect_p(";")?;
            return Ok(());
        }
        let found = self.peek().map_or(String::new(), |t| t.s.to_string());
        self.err(format!("expected an item, found `{found}`"))
    }

    /// One level further in, for as long as `f` reads.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= MAX_DEPTH {
            return self.un(&format!("code nested more than {MAX_DEPTH} deep"));
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn ty(&mut self) -> R<Ty> {
        self.nested(Self::ty_inner)
    }

    fn ty_inner(&mut self) -> R<Ty> {
        if self.eat_p("&") {
            if self.peek().is_some_and(|t| t.kind == Kind::Life) {
                self.i += 1;
            }
            let is_mut = self.eat_id("mut");
            let inner = Box::new(self.ty()?);
            return Ok(if is_mut { Ty::RefMut(inner) } else { Ty::Ref(inner) });
        }
        if self.eat_p("(") {
            let mut v = Vec::new();
            while !self.is_p(")") {
                v.push(self.ty()?);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(")")?;
            return Ok(Ty::Tuple(v));
        }
        if self.eat_p("[") {
            let inner = Box::new(self.ty()?);
            let fixed = self.eat_p(";");
            if fixed {
                self.expr(false)?;
            }
            self.expect_p("]")?;
            return Ok(if fixed { Ty::Array(inner) } else { Ty::Slice(inner) });
        }
        if self.eat_id("_") {
            return Ok(Ty::Infer);
        }
        if self.eat_id("impl") || self.eat_id("dyn") {
            // `impl Fn(i64) -> i64`: read past it.
            self.ty()?;
            while self.eat_p("+") {
                self.ty()?;
            }
            return Ok(Ty::Other);
        }
        let mut name = self.ident()?;
        while self.eat_p("::") {
            name = self.ident()?;
        }
        let mut args = Vec::new();
        if self.eat_p("<") {
            while !self.is_p(">") {
                if self.peek().is_some_and(|t| t.kind == Kind::Life) {
                    self.i += 1;
                } else {
                    args.push(self.ty()?);
                }
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(">")?;
        } else if self.is_p("(") && matches!(name.as_str(), "Fn" | "FnMut" | "FnOnce") {
            self.i += 1;
            while !self.is_p(")") {
                self.ty()?;
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(")")?;
            if self.eat_p("->") {
                self.ty()?;
            }
            return Ok(Ty::Other);
        }
        Ok(Ty::Path(name, args))
    }

    fn pat(&mut self) -> R<Pat> {
        self.eat_p("|");
        let first = self.pat_one()?;
        // `|` between patterns, not the `|` that closes a closure's parameters: callers that
        // parse closure parameters use `pat_one`.
        if !self.is_p("|") || self.is_pp("|", "|") {
            return Ok(first);
        }
        let mut alts = vec![first];
        while self.is_p("|") && !self.is_pp("|", "|") {
            self.i += 1;
            alts.push(self.pat_one()?);
        }
        Ok(Pat::Or(alts))
    }

    fn pat_lit(&mut self) -> R<Option<Lit>> {
        let neg = self.is_p("-") && self.at(1).is_some_and(|t| t.kind == Kind::Num);
        if neg {
            self.i += 1;
        }
        match self.peek() {
            Some(t) if matches!(t.kind, Kind::Num | Kind::Lit) => {
                let mut l = lit_of(t)?;
                self.i += 1;
                if let (true, Lit::Int(n, _)) = (neg, &mut l) {
                    *n = -*n;
                } else if let (true, Lit::Float(f)) = (neg, &mut l) {
                    *f = -*f;
                }
                Ok(Some(l))
            }
            Some(t) if t.kind == Kind::Ident && (t.s == "true" || t.s == "false") => {
                let b = t.s == "true";
                self.i += 1;
                Ok(Some(Lit::Bool(b)))
            }
            _ => Ok(None),
        }
    }

    fn pat_one(&mut self) -> R<Pat> {
        self.nested(Self::pat_one_inner)
    }

    fn pat_one_inner(&mut self) -> R<Pat> {
        if self.eat_id("_") {
            return Ok(Pat::Wild);
        }
        if self.is_p("..") && !self.at(1).is_some_and(|t| matches!(t.kind, Kind::Num | Kind::Lit)) {
            self.i += 1;
            return Ok(Pat::Rest);
        }
        if self.eat_p("&") {
            self.eat_id("mut");
            return Ok(Pat::Ref(Box::new(self.pat_one()?)));
        }
        if self.eat_p("(") {
            let mut v = Vec::new();
            let mut trailing = false;
            while !self.is_p(")") {
                v.push(self.pat()?);
                trailing = self.eat_p(",");
                if !trailing {
                    break;
                }
            }
            self.expect_p(")")?;
            if v.len() == 1 && !trailing && !matches!(v[0], Pat::Rest) {
                return Ok(v.pop().unwrap());
            }
            return Ok(Pat::Tuple(v));
        }
        if self.eat_p("[") {
            let mut v = Vec::new();
            while !self.is_p("]") {
                v.push(self.pat()?);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("]")?;
            return Ok(Pat::Slice(v));
        }
        if self.is_p("..=") {
            self.i += 1;
            let hi = self.pat_lit()?;
            return Ok(Pat::Range(None, hi, true));
        }
        if let Some(lo) = self.pat_lit()? {
            if self.is_p("..=") || self.is_p("..") {
                let inclusive = self.is_p("..=");
                self.i += 1;
                let hi = self.pat_lit()?;
                return Ok(Pat::Range(Some(lo), hi, inclusive));
            }
            return Ok(Pat::Lit(lo));
        }
        let by_ref = self.eat_id("ref");
        let mutable = self.eat_id("mut");
        if by_ref && mutable {
            return self.un("`ref mut` in a pattern");
        }
        let mut path = vec![self.ident()?];
        while self.eat_p("::") {
            path.push(self.ident()?);
        }
        if self.is_p("(") && !by_ref && !mutable {
            self.i += 1;
            let mut v = Vec::new();
            while !self.is_p(")") {
                v.push(self.pat()?);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(")")?;
            return Ok(Pat::TupleStruct(path, v));
        }
        if self.is_p("{") && !by_ref && !mutable && path.last().is_some_and(|s| s.starts_with(|c: char| c.is_ascii_uppercase())) {
            self.i += 1;
            let mut fields = Vec::new();
            while !self.is_p("}") {
                if self.eat_p("..") {
                    break;
                }
                let f_ref = self.eat_id("ref");
                let f_mut = self.eat_id("mut");
                if f_ref && f_mut {
                    return self.un("`ref mut` in a pattern");
                }
                let name = self.ident()?;
                let p = if self.eat_p(":") { self.pat()? } else { Pat::Bind(name.clone(), None) };
                fields.push((name, p));
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("}")?;
            return Ok(Pat::Struct(path, fields));
        }
        if path.len() > 1 {
            return Ok(Pat::Path(path));
        }
        let name = path.pop().unwrap();
        if self.eat_p("@") {
            return Ok(Pat::Bind(name, Some(Box::new(self.pat_one()?))));
        }
        // A lone name is a binding unless it names a constant or a unit value; the evaluator
        // knows which names those are.
        Ok(Pat::Bind(name, None))
    }

    pub fn block(&mut self) -> R<Block> {
        self.nested(Self::block_inner)
    }

    fn block_inner(&mut self) -> R<Block> {
        self.expect_p("{")?;
        let mut stmts = Vec::new();
        while !self.is_p("}") {
            if self.eat_p(";") {
                continue;
            }
            self.skip_attrs()?;
            if self.eat_id("let") {
                let pat = self.pat()?;
                let ty = if self.eat_p(":") { Some(self.ty()?) } else { None };
                let init = if self.eat_p("=") { Some(self.expr(false)?) } else { None };
                let els = if self.eat_id("else") { Some(self.block()?) } else { None };
                self.expect_p(";")?;
                stmts.push(Stmt::Let(pat, ty, init, els));
                continue;
            }
            if self.is_id("const") {
                self.i += 1;
                let name = self.ident()?;
                self.expect_p(":")?;
                let ty = self.ty()?;
                self.expect_p("=")?;
                let e = self.expr(false)?;
                self.expect_p(";")?;
                self.inner_consts.push(name.clone());
                stmts.push(Stmt::Let(Pat::Bind(name, None), Some(ty), Some(e), None));
                continue;
            }
            if self.is_id("fn") || self.is_id("struct") || self.is_id("enum") || self.is_id("impl") {
                if !self.is_id("impl") {
                    let Some(name) = self.at(1).filter(|t| t.kind == Kind::Ident).map(|t| t.s.to_string()) else { return self.err("expected a name") };
                    let line = self.line();
                    self.inner.nested.push((name, line));
                }
                let mut into = std::mem::take(&mut self.inner);
                let r = self.item(&mut into, None);
                // Items inside this one were put aside while it was read.
                let deeper = std::mem::replace(&mut self.inner, into);
                r?;
                if !deeper.nested.is_empty() {
                    return self.un("an item inside a function inside a function");
                }
                continue;
            }
            let block_like = self.is_id("if") || self.is_id("match") || self.is_id("for") || self.is_p("{");
            let e = self.expr(false)?;
            if self.eat_p(";") {
                stmts.push(Stmt::Expr(e, true));
            } else if self.is_p("}") {
                stmts.push(Stmt::Expr(e, false));
            } else if block_like {
                stmts.push(Stmt::Expr(e, true));
            } else {
                let found = self.peek().map_or(String::new(), |t| t.s.to_string());
                return self.err(format!("expected `;` or `}}`, found `{found}`"));
            }
        }
        self.expect_p("}")?;
        Ok(Block { stmts })
    }

    /// `no_struct`: in the condition of `if`, `match` and `for`, a `{` starts the block, not a struct literal.
    pub fn expr(&mut self, no_struct: bool) -> R<Expr> {
        self.nested(|p| p.expr_inner(no_struct))
    }

    fn expr_inner(&mut self, no_struct: bool) -> R<Expr> {
        let lhs = self.range(no_struct)?;
        if self.is_p("=") && !self.is_pp("=", "=") {
            self.i += 1;
            let rhs = self.expr(no_struct)?;
            return Ok(Expr::Assign(Box::new(lhs), None, Box::new(rhs)));
        }
        if let Some((op, n)) = self.assign_op() {
            self.i += n;
            let rhs = self.expr(no_struct)?;
            return Ok(Expr::Assign(Box::new(lhs), Some(op), Box::new(rhs)));
        }
        Ok(lhs)
    }

    /// `+=` and friends: the operator and how many tokens it takes.
    fn assign_op(&self) -> Option<(BinOp, usize)> {
        let t = self.peek()?;
        if t.kind != Kind::Punct {
            return None;
        }
        let one = match t.s {
            "+" => BinOp::Add,
            "-" => BinOp::Sub,
            "*" => BinOp::Mul,
            "/" => BinOp::Div,
            "%" => BinOp::Rem,
            "&" => BinOp::BitAnd,
            "|" => BinOp::BitOr,
            "^" => BinOp::BitXor,
            "<" if self.is_p_at(1, "<") && self.glued(0) && self.is_p_at(2, "=") && self.glued(1) => return Some((BinOp::Shl, 3)),
            ">" if self.is_p_at(1, ">") && self.glued(0) && self.is_p_at(2, "=") && self.glued(1) => return Some((BinOp::Shr, 3)),
            _ => return None,
        };
        (self.is_p_at(1, "=") && self.glued(0) && !(self.is_p_at(2, "=") && self.glued(1))).then_some((one, 2))
    }

    fn starts_expr(&self, no_struct: bool) -> bool {
        match self.peek() {
            None => false,
            Some(t) => match t.kind {
                Kind::Punct => matches!(t.s, "(" | "[" | "-" | "!" | "*" | "&" | "|") || (t.s == "{" && !no_struct),
                Kind::Ident => !matches!(t.s, "else" | "as"),
                _ => true,
            },
        }
    }

    fn range(&mut self, no_struct: bool) -> R<Expr> {
        if self.is_p("..") || self.is_p("..=") {
            let inclusive = self.is_p("..=");
            self.i += 1;
            let hi = if self.starts_expr(no_struct) { Some(Box::new(self.binary(3, no_struct)?)) } else { None };
            return Ok(Expr::Range(None, hi, inclusive));
        }
        let lo = self.binary(3, no_struct)?;
        if self.is_p("..") || self.is_p("..=") {
            let inclusive = self.is_p("..=");
            self.i += 1;
            let hi = if self.starts_expr(no_struct) { Some(Box::new(self.binary(3, no_struct)?)) } else { None };
            return Ok(Expr::Range(Some(Box::new(lo)), hi, inclusive));
        }
        Ok(lo)
    }

    /// The binary operator here: which, how tightly it binds, how many tokens it takes.
    fn bin_op(&self) -> Option<(BinOp, u8, usize)> {
        let t = self.peek()?;
        if t.kind != Kind::Punct {
            return None;
        }
        let next_eq = self.is_p_at(1, "=") && self.glued(0);
        let two = |b: &str| self.is_p_at(1, b) && self.glued(0);
        Some(match t.s {
            "|" if two("|") => (BinOp::Or, 3, 2),
            "&" if two("&") => (BinOp::And, 4, 2),
            "=" if next_eq => (BinOp::Eq, 5, 2),
            "!" if next_eq => (BinOp::Ne, 5, 2),
            "<" if two("<") => {
                if self.is_p_at(2, "=") && self.glued(1) {
                    return None;
                }
                (BinOp::Shl, 9, 2)
            }
            ">" if two(">") => {
                if self.is_p_at(2, "=") && self.glued(1) {
                    return None;
                }
                (BinOp::Shr, 9, 2)
            }
            "<" if next_eq => (BinOp::Le, 5, 2),
            ">" if next_eq => (BinOp::Ge, 5, 2),
            "<" => (BinOp::Lt, 5, 1),
            ">" => (BinOp::Gt, 5, 1),
            _ if next_eq => return None,
            "|" => (BinOp::BitOr, 6, 1),
            "^" => (BinOp::BitXor, 7, 1),
            "&" => (BinOp::BitAnd, 8, 1),
            "+" => (BinOp::Add, 10, 1),
            "-" => (BinOp::Sub, 10, 1),
            "*" => (BinOp::Mul, 11, 1),
            "/" => (BinOp::Div, 11, 1),
            "%" => (BinOp::Rem, 11, 1),
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8, no_struct: bool) -> R<Expr> {
        let mut lhs = self.unary(no_struct)?;
        let mut links = 0;
        loop {
            links += 1;
            if links > MAX_LINKS {
                return self.un(&format!("more than {MAX_LINKS} operators in a row"));
            }
            if self.is_id("as") && min <= 12 {
                self.i += 1;
                let ty = self.ty()?;
                lhs = Expr::Cast(Box::new(lhs), ty);
                continue;
            }
            let Some((op, prec, n)) = self.bin_op() else { break };
            if prec < min {
                break;
            }
            self.i += n;
            let rhs = self.binary(prec + 1, no_struct)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn unary(&mut self, no_struct: bool) -> R<Expr> {
        self.nested(|p| p.unary_inner(no_struct))
    }

    fn unary_inner(&mut self, no_struct: bool) -> R<Expr> {
        if self.eat_p("-") {
            return Ok(Expr::Neg(Box::new(self.unary_cast(no_struct)?)));
        }
        if self.eat_p("!") {
            return Ok(Expr::Not(Box::new(self.unary_cast(no_struct)?)));
        }
        if self.eat_p("*") {
            return Ok(Expr::Deref(Box::new(self.unary_cast(no_struct)?)));
        }
        if self.eat_p("&") {
            let mutable = self.eat_id("mut");
            let inner = Box::new(self.unary_cast(no_struct)?);
            return Ok(if mutable { Expr::RefMut(inner) } else { Expr::Ref(inner) });
        }
        let moves = self.is_id("move") && self.is_p_at(1, "|");
        if moves {
            self.i += 1;
        }
        if self.is_p("|") {
            self.i += 1;
            let (mut params, mut tys) = (Vec::new(), Vec::new());
            while !self.is_p("|") {
                let p = self.pat_one()?;
                tys.push(if self.eat_p(":") { Some(self.ty()?) } else { None });
                params.push(p);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("|")?;
            let ret = if self.eat_p("->") { Some(self.ty()?) } else { None };
            let body = if ret.is_some() { Expr::Block(self.block()?) } else { self.expr(no_struct)? };
            return Ok(Expr::Closure(params, tys, ret, Box::new(body), moves));
        }
        if self.eat_id("let") {
            let pat = self.pat()?;
            self.expect_p("=")?;
            let e = self.binary(5, true)?;
            return Ok(Expr::Let(pat, Box::new(e)));
        }
        self.postfix(no_struct)
    }

    /// The operand of a prefix operator. `-x as u8` is `(-x) as u8`, so casts are left to the caller.
    fn unary_cast(&mut self, no_struct: bool) -> R<Expr> {
        self.unary(no_struct)
    }

    fn args(&mut self) -> R<Vec<Expr>> {
        self.expect_p("(")?;
        let mut v = Vec::new();
        while !self.is_p(")") {
            v.push(self.expr(false)?);
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_p(")")?;
        Ok(v)
    }

    fn turbofish(&mut self) -> R<Vec<Ty>> {
        let mut v = Vec::new();
        if self.is_p("::") && self.is_p_at(1, "<") {
            self.i += 2;
            while !self.is_p(">") {
                v.push(self.ty()?);
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p(">")?;
        }
        Ok(v)
    }

    fn postfix(&mut self, no_struct: bool) -> R<Expr> {
        let e = self.primary(no_struct)?;
        self.postfix_from(e)
    }

    fn postfix_from(&mut self, mut e: Expr) -> R<Expr> {
        let mut links = 0;
        loop {
            links += 1;
            if links > MAX_LINKS {
                return self.un(&format!("more than {MAX_LINKS} calls, fields or `?` in a row"));
            }
            let block_expr = matches!(e, Expr::Block(_) | Expr::If(..) | Expr::Match(..) | Expr::For(..));
            if self.eat_p("?") {
                e = Expr::Try(Box::new(e));
            } else if self.is_p(".") {
                self.i += 1;
                match self.peek() {
                    Some(t) if t.kind == Kind::Num => {
                        // `pair.0.1` reaches the lexer as the number `0.1`.
                        let parts: Vec<String> = t.s.split('.').map(str::to_string).collect();
                        self.i += 1;
                        for p in parts {
                            e = Expr::Field(Box::new(e), p);
                        }
                    }
                    _ => {
                        let name = self.ident()?;
                        let generics = self.turbofish()?;
                        if self.is_p("(") {
                            let args = self.args()?;
                            e = Expr::Method(Box::new(e), name, generics, args);
                        } else {
                            e = Expr::Field(Box::new(e), name);
                        }
                    }
                }
            } else if !block_expr && self.is_p("(") {
                let args = self.args()?;
                e = Expr::Call(Box::new(e), args);
            } else if !block_expr && self.eat_p("[") {
                let idx = self.expr(false)?;
                self.expect_p("]")?;
                e = Expr::Index(Box::new(e), Box::new(idx));
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn block_expr(&mut self) -> R<Expr> {
        if self.is_p("{") {
            Ok(Expr::Block(self.block()?))
        } else if self.eat_id("if") {
            self.if_expr()
        } else if self.eat_id("match") {
            self.match_expr()
        } else if self.eat_id("for") {
            let pat = self.pat()?;
            if !self.eat_id("in") {
                return self.err("expected `in`");
            }
            let it = self.expr(true)?;
            let body = self.block()?;
            Ok(Expr::For(pat, Box::new(it), body))
        } else {
            self.expr(false)
        }
    }

    fn match_expr(&mut self) -> R<Expr> {
        let scrutinee = self.expr(true)?;
        self.expect_p("{")?;
        let mut arms = Vec::new();
        while !self.is_p("}") {
            self.skip_attrs()?;
            let pat = self.pat()?;
            let guard = if self.eat_id("if") { Some(self.expr(true)?) } else { None };
            self.expect_p("=>")?;
            let body = if self.is_p("{") || self.is_id("if") || self.is_id("match") || self.is_id("for") {
                let e = self.block_expr()?;
                if self.is_p(".") || self.is_p("?") { self.postfix_from(e)? } else { e }
            } else {
                self.expr(false)?
            };
            arms.push((pat, guard, body));
            self.eat_p(",");
        }
        self.expect_p("}")?;
        Ok(Expr::Match(Box::new(scrutinee), arms))
    }

    fn if_expr(&mut self) -> R<Expr> {
        // An `else if` is an `if` inside the `else`: a long chain of them is a deep tree.
        self.nested(Self::if_expr_inner)
    }

    fn if_expr_inner(&mut self) -> R<Expr> {
        let cond = self.expr(true)?;
        let then = self.block()?;
        let els = if self.eat_id("else") { Some(Box::new(if self.eat_id("if") { self.if_expr()? } else { Expr::Block(self.block()?) })) } else { None };
        Ok(Expr::If(Box::new(cond), then, els))
    }

    fn primary(&mut self, no_struct: bool) -> R<Expr> {
        let Some(t) = self.peek().copied() else { return self.err("expected an expression, found the end of the file") };
        match t.kind {
            Kind::Num | Kind::Lit => {
                self.i += 1;
                Ok(Expr::Lit(lit_of(&t)?))
            }
            Kind::Life => self.un("a loop label"),
            Kind::Punct => match t.s {
                "(" => {
                    self.i += 1;
                    let mut v = Vec::new();
                    let mut trailing = false;
                    while !self.is_p(")") {
                        v.push(self.expr(false)?);
                        trailing = self.eat_p(",");
                        if !trailing {
                            break;
                        }
                    }
                    self.expect_p(")")?;
                    if v.len() == 1 && !trailing { Ok(v.pop().unwrap()) } else { Ok(Expr::Tuple(v)) }
                }
                "[" => {
                    self.i += 1;
                    let mut v = Vec::new();
                    while !self.is_p("]") {
                        v.push(self.expr(false)?);
                        if v.len() == 1 && self.eat_p(";") {
                            let n = self.expr(false)?;
                            self.expect_p("]")?;
                            return Ok(Expr::Repeat(Box::new(v.pop().unwrap()), Box::new(n), true));
                        }
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect_p("]")?;
                    Ok(Expr::Array(v, true))
                }
                "{" => Ok(Expr::Block(self.block()?)),
                other => self.err(format!("expected an expression, found `{other}`")),
            },
            Kind::Ident => match t.s {
                "true" | "false" => {
                    self.i += 1;
                    Ok(Expr::Lit(Lit::Bool(t.s == "true")))
                }
                "if" => {
                    self.i += 1;
                    self.if_expr()
                }
                "match" => {
                    self.i += 1;
                    self.match_expr()
                }
                "for" => {
                    self.i += 1;
                    let pat = self.pat()?;
                    if !self.eat_id("in") {
                        return self.err("expected `in`");
                    }
                    let it = self.expr(true)?;
                    let body = self.block()?;
                    Ok(Expr::For(pat, Box::new(it), body))
                }
                "return" => {
                    self.i += 1;
                    let v = if self.starts_expr(no_struct) { Some(Box::new(self.expr(no_struct)?)) } else { None };
                    Ok(Expr::Return(v))
                }
                "break" => {
                    self.i += 1;
                    if self.starts_expr(no_struct) || self.peek().is_some_and(|t| t.kind == Kind::Life) {
                        return self.un("break with a value or a label");
                    }
                    Ok(Expr::Break)
                }
                "continue" => {
                    self.i += 1;
                    Ok(Expr::Continue)
                }
                _ => self.path_expr(no_struct),
            },
        }
    }

    fn path_expr(&mut self, no_struct: bool) -> R<Expr> {
        let line = self.line();
        let mut path = vec![self.ident()?];
        let mut generics = Vec::new();
        loop {
            if self.is_p("::") && self.is_p_at(1, "<") {
                generics = self.turbofish()?;
            } else if self.is_p("::") {
                self.i += 1;
                path.push(self.ident()?);
            } else {
                break;
            }
        }
        if path.len() == 1 && self.is_p("!") && (self.is_p_at(1, "(") || self.is_p_at(1, "[")) {
            let close = if self.is_p_at(1, "(") { ")" } else { "]" };
            self.i += 2;
            let e = match path[0].as_str() {
                "format" => {
                    let Some(Lit::Str(fmt)) = self.peek().filter(|t| t.kind == Kind::Lit).map(lit_of).transpose()? else {
                        return self.err("format! needs a string literal first");
                    };
                    self.i += 1;
                    let pieces = parse_format(&fmt, line)?;
                    let (mut pos, mut named) = (Vec::new(), Vec::new());
                    while self.eat_p(",") {
                        if self.is_p(close) {
                            break;
                        }
                        let is_named = self.peek().is_some_and(|t| t.kind == Kind::Ident) && self.is_p_at(1, "=") && !(self.is_p_at(2, "=") && self.glued(1));
                        if is_named {
                            let name = self.ident()?;
                            self.i += 1;
                            named.push((name, self.expr(false)?));
                        } else {
                            pos.push(self.expr(false)?);
                        }
                    }
                    Expr::Format(pieces, pos, named)
                }
                "vec" => {
                    let mut v = Vec::new();
                    let mut repeat = None;
                    while !self.is_p(close) {
                        v.push(self.expr(false)?);
                        if v.len() == 1 && self.eat_p(";") {
                            repeat = Some(self.expr(false)?);
                            break;
                        }
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    match repeat {
                        Some(n) => Expr::Repeat(Box::new(v.pop().unwrap()), Box::new(n), false),
                        None => Expr::Array(v, false),
                    }
                }
                "matches" => {
                    let e = self.expr(false)?;
                    self.expect_p(",")?;
                    let pat = self.pat()?;
                    let guard = if self.eat_id("if") { Some(Box::new(self.expr(false)?)) } else { None };
                    self.eat_p(",");
                    Expr::Matches(Box::new(e), pat, guard)
                }
                other => return self.err(format!("unsupported: the macro `{other}!`")),
            };
            self.expect_p(close)?;
            return Ok(e);
        }
        let type_like = path.last().is_some_and(|s| s.starts_with(|c: char| c.is_ascii_uppercase()));
        if self.is_p("{") && !no_struct && type_like && !is_keyword_start(&path[0]) {
            self.i += 1;
            let mut fields = Vec::new();
            let mut base = None;
            while !self.is_p("}") {
                if self.eat_p("..") {
                    base = Some(Box::new(self.expr(false)?));
                    break;
                }
                let name = match self.peek() {
                    Some(t) if t.kind == Kind::Num => {
                        let s = t.s.to_string();
                        self.i += 1;
                        s
                    }
                    _ => self.ident()?,
                };
                let value = if self.eat_p(":") { self.expr(false)? } else { Expr::Path(vec![name.clone()], Vec::new()) };
                fields.push((name, value));
                if !self.eat_p(",") {
                    break;
                }
            }
            self.expect_p("}")?;
            return Ok(Expr::Struct(path, fields, base));
        }
        Ok(Expr::Path(path, generics))
    }
}
