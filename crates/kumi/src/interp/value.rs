//! Dynamic values. Integers carry the type the compiler would give them where the source
//! says it (a suffix, a cast, an annotation, a value that came from the spec); a bare literal
//! is `Infer` until it meets a typed one.
use super::ast::{Expr, Pat};
use std::cmp::Ordering;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntTy {
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    /// A literal nothing has given a type yet.
    Infer,
}

impl IntTy {
    pub fn parse(s: &str) -> Option<IntTy> {
        Some(match s {
            "i8" => IntTy::I8,
            "i16" => IntTy::I16,
            "i32" => IntTy::I32,
            "i64" => IntTy::I64,
            "i128" => IntTy::I128,
            "isize" => IntTy::Isize,
            "u8" => IntTy::U8,
            "u16" => IntTy::U16,
            "u32" => IntTy::U32,
            "u64" => IntTy::U64,
            "u128" => IntTy::U128,
            "usize" => IntTy::Usize,
            _ => return None,
        })
    }
    pub fn bits(self) -> u32 {
        match self {
            IntTy::I8 | IntTy::U8 => 8,
            IntTy::I16 | IntTy::U16 => 16,
            IntTy::I32 | IntTy::U32 => 32,
            IntTy::I128 | IntTy::U128 => 128,
            // An untyped literal is taken for an i64: see the write-up for what that misses.
            _ => 64,
        }
    }
    pub fn signed(self) -> bool {
        !matches!(self, IntTy::U8 | IntTy::U16 | IntTy::U32 | IntTy::U64 | IntTy::U128 | IntTy::Usize)
    }
    pub fn min(self) -> i128 {
        if !self.signed() {
            0
        } else if self.bits() == 128 {
            i128::MIN
        } else {
            -(1i128 << (self.bits() - 1))
        }
    }
    pub fn max(self) -> i128 {
        match (self.signed(), self.bits()) {
            (_, 128) => i128::MAX,
            (true, b) => (1i128 << (b - 1)) - 1,
            (false, b) => (1i128 << b) - 1,
        }
    }
    pub fn fits(self, n: i128) -> bool {
        n >= self.min() && n <= self.max()
    }
    /// What `as` does: keep the low bits.
    pub fn wrap(self, n: i128) -> i128 {
        let b = self.bits();
        if b == 128 {
            return n;
        }
        let m = n & ((1i128 << b) - 1);
        if self.signed() && m >= (1i128 << (b - 1)) { m - (1i128 << b) } else { m }
    }
}

#[derive(Debug, Clone)]
pub struct Closure {
    /// The parsed body lives for the whole process (the harness leaks it), so a closure
    /// points into it instead of copying.
    pub params: &'static [Pat],
    /// The type each parameter is declared with, where it is.
    pub tys: &'static [Option<crate::interp::ast::Ty>],
    /// The type its answer is declared with, where it is.
    pub ret: Option<&'static crate::interp::ast::Ty>,
    pub body: &'static Expr,
    /// The function activation it was made in. Its variables are only reachable there.
    pub frame: u64,
    /// The scopes it can see: each one's identity and how many variables it held then.
    pub captured: Vec<(u64, usize)>,
    /// A `move` closure: its own copies of the variables that existed where it was written,
    /// as they were then. What it changes, it changes there, from one call to the next.
    pub own: Option<Rc<std::cell::RefCell<Owned>>>,
}

/// The items of a list or a map, or the fields of a struct. A copy of a value is the same
/// items under another name until one of the two is changed: reading a variable costs nothing,
/// however long the list in it is.
#[derive(Debug)]
pub struct Shared<T>(Rc<Vec<T>>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<T> Default for Shared<T> {
    fn default() -> Self {
        Shared(Rc::new(Vec::new()))
    }
}

impl<T> From<Vec<T>> for Shared<T> {
    fn from(items: Vec<T>) -> Self {
        Shared(Rc::new(items))
    }
}

impl<T> std::ops::Deref for Shared<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        Rc::make_mut(&mut self.0)
    }
}

impl<T: Clone> Shared<T> {
    pub fn into_vec(self) -> Vec<T> {
        Rc::try_unwrap(self.0).unwrap_or_else(|shared| shared.to_vec())
    }
}

impl<T: Clone> IntoIterator for Shared<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Shared<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// The variables a `move` closure took with it: the scopes and their identities.
pub type Owned = (Vec<Vec<(String, V)>>, Vec<u64>);

/// A lazy iterator, pulled one item at a time, so that closures with effects run in the
/// order and number the compiled code runs them.
#[derive(Debug, Clone)]
pub enum It {
    Items(std::collections::VecDeque<V>),
    /// A list being walked where it is: what is left of it lies between the two places.
    List(Shared<V>, usize, usize),
    Range(i128, i128, IntTy),
    Rev(Box<It>),
    Map(Box<It>, V),
    Filter(Box<It>, V),
    FilterMap(Box<It>, V),
    FlatMap(Box<It>, Option<V>, Option<Box<It>>),
    Enumerate(Box<It>, i128),
    Zip(Box<It>, Box<It>),
    Take(Box<It>, i128),
    Skip(Box<It>, i128),
    TakeWhile(Box<It>, V, bool),
    SkipWhile(Box<It>, V, bool),
    Chain(Box<It>, Box<It>),
    StepBy(Box<It>, i128, bool),
    Inspect(Box<It>, V),
}

/// The claims of a token: a payload, which says nothing about itself.
#[derive(Clone)]
pub struct Claims(pub Rc<kumi_rt::webhook::Payload>);

impl std::fmt::Debug for Claims {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Claims")
    }
}

#[derive(Debug, Clone)]
pub enum V {
    Unit,
    Int(i128, IntTy),
    Float(f64),
    Bool(bool),
    Char(char),
    Str(String),
    Tuple(Vec<V>),
    Vec(Shared<V>),
    Opt(Option<Box<V>>),
    Res(Result<Box<V>, Box<V>>),
    /// A struct, or an enum variant with named fields (then the name is `Enum::Variant`).
    Struct(Rc<str>, Shared<(Rc<str>, V)>),
    /// Enum type, variant, payload.
    Enum(Rc<str>, Rc<str>, Vec<V>),
    DbErr(String),
    /// A calendar day, a UTC instant, and a local date-time with offset: the runtime's own values.
    Date(kumi_rt::time::Date),
    DateTime(kumi_rt::time::DateTime),
    LocalDateTime(kumi_rt::time::LocalDateTime),
    /// A JSON tree (`kumi_rt::json::Json`).
    Json(kumi_rt::json::Json),
    /// A parsed HTTP/HTTPS URL (`kumi_rt::fmt::Url`).
    Url(kumi_rt::fmt::Url),
    /// What another server answered (`kumi_rt::outbound::HttpAnswer`).
    HttpAnswer(Rc<kumi_rt::outbound::HttpAnswer>),
    /// What a script that answers a file returns, and a CSV file being written.
    File(Box<kumi_rt::files::FileAnswer>),
    Csv(Box<kumi_rt::csv::Csv>),
    /// An email being put together (`Mail::new(..)`).
    Mail(Box<kumi_rt::run::Mail>),
    /// What `jwt_claims_unverified` reads out of a token.
    Payload(Claims),
    /// A map or set, kept sorted by key. Bit 0 of the flags: it is a set. Bit 1: it is a
    /// `HashMap` or `HashSet`, whose order of iteration the compiled code does not fix.
    Map(Shared<(V, V)>, u8),
    Closure(Rc<Closure>),
    Func(Rc<str>),
    /// A function from `helpers/<module>.rs`, carrying its module stem and function name.
    HelperFunc(Rc<str>, Rc<str>),
    Ctor(Rc<Vec<String>>),
    Iter(Box<It>),
    Range(Option<i128>, Option<i128>, IntTy),
    /// A range of floats, which nothing can walk through; `true` when its end belongs to it.
    Floats(Option<f64>, Option<f64>, bool),
    /// A range of anything else that has an order (`'a'..='f'`, a day to a day); `true` as above.
    Between(Box<(Option<V>, Option<V>)>, bool),
    /// An error value of a standard type the interpreter does not model, such as `ParseIntError`.
    /// It holds what `{:?}` and `{}` print for it.
    Opaque(Rc<str>, Rc<str>),
    Cx,
    CapDb,
    CapMail,
    CapFiles,
    CapSecrets,
    CapEnv,
    CapFlags,
    CapCookies,
    CapJobs,
    CapSession,
    CapRng,
    CapPassword,
    CapCrypto,
    CapPayload,
    CapHttp,
    CapJob,
    CapSteps,
    CapPipeline(usize),
    CapPipelineOut(usize),
}

/// Which variant of its enum a value with named fields is: `Kind::Late` and
/// `helpers::due::Kind::Late` are `Late`. `None` for a struct, which has only itself.
pub fn variant_of(name: &str) -> Option<&str> {
    let own = name.strip_prefix("helpers::").and_then(|rest| rest.split_once("::")).map_or(name, |(_, own)| own);
    own.rsplit_once("::").map(|(_, variant)| variant)
}

impl V {
    pub fn list(items: Vec<V>) -> V {
        V::Vec(items.into())
    }

    pub fn map(items: Vec<(V, V)>, flags: u8) -> V {
        V::Map(items.into(), flags)
    }

    pub fn object(name: Rc<str>, fields: Vec<(Rc<str>, V)>) -> V {
        V::Struct(name, fields.into())
    }

    /// `cx`, or a capability in it.
    pub fn is_cap(&self) -> bool {
        matches!(
            self,
            V::Cx
                | V::CapDb
                | V::CapMail
                | V::CapFiles
                | V::CapSecrets
                | V::CapEnv
                | V::CapFlags
                | V::CapCookies
                | V::CapJobs
                | V::CapSession
                | V::CapRng
                | V::CapPassword
                | V::CapCrypto
                | V::CapPayload
                | V::CapHttp
                | V::CapJob
                | V::CapSteps
                | V::CapPipeline(_)
                | V::CapPipelineOut(_)
        )
    }
    pub fn int(n: i64) -> V {
        V::Int(n as i128, IntTy::I64)
    }
    pub fn usize(n: usize) -> V {
        V::Int(n as i128, IntTy::Usize)
    }
    pub fn str(s: &str) -> V {
        V::Str(s.to_string())
    }
    pub fn some(v: V) -> V {
        V::Opt(Some(Box::new(v)))
    }
    pub fn none() -> V {
        V::Opt(None)
    }
    pub fn ok(v: V) -> V {
        V::Res(Ok(Box::new(v)))
    }
    pub fn err(v: V) -> V {
        V::Res(Err(Box::new(v)))
    }
    pub fn kind(&self) -> &'static str {
        match self {
            V::Unit => "()",
            V::Int(..) => "an integer",
            V::Float(_) => "a float",
            V::Bool(_) => "a bool",
            V::Char(_) => "a char",
            V::Str(_) => "a string",
            V::Tuple(_) => "a tuple",
            V::Vec(_) => "a Vec",
            V::Opt(_) => "an Option",
            V::Res(_) => "a Result",
            V::Struct(..) => "a struct",
            V::Enum(..) => "an enum value",
            V::DbErr(_) => "a DbError",
            V::Date(_) => "a date",
            V::DateTime(_) => "a time",
            V::LocalDateTime(_) => "a local time",
            V::Json(_) => "a Json value",
            V::Url(_) => "a Url",
            V::HttpAnswer(_) => "an HttpAnswer",
            V::Map(_, k) => {
                if k & 1 == 0 {
                    "a map"
                } else {
                    "a set"
                }
            }
            V::Closure(_) | V::Func(_) | V::HelperFunc(..) | V::Ctor(_) => "a function",
            V::Iter(_) => "an iterator",
            V::Range(..) => "a range",
            V::Floats(..) => "a range of floats",
            V::Between(..) => "a range of values that are no numbers",
            V::Mail(_) => "a Mail",
            V::File(_) => "a FileAnswer",
            V::Csv(_) => "a Csv",
            V::Payload(_) => "the claims of a token",
            V::Opaque(..) => "an error value",
            V::Cx
            | V::CapDb
            | V::CapMail
            | V::CapFiles
            | V::CapSecrets
            | V::CapEnv
            | V::CapFlags
            | V::CapCookies
            | V::CapJobs
            | V::CapSession
            | V::CapRng
            | V::CapPassword
            | V::CapCrypto
            | V::CapPayload
            | V::CapHttp
            | V::CapJob
            | V::CapSteps
            | V::CapPipeline(_)
            | V::CapPipelineOut(_) => "a capability",
        }
    }
}

/// What `{:?}` prints for the same value in compiled code.
pub fn debug(v: &V, out: &mut String) {
    use std::fmt::Write;
    let list = |items: &[V], out: &mut String| {
        for (i, x) in items.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            debug(x, out);
        }
    };
    match v {
        V::Unit => out.push_str("()"),
        V::Int(n, _) => {
            let _ = write!(out, "{n}");
        }
        V::Float(f) => {
            let _ = write!(out, "{f:?}");
        }
        V::Bool(b) => {
            let _ = write!(out, "{b}");
        }
        V::Char(c) => {
            let _ = write!(out, "{c:?}");
        }
        V::Str(s) => {
            let _ = write!(out, "{s:?}");
        }
        V::Tuple(items) => {
            out.push('(');
            list(items, out);
            if items.len() == 1 {
                out.push(',');
            }
            out.push(')');
        }
        V::Vec(items) => {
            out.push('[');
            list(items, out);
            out.push(']');
        }
        V::Opt(None) => out.push_str("None"),
        V::Opt(Some(x)) => {
            out.push_str("Some(");
            debug(x, out);
            out.push(')');
        }
        V::Res(Ok(x)) => {
            out.push_str("Ok(");
            debug(x, out);
            out.push(')');
        }
        V::Res(Err(x)) => {
            out.push_str("Err(");
            debug(x, out);
            out.push(')');
        }
        V::Struct(name, fields) => {
            out.push_str(name.rsplit("::").next().unwrap_or(name));
            if fields.is_empty() {
                return;
            }
            if fields.first().is_some_and(|(n, _)| n.as_ref() == "0") {
                out.push('(');
                for (i, (_, x)) in fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    debug(x, out);
                }
                out.push(')');
                return;
            }
            out.push_str(" { ");
            for (i, (n, x)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(n);
                out.push_str(": ");
                debug(x, out);
            }
            out.push_str(" }");
        }
        V::Enum(_, variant, payload) => {
            out.push_str(variant);
            if !payload.is_empty() {
                out.push('(');
                list(payload, out);
                out.push(')');
            }
        }
        V::DbErr(s) => {
            let _ = write!(out, "DbError({s:?})");
        }
        V::Map(items, k) if k & 1 == 0 => {
            out.push('{');
            for (i, (k, x)) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                debug(k, out);
                out.push_str(": ");
                debug(x, out);
            }
            out.push('}');
        }
        V::Map(items, _) => {
            out.push('{');
            for (i, (k, _)) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                debug(k, out);
            }
            out.push('}');
        }
        V::Range(lo, hi, _) => {
            let _ = write!(out, "{}..{}", lo.map_or(String::new(), |n| n.to_string()), hi.map_or(String::new(), |n| n.to_string()));
        }
        V::Opaque(debug, _) => out.push_str(debug),
        V::Date(d) => out.push_str(&format!("{d:?}")),
        V::DateTime(t) => out.push_str(&format!("{t:?}")),
        V::LocalDateTime(t) => out.push_str(&format!("{t:?}")),
        V::Json(j) => out.push_str(&format!("{j:?}")),
        V::Url(u) => out.push_str(&format!("{u:?}")),
        V::HttpAnswer(a) => out.push_str(&format!("{a:?}")),
        V::Mail(m) => out.push_str(&format!("{m:?}")),
        V::File(f) => out.push_str(&format!("{f:?}")),
        V::Csv(c) => out.push_str(&format!("{c:?}")),
        other => out.push_str(&format!("<{}>", other.kind())),
    }
}

pub fn debug_string(v: &V) -> String {
    let mut s = String::new();
    debug(v, &mut s);
    s
}

/// The type of a `Reverse(x)`, under a name no type of a script can have.
pub const REVERSE: &str = "cmp::Reverse";

/// Structural order, the one `derive(PartialOrd)` gives. `None` when the two are of different kinds.
pub fn compare(a: &V, b: &V) -> Option<Ordering> {
    fn seq(a: &[V], b: &[V]) -> Option<Ordering> {
        for (x, y) in a.iter().zip(b) {
            match compare(x, y)? {
                Ordering::Equal => {}
                o => return Some(o),
            }
        }
        Some(a.len().cmp(&b.len()))
    }
    Some(match (a, b) {
        (V::Unit, V::Unit) => Ordering::Equal,
        (V::Int(x, _), V::Int(y, _)) => x.cmp(y),
        (V::Float(x), V::Float(y)) => return x.partial_cmp(y),
        (V::Bool(x), V::Bool(y)) => x.cmp(y),
        (V::Char(x), V::Char(y)) => x.cmp(y),
        (V::Str(x), V::Str(y)) => x.cmp(y),
        (V::Tuple(x), V::Tuple(y)) => return seq(x, y),
        (V::Vec(x), V::Vec(y)) => return seq(x, y),
        (V::Opt(None), V::Opt(None)) => Ordering::Equal,
        (V::Opt(None), V::Opt(Some(_))) => Ordering::Less,
        (V::Opt(Some(_)), V::Opt(None)) => Ordering::Greater,
        (V::Opt(Some(x)), V::Opt(Some(y))) => return compare(x, y),
        (V::Res(Ok(x)), V::Res(Ok(y))) | (V::Res(Err(x)), V::Res(Err(y))) => return compare(x, y),
        (V::Res(Ok(_)), V::Res(Err(_))) => Ordering::Less,
        (V::Res(Err(_)), V::Res(Ok(_))) => Ordering::Greater,
        (V::Struct(n, x), V::Struct(m, y)) if n == m => {
            for ((_, p), (_, q)) in x.iter().zip(y) {
                match compare(p, q)? {
                    Ordering::Equal => {}
                    o => return Some(o),
                }
            }
            Ordering::Equal
        }
        (V::Enum(t, _, x), V::Enum(u, _, y)) if t == u && t.as_ref() == REVERSE => return seq(y, x),
        (V::Enum(t, v, x), V::Enum(u, w, y)) if t == u => {
            if v == w {
                return seq(x, y);
            }
            // Variants order by declaration; the evaluator compares those itself. Here they only differ.
            return None;
        }
        (V::DbErr(x), V::DbErr(y)) => x.cmp(y),
        (V::Date(x), V::Date(y)) => x.cmp(y),
        (V::DateTime(x), V::DateTime(y)) => x.cmp(y),
        (V::Map(x, _), V::Map(y, _)) => {
            for ((k, p), (l, q)) in x.iter().zip(y) {
                match compare(k, l)?.then(compare(p, q)?) {
                    Ordering::Equal => {}
                    o => return Some(o),
                }
            }
            x.len().cmp(&y.len())
        }
        _ => return None,
    })
}

pub fn equal(a: &V, b: &V) -> Option<bool> {
    match (a, b) {
        // PartialEq does not require the payload to have an ordering (e.g. Json or NaN).
        (V::Opt(Some(x)), V::Opt(Some(y))) => equal(x, y),
        (V::Float(x), V::Float(y)) => Some(x == y),
        (V::LocalDateTime(x), V::LocalDateTime(y)) => Some(x == y),
        (V::Json(x), V::Json(y)) => Some(x == y),
        (V::Url(x), V::Url(y)) => Some(x == y),
        (V::HttpAnswer(x), V::HttpAnswer(y)) => Some(x == y),
        (V::Mail(x), V::Mail(y)) => Some(x == y),
        (V::File(x), V::File(y)) => Some(x == y),
        (V::Csv(x), V::Csv(y)) => Some(x == y),
        (V::Enum(t, v, _), V::Enum(u, w, _)) if t == u && v != w => Some(false),
        (V::Struct(n, _), V::Struct(m, _)) if n != m && n.contains("::") && m.contains("::") => Some(false),
        _ => compare(a, b).map(|o| o == Ordering::Equal),
    }
}
