//! Zero-dependency, guaranteed-linear-time (Thompson NFA / PikeVM) regular expression engine.
//!
//! Unlike backtracking engines, execution time is strictly bounded by `O(len(haystack) * states)`
//! so adversarial inputs or wide bounded repeats like `{0,60}` can never hang or ReDoS.

const MAX_PATTERN_BYTES: usize = 4_096;
const MAX_STATES: usize = 4_096;
const MAX_CAPTURES: usize = 32;
const MAX_REPEAT: usize = 256;

/// One matched span returned by [`Regex::find`] or [`Regex::find_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexMatch {
    /// Start byte offset in the haystack.
    pub start: usize,
    /// End byte offset in the haystack (exclusive).
    pub end: usize,
    /// Matched substring.
    pub text: String,
}

/// A compiled linear-time regular expression.
#[derive(Debug, Clone)]
pub struct Regex {
    insts: Vec<Inst>,
    num_caps: usize,
}

#[derive(Debug, Clone)]
enum Inst {
    Char(char, bool),
    Any { dotall: bool },
    Class(CharClass),
    Assert(AssertKind),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Match,
}

#[derive(Debug, Clone, Copy)]
enum AssertKind {
    StartText,
    EndText,
    StartLine,
    EndLine,
    WordBoundary,
    NotWordBoundary,
}

#[derive(Debug, Clone)]
struct CharClass {
    negated: bool,
    ignore_case: bool,
    items: Vec<ClassItem>,
}

#[derive(Debug, Clone)]
enum ClassItem {
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

impl CharClass {
    fn matches(&self, c: char) -> bool {
        let hit = self.items.iter().any(|it| match *it {
            ClassItem::Range(lo, hi) => {
                if self.ignore_case {
                    let cl = c.to_lowercase().next().unwrap_or(c);
                    let cu = c.to_uppercase().next().unwrap_or(c);
                    (cl >= lo && cl <= hi) || (cu >= lo && cu <= hi) || (c >= lo && c <= hi)
                } else {
                    c >= lo && c <= hi
                }
            }
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::NotDigit => !c.is_ascii_digit(),
            ClassItem::Word => is_word_char(c),
            ClassItem::NotWord => !is_word_char(c),
            ClassItem::Space => c.is_whitespace(),
            ClassItem::NotSpace => !c.is_whitespace(),
        });
        if self.negated { !hit } else { hit }
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Regex {
    /// Compile a regular expression pattern. Returns `Err` if the pattern is invalid or exceeds
    /// safety bounds (4 KB pattern, 4,096 NFA states, 32 capture groups, `{m,n}` up to 256).
    pub fn new(pattern: &str) -> Result<Regex, String> {
        if pattern.len() > MAX_PATTERN_BYTES {
            return Err(format!("regex pattern exceeds {MAX_PATTERN_BYTES} bytes"));
        }
        let mut p = Parser::new(pattern);
        let ast = p.parse_alt()?;
        if p.pos < p.chars.len() {
            return Err(format!("regex: unexpected `{}` at char {}", p.chars[p.pos], p.pos));
        }
        let mut c = Compiler { insts: Vec::new() };
        c.emit(Inst::Save(0))?;
        c.compile(&ast)?;
        c.emit(Inst::Save(1))?;
        c.emit(Inst::Match)?;
        Ok(Regex { insts: c.insts, num_caps: p.num_caps })
    }

    /// True when the pattern matches anywhere in `haystack`.
    pub fn is_match(&self, haystack: &str) -> bool {
        self.find_at(haystack, 0).is_some()
    }

    /// Find the leftmost-first match in `haystack`.
    pub fn find(&self, haystack: &str) -> Option<RegexMatch> {
        let caps = self.find_at(haystack, 0)?;
        let (start, end) = (caps[0]?, caps[1]?);
        Some(RegexMatch { start, end, text: haystack[start..end].to_string() })
    }

    /// Find all non-overlapping matches in `haystack`.
    pub fn find_all(&self, haystack: &str) -> Vec<RegexMatch> {
        let mut out = Vec::new();
        let mut pos = 0;
        while pos <= haystack.len() {
            let Some(caps) = self.find_at(haystack, pos) else {
                break;
            };
            let (Some(start), Some(end)) = (caps[0], caps[1]) else {
                break;
            };
            out.push(RegexMatch { start, end, text: haystack[start..end].to_string() });
            if end > pos {
                pos = end;
            } else if pos < haystack.len() {
                pos += haystack[pos..].chars().next().map_or(1, char::len_utf8);
            } else {
                break;
            }
        }
        out
    }

    /// Find the leftmost-first match and return capture groups (`[0]` = full match, `[1..]` = groups).
    pub fn captures(&self, haystack: &str) -> Option<Vec<Option<String>>> {
        let caps = self.find_at(haystack, 0)?;
        Some(extract_caps(haystack, &caps, self.num_caps))
    }

    /// Find all non-overlapping matches with their capture groups.
    pub fn captures_all(&self, haystack: &str) -> Vec<Vec<Option<String>>> {
        let mut out = Vec::new();
        let mut pos = 0;
        while pos <= haystack.len() {
            let Some(caps) = self.find_at(haystack, pos) else {
                break;
            };
            let (Some(_start), Some(end)) = (caps[0], caps[1]) else {
                break;
            };
            out.push(extract_caps(haystack, &caps, self.num_caps));
            if end > pos {
                pos = end;
            } else if pos < haystack.len() {
                pos += haystack[pos..].chars().next().map_or(1, char::len_utf8);
            } else {
                break;
            }
        }
        out
    }

    /// Replace all non-overlapping matches in `haystack` with `replacement` (literal text).
    pub fn replace_all(&self, haystack: &str, replacement: &str) -> String {
        let mut out = String::with_capacity(haystack.len());
        let mut last = 0;
        for m in self.find_all(haystack) {
            out.push_str(&haystack[last..m.start]);
            out.push_str(replacement);
            last = m.end;
        }
        out.push_str(&haystack[last..]);
        out
    }

    /// PikeVM leftmost-first search starting at byte offset `from` (must be a char boundary).
    fn find_at(&self, haystack: &str, from: usize) -> Option<Vec<Option<usize>>> {
        let slots = self.num_caps * 2;
        let mut curr: Vec<Thread> = Vec::new();
        let mut next: Vec<Thread> = Vec::new();
        let mut epoch = 1u32;
        let mut seen = vec![0u32; self.insts.len()];
        let mut best: Option<Vec<Option<usize>>> = None;

        // Build char boundaries starting from `from` (keeping `prev_char` for \b and ^).
        let mut byte_idx = from;
        let mut prev_ch = if from > 0 { haystack[..from].chars().next_back() } else { None };
        let mut iter = haystack[from..].chars().peekable();

        loop {
            let cur_ch = iter.peek().copied();
            if best.is_none() {
                // Spawn a fresh unanchored start thread at `byte_idx` with lowest priority.
                add_thread(&self.insts, &mut curr, &mut seen, epoch, 0, vec![None; slots], haystack, byte_idx, prev_ch, cur_ch);
            }
            if curr.is_empty() && best.is_some() {
                break;
            }
            epoch = epoch.wrapping_add(1);
            if epoch == 0 {
                seen.fill(0);
                epoch = 1;
            }
            next.clear();

            for t in curr.drain(..) {
                match &self.insts[t.pc] {
                    Inst::Match => {
                        best = Some(t.caps);
                        // Leftmost-first: discard all lower-priority threads at this step.
                        break;
                    }
                    Inst::Char(want, ci) => {
                        if let Some(c) = cur_ch
                            && char_eq(c, *want, *ci)
                        {
                            let n_byte = byte_idx + c.len_utf8();
                            let n_next = haystack[n_byte..].chars().next();
                            add_thread(&self.insts, &mut next, &mut seen, epoch, t.pc + 1, t.caps, haystack, n_byte, Some(c), n_next);
                        }
                    }
                    Inst::Any { dotall } => {
                        if let Some(c) = cur_ch
                            && (*dotall || c != '\n')
                        {
                            let n_byte = byte_idx + c.len_utf8();
                            let n_next = haystack[n_byte..].chars().next();
                            add_thread(&self.insts, &mut next, &mut seen, epoch, t.pc + 1, t.caps, haystack, n_byte, Some(c), n_next);
                        }
                    }
                    Inst::Class(cls) => {
                        if let Some(c) = cur_ch
                            && cls.matches(c)
                        {
                            let n_byte = byte_idx + c.len_utf8();
                            let n_next = haystack[n_byte..].chars().next();
                            add_thread(&self.insts, &mut next, &mut seen, epoch, t.pc + 1, t.caps, haystack, n_byte, Some(c), n_next);
                        }
                    }
                    Inst::Assert(_) | Inst::Split(_, _) | Inst::Jmp(_) | Inst::Save(_) => {}
                }
            }
            std::mem::swap(&mut curr, &mut next);
            match iter.next() {
                Some(c) => {
                    prev_ch = Some(c);
                    byte_idx += c.len_utf8();
                }
                None => break,
            }
        }
        // Check end-of-input matches remaining in `curr`.
        for t in curr {
            if matches!(self.insts[t.pc], Inst::Match) {
                best = Some(t.caps);
                break;
            }
        }
        best
    }
}

fn extract_caps(haystack: &str, caps: &[Option<usize>], num_caps: usize) -> Vec<Option<String>> {
    let mut out = Vec::with_capacity(num_caps);
    for g in 0..num_caps {
        let s = match (caps.get(g * 2).copied().flatten(), caps.get(g * 2 + 1).copied().flatten()) {
            (Some(a), Some(b)) if a <= b && b <= haystack.len() => Some(haystack[a..b].to_string()),
            _ => None,
        };
        out.push(s);
    }
    out
}

fn char_eq(a: char, b: char, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if !ignore_case {
        return false;
    }
    a.to_lowercase().eq(b.to_lowercase())
}

struct Thread {
    pc: usize,
    caps: Vec<Option<usize>>,
}

#[allow(clippy::too_many_arguments)]
fn add_thread(
    insts: &[Inst],
    list: &mut Vec<Thread>,
    seen: &mut [u32],
    epoch: u32,
    pc: usize,
    caps: Vec<Option<usize>>,
    haystack: &str,
    byte_idx: usize,
    prev_ch: Option<char>,
    cur_ch: Option<char>,
) {
    // Iterative epsilon-closure (avoids recursion depth issues on wide alternations).
    let mut stack = vec![(pc, caps)];
    while let Some((pc, mut caps)) = stack.pop() {
        if seen[pc] == epoch {
            continue;
        }
        seen[pc] = epoch;
        match &insts[pc] {
            Inst::Jmp(to) => stack.push((*to, caps)),
            Inst::Split(a, b) => {
                // Push `b` first so `a` runs first (preserving leftmost-first / greedy priority).
                stack.push((*b, caps.clone()));
                stack.push((*a, caps));
            }
            Inst::Save(slot) => {
                if *slot < caps.len() {
                    caps[*slot] = Some(byte_idx);
                }
                stack.push((pc + 1, caps));
            }
            Inst::Assert(kind) => {
                let ok = match kind {
                    AssertKind::StartText => byte_idx == 0,
                    AssertKind::EndText => byte_idx == haystack.len(),
                    AssertKind::StartLine => byte_idx == 0 || prev_ch == Some('\n'),
                    AssertKind::EndLine => byte_idx == haystack.len() || cur_ch == Some('\n'),
                    AssertKind::WordBoundary => {
                        let before = prev_ch.is_some_and(is_word_char);
                        let after = cur_ch.is_some_and(is_word_char);
                        before != after
                    }
                    AssertKind::NotWordBoundary => {
                        let before = prev_ch.is_some_and(is_word_char);
                        let after = cur_ch.is_some_and(is_word_char);
                        before == after
                    }
                };
                if ok {
                    stack.push((pc + 1, caps));
                }
            }
            Inst::Char(..) | Inst::Any { .. } | Inst::Class(_) | Inst::Match => {
                list.push(Thread { pc, caps });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Parser & Compiler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Ast {
    Empty,
    Char(char, bool),
    Any { dotall: bool },
    Class(CharClass),
    Assert(AssertKind),
    Seq(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat { inner: Box<Ast>, min: usize, max: Option<usize>, lazy: bool },
    Group { idx: Option<usize>, inner: Box<Ast> },
}

#[derive(Clone, Copy)]
struct Flags {
    ignore_case: bool,
    dotall: bool,
    multiline: bool,
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    flags: Flags,
    num_caps: usize,
}

impl Parser {
    fn new(pat: &str) -> Parser {
        Parser { chars: pat.chars().collect(), pos: 0, flags: Flags { ignore_case: false, dotall: false, multiline: false }, num_caps: 1 }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_alt(&mut self) -> Result<Ast, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_seq()?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap() } else { Ast::Alt(branches) })
    }

    fn parse_seq(&mut self) -> Result<Ast, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            if let Some(atom) = self.parse_quantified()? {
                items.push(atom);
            }
        }
        Ok(match items.len() {
            0 => Ast::Empty,
            1 => items.pop().unwrap(),
            _ => Ast::Seq(items),
        })
    }

    fn parse_quantified(&mut self) -> Result<Option<Ast>, String> {
        let Some(atom) = self.parse_atom()? else {
            return Ok(None);
        };
        let (min, max) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0, None)
            }
            Some('+') => {
                self.pos += 1;
                (1, None)
            }
            Some('?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some('{') => {
                if let Some((lo, hi)) = self.try_parse_brace()? {
                    (lo, hi)
                } else {
                    return Ok(Some(atom));
                }
            }
            _ => return Ok(Some(atom)),
        };
        let lazy = if self.peek() == Some('?') {
            self.pos += 1;
            true
        } else {
            false
        };
        Ok(Some(Ast::Repeat { inner: Box::new(atom), min, max, lazy }))
    }

    fn try_parse_brace(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let save = self.pos;
        self.pos += 1; // '{'
        let lo_start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == lo_start {
            self.pos = save;
            return Ok(None);
        }
        let lo: usize = self.chars[lo_start..self.pos].iter().collect::<String>().parse().map_err(|_| "regex: repeat count overflow".to_string())?;
        if lo > MAX_REPEAT {
            return Err(format!("regex: repeat count `{lo}` exceeds maximum {MAX_REPEAT}"));
        }
        let hi = match self.peek() {
            Some('}') => {
                self.pos += 1;
                Some(lo)
            }
            Some(',') => {
                self.pos += 1;
                if self.peek() == Some('}') {
                    self.pos += 1;
                    None
                } else {
                    let hi_start = self.pos;
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.pos += 1;
                    }
                    if self.pos == hi_start || self.peek() != Some('}') {
                        self.pos = save;
                        return Ok(None);
                    }
                    let hi: usize =
                        self.chars[hi_start..self.pos].iter().collect::<String>().parse().map_err(|_| "regex: repeat count overflow".to_string())?;
                    if hi > MAX_REPEAT {
                        return Err(format!("regex: repeat upper bound `{hi}` exceeds maximum {MAX_REPEAT}"));
                    }
                    if hi < lo {
                        return Err(format!("regex: invalid repeat {{{lo},{hi}}}"));
                    }
                    self.pos += 1;
                    Some(hi)
                }
            }
            _ => {
                self.pos = save;
                return Ok(None);
            }
        };
        Ok(Some((lo, hi)))
    }

    fn parse_atom(&mut self) -> Result<Option<Ast>, String> {
        let Some(c) = self.peek() else {
            return Ok(None);
        };
        match c {
            '^' => {
                self.pos += 1;
                Ok(Some(Ast::Assert(if self.flags.multiline { AssertKind::StartLine } else { AssertKind::StartText })))
            }
            '$' => {
                self.pos += 1;
                Ok(Some(Ast::Assert(if self.flags.multiline { AssertKind::EndLine } else { AssertKind::EndText })))
            }
            '.' => {
                self.pos += 1;
                Ok(Some(Ast::Any { dotall: self.flags.dotall }))
            }
            '(' => self.parse_group(),
            '[' => self.parse_class().map(Some),
            '\\' => self.parse_escape().map(Some),
            '*' | '+' | '?' => Err(format!("regex: nothing to repeat before `{c}` at char {}", self.pos)),
            _ => {
                self.pos += 1;
                Ok(Some(Ast::Char(c, self.flags.ignore_case)))
            }
        }
    }

    fn parse_group(&mut self) -> Result<Option<Ast>, String> {
        self.pos += 1; // '('
        let saved_flags = self.flags;
        if self.peek() == Some('?') {
            self.pos += 1;
            if self.peek() == Some(':') {
                self.pos += 1;
                let inner = self.parse_alt()?;
                if self.peek() != Some(')') {
                    return Err("regex: unclosed `(?:...` group".to_string());
                }
                self.pos += 1;
                self.flags = saved_flags;
                return Ok(Some(Ast::Group { idx: None, inner: Box::new(inner) }));
            }
            // Inline flags: (?i), (?-i), (?is:...)
            let mut adding = true;
            let mut saw_flag = false;
            while let Some(fc) = self.peek() {
                match fc {
                    '-' => {
                        adding = false;
                        self.pos += 1;
                    }
                    'i' => {
                        self.flags.ignore_case = adding;
                        saw_flag = true;
                        self.pos += 1;
                    }
                    's' => {
                        self.flags.dotall = adding;
                        saw_flag = true;
                        self.pos += 1;
                    }
                    'm' => {
                        self.flags.multiline = adding;
                        saw_flag = true;
                        self.pos += 1;
                    }
                    ')' if saw_flag => {
                        self.pos += 1;
                        return Ok(None);
                    }
                    ':' if saw_flag => {
                        self.pos += 1;
                        let inner = self.parse_alt()?;
                        if self.peek() != Some(')') {
                            return Err("regex: unclosed scoped flag group".to_string());
                        }
                        self.pos += 1;
                        self.flags = saved_flags;
                        return Ok(Some(Ast::Group { idx: None, inner: Box::new(inner) }));
                    }
                    _ => return Err(format!("regex: unsupported group modifier `(?{fc}` (lookarounds are not supported in linear-time regex)")),
                }
            }
            return Err("regex: unclosed `(?...` group".to_string());
        }
        if self.num_caps >= MAX_CAPTURES {
            return Err(format!("regex: too many capture groups (maximum {MAX_CAPTURES})"));
        }
        let idx = self.num_caps;
        self.num_caps += 1;
        let inner = self.parse_alt()?;
        if self.peek() != Some(')') {
            return Err("regex: unclosed `(` group".to_string());
        }
        self.pos += 1;
        self.flags = saved_flags;
        Ok(Some(Ast::Group { idx: Some(idx), inner: Box::new(inner) }))
    }

    fn parse_escape(&mut self) -> Result<Ast, String> {
        self.pos += 1; // '\'
        let Some(c) = self.peek() else {
            return Err("regex: trailing backslash".to_string());
        };
        self.pos += 1;
        let ci = self.flags.ignore_case;
        Ok(match c {
            'd' => Ast::Class(CharClass { negated: false, ignore_case: false, items: vec![ClassItem::Digit] }),
            'D' => Ast::Class(CharClass { negated: false, ignore_case: false, items: vec![ClassItem::NotDigit] }),
            'w' => Ast::Class(CharClass { negated: false, ignore_case: false, items: vec![ClassItem::Word] }),
            'W' => Ast::Class(CharClass { negated: false, ignore_case: false, items: vec![ClassItem::NotWord] }),
            's' => Ast::Class(CharClass { negated: false, ignore_case: false, items: vec![ClassItem::Space] }),
            'S' => Ast::Class(CharClass { negated: false, ignore_case: false, items: vec![ClassItem::NotSpace] }),
            'b' => Ast::Assert(AssertKind::WordBoundary),
            'B' => Ast::Assert(AssertKind::NotWordBoundary),
            'n' => Ast::Char('\n', false),
            'r' => Ast::Char('\r', false),
            't' => Ast::Char('\t', false),
            'x' => Ast::Char(self.parse_hex(2)?, ci),
            'u' => Ast::Char(self.parse_unicode_escape()?, ci),
            other => Ast::Char(other, ci),
        })
    }

    fn parse_hex(&mut self, digits: usize) -> Result<char, String> {
        if self.pos + digits > self.chars.len() {
            return Err("regex: incomplete hex escape".to_string());
        }
        let s: String = self.chars[self.pos..self.pos + digits].iter().collect();
        self.pos += digits;
        let code = u32::from_str_radix(&s, 16).map_err(|_| format!("regex: invalid hex escape `{s}`"))?;
        char::from_u32(code).ok_or_else(|| format!("regex: invalid Unicode scalar `0x{s}`"))
    }

    fn parse_unicode_escape(&mut self) -> Result<char, String> {
        if self.peek() == Some('{') {
            self.pos += 1;
            let start = self.pos;
            while self.peek().is_some_and(|c| c != '}') {
                self.pos += 1;
            }
            if self.peek() != Some('}') || self.pos == start {
                return Err("regex: invalid `\\u{...}` escape".to_string());
            }
            let s: String = self.chars[start..self.pos].iter().collect();
            self.pos += 1;
            let code = u32::from_str_radix(&s, 16).map_err(|_| format!("regex: invalid hex `{s}`"))?;
            char::from_u32(code).ok_or_else(|| format!("regex: invalid Unicode scalar `0x{s}`"))
        } else {
            self.parse_hex(4)
        }
    }

    fn parse_class(&mut self) -> Result<Ast, String> {
        self.pos += 1; // '['
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(c) = self.peek() {
            if c == ']' && !first {
                self.pos += 1;
                return Ok(Ast::Class(CharClass { negated, ignore_case: self.flags.ignore_case, items }));
            }
            first = false;
            let item = self.parse_class_atom()?;
            if let ClassItem::Range(lo, hi) = item
                && lo == hi
                && self.peek() == Some('-')
                && self.chars.get(self.pos + 1).is_some_and(|&n| n != ']')
            {
                self.pos += 1; // '-'
                let end_item = self.parse_class_atom()?;
                if let ClassItem::Range(end_lo, end_hi) = end_item
                    && end_lo == end_hi
                {
                    if end_lo < lo {
                        return Err(format!("regex: invalid character range `{lo}-{end_lo}`"));
                    }
                    items.push(ClassItem::Range(lo, end_lo));
                } else {
                    return Err("regex: cannot use shorthand class as range endpoint".to_string());
                }
            } else {
                items.push(item);
            }
        }
        Err("regex: unclosed `[` character class".to_string())
    }

    fn parse_class_atom(&mut self) -> Result<ClassItem, String> {
        let Some(c) = self.peek() else {
            return Err("regex: unclosed `[` character class".to_string());
        };
        self.pos += 1;
        if c != '\\' {
            return Ok(ClassItem::Range(c, c));
        }
        let Some(esc) = self.peek() else {
            return Err("regex: trailing backslash in character class".to_string());
        };
        self.pos += 1;
        Ok(match esc {
            'd' => ClassItem::Digit,
            'D' => ClassItem::NotDigit,
            'w' => ClassItem::Word,
            'W' => ClassItem::NotWord,
            's' => ClassItem::Space,
            'S' => ClassItem::NotSpace,
            'n' => ClassItem::Range('\n', '\n'),
            'r' => ClassItem::Range('\r', '\r'),
            't' => ClassItem::Range('\t', '\t'),
            'x' => {
                let ch = self.parse_hex(2)?;
                ClassItem::Range(ch, ch)
            }
            'u' => {
                let ch = self.parse_unicode_escape()?;
                ClassItem::Range(ch, ch)
            }
            other => ClassItem::Range(other, other),
        })
    }
}

struct Compiler {
    insts: Vec<Inst>,
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> Result<usize, String> {
        if self.insts.len() >= MAX_STATES {
            return Err(format!("regex: compiled pattern exceeds {MAX_STATES} states"));
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn compile(&mut self, ast: &Ast) -> Result<(), String> {
        match ast {
            Ast::Empty => Ok(()),
            Ast::Char(c, ci) => self.emit(Inst::Char(*c, *ci)).map(|_| ()),
            Ast::Any { dotall } => self.emit(Inst::Any { dotall: *dotall }).map(|_| ()),
            Ast::Class(cls) => self.emit(Inst::Class(cls.clone())).map(|_| ()),
            Ast::Assert(a) => self.emit(Inst::Assert(*a)).map(|_| ()),
            Ast::Seq(items) => {
                for it in items {
                    self.compile(it)?;
                }
                Ok(())
            }
            Ast::Group { idx, inner } => {
                if let Some(g) = idx {
                    self.emit(Inst::Save(g * 2))?;
                    self.compile(inner)?;
                    self.emit(Inst::Save(g * 2 + 1))?;
                } else {
                    self.compile(inner)?;
                }
                Ok(())
            }
            Ast::Alt(branches) => {
                let mut jmps = Vec::new();
                for (bi, branch) in branches.iter().enumerate() {
                    if bi + 1 < branches.len() {
                        let split_pc = self.emit(Inst::Split(0, 0))?;
                        let left_start = self.insts.len();
                        self.compile(branch)?;
                        let jmp_pc = self.emit(Inst::Jmp(0))?;
                        jmps.push(jmp_pc);
                        let right_start = self.insts.len();
                        self.insts[split_pc] = Inst::Split(left_start, right_start);
                    } else {
                        self.compile(branch)?;
                    }
                }
                let end = self.insts.len();
                for j in jmps {
                    self.insts[j] = Inst::Jmp(end);
                }
                Ok(())
            }
            Ast::Repeat { inner, min, max, lazy } => {
                // Emit `min` mandatory copies.
                for _ in 0..*min {
                    self.compile(inner)?;
                }
                match max {
                    Some(hi) => {
                        // Emit `hi - min` optional copies (bounded linear NFA, never backtracks).
                        for _ in *min..*hi {
                            let split_pc = self.emit(Inst::Split(0, 0))?;
                            let body_start = self.insts.len();
                            self.compile(inner)?;
                            let after = self.insts.len();
                            self.insts[split_pc] = if *lazy { Inst::Split(after, body_start) } else { Inst::Split(body_start, after) };
                        }
                    }
                    None => {
                        let split_pc = self.emit(Inst::Split(0, 0))?;
                        let body_start = self.insts.len();
                        self.compile(inner)?;
                        self.emit(Inst::Jmp(split_pc))?;
                        let after = self.insts.len();
                        self.insts[split_pc] = if *lazy { Inst::Split(after, body_start) } else { Inst::Split(body_start, after) };
                    }
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_emails_phones_registration_numbers_and_captures() {
        let email = Regex::new(r"(?i)[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}").unwrap();
        let found: Vec<String> = email.find_all("Kontakt Hej@Nordic.DK eller support+1@sub.example.com!").into_iter().map(|m| m.text).collect();
        assert_eq!(found, vec!["Hej@Nordic.DK", "support+1@sub.example.com"]);

        let reg = Regex::new(r"(?i)\bORG(?:\s*[-.:]?\s*(?:nr\.?)?\s*[-.:]?)?\s*(?:DK)?\s*(\d{2}\s?\d{2}\s?\d{2}\s?\d{2})\b").unwrap();
        let caps = reg.captures("Vores ORG-nr.: DK 12 34 56 78 i K\u{00f8}benhavn").unwrap();
        assert_eq!(caps[1].as_deref(), Some("12 34 56 78"));

        let word = Regex::new(r"\b[a-z\u{00e6}\u{00f8}\u{00e5}]+\b").unwrap();
        assert_eq!(word.find("123 b\u{00e6}redygtig 456").unwrap().text, "b\u{00e6}redygtig");

        let ws = Regex::new(r"\s+").unwrap();
        assert_eq!(ws.replace_all("a   b\t\nc", " "), "a b c");
    }

    #[test]
    fn linear_time_on_wide_bounded_repeats_and_evil_inputs() {
        // Classic ReDoS patterns that hang backtracking engines finish instantly in Thompson NFA.
        let re = Regex::new(r"a{0,60}a{0,60}b").unwrap();
        let hay = "a".repeat(200);
        assert!(!re.is_match(&hay));
        assert!(re.is_match(&format!("{hay}b")));

        let nested = Regex::new(r"(a+)+b").unwrap();
        assert!(!nested.is_match(&"a".repeat(200)));
    }
}
