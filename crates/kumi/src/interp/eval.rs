//! The evaluator: walks the tree of a body with dynamic values.
//!
//! Three rules keep it from saying something the compiled code would not:
//! - a construct or method it does not know ends the run with `Unsupported`, which the
//!   harness reports as "not run", never as a pass;
//! - where the compiler would pick a type from context the interpreter cannot see
//!   (`collect`, `parse`, `into`, `unwrap_or_default` without an annotation), it refuses;
//! - integer arithmetic checks for overflow at the width of the operands' type.
use super::ast::*;
use super::value::*;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::rc::Rc;

pub enum Ctl {
    Return(V),
    Break,
    Continue,
    /// What compiled code would panic with (overflow, an index out of range, division by zero).
    Panic(String),
    Unsupported(String),
}

pub type E<T> = Result<T, Ctl>;

pub fn un<T>(msg: impl Into<String>) -> E<T> {
    Err(Ctl::Unsupported(msg.into()))
}

fn panic<T>(msg: impl Into<String>) -> E<T> {
    Err(Ctl::Panic(msg.into()))
}

/// What the generated code around a body provides: the capabilities and the generated types.
pub trait Host {
    /// `cx.<name>`.
    fn cx_field(&mut self, name: &str) -> E<V>;
    /// A method on `cx.db`, `cx.mail`, `cx.jobs`, `cx.session`, `cx.rng` or `cx.password`.
    fn cap_call(&mut self, cap: &V, method: &str, args: Vec<V>) -> E<V>;
    /// `cx.http.stream_post_json(url, body, ..)` and, with `events`, `stream_post_json_sse`: the
    /// answer, and what the closure is called with, one after the other.
    fn http_stream(&mut self, events: bool, args: Vec<V>) -> E<(V, Vec<Vec<V>>)>;
    /// The fields of a generated struct in declaration order (`Output`, `Input`, a row).
    fn layout_of(&self, name: &str) -> Option<Rc<Layout>>;
    /// The type a field of a generated struct (`Input`, `Output`, `Actor`, a row, or a declared
    /// type) is declared with, as a hint for `collect`, `unwrap_or_default` and friends.
    fn field_ty(&self, strukt: &str, field: &str) -> Option<Ty> {
        self.layout_of(strukt)?.fields.iter().find(|(n, _)| n.as_ref() == field)?.1.clone()
    }
    /// The inner value type of a query returning `Option<T>` (`one?` or scalar), as a hint for `unwrap_or_default`.
    fn query_return_ty(&self, _query: &str) -> Option<Ty> {
        None
    }
    /// The variants of the generated `Error`, in declaration order.
    fn error_variants(&self) -> Vec<String>;
    /// True when `Error::<variant>` takes a `String` payload (`Invalid`, `Redirect`, or a
    /// declared error with `detail = true` / `json = true`).
    fn error_has_string_payload(&self, _variant: &str) -> bool {
        false
    }
}

/// The fields of a type the script's spec gives it, in order, with their types where the
/// interpreter has a use for them.
pub struct Layout {
    /// What the type is called: two queries with the same columns have one row type, by the first one's name.
    pub name: Rc<str>,
    pub fields: Vec<(Rc<str>, Option<Ty>)>,
}

mod refs;
use refs::{Held, hands_out, is_out, iterates};
pub(super) use refs::{Known, misuse};

/// Whether a pattern binds the name `name` anywhere in it.
fn pat_binds(pat: &Pat, name: &str) -> bool {
    match pat {
        Pat::Bind(n, inner) => n == name || inner.as_ref().is_some_and(|p| pat_binds(p, name)),
        Pat::Tuple(items) | Pat::Or(items) | Pat::Slice(items) | Pat::TupleStruct(_, items) => items.iter().any(|p| pat_binds(p, name)),
        Pat::Struct(_, fields) => fields.iter().any(|(_, p)| pat_binds(p, name)),
        Pat::Ref(inner) => pat_binds(inner, name),
        Pat::Wild | Pat::Lit(_) | Pat::Range(..) | Pat::Path(_) | Pat::Rest => false,
    }
}

#[derive(Debug, Clone)]
enum Proj {
    Field(String),
    Index(usize),
    /// What a map holds under a key, and what is put there when it holds nothing.
    Entry(V, V),
    /// What a `Some` holds.
    Inner,
    /// One of the values an enum variant holds.
    Part(usize),
}

#[derive(Debug, Clone)]
struct Place {
    scope: usize,
    slot: usize,
    proj: Vec<Proj>,
}

pub struct Interp<'a> {
    pub file: &'static File,
    pub helpers: &'static [(String, Result<File, String>)],
    cur_helper: Option<&'static str>,
    cur_self: Option<String>,
    pub host: &'a mut dyn Host,
    scopes: Vec<Vec<(String, V)>>,
    /// Names that stand for a place (`let x = map.entry(k).or_insert(...);`, `if let Some(x) = v.last_mut()`),
    /// keyed by `(scope_index, slot_index)` so reads and mutations hit the underlying place.
    aliases: std::collections::BTreeMap<(usize, usize), Place>,
    /// An identity for each scope on the stack, so a closure can tell whether the scopes it
    /// was made in are still the ones there.
    ids: Vec<u64>,
    next_id: u64,
    /// The scopes of the functions that are waiting for a call to return, with their frame.
    // The interpreter's own stack of frames, taken apart in one place.
    #[allow(clippy::type_complexity)]
    suspended: Vec<(u64, Vec<Vec<(String, V)>>, Vec<u64>, std::collections::BTreeMap<(usize, usize), Place>)>,
    frame: u64,
    frames: u64,
    ret: Option<&'static Ty>,
    depth: usize,
    /// Expressions evaluated and iterator items pulled so far in this call.
    steps: u64,
    /// How many expressions are being evaluated inside one another right now.
    nest: usize,
    /// Bytes of large texts and lists produced so far in this call.
    made: usize,
}

/// How much one call may build. A compiled test that runs out of memory takes its own process
/// down and is reported; the interpreter runs inside the command, so it stops before that.
/// One text or list above `MAX_VALUE`, or more than `MAX_MADE` of large ones in all (every
/// value of more than a megabyte counts each time an expression yields it), is "not run".
const MAX_VALUE: usize = 256 << 20;
const MAX_MADE: usize = 4 << 30;
const LARGE: usize = 1 << 20;
/// What one item of a list is counted as.
const ITEM: usize = 64;

/// How deep evaluation may go: the tree is walked by recursion, and a stack that runs out
/// ends the whole command. Far beyond what code written by hand reaches.
const MAX_NEST: usize = 1500;

/// How much work one call may be before the interpreter stops following it. A compiled body
/// does this much in a moment; here it is the difference between a quick answer and none.
const MAX_STEPS: u64 = 5_000_000;
/// The longest list the interpreter builds in one go (a reversed range, a repeated value).
const MAX_ITEMS: i128 = 1_000_000;

const MUTATING: &[&str] = &[
    "push",
    "push_str",
    "pop",
    "insert",
    "remove",
    "clear",
    "truncate",
    "extend",
    "extend_from_slice",
    "sort",
    "sort_unstable",
    "sort_by",
    "sort_by_key",
    "sort_unstable_by",
    "sort_unstable_by_key",
    "dedup",
    "reverse",
    "retain",
    "swap",
    "take",
    "insert_str",
    "append",
    "drain",
    "resize",
    "replace",
    "row",
    "make_ascii_uppercase",
    "make_ascii_lowercase",
];

/// Methods that change an iterator they are called on: it goes on behind what they took.
const ADVANCING: &[&str] = &["next", "next_back", "nth", "any", "all", "find", "rfind", "find_map", "position", "by_ref"];

fn ty_int(ty: &Ty) -> Option<IntTy> {
    match ty {
        Ty::Path(n, a) if a.is_empty() => IntTy::parse(n),
        Ty::Ref(inner) | Ty::RefMut(inner) => ty_int(inner),
        _ => None,
    }
}

/// Whether a type says anything about a number: which one it is, or that it holds some.
fn numbers(ty: &Ty) -> bool {
    match ty {
        Ty::Path(n, a) => (a.is_empty() && (n == "f32" || IntTy::parse(n).is_some())) || a.iter().any(numbers),
        Ty::Ref(t) | Ty::RefMut(t) | Ty::Slice(t) | Ty::Array(t) => numbers(t),
        Ty::Tuple(ts) => ts.iter().any(numbers),
        _ => false,
    }
}

/// Whether `v` holds a number that the declared type `ty` has something to say about: one
/// written without a type, or a float where an `f32` is declared.
fn open(v: &V, ty: &Ty) -> bool {
    let all = |items: &[V], t: Option<&Ty>| t.is_some_and(|t| numbers(t) && items.iter().any(|x| open(x, t)));
    match (v, ty) {
        (v, Ty::Ref(t) | Ty::RefMut(t)) => open(v, t),
        (V::Int(_, t), _) => *t == IntTy::Infer,
        (V::Float(_), Ty::Path(n, _)) => n == "f32",
        (V::Opt(Some(x)) | V::Res(Ok(x)), Ty::Path(_, a)) => a.first().is_some_and(|t| open(x, t)),
        (V::Res(Err(x)), Ty::Path(_, a)) => a.get(1).is_some_and(|t| open(x, t)),
        (V::Vec(items), Ty::Path(_, a)) => all(items, a.first()),
        (V::Vec(items), Ty::Slice(t) | Ty::Array(t)) => all(items, Some(t)),
        (V::Tuple(items), Ty::Tuple(ts)) => items.iter().zip(ts).any(|(x, t)| open(x, t)),
        (V::Map(items, _), Ty::Path(_, a)) => {
            a.iter().any(numbers) && items.iter().any(|(k, x)| a.first().is_some_and(|t| open(k, t)) || a.get(1).is_some_and(|t| open(x, t)))
        }
        _ => false,
    }
}

/// Give the numbers written without a type in `v` the types a declaration names: the value
/// itself, and what it holds (the items of a tuple, a list, an `Option`, a `Result`, a map).
fn coerce(v: V, ty: Option<&Ty>) -> E<V> {
    let Some(ty) = ty.filter(|t| open(&v, t)) else { return Ok(v) };
    let each = |items: Vec<V>, t: Option<&Ty>| items.into_iter().map(|x| coerce(x, t)).collect::<E<Vec<V>>>();
    match (v, ty) {
        (v, Ty::Ref(inner) | Ty::RefMut(inner)) => coerce(v, Some(inner)),
        (V::Int(n, IntTy::Infer), t) => match ty_int(t) {
            Some(it) if !it.fits(n) => un(format!("the literal {n} does not fit its type (the compiler rejects this)")),
            Some(it) => Ok(V::Int(n, it)),
            None => Ok(V::Int(n, IntTy::Infer)),
        },
        (V::Opt(Some(x)), Ty::Path(n, a)) if n == "Option" && a.len() == 1 => Ok(V::some(coerce(*x, a.first())?)),
        (V::Res(Ok(x)), Ty::Path(n, a)) if n == "Result" && !a.is_empty() => Ok(V::ok(coerce(*x, a.first())?)),
        (V::Res(Err(x)), Ty::Path(n, a)) if n == "Result" && a.len() == 2 => Ok(V::err(coerce(*x, a.get(1))?)),
        (V::Vec(items), Ty::Path(n, a)) if n == "Vec" && a.len() == 1 => Ok(V::list(each(items.into_vec(), a.first())?)),
        (V::Vec(items), Ty::Slice(inner) | Ty::Array(inner)) => Ok(V::list(each(items.into_vec(), Some(inner))?)),
        (V::Float(_), Ty::Path(n, _)) if n == "f32" => un("an `f32`: the interpreter computes with `f64`"),
        (V::Tuple(items), Ty::Tuple(tys)) if items.len() == tys.len() => {
            Ok(V::Tuple(items.into_iter().zip(tys).map(|(x, t)| coerce(x, Some(t))).collect::<E<Vec<V>>>()?))
        }
        (V::Map(items, flags), Ty::Path(n, a)) if matches!(n.as_str(), "BTreeMap" | "HashMap" | "BTreeSet" | "HashSet") && !a.is_empty() => {
            let typed = items.into_iter().map(|(k, x)| Ok((coerce(k, a.first())?, coerce(x, a.get(1))?))).collect::<E<Vec<(V, V)>>>()?;
            Ok(V::map(typed, flags))
        }
        (v, _) => Ok(v),
    }
}

/// Whether arithmetic between two numbers written without a type may be followed: only
/// where the result is the same whatever integer type the compiler gives them. Which type
/// that is depends on every line that uses them, also later ones (a comparison with a
/// `len()` makes it `usize`, a `u8` parameter `u8`, nothing at all `i32`), and the
/// interpreter has seen only the lines it ran. From 0 to 127 every integer type agrees; below
/// zero the signed ones do, and a number that is already negative has a signed type.
fn untyped_ok(result: i128, an_operand_is_negative: bool) -> bool {
    (0..=127).contains(&result) || (an_operand_is_negative && (-128..0).contains(&result))
}

/// A number written without a type, and nothing else: `60`, `-1`, `24 * 60 * 60 * 1000`.
fn untyped_tree(e: &Expr) -> bool {
    match e {
        Expr::Lit(Lit::Int(_, None)) => true,
        Expr::Neg(inner) => untyped_tree(inner),
        Expr::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor, l, r) => {
            untyped_tree(l) && untyped_tree(r)
        }
        // What is shifted has the type; by how much is a number of its own.
        Expr::Binary(BinOp::Shl | BinOp::Shr, l, r) => untyped_tree(l) && matches!(r.as_ref(), Expr::Lit(Lit::Int(_, None))),
        _ => false,
    }
}

fn unify(a: IntTy, b: IntTy) -> E<IntTy> {
    match (a, b) {
        (IntTy::Infer, t) | (t, IntTy::Infer) => Ok(t),
        (a, b) if a == b => Ok(a),
        (a, b) => un(format!("arithmetic between {a:?} and {b:?} (the compiler rejects this)")),
    }
}

fn truthy(v: &V) -> E<bool> {
    match v {
        V::Bool(b) => Ok(*b),
        other => un(format!("{} used as a condition", other.kind())),
    }
}

fn as_int(v: &V) -> E<i128> {
    match v {
        V::Int(n, _) => Ok(*n),
        other => un(format!("{} where an integer is needed", other.kind())),
    }
}

fn as_str(v: &V) -> E<&str> {
    match v {
        V::Str(s) => Ok(s),
        other => un(format!("{} where text is needed", other.kind())),
    }
}

fn index_of(v: &V, len: usize) -> E<usize> {
    let n = as_int(v)?;
    if n < 0 || n as usize >= len {
        return panic(format!("index out of bounds: the len is {len} but the index is {n}"));
    }
    Ok(n as usize)
}

/// What `{}` prints.
fn display(v: &V) -> E<String> {
    Ok(match v {
        V::Int(n, _) => n.to_string(),
        V::Float(f) => f.to_string(),
        V::Str(s) => s.clone(),
        V::Char(c) => c.to_string(),
        V::Bool(b) => b.to_string(),
        V::DbErr(s) => s.clone(),
        V::Json(j) => j.to_text(),
        V::Opaque(_, shown) => shown.to_string(),
        V::Date(d) => d.to_string(),
        V::DateTime(t) => t.to_string(),
        V::LocalDateTime(t) => t.to_string(),
        // `c.to_uppercase()`: the one iterator of characters that prints itself.
        V::Iter(it) if matches!(it.as_ref(), It::Items(q) if q.iter().all(|c| matches!(c, V::Char(_)))) => {
            let It::Items(q) = it.as_ref() else { return un("internal: an iterator of characters") };
            q.iter().map(|c| if let V::Char(c) = c { *c } else { '?' }).collect()
        }
        other => return un(format!("`{{}}` of {} (it has no Display)", other.kind())),
    })
}

fn pad(body: String, f: &FmtSpec, numeric: bool) -> String {
    let Some(width) = f.width else { return body };
    let len = body.chars().count();
    if len >= width {
        return body;
    }
    let gap = width - len;
    if f.zero && numeric {
        // The zeros go behind a sign, and behind the `0x` of `{:#06x}`.
        let sign = if body.starts_with(['-', '+']) { 1 } else { 0 };
        let sign = if f.alt && body[sign..].starts_with(['0']) && !f.kind.is_empty() { sign + 2 } else { sign };
        let (sign, digits) = body.split_at(sign);
        return format!("{sign}{}{digits}", "0".repeat(gap));
    }
    let fill = f.fill.unwrap_or(' ').to_string();
    match f.align.unwrap_or(if numeric { '>' } else { '<' }) {
        '<' => format!("{body}{}", fill.repeat(gap)),
        '^' => format!("{}{body}{}", fill.repeat(gap / 2), fill.repeat(gap - gap / 2)),
        _ => format!("{}{body}", fill.repeat(gap)),
    }
}

fn format_one(v: &V, f: &FmtSpec) -> E<String> {
    let numeric = matches!(v, V::Int(..) | V::Float(_));
    let laid_out = f.width.is_some() || f.precision.is_some() || f.plus || f.zero;
    let body = match (f.kind.as_str(), v) {
        ("" | "?", V::Float(x)) => match (f.kind == "?", f.precision, f.plus) {
            (false, None, false) => format!("{x}"),
            (false, None, true) => format!("{x:+}"),
            (false, Some(p), false) => format!("{x:.p$}"),
            (false, Some(p), true) => format!("{x:+.p$}"),
            (true, None, false) => format!("{x:?}"),
            (true, None, true) => format!("{x:+?}"),
            (true, Some(p), false) => format!("{x:.p$?}"),
            (true, Some(p), true) => format!("{x:+.p$?}"),
        },
        // These write what they print themselves: a width or a precision changes nothing.
        ("", V::Date(_) | V::DateTime(_) | V::LocalDateTime(_) | V::Json(_) | V::DbErr(_)) => return display(v),
        ("?", V::Str(_) | V::Char(_)) => return Ok(debug_string(v)),
        ("" | "?", V::Bool(_)) | ("", V::Char(_)) => {
            let shown = display(v)?;
            f.precision.map_or(shown.clone(), |p| shown.chars().take(p).collect())
        }
        ("", V::Opaque(..)) if laid_out => return un("a width or a precision for an error of the standard library"),
        ("?", other) if laid_out && !matches!(other, V::Int(..)) => {
            return un(format!("a width or a precision with `{{:?}}` of {}: it applies to each number inside", other.kind()));
        }
        ("?", V::Int(..)) | ("", V::Int(..)) => {
            let n = as_int(v)?;
            if f.plus && n >= 0 { format!("+{n}") } else { n.to_string() }
        }
        ("?", _) => debug_string(v),
        ("", V::Str(s)) => match f.precision {
            Some(p) => s.chars().take(p).collect(),
            None => s.clone(),
        },
        ("", _) => display(v)?,
        (k, V::Int(n, IntTy::Infer)) if *n < 0 => {
            return un(format!("`{{:{k}}}` of a negative number written without a type: its digits depend on the type. Write the type (`-1i64`)"));
        }
        (k, V::Int(n, t)) => {
            // Negative numbers print as their two's complement at the type's width.
            let bits = if *n < 0 { (*n as u128) & (u128::MAX >> (128 - t.bits())) } else { *n as u128 };
            let (digits, prefix) = match k {
                "x" => (format!("{bits:x}"), "0x"),
                "X" => (format!("{bits:X}"), "0x"),
                "b" => (format!("{bits:b}"), "0b"),
                _ => (format!("{bits:o}"), "0o"),
            };
            if f.alt { format!("{prefix}{digits}") } else { digits }
        }
        (k, other) => return un(format!("`{{:{k}}}` of {}", other.kind())),
    };
    Ok(pad(body, f, numeric))
}

fn sorted_insert(items: &mut Vec<(V, V)>, k: V, v: V) -> E<Option<V>> {
    for (i, (key, val)) in items.iter_mut().enumerate() {
        match compare(key, &k) {
            Some(Ordering::Equal) => return Ok(Some(std::mem::replace(val, v))),
            Some(Ordering::Greater) => {
                items.insert(i, (k, v));
                return Ok(None);
            }
            Some(Ordering::Less) => {}
            None => return un("map keys of different kinds"),
        }
    }
    items.push((k, v));
    Ok(None)
}

fn map_find(items: &[(V, V)], k: &V) -> Option<usize> {
    items.iter().position(|(key, _)| equal(key, k) == Some(true))
}

impl<'a> Interp<'a> {
    pub fn with_helpers(file: &'static File, helpers: &'static [(String, Result<File, String>)], host: &'a mut dyn Host) -> Interp<'a> {
        Interp {
            file,
            helpers,
            cur_helper: None,
            cur_self: None,
            host,
            scopes: Vec::new(),
            aliases: std::collections::BTreeMap::new(),
            ids: Vec::new(),
            next_id: 0,
            suspended: Vec::new(),
            frame: 0,
            frames: 0,
            ret: None,
            depth: 0,
            steps: 0,
            nest: 0,
            made: 0,
        }
    }

    fn helper_entry(&self, stem: &str) -> E<(&'static str, &'static File)> {
        match self.helpers.iter().find(|(s, _)| s == stem) {
            Some((s, Ok(f))) => Ok((s.as_str(), f)),
            Some((s, Err(why))) => un(format!("helpers/{s}.rs: {why}")),
            None => un(format!("`helpers::{stem}` (no helper file helpers/{stem}.rs)")),
        }
    }

    fn helper_func(&self, stem: &str, name: &str) -> Option<&'static Func> {
        self.helpers.iter().find(|(s, _)| s == stem).and_then(|(_, r)| r.as_ref().ok()).and_then(|f| f.funcs.iter().find(|x| x.name == name))
    }

    fn qualify_type(&self, ty: &str) -> String {
        if let Some(h_stem) = self.cur_helper
            && (self.file.enums.iter().any(|(n, _)| n == ty) || self.file.structs.iter().any(|(n, _)| n == ty))
        {
            format!("helpers::{h_stem}::{ty}")
        } else {
            ty.to_string()
        }
    }

    fn resolve_imported_type(&self, name: &str) -> Option<(String, String)> {
        self.file.imports.iter().find_map(|(local, stem, item)| {
            if local == name {
                Some((stem.clone(), item.clone()))
            } else if local == "*" {
                // Only match wildcard if that helper actually defines the type.
                let hf = self.helpers.iter().find(|(s, _)| s == stem).and_then(|(_, r)| r.as_ref().ok())?;
                if hf.enums.iter().any(|(n, _)| n == name) || hf.structs.iter().any(|(n, _)| n == name) || hf.type_aliases.iter().any(|(n, _)| n == name) {
                    Some((stem.clone(), name.to_string()))
                } else {
                    None
                }
            } else {
                None
            }
        })
    }

    fn call_helper_fn(&mut self, stem: &str, name: &str, args: Vec<V>) -> E<V> {
        let (h_stem, h_file) = self.helper_entry(stem)?;
        let Some(f) = h_file.funcs.iter().find(|f| f.name == name) else {
            return un(format!("`helpers::{stem}::{name}` (no function `{name}` in helpers/{stem}.rs)"));
        };
        let (saved_file, saved_helper, saved_self) = (self.file, self.cur_helper, self.cur_self.take());
        self.file = h_file;
        self.cur_helper = Some(h_stem);
        let res = self.call_fn(f, args, false).map(|(v, _)| v);
        self.file = saved_file;
        self.cur_helper = saved_helper;
        self.cur_self = saved_self;
        res
    }

    fn eval_helper_const(&mut self, stem: &str, name: &str) -> E<Option<V>> {
        let (h_stem, h_file) = self.helper_entry(stem)?;
        if !h_file.consts.iter().any(|(n, _, _)| n == name) {
            return Ok(None);
        }
        let (saved_file, saved_helper, saved_self) = (self.file, self.cur_helper, self.cur_self.take());
        self.file = h_file;
        self.cur_helper = Some(h_stem);
        let res = self.const_value(name);
        self.file = saved_file;
        self.cur_helper = saved_helper;
        self.cur_self = saved_self;
        res
    }

    /// Count one step of work, and stop when a call has become too much to interpret.
    fn tick(&mut self) -> E<()> {
        self.steps += 1;
        // Once per step of every interpreted body: left as the plain remainder it compiles to.
        #[allow(clippy::manual_is_multiple_of)]
        if self.steps % 1024 == 0 {
            if super::stopped() {
                return un(super::STOPPED);
            }
            if super::script_timed_out() {
                return un(super::TOO_LONG);
            }
        }
        if self.steps > MAX_STEPS { un(format!("a call that takes more than {MAX_STEPS} steps to interpret")) } else { Ok(()) }
    }

    fn push_scope(&mut self) {
        self.ids.truncate(self.scopes.len());
        self.next_id += 1;
        self.ids.push(self.next_id);
        self.scopes.push(Vec::new());
    }

    fn truncate_scopes(&mut self, depth: usize) {
        self.scopes.truncate(depth);
        self.aliases.retain(|&(s, _), _| s < depth);
    }

    fn declare_alias(&mut self, name: &str, pl: Place) {
        let len = self.scopes.len();
        if let Some(s) = self.scopes.last_mut() {
            let scope = len - 1;
            let slot = s.len();
            s.push((name.to_string(), V::Unit));
            self.aliases.insert((scope, slot), pl);
        }
    }

    /// Call a function of the body by name.
    pub fn call_named(&mut self, name: &str, args: Vec<V>) -> E<V> {
        let Some(f) = self.file.funcs.iter().find(|f| f.name == name) else { return un(format!("no function `{name}` in the body")) };
        Ok(self.call_fn(f, args, false)?.0)
    }

    /// Run a function. Returns its value and, for each `&mut` parameter (`&mut self` too), what
    /// it was at the end. `placed`: the caller puts those back (`arguments`, `give_back`).
    fn call_fn(&mut self, f: &'static Func, args: Vec<V>, placed: bool) -> E<(V, Vec<Option<V>>)> {
        if let Some(why) = f.unsupported {
            return un(why);
        }
        if args.len() != f.params.len() {
            return un(format!("`{}` takes {} arguments, got {}", f.name, f.params.len(), args.len()));
        }
        if !placed {
            for ((pat, ty), arg) in f.params.iter().zip(&args) {
                if is_out(ty) && !arg.is_cap() && !matches!(pat, Pat::Bind(n, None) if n == "self") {
                    return un(format!("calling `{}` with a `&mut` parameter", f.name));
                }
            }
        }
        if self.depth > 200 {
            return un("calls nested more than 200 deep");
        }
        self.ids.truncate(self.scopes.len());
        let (scopes, ids, aliases) = (std::mem::take(&mut self.scopes), std::mem::take(&mut self.ids), std::mem::take(&mut self.aliases));
        self.suspended.push((self.frame, scopes, ids, aliases));
        let (saved_frame, saved_ret) = (self.frame, self.ret);
        self.frames += 1;
        self.frame = self.frames;
        self.ret = f.ret.as_ref();
        self.depth += 1;
        self.push_scope();
        let mut result = Ok(V::Unit);
        for ((pat, ty), arg) in f.params.iter().zip(args) {
            let arg = match coerce(arg, Some(ty)) {
                Ok(a) => a,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            match self.bind(pat, &arg) {
                // A `&mut` parameter stands for the place it is in while the function runs.
                Ok(true) if is_out(ty) => {
                    if let (Pat::Bind(..), Some(slot)) = (pat, self.scopes.last().map(|s| s.len() - 1)) {
                        self.aliases.insert((0, slot), Place { scope: 0, slot, proj: Vec::new() });
                    }
                }
                Ok(true) => {}
                Ok(false) => {
                    result = un("a parameter pattern that does not match");
                    break;
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if result.is_ok() {
            result = match self.block(&f.body, f.ret.as_ref()) {
                Err(Ctl::Return(v)) => Ok(v),
                Err(Ctl::Break) | Err(Ctl::Continue) => un("break or continue outside a loop"),
                other => other,
            };
        }
        let mut changed: Vec<Option<V>> = Vec::new();
        if let Some(vars) = self.scopes.first_mut() {
            changed.extend(f.params.iter().map(|(pat, ty)| match pat {
                Pat::Bind(name, None) if is_out(ty) => vars.iter_mut().find(|(n, _)| n == name).map(|(_, v)| std::mem::replace(v, V::Unit)),
                _ => None,
            }));
        }
        if let Some((_, scopes, ids, aliases)) = self.suspended.pop() {
            self.scopes = scopes;
            self.ids = ids;
            self.aliases = aliases;
        }
        self.frame = saved_frame;
        self.ret = saved_ret;
        self.depth -= 1;
        let v = coerce(result?, f.ret.as_ref())?;
        Ok((v, changed))
    }

    fn lookup(&self, name: &str) -> Option<(usize, usize)> {
        for (si, scope) in self.scopes.iter().enumerate().rev() {
            if let Some(i) = scope.iter().rposition(|(n, _)| n == name) {
                return Some((si, i));
            }
        }
        None
    }

    fn declare(&mut self, name: &str, v: V) {
        if let Some(s) = self.scopes.last_mut() {
            s.push((name.to_string(), v));
        }
    }

    fn const_value(&mut self, name: &str) -> E<Option<V>> {
        thread_local! {
            // The parsed files live as long as the process: a constant is known by its place in them.
            static MADE: std::cell::RefCell<std::collections::HashMap<*const Expr, V>> = std::cell::RefCell::default();
        }
        let file = self.file;
        let Some((_, ty, e)) = file.consts.iter().find(|(n, _, _)| n == name) else { return Ok(None) };
        let at: *const Expr = e;
        if let Some(v) = MADE.with_borrow(|made| made.get(&at).cloned()) {
            return Ok(Some(v));
        }
        self.ids.truncate(self.scopes.len());
        let (saved, saved_ids, saved_aliases) = (std::mem::take(&mut self.scopes), std::mem::take(&mut self.ids), std::mem::take(&mut self.aliases));
        self.push_scope();
        let r = self.eval(e, Some(ty));
        self.scopes = saved;
        self.ids = saved_ids;
        self.aliases = saved_aliases;
        // A constant has the type it is declared with, and is the same every time.
        let v = coerce(r?, Some(ty))?;
        MADE.with_borrow_mut(|made| made.insert(at, v.clone()));
        Ok(Some(v))
    }

    /// A number written without a type, computed in the type `t` that its context gives it.
    fn typed_tree(&mut self, e: &'static Expr, t: IntTy) -> E<V> {
        let fit = |n: i128| if t.fits(n) { Ok(V::Int(n, t)) } else { un(format!("the literal {n} does not fit its type (the compiler rejects this)")) };
        match e {
            Expr::Lit(Lit::Int(n, None)) => fit(*n),
            Expr::Neg(inner) => match inner.as_ref() {
                Expr::Lit(Lit::Int(n, None)) => fit(-*n),
                inner => match self.typed_tree(inner, t)? {
                    V::Int(n, _) if t.fits(-n) => Ok(V::Int(-n, t)),
                    _ => panic("attempt to negate with overflow"),
                },
            },
            Expr::Binary(op @ (BinOp::Shl | BinOp::Shr), l, r) => {
                let (a, by) = (self.typed_tree(l, t)?, self.eval(r, None)?);
                self.arith(*op, &a, &by)
            }
            Expr::Binary(op, l, r) => {
                let (a, b) = (self.typed_tree(l, t)?, self.typed_tree(r, t)?);
                self.arith(*op, &a, &b)
            }
            _ => un("a number without a type in a form the interpreter does not follow"),
        }
    }

    fn is_unit_name(&self, name: &str) -> bool {
        name == "None"
            || self.file.consts.iter().any(|(n, _, _)| n == name)
            || self.file.structs.iter().any(|(n, f)| n == name && f.as_ref().is_some_and(|f| f.is_empty()))
    }

    fn lit_value(&self, l: &Lit) -> E<V> {
        Ok(match l {
            Lit::Int(n, None) => V::Int(*n, IntTy::Infer),
            Lit::Int(n, Some(s)) => {
                let t = IntTy::parse(s).unwrap_or(IntTy::I64);
                if !t.fits(*n) {
                    return un(format!("the literal {n}{s} is out of range (the compiler rejects this)"));
                }
                V::Int(*n, t)
            }
            Lit::Float(f) => V::Float(*f),
            Lit::Str(s) => V::Str(s.clone()),
            Lit::Bytes(b) => V::list(b.iter().map(|&x| V::Int(x as i128, IntTy::U8)).collect()),
            Lit::Char(c) => V::Char(*c),
            Lit::Bool(b) => V::Bool(*b),
        })
    }

    /// Match `v` against `pat`, declaring its names in the current scope. Names stay
    /// declared after a failed match; callers match inside a scope they then drop.
    fn bind(&mut self, pat: &Pat, v: &V) -> E<bool> {
        Ok(match pat {
            Pat::Wild | Pat::Rest => true,
            Pat::Bind(name, sub) => {
                if self.is_unit_name(name) && sub.is_none() {
                    if name == "None" {
                        return Ok(matches!(v, V::Opt(None)));
                    }
                    return match self.const_value(name)? {
                        Some(c) => equal(&c, v).map_or_else(|| un("a constant pattern of another kind than the value"), Ok),
                        None => Ok(matches!(v, V::Struct(n, _) if n.as_ref() == name)),
                    };
                }
                if let Some(sub) = sub
                    && !self.bind(sub, v)?
                {
                    return Ok(false);
                }
                self.declare(name, v.clone());
                true
            }
            Pat::Lit(l) => {
                let lv = self.lit_value(l)?;
                equal(&lv, v).map_or_else(|| un("a literal pattern of another kind than the value"), Ok)?
            }
            Pat::Range(lo, hi, inclusive) => {
                let lo = lo.as_ref().map(|l| self.lit_value(l)).transpose()?;
                let hi = hi.as_ref().map(|l| self.lit_value(l)).transpose()?;
                let above = match &lo {
                    Some(l) => compare(v, l).map_or_else(|| un("a range pattern of another kind than the value"), Ok)? != Ordering::Less,
                    None => true,
                };
                let below = match &hi {
                    Some(h) => {
                        let o = compare(v, h).map_or_else(|| un("a range pattern of another kind than the value"), Ok)?;
                        o == Ordering::Less || (*inclusive && o == Ordering::Equal)
                    }
                    None => true,
                };
                above && below
            }
            Pat::Tuple(pats) => match v {
                V::Tuple(items) => self.bind_seq(pats, items)?,
                other => return un(format!("a tuple pattern against {}", other.kind())),
            },
            Pat::Slice(pats) => match v {
                V::Vec(items) => self.bind_seq(pats, items)?,
                other => return un(format!("a slice pattern against {}", other.kind())),
            },
            Pat::Path(path) => {
                let last = path.last().map(String::as_str).unwrap_or("");
                match v {
                    V::Opt(None) => last == "None",
                    V::Opt(Some(_)) if last == "None" => false,
                    V::Enum(ty, variant, payload) => {
                        if path.len() >= 2 {
                            let pat_ty = path[path.len() - 2].as_str();
                            let val_ty_short = ty.rsplit("::").next().unwrap_or(ty.as_ref());
                            if pat_ty != ty.as_ref() && pat_ty != val_ty_short && pat_ty != "Self" {
                                return un(format!("pattern `{}` against a value of enum `{ty}`", path.join("::")));
                            }
                        }
                        variant.as_ref() == last && payload.is_empty()
                    }
                    V::Struct(name, _) if variant_of(name).is_some() => false,
                    V::Struct(name, fields) if fields.is_empty() && name.rsplit("::").next() == Some(last) => true,
                    V::Json(j) if path.len() == 2 && last == "Null" => matches!(j, kumi_rt::json::Json::Null),
                    _ => match self.const_value(&path.join("::"))? {
                        Some(c) => equal(&c, v).map_or_else(|| un("a constant pattern of another kind than the value"), Ok)?,
                        None => return un(format!("pattern `{}` against {}", path.join("::"), v.kind())),
                    },
                }
            }
            Pat::TupleStruct(path, pats) => {
                let last = path.last().map(String::as_str).unwrap_or("");
                match (last, v) {
                    ("Some", V::Opt(Some(x))) if pats.len() == 1 => self.bind(&pats[0], x)?,
                    ("Some", V::Opt(None)) => false,
                    ("Ok", V::Res(Ok(x))) | ("Err", V::Res(Err(x))) if pats.len() == 1 => self.bind(&pats[0], x)?,
                    ("Ok" | "Err", V::Res(_)) => false,
                    (_, V::Json(j)) if pats.len() == 1 => match (last, j) {
                        ("Bool", kumi_rt::json::Json::Bool(b)) => self.bind(&pats[0], &V::Bool(*b))?,
                        ("Int", kumi_rt::json::Json::Int(n)) => self.bind(&pats[0], &V::int(*n))?,
                        ("Float", kumi_rt::json::Json::Float(f)) => self.bind(&pats[0], &V::Float(*f))?,
                        ("Str", kumi_rt::json::Json::Str(s)) => self.bind(&pats[0], &V::Str(s.clone()))?,
                        ("Arr", kumi_rt::json::Json::Arr(xs)) => self.bind(&pats[0], &V::list(xs.iter().cloned().map(V::Json).collect()))?,
                        ("Obj", kumi_rt::json::Json::Obj(kv)) => {
                            let pairs = kv.iter().map(|(k, x)| V::Tuple(vec![V::Str(k.clone()), V::Json(x.clone())])).collect();
                            self.bind(&pats[0], &V::list(pairs))?
                        }
                        ("Bool" | "Int" | "Float" | "Str" | "Arr" | "Obj", _) => false,
                        _ => return un(format!("pattern `{}(..)` against a Json value", path.join("::"))),
                    },
                    (_, V::Enum(_, variant, payload)) => variant.as_ref() == last && self.bind_seq(pats, payload)?,
                    // The compiler has checked that a struct's pattern is one of its own.
                    (_, V::Struct(name, fields)) if variant_of(name).is_none() => {
                        let items: Vec<V> = fields.iter().map(|(_, x)| x.clone()).collect();
                        self.bind_seq(pats, &items)?
                    }
                    (_, V::Struct(..)) => false,
                    (_, other) => return un(format!("pattern `{}(..)` against {}", path.join("::"), other.kind())),
                }
            }
            Pat::Struct(path, fields) => {
                match v {
                    // A struct is what its pattern says, by whatever name it goes; an enum's value may be another variant.
                    V::Struct(name, have) if variant_of(name).is_none_or(|v| path.last().is_some_and(|p| p == v)) => {
                        for (fname, p) in fields {
                            let Some((_, x)) = have.iter().find(|(n, _)| n.as_ref() == fname) else { return un(format!("no field `{fname}` in `{name}`")) };
                            if !self.bind(p, x)? {
                                return Ok(false);
                            }
                        }
                        true
                    }
                    // `Kind::Late { .. }` is any `Late`, whatever it holds.
                    V::Enum(_, variant, _) if fields.is_empty() => path.last().is_some_and(|p| p == variant.as_ref()),
                    V::Struct(..) | V::Enum(..) => false,
                    other => return un(format!("a struct pattern against {}", other.kind())),
                }
            }
            Pat::Or(alts) => {
                for a in alts {
                    if self.bind(a, v)? {
                        return Ok(true);
                    }
                }
                false
            }
            Pat::Ref(inner) => self.bind(inner, v)?,
        })
    }

    fn bind_seq(&mut self, pats: &[Pat], items: &[V]) -> E<bool> {
        match pats.iter().position(|p| matches!(p, Pat::Rest)) {
            None => {
                if pats.len() != items.len() {
                    return Ok(false);
                }
                for (p, x) in pats.iter().zip(items) {
                    if !self.bind(p, x)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Some(at) => {
                let tail = pats.len() - at - 1;
                if items.len() < at + tail {
                    return Ok(false);
                }
                for (p, x) in pats[..at].iter().zip(items) {
                    if !self.bind(p, x)? {
                        return Ok(false);
                    }
                }
                for (p, x) in pats[at + 1..].iter().zip(&items[items.len() - tail..]) {
                    if !self.bind(p, x)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }

    pub fn block(&mut self, b: &'static Block, hint: Option<&Ty>) -> E<V> {
        let depth = self.scopes.len();
        self.push_scope();
        let r = self.block_inner(b, hint);
        self.truncate_scopes(depth);
        r
    }

    fn block_inner(&mut self, b: &'static Block, hint: Option<&Ty>) -> E<V> {
        let mut last = V::Unit;
        for (i, s) in b.stmts.iter().enumerate() {
            let is_last = i + 1 == b.stmts.len();
            match s {
                Stmt::Let(pat, ty, init, els) => {
                    let Some(init) = init else {
                        match pat {
                            Pat::Bind(name, None) => self.declare(name, V::Unit),
                            _ => return un("a `let` with a pattern and no value"),
                        }
                        continue;
                    };
                    if let (Pat::Bind(name, None), None, Expr::Method(_, method, _, _)) = (pat, els, init)
                        && matches!(method.as_str(), "or_insert" | "or_insert_with" | "or_default" | "get_or_insert" | "get_or_insert_with")
                    {
                        let fallback = ty.as_ref().and_then(|t| self.default_of(Some(t)).ok());
                        if let Some(pl) = self.place_with_default(init, fallback)? {
                            let _ = self.place_mut(&pl)?;
                            self.declare_alias(name, pl);
                            last = V::Unit;
                            continue;
                        }
                    }
                    if let Some(h) = self.held(init)? {
                        if !self.bind_held(pat, &h)? {
                            match els {
                                Some(block) => {
                                    self.block(block, None)?;
                                    return un("a `let ... else` whose else block does not leave");
                                }
                                None => return un("a `let` pattern that does not match (the compiler rejects a refutable pattern here)"),
                            }
                        }
                        last = V::Unit;
                        continue;
                    }
                    // `let xs = it.collect();` gets its type from a later line of the same block,
                    // when that line is one of two the compiler reads no other way.
                    let later = match (pat, ty, init) {
                        (Pat::Bind(name, None), None, Expr::Method(_, method, generics, args))
                            if method == "collect" && generics.is_empty() && args.is_empty() =>
                        {
                            self.typed_later(name, &b.stmts[i + 1..])
                        }
                        _ => None,
                    };
                    let v = self.eval(init, ty.as_ref().or(later.as_ref()))?;
                    let v = coerce(v, ty.as_ref())?;
                    if !self.bind(pat, &v)? {
                        match els {
                            Some(block) => {
                                self.block(block, None)?;
                                return un("a `let ... else` whose else block does not leave");
                            }
                            None => return un("a `let` pattern that does not match (the compiler rejects a refutable pattern here)"),
                        }
                    }
                    last = V::Unit;
                }
                Stmt::Expr(e, semi) => {
                    let v = self.eval(e, if is_last && !semi { hint } else { None })?;
                    last = if *semi { V::Unit } else { v };
                }
            }
        }
        Ok(last)
    }

    /// The type a later statement or expression gives the variable `name`, which a `let` without
    /// a type has just bound to a `collect()`. Checks only sites that fix the collection type
    /// beyond doubt: `let other: T = name;`, building a struct whose field has a declared type
    /// (`Output` or a local/helper/spec struct), or calling a `Vec`-only method on `name`
    /// (`sort*`, `dedup*`, `first`, `last`, `chunks`, `windows`, `swap_remove`, `binary_search*`).
    /// Stops as soon as a statement rebinds `name`.
    fn typed_later(&self, name: &str, rest: &'static [Stmt]) -> Option<Ty> {
        for s in rest {
            match s {
                Stmt::Let(pat, ty, init, els) => {
                    if let (Some(ty), Some(init)) = (ty, init)
                        && Self::is_local_name(init, name)
                    {
                        return Some(ty.clone());
                    }
                    if let Some(init) = init
                        && let Some(t) = self.typed_in_expr(name, init)
                    {
                        return Some(t);
                    }
                    if let Some(block) = els
                        && let Some(t) = self.typed_later(name, &block.stmts)
                    {
                        return Some(t);
                    }
                    if pat_binds(pat, name) {
                        return None;
                    }
                }
                Stmt::Expr(e, _) => {
                    if let Some(t) = self.typed_in_expr(name, e) {
                        return Some(t);
                    }
                }
            }
        }
        None
    }

    fn is_local_name(e: &Expr, name: &str) -> bool {
        matches!(e, Expr::Path(p, generics) if p.len() == 1 && p[0] == name && generics.is_empty())
    }

    /// A type the spec gives the script, unless the file at hand has its own of that name.
    fn spec_layout(&self, name: &str) -> Option<Rc<Layout>> {
        if self.file.structs.iter().any(|(n, _)| n == name) { None } else { self.host.layout_of(name) }
    }

    fn spec_field_ty(&self, name: &str, field: &str) -> Option<Ty> {
        self.spec_layout(name)?.fields.iter().find(|(n, _)| n.as_ref() == field)?.1.clone()
    }

    fn struct_field_ty(&self, path: &[String], field: &str) -> Option<Ty> {
        if path.len() == 1 {
            if let Some(t) = self.spec_field_ty(&path[0], field) {
                return Some(t);
            }
            if let Some((_, Some(names))) = self.file.structs.iter().find(|(n, _)| n == &path[0])
                && let Some(idx) = names.iter().position(|n| n == field)
                && let Some((_, tys)) = self.file.field_tys.iter().find(|(n, _)| n == &path[0])
            {
                return tys.get(idx).cloned();
            }
        } else if path.len() == 3 && (path[0] == "helpers" || (path[0] == "super" && self.cur_helper.is_some())) {
            let hf = self.helpers.iter().find(|(k, _)| k == &path[1])?.1.as_ref().ok()?;
            if let Some((_, Some(names))) = hf.structs.iter().find(|(n, _)| n == &path[2])
                && let Some(idx) = names.iter().position(|n| n == field)
                && let Some((_, tys)) = hf.field_tys.iter().find(|(n, _)| n == &path[2])
            {
                return tys.get(idx).cloned();
            }
        }
        None
    }

    fn typed_in_expr(&self, name: &str, e: &'static Expr) -> Option<Ty> {
        match e {
            Expr::Struct(path, fields, rest) => {
                for (field, value) in fields {
                    if Self::is_local_name(value, name)
                        && let Some(t) = self.struct_field_ty(path, field)
                    {
                        return Some(t);
                    }
                    if let Some(t) = self.typed_in_expr(name, value) {
                        return Some(t);
                    }
                }
                rest.as_deref().and_then(|r| self.typed_in_expr(name, r))
            }
            Expr::Method(recv, method, _, args) => {
                if Self::is_local_name(recv, name)
                    && matches!(
                        method.as_str(),
                        "sort"
                            | "sort_by"
                            | "sort_by_key"
                            | "sort_unstable"
                            | "sort_unstable_by"
                            | "sort_unstable_by_key"
                            | "dedup"
                            | "dedup_by"
                            | "dedup_by_key"
                            | "first"
                            | "last"
                            | "chunks"
                            | "windows"
                            | "swap_remove"
                            | "binary_search"
                            | "binary_search_by"
                            | "binary_search_by_key"
                    )
                {
                    return Some(Ty::Path("Vec".into(), Vec::new()));
                }
                self.typed_in_expr(name, recv).or_else(|| args.iter().find_map(|a| self.typed_in_expr(name, a)))
            }
            Expr::Call(callee, args) => self.typed_in_expr(name, callee).or_else(|| args.iter().find_map(|a| self.typed_in_expr(name, a))),
            Expr::Return(Some(inner))
            | Expr::Neg(inner)
            | Expr::Not(inner)
            | Expr::Deref(inner)
            | Expr::Ref(inner)
            | Expr::RefMut(inner)
            | Expr::Try(inner)
            | Expr::Field(inner, _)
            | Expr::Cast(inner, _) => self.typed_in_expr(name, inner),
            Expr::Binary(_, a, b) | Expr::Assign(a, _, b) | Expr::Index(a, b) => self.typed_in_expr(name, a).or_else(|| self.typed_in_expr(name, b)),
            Expr::If(cond, then_b, else_e) => self
                .typed_in_expr(name, cond)
                .or_else(|| self.typed_later(name, &then_b.stmts))
                .or_else(|| else_e.as_deref().and_then(|el| self.typed_in_expr(name, el))),
            Expr::Match(scrut, arms) => self.typed_in_expr(name, scrut).or_else(|| {
                arms.iter().find_map(|(pat, guard, body)| {
                    if pat_binds(pat, name) {
                        None
                    } else {
                        guard.as_ref().and_then(|g| self.typed_in_expr(name, g)).or_else(|| self.typed_in_expr(name, body))
                    }
                })
            }),
            Expr::Block(b) => self.typed_later(name, &b.stmts),
            Expr::For(pat, iter, body) => {
                self.typed_in_expr(name, iter).or_else(|| if pat_binds(pat, name) { None } else { self.typed_later(name, &body.stmts) })
            }
            Expr::Tuple(xs) | Expr::Array(xs, _) => xs.iter().find_map(|x| self.typed_in_expr(name, x)),
            _ => None,
        }
    }

    fn default_like(v: &V) -> Option<V> {
        Some(match v {
            V::Int(_, t) => V::Int(0, *t),
            V::Float(_) => V::Float(0.0),
            V::Bool(_) => V::Bool(false),
            V::Str(_) => V::Str(String::new()),
            V::Vec(_) => V::list(Vec::new()),
            V::Opt(_) => V::Opt(None),
            V::Map(_, flags) => V::map(Vec::new(), *flags),
            _ => return None,
        })
    }

    fn place(&mut self, e: &'static Expr) -> E<Option<Place>> {
        self.place_with_default(e, None)
    }

    fn place_with_default(&mut self, e: &'static Expr, fallback: Option<V>) -> E<Option<Place>> {
        Ok(match e {
            Expr::Path(p, _) if p.len() == 1 => {
                self.lookup(&p[0]).map(|(scope, slot)| self.aliases.get(&(scope, slot)).cloned().unwrap_or(Place { scope, slot, proj: Vec::new() }))
            }
            Expr::Field(inner, name) => match self.place(inner)? {
                Some(mut pl) => {
                    pl.proj.push(Proj::Field(name.clone()));
                    Some(pl)
                }
                None => None,
            },
            Expr::Index(inner, idx) => {
                let Some(mut pl) = self.place(inner)? else { return Ok(None) };
                let i = self.eval(idx, None)?;
                let V::Int(n, _) = i else { return Ok(None) };
                if n < 0 {
                    return panic(format!("index out of bounds: the index is {n}"));
                }
                pl.proj.push(Proj::Index(n as usize));
                Some(pl)
            }
            Expr::Deref(inner) | Expr::Ref(inner) | Expr::RefMut(inner) => self.place_with_default(inner, fallback)?,
            // `*map.entry(key).or_insert(start) += n`
            // `map.entry(key).or_insert_with(|| ...).push(x)`
            // `map.entry(key).or_default().push(x)`
            // `*map.entry(key).and_modify(|v| *v += 1).or_insert(1)`
            Expr::Method(recv, name, generics, args)
                if ((name == "or_insert" || name == "or_insert_with") && args.len() == 1) || (name == "or_default" && args.is_empty()) =>
            {
                let (map_expr, key_expr, modify_fn) = match recv.as_ref() {
                    Expr::Method(map, entry, _, key) if entry == "entry" && key.len() == 1 => (map.as_ref(), &key[0], None),
                    Expr::Method(inner, am, _, am_args) if am == "and_modify" && am_args.len() == 1 => {
                        let Expr::Method(map, entry, _, key) = inner.as_ref() else { return Ok(None) };
                        if entry != "entry" || key.len() != 1 {
                            return Ok(None);
                        }
                        (map.as_ref(), &key[0], Some(&am_args[0]))
                    }
                    _ => return Ok(None),
                };
                let Some(mut pl) = self.place(map_expr)? else { return Ok(None) };
                let k = self.eval(key_expr, None)?;
                // Check if key already exists so `or_insert_with` is lazy and `and_modify` runs only on hit.
                let (existing, sample) = {
                    let cur = self.place_mut(&pl)?;
                    if let V::Map(items, flags) = cur
                        && *flags & 1 == 0
                    {
                        (map_find(items, &k).map(|i| items[i].1.clone()), items.first().map(|(_, v)| v.clone()))
                    } else {
                        (None, None)
                    }
                };
                let d = if let Some(cur_val) = existing {
                    if let Some(mf) = modify_fn {
                        let f = self.eval(mf, None)?;
                        if let V::Closure(c) = &f
                            && c.params.len() == 1
                            && let Pat::Bind(var, None) = &c.params[0]
                        {
                            let var = var.clone();
                            let depth = self.scopes.len();
                            self.push_scope();
                            self.scopes.last_mut().unwrap().push((var.clone(), cur_val));
                            let _ = self.eval(c.body, None)?;
                            let updated = self.scopes.last().and_then(|s| s.iter().find(|(n, _)| n == &var).map(|(_, v)| v.clone()));
                            self.truncate_scopes(depth);
                            if let Some(nv) = updated
                                && let V::Map(items, _) = self.place_mut(&pl)?
                                && let Some(at) = map_find(items, &k)
                            {
                                items[at].1 = nv;
                            }
                        }
                    }
                    // Even on a hit, or_insert evaluates its argument after and_modify.
                    if name == "or_insert" {
                        self.eval(&args[0], None)?;
                    }
                    V::Unit
                } else if name == "or_insert_with" {
                    let f = self.eval(&args[0], None)?;
                    self.call_value(&f, vec![])?
                } else if name == "or_default" {
                    let known = generics.first().and_then(|t| self.default_of(Some(t)).ok());
                    match known.or_else(|| sample.as_ref().and_then(Self::default_like)).or(fallback) {
                        Some(v) => v,
                        None => return un("`entry(...).or_default()` without a type the interpreter can see: use `or_insert(...)` or `or_insert_with(...)`"),
                    }
                } else {
                    self.eval(&args[0], None)?
                };
                pl.proj.push(Proj::Entry(k, d));
                Some(pl)
            }
            // `cache.get_or_insert_with(BTreeMap::new).insert(k, v)`
            Expr::Method(recv, name, _, args) if matches!(name.as_str(), "get_or_insert" | "get_or_insert_with") && args.len() == 1 => {
                let Some(pl) = self.place(recv)? else { return Ok(None) };
                let V::Opt(o) = self.place_mut(&pl)? else { return Ok(None) };
                let empty = o.is_none();
                // The value of `get_or_insert` is made whether it is needed or not.
                if empty || name == "get_or_insert" {
                    let arg = self.eval(&args[0], None)?;
                    let v = if name == "get_or_insert" { arg } else { self.call_value(&arg, Vec::new())? };
                    if empty {
                        *self.place_mut(&pl)? = V::some(v);
                    }
                }
                Some(refs::inside(pl, Proj::Inner))
            }
            // `*list.last_mut().unwrap() = x`
            Expr::Method(..) | Expr::Try(_) if hands_out(e) => match self.held(e)? {
                Some(Held::Place(pl)) => Some(pl),
                _ => None,
            },
            _ => None,
        })
    }

    fn place_mut(&mut self, pl: &Place) -> E<&mut V> {
        let mut v = &mut self.scopes[pl.scope][pl.slot].1;
        for p in &pl.proj {
            v = match p {
                Proj::Inner => match v {
                    V::Opt(Some(x)) => x.as_mut(),
                    other => return un(format!("what {} holds", other.kind())),
                },
                Proj::Part(i) => match v {
                    V::Enum(_, _, held) => match held.get_mut(*i) {
                        Some(x) => x,
                        None => return un(format!("part {i} of a variant that has fewer")),
                    },
                    other => return un(format!("part {i} of {}", other.kind())),
                },
                Proj::Field(name) => match v {
                    V::Struct(_, fields) => match fields.iter_mut().find(|(n, _)| n.as_ref() == name) {
                        Some((_, x)) => x,
                        None => return un(format!("no field `{name}`")),
                    },
                    V::Tuple(items) => match name.parse::<usize>().ok().and_then(|i| items.get_mut(i)) {
                        Some(x) => x,
                        None => return un(format!("no tuple field `{name}`")),
                    },
                    other => return un(format!("assigning to field `{name}` of {}", other.kind())),
                },
                Proj::Index(i) => match v {
                    V::Vec(items) => {
                        let len = items.len();
                        match items.get_mut(*i) {
                            Some(x) => x,
                            None => return panic(format!("index out of bounds: the len is {len} but the index is {i}")),
                        }
                    }
                    other => return un(format!("assigning to an index of {}", other.kind())),
                },
                Proj::Entry(k, d) => {
                    if !matches!(v, V::Map(_, flags) if *flags & 1 == 0) {
                        return un(format!("`entry` on {}", v.kind()));
                    }
                    let V::Map(items, _) = v else { return un("`entry`") };
                    let at = match map_find(items, k) {
                        Some(at) => at,
                        None => {
                            sorted_insert(items, k.clone(), d.clone())?;
                            map_find(items, k).unwrap_or(0)
                        }
                    };
                    &mut items[at].1
                }
            };
        }
        Ok(v)
    }

    fn arith(&self, op: BinOp, a: &V, b: &V) -> E<V> {
        match (a, b) {
            (V::Int(x, tx), V::Int(y, ty)) => {
                let (x, y) = (*x, *y);
                if matches!(op, BinOp::Shl | BinOp::Shr) {
                    let t = *tx;
                    if t == IntTy::Infer {
                        // The narrowest type has 8 bits, and loses the bits shifted past them.
                        let r = if op == BinOp::Shl { x.checked_shl(y.clamp(0, 7) as u32).unwrap_or(i128::MAX) } else { x >> y.clamp(0, 7) };
                        if !(0..8).contains(&y) || !untyped_ok(r, x < 0) {
                            return untyped_refused();
                        }
                    }
                    if y < 0 || y >= t.bits() as i128 {
                        return panic(format!("attempt to shift {} with overflow", if op == BinOp::Shl { "left" } else { "right" }));
                    }
                    let r = if op == BinOp::Shl { t.wrap(x.wrapping_shl(y as u32)) } else { x >> y };
                    return Ok(V::Int(r, t));
                }
                let t = unify(*tx, *ty)?;
                let untyped = t == IntTy::Infer;
                let (r, what) = match op {
                    BinOp::Add => (x.checked_add(y), "add"),
                    BinOp::Sub => (x.checked_sub(y), "subtract"),
                    BinOp::Mul => (x.checked_mul(y), "multiply"),
                    BinOp::Div => {
                        if y == 0 {
                            return panic("attempt to divide by zero");
                        }
                        (x.checked_div(y), "divide")
                    }
                    BinOp::Rem => {
                        if y == 0 {
                            return panic("attempt to calculate the remainder with a divisor of zero");
                        }
                        if y == -1 && x == t.min() {
                            return panic("attempt to calculate the remainder with overflow");
                        }
                        (x.checked_rem(y), "calculate the remainder")
                    }
                    BinOp::BitAnd => (Some(x & y), ""),
                    BinOp::BitOr => (Some(x | y), ""),
                    BinOp::BitXor => (Some(x ^ y), ""),
                    _ => return un("this operator on integers"),
                };
                match r {
                    Some(r) if untyped && !untyped_ok(r, x < 0 || y < 0) => untyped_refused(),
                    Some(r) if t.fits(r) => Ok(V::Int(r, t)),
                    _ => panic(format!("attempt to {what} with overflow")),
                }
            }
            (V::Float(x), V::Float(y)) => Ok(V::Float(match op {
                BinOp::Add => x + y,
                BinOp::Sub => x - y,
                BinOp::Mul => x * y,
                BinOp::Div => x / y,
                BinOp::Rem => x % y,
                _ => return un("this operator on floats"),
            })),
            (V::Str(x), V::Str(y)) if op == BinOp::Add => Ok(V::Str(format!("{x}{y}"))),
            (V::Bool(x), V::Bool(y)) => Ok(V::Bool(match op {
                BinOp::BitAnd => x & y,
                BinOp::BitOr => x | y,
                BinOp::BitXor => x ^ y,
                _ => return un("this operator on bools"),
            })),
            (a, b) => un(format!("{op:?} between {} and {}", a.kind(), b.kind())),
        }
    }

    fn order(&self, a: &V, b: &V) -> E<Ordering> {
        if let (V::Enum(t, v, _), V::Enum(u, w, _)) = (a, b)
            && t == u
            && v != w
        {
            let variants: Vec<String> = if let Some(rest) = t.strip_prefix("helpers::")
                && let Some((stem, en)) = rest.split_once("::")
                && let Some((_, vs)) =
                    self.helpers.iter().find(|(s, _)| s == stem).and_then(|(_, r)| r.as_ref().ok()).and_then(|hf| hf.enums.iter().find(|(n, _)| n == en))
            {
                vs.iter().map(|(n, _)| n.clone()).collect()
            } else {
                match self.file.enums.iter().find(|(n, _)| n == t.as_ref()) {
                    Some((_, vs)) => vs.iter().map(|(n, _)| n.clone()).collect(),
                    None => self.host.error_variants(),
                }
            };
            let pos = |x: &str| variants.iter().position(|n| n == x);
            return match (pos(v), pos(w)) {
                (Some(p), Some(q)) => Ok(p.cmp(&q)),
                _ => un("comparing enum variants the interpreter does not know the order of"),
            };
        }
        compare(a, b).map_or_else(|| un(format!("comparing {} with {}", a.kind(), b.kind())), Ok)
    }

    fn binary(&mut self, op: BinOp, l: &'static Expr, r: &'static Expr, hint: Option<&Ty>) -> E<V> {
        if op == BinOp::And {
            // Names bound by `let` on the left stay visible on the right and in the block.
            return Ok(V::Bool(truthy(&self.eval(l, None)?)? && truthy(&self.eval(r, None)?)?));
        }
        if op == BinOp::Or {
            return Ok(V::Bool(truthy(&self.eval(l, None)?)? || truthy(&self.eval(r, None)?)?));
        }
        // Numbers without a type on one side take the type of the other side, as they do for
        // the compiler. Computing them has no effects, so the typed side may run first.
        let typed = |v: &V| match v {
            V::Int(_, t) if *t != IntTy::Infer => Some(*t),
            _ => None,
        };
        let shift = matches!(op, BinOp::Shl | BinOp::Shr);
        let is_arith = matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor);
        let op_hint = if is_arith { hint } else { None };
        let l_hint = if is_arith || shift { hint } else { None };
        let (mut a, mut b) = if untyped_tree(l) && !untyped_tree(r) && !shift {
            let b = self.eval(r, op_hint)?;
            let a = match typed(&b).or_else(|| op_hint.and_then(ty_int)) {
                Some(t) => self.typed_tree(l, t)?,
                None => self.eval(l, op_hint)?,
            };
            (a, b)
        } else {
            let a = self.eval(l, l_hint)?;
            let b = match typed(&a).or_else(|| op_hint.and_then(ty_int)).filter(|_| untyped_tree(r) && !shift) {
                Some(t) => self.typed_tree(r, t)?,
                None => self.eval(r, op_hint)?,
            };
            (a, b)
        };
        if let Some(t) = op_hint.and_then(ty_int) {
            if let V::Int(n, IntTy::Infer) = a
                && t.fits(n)
            {
                a = V::Int(n, t);
            }
            if let V::Int(n, IntTy::Infer) = b
                && t.fits(n)
            {
                b = V::Int(n, t);
            }
        } else if shift
            && let Some(t) = l_hint.and_then(ty_int)
            && let V::Int(n, IntTy::Infer) = a
            && t.fits(n)
        {
            a = V::Int(n, t);
        }
        Ok(match op {
            BinOp::Eq => V::Bool(equal(&a, &b).map_or_else(|| un(format!("`==` between {} and {}", a.kind(), b.kind())), Ok)?),
            BinOp::Ne => V::Bool(!equal(&a, &b).map_or_else(|| un(format!("`!=` between {} and {}", a.kind(), b.kind())), Ok)?),
            BinOp::Lt => match (&a, &b) {
                (V::Float(x), V::Float(y)) => V::Bool(x < y),
                _ => V::Bool(self.order(&a, &b)? == Ordering::Less),
            },
            BinOp::Le => match (&a, &b) {
                (V::Float(x), V::Float(y)) => V::Bool(x <= y),
                _ => V::Bool(self.order(&a, &b)? != Ordering::Greater),
            },
            BinOp::Gt => match (&a, &b) {
                (V::Float(x), V::Float(y)) => V::Bool(x > y),
                _ => V::Bool(self.order(&a, &b)? == Ordering::Greater),
            },
            BinOp::Ge => match (&a, &b) {
                (V::Float(x), V::Float(y)) => V::Bool(x >= y),
                _ => V::Bool(self.order(&a, &b)? != Ordering::Less),
            },
            _ => self.arith(op, &a, &b)?,
        })
    }

    /// The values of a struct's or variant's fields, in declaration order, with the numbers
    /// written without a type given the types the fields are declared with.
    fn typed_fields(&self, owner: &str, values: Vec<V>) -> E<Vec<V>> {
        match self.file.field_tys.iter().find(|(n, _)| n == owner) {
            Some((_, tys)) if tys.len() == values.len() => values.into_iter().zip(tys).map(|(v, t)| coerce(v, Some(t))).collect(),
            _ => Ok(values),
        }
    }

    fn make_struct(&mut self, name: &str, mut fields: Vec<(String, V)>) -> E<V> {
        let helper_lookup: Option<(&'static str, &'static File, &str)> = {
            let parts: Vec<&str> = name.split("::").collect();
            if parts.len() == 3 && (parts[0] == "helpers" || (parts[0] == "super" && self.cur_helper.is_some())) {
                let (h_stem, h_file) = self.helper_entry(parts[1])?;
                Some((h_stem, h_file, parts[2]))
            } else {
                None
            }
        };
        if let Some(layout) = self.spec_layout(name) {
            let mut out = Vec::with_capacity(layout.fields.len());
            for (n, ty) in &layout.fields {
                let Some(at) = fields.iter().position(|(f, _)| f == n.as_ref()) else {
                    return un(format!("struct `{name}` built without its field `{n}` (the compiler rejects this)"));
                };
                // Numbers written without a type take the types the fields are declared with.
                out.push((n.clone(), coerce(fields.swap_remove(at).1, ty.as_ref())?));
            }
            if let Some((extra, _)) = fields.first() {
                return un(format!("struct `{name}` has no field `{extra}` (the compiler rejects this)"));
            }
            return Ok(V::object(layout.name.clone(), out));
        }
        let order = None.or_else(|| {
            if let Some((_, h_file, sname)) = helper_lookup {
                return h_file.structs.iter().find(|(n, _)| n == sname).and_then(|(_, f)| f.clone());
            }
            let last = name.rsplit("::").next().unwrap_or(name);
            let from_struct = self.file.structs.iter().find(|(n, _)| n == name).and_then(|(_, f)| f.clone());
            from_struct.or_else(|| {
                self.file.enums.iter().flat_map(|(en, vs)| vs.iter().map(move |v| (en, v))).find_map(|(en, (vn, kind))| match kind {
                    VariantKind::Named(names) if vn == last && name == format!("{en}::{vn}") => Some(names.clone()),
                    _ => None,
                })
            })
        });
        let Some(order) = order else { return un(format!("a literal of struct `{name}`, which the interpreter does not know")) };
        let mut out = Vec::with_capacity(order.len());
        for n in &order {
            let Some(at) = fields.iter().position(|(f, _)| f == n) else {
                return un(format!("struct `{name}` built without its field `{n}` (the compiler rejects this)"));
            };
            let (f, v) = fields.swap_remove(at);
            out.push((Rc::from(f.as_str()), v));
        }
        if let Some((extra, _)) = fields.first() {
            return un(format!("struct `{name}` has no field `{extra}` (the compiler rejects this)"));
        }
        // As above, for the types the body and the helpers declare.
        if let Some((_, h_file, sname)) = helper_lookup {
            let (names, values): (Vec<Rc<str>>, Vec<V>) = out.into_iter().unzip();
            let typed = match h_file.field_tys.iter().find(|(n, _)| n == sname) {
                Some((_, tys)) if tys.len() == values.len() => values.into_iter().zip(tys).map(|(v, t)| coerce(v, Some(t))).collect::<E<Vec<V>>>()?,
                _ => values,
            };
            out = names.into_iter().zip(typed).collect();
        } else {
            let (names, values): (Vec<Rc<str>>, Vec<V>) = out.into_iter().unzip();
            out = names.into_iter().zip(self.typed_fields(name, values)?).collect();
        }
        let stored_name = match helper_lookup {
            Some((h_stem, _, sname)) => format!("helpers::{h_stem}::{sname}"),
            None => self.qualify_type(name),
        };
        Ok(V::object(Rc::from(stored_name.as_str()), out))
    }

    /// The value a path names: a variable, a constant, a unit variant, a function.
    fn path_value(&mut self, path: &[String]) -> E<V> {
        if path.len() == 1 {
            let name = path[0].as_str();
            if let Some((s, i)) = self.lookup(name) {
                if let Some(pl) = self.aliases.get(&(s, i)).cloned() {
                    return Ok(self.place_mut(&pl)?.clone());
                }
                return Ok(self.scopes[s][i].1.clone());
            }
            if let Some(c) = self.const_value(name)? {
                return Ok(c);
            }
            if name == "None" {
                return Ok(V::none());
            }
            if self.file.funcs.iter().any(|f| f.name == name) {
                return Ok(match self.cur_helper {
                    Some(stem) => V::HelperFunc(Rc::from(stem), Rc::from(name)),
                    None => V::Func(Rc::from(name)),
                });
            }
            // A named import takes precedence over the glob that supplies utilities
            // such as money() and sha256_hex(), just as in the generated module.
            if let Some((_, stem, item)) = self.file.imports.iter().find(|(local, _, _)| local == name) {
                return self.path_value(&["helpers".to_string(), stem.clone(), item.clone()]);
            }
            if matches!(
                name,
                "money"
                    | "date"
                    | "datetime"
                    | "tz_offset_mins"
                    | "sha256_hex"
                    | "hmac_sha256_hex"
                    | "sha256_base64url"
                    | "jwt_claims_unverified"
                    | "totp"
                    | "totp_secret"
                    | "verify_jwt"
                    | "verify_jwt_with_leeway"
                    | "verify_rs256_jwt"
                    | "verify_rs256_jwt_with_leeway"
                    | "json_text"
                    | "pg_vector"
                    | "file_url"
                    | "public_file_url"
                    | "url_encode"
                    | "url_decode"
                    | "base64_encode"
                    | "base64_decode"
                    | "drop"
            ) {
                return Ok(V::Func(Rc::from(name)));
            }
            if let Some(c) = match name {
                "PI" => Some(std::f64::consts::PI),
                "TAU" => Some(std::f64::consts::TAU),
                "FRAC_PI_2" => Some(std::f64::consts::FRAC_PI_2),
                "FRAC_PI_4" => Some(std::f64::consts::FRAC_PI_4),
                "E" => Some(std::f64::consts::E),
                "SQRT_2" => Some(std::f64::consts::SQRT_2),
                "LN_2" => Some(std::f64::consts::LN_2),
                "LN_10" => Some(std::f64::consts::LN_10),
                _ => None,
            } {
                return Ok(V::Float(c));
            }
            if matches!(name, "Some" | "Ok" | "Err" | "Reverse") || self.file.structs.iter().any(|(n, f)| n == name && f.is_none()) {
                return Ok(V::Ctor(Rc::new(path.to_vec())));
            }
            if self.file.structs.iter().any(|(n, f)| n == name && f.as_ref().is_some_and(|f| f.is_empty())) {
                return Ok(V::object(Rc::from(name), Vec::new()));
            }
            // Helper files also allow glob imports.
            if let Some((_, stem, _)) = self.file.imports.iter().find(|(local, _, _)| local == "*") {
                return self.path_value(&["helpers".to_string(), stem.clone(), name.to_string()]);
            }
            return un(format!("the name `{name}` (not a variable, constant or function of the body)"));
        }
        // `helpers::<stem>::<item>` or `super::<stem>::<item>` (from another helper).
        if path.len() == 3 && (path[0] == "helpers" || (path[0] == "super" && self.cur_helper.is_some())) {
            let (stem, item) = (path[1].as_str(), path[2].as_str());
            if let Some(c) = self.eval_helper_const(stem, item)? {
                return Ok(c);
            }
            let (h_stem, h_file) = self.helper_entry(stem)?;
            if h_file.funcs.iter().any(|f| f.name == item) {
                return Ok(V::HelperFunc(Rc::from(h_stem), Rc::from(item)));
            }
            if h_file.structs.iter().any(|(n, f)| n == item && f.as_ref().is_some_and(|f| f.is_empty())) {
                return Ok(V::object(Rc::from(format!("helpers::{h_stem}::{item}").as_str()), Vec::new()));
            }
            return Ok(V::Ctor(Rc::new(vec!["helpers".to_string(), h_stem.to_string(), item.to_string()])));
        }
        if path.len() == 4 && (path[0] == "helpers" || (path[0] == "super" && self.cur_helper.is_some())) {
            let (stem, ty, item) = (path[1].as_str(), path[2].as_str(), path[3].as_str());
            let (h_stem, h_file) = self.helper_entry(stem)?;
            if let Some((_, variants)) = h_file.enums.iter().find(|(n, _)| n == ty) {
                return match variants.iter().find(|(n, _)| n == item) {
                    Some((_, VariantKind::Unit)) => Ok(V::Enum(Rc::from(format!("helpers::{h_stem}::{ty}").as_str()), Rc::from(item), Vec::new())),
                    Some(_) => Ok(V::Ctor(Rc::new(vec!["helpers".to_string(), h_stem.to_string(), ty.to_string(), item.to_string()]))),
                    None if h_file.methods.iter().any(|(t, f)| t == ty && f.name == item) => {
                        Ok(V::Ctor(Rc::new(vec!["helpers".to_string(), h_stem.to_string(), ty.to_string(), item.to_string()])))
                    }
                    None => un(format!("`helpers::{h_stem}::{ty}::{item}` is not a variant of `{ty}`")),
                };
            }
            return Ok(V::Ctor(Rc::new(vec!["helpers".to_string(), h_stem.to_string(), ty.to_string(), item.to_string()])));
        }
        let raw_ty = path[path.len() - 2].as_str();
        let item = path[path.len() - 1].as_str();
        let resolved_self = if raw_ty == "Self" { self.cur_self.clone() } else { None };
        let ty = resolved_self.as_deref().unwrap_or(raw_ty);
        if path.len() == 2
            && raw_ty != "Self"
            && let Some((stem, imported_ty)) = self.resolve_imported_type(raw_ty)
        {
            return self.path_value(&["helpers".to_string(), stem, imported_ty, item.to_string()]);
        }
        if let Some(t) = IntTy::parse(ty) {
            return match item {
                "MAX" => Ok(V::Int(t.max(), t)),
                "MIN" => Ok(V::Int(t.min(), t)),
                "BITS" => Ok(V::Int(t.bits() as i128, IntTy::U32)),
                _ => Ok(V::Ctor(Rc::new(path.to_vec()))),
            };
        }
        if let Some(c) = self.const_value(&path.join("::"))? {
            return Ok(c);
        }
        if ty == "Error" {
            if !self.host.error_variants().iter().any(|v| v == item) {
                return un(format!("`Error::{item}` is not a variant of this script's Error (the compiler rejects this)"));
            }
            return Ok(if matches!(item, "Invalid" | "Redirect" | "Db") || self.host.error_has_string_payload(item) {
                V::Ctor(Rc::new(path.to_vec()))
            } else {
                V::Enum(Rc::from("Error"), Rc::from(item), Vec::new())
            });
        }
        if let Some((_, variants)) = self.file.enums.iter().find(|(n, _)| n == ty) {
            let qname = self.qualify_type(ty);
            return match variants.iter().find(|(n, _)| n == item) {
                Some((_, VariantKind::Unit)) => Ok(V::Enum(Rc::from(qname.as_str()), Rc::from(item), Vec::new())),
                Some(_) => Ok(V::Ctor(Rc::new(path.to_vec()))),
                None if self.file.methods.iter().any(|(t, f)| t == ty && f.name == item) => Ok(V::Ctor(Rc::new(path.to_vec()))),
                None => un(format!("`{ty}::{item}` is not a variant of `{ty}`")),
            };
        }
        if ty == "Option" && item == "None" {
            return Ok(V::none());
        }
        if ty == "f64" {
            let known = match item {
                "MAX" => f64::MAX,
                "MIN" => f64::MIN,
                "INFINITY" => f64::INFINITY,
                "NEG_INFINITY" => f64::NEG_INFINITY,
                "NAN" => f64::NAN,
                "EPSILON" => f64::EPSILON,
                "MIN_POSITIVE" => f64::MIN_POSITIVE,
                _ => return Ok(V::Ctor(Rc::new(path.to_vec()))),
            };
            return Ok(V::Float(known));
        }
        if ty == "Ordering" && matches!(item, "Less" | "Equal" | "Greater") {
            return Ok(V::Enum(Rc::from("Ordering"), Rc::from(item), Vec::new()));
        }
        if ty == "Json" && item == "Null" {
            return Ok(V::Json(kumi_rt::json::Json::Null));
        }
        Ok(V::Ctor(Rc::new(path.to_vec())))
    }

    /// Run a closure's body seeing exactly the variables that existed where it was written:
    /// the scopes it was made in must still be there, and what was declared since is put aside.
    /// What it made of its `&mut` parameters goes into `changed`, by their number.
    fn run_closure(&mut self, c: &Closure, args: Vec<V>, changed: &mut Vec<Option<V>>) -> E<V> {
        self.ids.truncate(self.scopes.len());
        let depth = c.captured.len();
        if depth > self.scopes.len() || c.captured.iter().zip(&self.ids).any(|((id, _), cur)| id != cur) {
            return un("a closure called after the block it was made in has ended");
        }
        let later_scopes = self.scopes.split_off(depth);
        let later_ids = self.ids.split_off(depth);
        let later_vars: Vec<Vec<(String, V)>> = c.captured.iter().zip(self.scopes.iter_mut()).map(|((_, len), s)| s.split_off((*len).min(s.len()))).collect();
        let saved_aliases = std::mem::take(&mut self.aliases);
        for (&(s, slot), pl) in &saved_aliases {
            if s < depth && slot < c.captured[s].1 {
                self.aliases.insert((s, slot), pl.clone());
            }
        }
        self.push_scope();
        let mut r = Ok(V::Unit);
        let mut outs = Vec::new();
        for ((i, (p, ty)), a) in c.params.iter().zip(c.tys).enumerate().zip(args) {
            // A number written without a type takes the type the parameter is declared with.
            let a = match coerce(a, ty.as_ref()) {
                Ok(a) => a,
                Err(e) => {
                    r = Err(e);
                    break;
                }
            };
            match self.bind(p, &a) {
                // As in a function: the parameter stands for the place it is in.
                Ok(true) if ty.as_ref().is_some_and(is_out) => {
                    if let (Pat::Bind(..), Some(slot)) = (p, self.scopes.last().map(|s| s.len() - 1)) {
                        self.aliases.insert((depth, slot), Place { scope: depth, slot, proj: Vec::new() });
                        outs.push((i, slot));
                    }
                }
                Ok(true) => {}
                Ok(false) => r = un("a closure parameter pattern that does not match"),
                Err(e) => r = Err(e),
            }
        }
        if r.is_ok() {
            let ret = std::mem::replace(&mut self.ret, c.ret);
            r = match self.eval(c.body, c.ret) {
                Err(Ctl::Return(v)) => Ok(v),
                other => other,
            }
            .and_then(|v| coerce(v, c.ret));
            self.ret = ret;
        }
        changed.resize(c.params.len(), None);
        for (i, slot) in outs {
            changed[i] = self.scopes.get_mut(depth).and_then(|s| s.get_mut(slot)).map(|(_, v)| std::mem::replace(v, V::Unit));
        }
        self.truncate_scopes(depth);
        self.ids.truncate(depth);
        for (s, vars) in self.scopes.iter_mut().zip(later_vars) {
            s.extend(vars);
        }
        self.scopes.extend(later_scopes);
        self.ids.extend(later_ids);
        self.aliases = saved_aliases;
        r
    }

    /// Whether calling `f` is seen to change nothing outside itself: a function of the body
    /// (which has no variables of its caller's and is not handed `cx` here), or a closure
    /// whose body holds no assignment, no changing method, no `cx` and no call of anything
    /// but the body's functions and the built-in ones.
    fn changes_nothing(&self, f: &V) -> bool {
        // Through a `&mut` parameter or `&mut self` a function changes something of its caller's.
        fn through(f: &Func) -> bool {
            f.params.iter().any(|(_, t)| is_out(t))
        }
        fn block(file: &Known, b: &Block) -> bool {
            b.stmts.iter().all(|s| match s {
                Stmt::Let(_, _, init, els) => init.as_ref().is_none_or(|e| expr(file, e)) && els.as_ref().is_none_or(|b| block(file, b)),
                Stmt::Expr(e, _) => expr(file, e),
            })
        }
        fn all(file: &Known, es: &[Expr]) -> bool {
            es.iter().all(|e| expr(file, e))
        }
        fn expr(file: &Known, e: &Expr) -> bool {
            match e {
                Expr::Lit(_) | Expr::Break | Expr::Continue => true,
                Expr::Path(p, _) => p.first().is_none_or(|n| n != "cx"),
                Expr::Assign(..) | Expr::RefMut(_) => false,
                Expr::Closure(_, _, _, body, _) => expr(file, body),
                Expr::Neg(x) | Expr::Not(x) | Expr::Deref(x) | Expr::Ref(x) | Expr::Try(x) | Expr::Cast(x, _) | Expr::Field(x, _) | Expr::Let(_, x) => {
                    expr(file, x)
                }
                Expr::Binary(_, l, r) | Expr::Index(l, r) | Expr::Repeat(l, r, _) => expr(file, l) && expr(file, r),
                Expr::Call(callee, args) => {
                    if matches!(callee.as_ref(), Expr::Path(p, _) if file.function(p).is_some_and(through)) {
                        return false;
                    }
                    let known = matches!(callee.as_ref(), Expr::Path(p, _) if p.len() > 1 || file.function(p).is_some()
                        || p.first().is_some_and(|n| matches!(n.as_str(), "Some" | "Ok" | "Err" | "Reverse" | "money" | "date" | "datetime" | "sha256_hex" | "hmac_sha256_hex" | "sha256_base64url" | "jwt_claims_unverified" | "totp" | "totp_secret" | "verify_jwt" | "verify_jwt_with_leeway" | "verify_rs256_jwt" | "verify_rs256_jwt_with_leeway" | "json_text" | "pg_vector" | "file_url" | "public_file_url" | "url_encode" | "url_decode" | "base64_encode" | "base64_decode")
                            || file.file.structs.iter().any(|(s, _)| s == n)));
                    known && all(file, args)
                }
                Expr::Method(recv, name, _, args) => {
                    !MUTATING.contains(&name.as_str()) && !file.methods(name).any(through) && !hands_out(e) && expr(file, recv) && all(file, args)
                }
                Expr::If(c, then, els) => expr(file, c) && block(file, then) && els.as_ref().is_none_or(|e| expr(file, e)),
                Expr::Match(x, arms) => expr(file, x) && arms.iter().all(|(_, guard, body)| guard.as_ref().is_none_or(|g| expr(file, g)) && expr(file, body)),
                Expr::Block(b) => block(file, b),
                Expr::For(_, it, body) => expr(file, it) && block(file, body),
                Expr::Return(x) => x.as_ref().is_none_or(|x| expr(file, x)),
                Expr::Tuple(es) | Expr::Array(es, _) => all(file, es),
                Expr::Struct(_, fields, base) => fields.iter().all(|(_, e)| expr(file, e)) && base.as_ref().is_none_or(|b| expr(file, b)),
                Expr::Range(lo, hi, _) => lo.as_ref().is_none_or(|x| expr(file, x)) && hi.as_ref().is_none_or(|x| expr(file, x)),
                Expr::Format(_, pos, named) => all(file, pos) && named.iter().all(|(_, e)| expr(file, e)),
                Expr::Matches(x, _, guard) => expr(file, x) && guard.as_ref().is_none_or(|g| expr(file, g)),
            }
        }
        match f {
            V::Func(_) | V::HelperFunc(..) => true,
            V::Closure(c) => expr(&Known { file: self.file, helpers: self.helpers }, c.body),
            _ => false,
        }
    }

    /// Call a closure with what it takes; `placed`: whoever calls puts what it made of its
    /// `&mut` parameters back where they came from.
    fn call_closure(&mut self, c: &Rc<Closure>, args: Vec<V>, placed: bool) -> E<(V, Vec<Option<V>>)> {
        if args.len() != c.params.len() {
            return un("a closure called with the wrong number of arguments");
        }
        if !placed && c.tys.iter().zip(&args).any(|(ty, a)| ty.as_ref().is_some_and(is_out) && !a.is_cap()) {
            return un("a closure with a `&mut` parameter, called by something else than its name");
        }
        let mut changed = Vec::new();
        let c = c.clone();
        // A `move` closure runs among its own variables, wherever it is called.
        if let Some(own) = &c.own {
            let (scopes, ids) = own.take();
            self.ids.truncate(self.scopes.len());
            let outer = (std::mem::replace(&mut self.scopes, scopes), std::mem::replace(&mut self.ids, ids), std::mem::take(&mut self.aliases));
            let (frame, saved_ret) = (std::mem::replace(&mut self.frame, c.frame), self.ret.take());
            let r = self.run_closure(&c, args, &mut changed);
            self.ids.truncate(self.scopes.len());
            let kept = (std::mem::replace(&mut self.scopes, outer.0), std::mem::replace(&mut self.ids, outer.1));
            self.aliases = outer.2;
            *own.borrow_mut() = kept;
            (self.frame, self.ret) = (frame, saved_ret);
            return Ok((r?, changed));
        }
        // A closure passed to another function runs among the variables of the one that made it.
        let other = if c.frame != self.frame {
            let Some(at) = self.suspended.iter().position(|(f, _, _, _)| *f == c.frame) else {
                return un("a closure called after the function that made it returned");
            };
            self.ids.truncate(self.scopes.len());
            std::mem::swap(&mut self.scopes, &mut self.suspended[at].1);
            std::mem::swap(&mut self.ids, &mut self.suspended[at].2);
            std::mem::swap(&mut self.aliases, &mut self.suspended[at].3);
            Some((at, std::mem::replace(&mut self.frame, c.frame)))
        } else {
            None
        };
        let saved_ret = self.ret.take();
        let r = self.run_closure(&c, args, &mut changed);
        self.ret = saved_ret;
        if let Some((at, frame)) = other {
            self.ids.truncate(self.scopes.len());
            std::mem::swap(&mut self.scopes, &mut self.suspended[at].1);
            std::mem::swap(&mut self.ids, &mut self.suspended[at].2);
            std::mem::swap(&mut self.aliases, &mut self.suspended[at].3);
            self.frame = frame;
        }
        Ok((r?, changed))
    }

    pub fn call_value(&mut self, f: &V, args: Vec<V>) -> E<V> {
        match f {
            V::Closure(c) => Ok(self.call_closure(c, args, false)?.0),
            V::Func(name) => match name.as_ref() {
                "money" | "date" | "datetime" => {
                    let [V::Int(n, _)] = args.as_slice() else { return un(format!("`{name}` takes one integer")) };
                    let n = *n as i64;
                    Ok(V::Str(match name.as_ref() {
                        "money" => kumi_rt::fmt::money(n),
                        "date" => kumi_rt::fmt::date(n),
                        _ => kumi_rt::fmt::datetime(n),
                    }))
                }
                "hmac_sha256_hex" => {
                    let [V::Str(key), V::Str(text)] = args.as_slice() else { return un("`hmac_sha256_hex` takes a key and a text".to_string()) };
                    Ok(V::Str(kumi_rt::sha::hmac_sha256_hex(key, text)))
                }
                "sha256_base64url" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`sha256_base64url` takes one text".to_string()) };
                    Ok(V::Str(kumi_rt::otp::sha256_base64url(text)))
                }
                "jwt_claims_unverified" => {
                    let [V::Str(token)] = args.as_slice() else { return un("`jwt_claims_unverified` takes one text".to_string()) };
                    Ok(V::Payload(Claims(Rc::new(kumi_rt::otp::jwt_claims_unverified(token)))))
                }
                "totp_secret" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`totp_secret` takes one text".to_string()) };
                    Ok(V::Str(kumi_rt::otp::totp_secret(text)))
                }
                "totp" => {
                    let [V::Str(secret), V::Int(now, _)] = args.as_slice() else { return un("`totp` takes a secret and a time in milliseconds".to_string()) };
                    Ok(V::Str(kumi_rt::otp::totp(secret, *now as i64)))
                }
                "verify_jwt" | "verify_jwt_with_leeway" | "verify_rs256_jwt" | "verify_rs256_jwt_with_leeway" => {
                    let (token, jwks, issuer, aud, now, leeway) = if matches!(name.as_ref(), "verify_jwt" | "verify_rs256_jwt") {
                        let [V::Str(token), V::Str(jwks), V::Str(issuer), aud, V::Int(now, _)] = args.as_slice() else {
                            return un(format!("`{name}` takes (token, jwks, issuer, audience, now_ms)"));
                        };
                        (token, jwks, issuer, aud, *now as i64, 0i64)
                    } else {
                        let [V::Str(token), V::Str(jwks), V::Str(issuer), aud, V::Int(now, _), V::Int(leeway, _)] = args.as_slice() else {
                            return un(format!("`{name}` takes (token, jwks, issuer, audience, now_ms, leeway_secs)"));
                        };
                        (token, jwks, issuer, aud, *now as i64, *leeway as i64)
                    };
                    let audience = match aud {
                        V::Opt(None) => None,
                        V::Opt(Some(x)) => match x.as_ref() {
                            V::Str(s) => Some(s.as_str()),
                            _ => return un(format!("`{name}` audience must be Option<&str>")),
                        },
                        _ => return un(format!("`{name}` audience must be Option<&str>")),
                    };
                    Ok(match kumi_rt::jwt::verify_jwt_with_leeway(token, jwks, issuer, audience, now, leeway) {
                        Ok(v) => V::ok(V::object(
                            Rc::from("VerifiedJwt"),
                            vec![
                                (Rc::from("sub"), V::Str(v.sub)),
                                (Rc::from("org_id"), V::Opt(v.org_id.map(|s| Box::new(V::Str(s))))),
                                (Rc::from("org_role"), V::Opt(v.org_role.map(|s| Box::new(V::Str(s))))),
                                (Rc::from("email"), V::Opt(v.email.map(|s| Box::new(V::Str(s))))),
                                (Rc::from("azp"), V::Opt(v.azp.map(|s| Box::new(V::Str(s))))),
                                (Rc::from("sts"), V::Opt(v.sts.map(|s| Box::new(V::Str(s))))),
                                (Rc::from("version"), V::Opt(v.version.map(|n| Box::new(V::int(n))))),
                                (Rc::from("exp"), V::int(v.exp)),
                                (Rc::from("claims_json"), V::Str(v.claims_json)),
                            ],
                        )),
                        Err(e) => V::err(V::Str(e)),
                    })
                }
                "tz_offset_mins" => {
                    let [V::Str(tz), V::Int(ms, _)] = args.as_slice() else {
                        return un("`tz_offset_mins` takes a timezone name and a time in milliseconds".to_string());
                    };
                    Ok(V::Opt(kumi_rt::time::tz_offset_mins(tz, *ms as i64).map(|m| Box::new(V::int(m)))))
                }
                "sha256_hex" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`sha256_hex` takes one text".to_string()) };
                    Ok(V::Str(kumi_rt::sha::sha256_hex(text)))
                }
                "json_text" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`json_text` takes one text".to_string()) };
                    Ok(V::Str(kumi_rt::outbound::json_text(text)))
                }
                "pg_vector" => {
                    let [V::Vec(items)] = args.as_slice() else {
                        return un("`pg_vector` takes a float slice/Vec".to_string());
                    };
                    let mut vals = Vec::with_capacity(items.len());
                    for item in items {
                        match item {
                            V::Float(f) => vals.push(*f),
                            V::Int(n, _) => vals.push(*n as f64),
                            _ => return un("`pg_vector` items must be numbers".to_string()),
                        }
                    }
                    Ok(V::Str(kumi_rt::fmt::pg_vector(&vals)))
                }
                "file_url" => {
                    let [V::Int(id, _)] = args.as_slice() else { return un("`file_url` takes one integer file id".to_string()) };
                    Ok(V::Str(kumi_rt::files::url(*id as i64)))
                }
                "public_file_url" => {
                    let [V::Int(id, _)] = args.as_slice() else { return un("`public_file_url` takes one integer file id".to_string()) };
                    Ok(V::Str(kumi_rt::files::public_url(*id as i64)))
                }
                "url_encode" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`url_encode` takes one text".to_string()) };
                    Ok(V::Str(kumi_rt::fmt::url_encode(text)))
                }
                "url_decode" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`url_decode` takes one text".to_string()) };
                    Ok(V::Opt(kumi_rt::fmt::url_decode(text).map(|s| Box::new(V::Str(s)))))
                }
                "base64_encode" => match args.as_slice() {
                    [V::Vec(items)] => {
                        let mut bytes = Vec::with_capacity(items.len());
                        for x in items {
                            let V::Int(n, _) = x else { return un("`base64_encode` expects bytes".to_string()) };
                            bytes.push(*n as u8);
                        }
                        Ok(V::Str(kumi_rt::fmt::base64_encode(&bytes)))
                    }
                    [V::Str(text)] => Ok(V::Str(kumi_rt::fmt::base64_encode(text.as_bytes()))),
                    _ => un("`base64_encode` takes bytes".to_string()),
                },
                "base64_decode" => {
                    let [V::Str(text)] = args.as_slice() else { return un("`base64_decode` takes one text".to_string()) };
                    Ok(V::Opt(kumi_rt::fmt::base64_decode(text).map(|b| Box::new(V::list(b.into_iter().map(|x| V::Int(x as i128, IntTy::U8)).collect())))))
                }
                "drop" => Ok(V::Unit),
                _ => self.call_named(name, args),
            },
            V::HelperFunc(stem, name) => self.call_helper_fn(stem, name, args),
            V::Ctor(path) => self.construct(path, args),
            other => un(format!("calling {}", other.kind())),
        }
    }

    fn construct(&mut self, path: &[String], mut args: Vec<V>) -> E<V> {
        let last = path.last().map(String::as_str).unwrap_or("");
        let ty = if path.len() >= 2 { path[path.len() - 2].as_str() } else { "" };
        let one = |args: &mut Vec<V>| if args.len() == 1 { Ok(args.remove(0)) } else { un(format!("`{}` takes one argument", path.join("::"))) };
        if last == "default" && args.is_empty() && path.len() >= 2 && ty != "Default" {
            return self.default_of(Some(&Ty::Path(ty.to_string(), Vec::new())));
        }
        // A `type` of the file's own stands for what it is an alias of.
        if path.len() == 2
            && let Some((_, Ty::Path(real, _))) = self.file.type_aliases.iter().find(|(n, _)| n == ty)
            && real != ty
        {
            let real: Vec<String> = real.split("::").map(str::to_string).chain([last.to_string()]).collect();
            return self.construct(&real, args);
        }
        if path.len() == 1 || ty == "Option" || ty == "Result" {
            match last {
                "Some" => return Ok(V::some(one(&mut args)?)),
                "Ok" => return Ok(V::ok(one(&mut args)?)),
                "Err" => return Ok(V::err(one(&mut args)?)),
                _ => {}
            }
        }
        if path.len() == 1 {
            if self.file.structs.iter().any(|(n, f)| n == last && f.is_none()) {
                let args = self.typed_fields(last, args)?;
                let fields = args.into_iter().enumerate().map(|(i, v)| (Rc::from(i.to_string().as_str()), v)).collect();
                return Ok(V::object(Rc::from(last), fields));
            }
            // `sort_by_key(|r| Reverse(r.total))`: `value::compare` turns it around.
            if last == "Reverse" {
                return Ok(V::Enum(Rc::from(crate::interp::value::REVERSE), Rc::from("Reverse"), vec![one(&mut args)?]));
            }
            return un(format!("calling `{last}`"));
        }
        if path.len() == 3 && (path[0] == "helpers" || (path[0] == "super" && self.cur_helper.is_some())) {
            let (h_stem, h_file) = self.helper_entry(&path[1])?;
            let item = path[2].as_str();
            if h_file.funcs.iter().any(|f| f.name == item) {
                return self.call_helper_fn(h_stem, item, args);
            }
            if h_file.structs.iter().any(|(n, f)| n == item && f.is_none()) {
                let typed = match h_file.field_tys.iter().find(|(n, _)| n == item) {
                    Some((_, tys)) if tys.len() == args.len() => args.into_iter().zip(tys).map(|(v, t)| coerce(v, Some(t))).collect::<E<Vec<V>>>()?,
                    _ => args,
                };
                let fields = typed.into_iter().enumerate().map(|(i, v)| (Rc::from(i.to_string().as_str()), v)).collect();
                return Ok(V::object(Rc::from(format!("helpers::{h_stem}::{item}").as_str()), fields));
            }
        }
        if path.len() == 4 && (path[0] == "helpers" || (path[0] == "super" && self.cur_helper.is_some())) {
            let (h_stem, h_file) = self.helper_entry(&path[1])?;
            let (hty, hitem) = (path[2].as_str(), path[3].as_str());
            if let Some((_, f)) = h_file.methods.iter().find(|(t, f)| t == hty && f.name == hitem) {
                let (saved_file, saved_helper, saved_self) = (self.file, self.cur_helper, self.cur_self.take());
                self.file = h_file;
                self.cur_helper = Some(h_stem);
                self.cur_self = Some(hty.to_string());
                let res = self.call_fn(f, args, false).map(|(v, _)| v);
                self.file = saved_file;
                self.cur_helper = saved_helper;
                self.cur_self = saved_self;
                return res;
            }
            if let Some((_, variants)) = h_file.enums.iter().find(|(n, _)| n == hty) {
                return match variants.iter().find(|(n, _)| n == hitem) {
                    Some((_, VariantKind::Tuple(n))) if *n == args.len() => {
                        let owner = format!("{hty}::{hitem}");
                        let typed = match h_file.field_tys.iter().find(|(n, _)| n == &owner) {
                            Some((_, tys)) if tys.len() == args.len() => args.into_iter().zip(tys).map(|(v, t)| coerce(v, Some(t))).collect::<E<Vec<V>>>()?,
                            _ => args,
                        };
                        Ok(V::Enum(Rc::from(format!("helpers::{h_stem}::{hty}").as_str()), Rc::from(hitem), typed))
                    }
                    _ => un(format!("`helpers::{h_stem}::{hty}::{hitem}` with these arguments")),
                };
            }
            if h_file.type_aliases.iter().any(|(n, _)| n == hty) {
                let (saved_file, saved_helper) = (self.file, self.cur_helper);
                self.file = h_file;
                self.cur_helper = Some(h_stem);
                let res = self.construct(&[hty.to_string(), hitem.to_string()], args);
                self.file = saved_file;
                self.cur_helper = saved_helper;
                return res;
            }
        }
        if path.len() == 2
            && ty != "Self"
            && let Some((stem, imported_ty)) = self.resolve_imported_type(ty)
        {
            return self.construct(&["helpers".to_string(), stem, imported_ty, last.to_string()], args);
        }
        let resolved_self = if ty == "Self" { self.cur_self.clone() } else { None };
        let ty = resolved_self.as_deref().unwrap_or(ty);
        if ty == "char"
            && args.len() == 1
            && let V::Char(c) = args[0]
        {
            return Ok(V::Bool(match last {
                "is_whitespace" => c.is_whitespace(),
                "is_ascii_whitespace" => c.is_ascii_whitespace(),
                "is_numeric" => c.is_numeric(),
                "is_alphanumeric" => c.is_alphanumeric(),
                "is_alphabetic" => c.is_alphabetic(),
                "is_lowercase" => c.is_lowercase(),
                "is_uppercase" => c.is_uppercase(),
                "is_control" => c.is_control(),
                "is_ascii" => c.is_ascii(),
                "is_ascii_digit" => c.is_ascii_digit(),
                "is_ascii_alphanumeric" => c.is_ascii_alphanumeric(),
                "is_ascii_alphabetic" => c.is_ascii_alphabetic(),
                "is_ascii_lowercase" => c.is_ascii_lowercase(),
                "is_ascii_uppercase" => c.is_ascii_uppercase(),
                "is_ascii_punctuation" => c.is_ascii_punctuation(),
                "is_ascii_hexdigit" => c.is_ascii_hexdigit(),
                "is_ascii_control" => c.is_ascii_control(),
                "is_ascii_graphic" => c.is_ascii_graphic(),
                _ => return un(format!("`char::{last}`")),
            }));
        }
        if ty == "Error" {
            return match (last, args.as_slice()) {
                ("Invalid", [V::Str(_)]) | ("Redirect", [V::Str(_)]) | ("Db", [V::DbErr(_)]) => Ok(V::Enum(Rc::from("Error"), Rc::from(last), args)),
                (v, [V::Str(_)]) if self.host.error_has_string_payload(v) => Ok(V::Enum(Rc::from("Error"), Rc::from(v), args)),
                _ => un(format!("`Error::{last}` with these arguments (the compiler rejects this)")),
            };
        }
        let file = self.file;
        if let Some((_, f)) = file.methods.iter().find(|(t, f)| t == ty && f.name == last) {
            let saved_self = self.cur_self.replace(ty.to_string());
            let res = self.call_fn(f, args, false).map(|(v, _)| v);
            self.cur_self = saved_self;
            return res;
        }
        if let Some((_, variants)) = file.enums.iter().find(|(n, _)| n == ty) {
            let qname = self.qualify_type(ty);
            return match variants.iter().find(|(n, _)| n == last) {
                Some((_, VariantKind::Tuple(n))) if *n == args.len() => {
                    let args = self.typed_fields(&format!("{ty}::{last}"), args)?;
                    Ok(V::Enum(Rc::from(qname.as_str()), Rc::from(last), args))
                }
                _ => un(format!("`{ty}::{last}` with these arguments")),
            };
        }
        // Associated functions of the standard types a body can name.
        match (ty, last, args.len()) {
            // Dates and times: the runtime's own constructors.
            ("Date", "new", 3) => {
                let (y, m, d) = (as_int(&args[0])?, as_int(&args[1])?, as_int(&args[2])?);
                let fit = |n: i128| i64::try_from(n).unwrap_or(i64::MAX);
                Ok(V::Opt(kumi_rt::time::Date::new(fit(y), fit(m), fit(d)).map(|d| Box::new(V::Date(d)))))
            }
            ("Date", "parse", 1) => Ok(V::Opt(kumi_rt::time::Date::parse(as_str(&args[0])?).map(|d| Box::new(V::Date(d))))),
            ("Date", "from_ms", 1) => match &args[0] {
                V::Int(n, IntTy::I64 | IntTy::Infer) if IntTy::I64.fits(*n) => Ok(V::Date(kumi_rt::time::Date::from_ms(*n as i64))),
                other => un(format!("Date::from_ms({})", other.kind())),
            },
            ("DateTime", "parse", 1) => Ok(V::Opt(kumi_rt::time::DateTime::parse(as_str(&args[0])?).map(|t| Box::new(V::DateTime(t))))),
            ("DateTime", "from_ms", 1) => match &args[0] {
                V::Int(n, IntTy::I64 | IntTy::Infer) if IntTy::I64.fits(*n) => Ok(V::DateTime(kumi_rt::time::DateTime::from_ms(*n as i64))),
                other => un(format!("DateTime::from_ms({})", other.kind())),
            },
            ("DateTime", "from_local", 7) => {
                let fit = |v: &V| -> E<i64> { Ok(i64::try_from(as_int(v)?).unwrap_or(i64::MAX)) };
                Ok(V::Opt(
                    kumi_rt::time::DateTime::from_local(
                        fit(&args[0])?,
                        fit(&args[1])?,
                        fit(&args[2])?,
                        fit(&args[3])?,
                        fit(&args[4])?,
                        fit(&args[5])?,
                        fit(&args[6])?,
                    )
                    .map(|t| Box::new(V::DateTime(t))),
                ))
            }
            ("DateTime", "from_tz_local", 7) => {
                let fit = |v: &V| -> E<i64> { Ok(i64::try_from(as_int(v)?).unwrap_or(i64::MAX)) };
                let tz = as_str(&args[6])?;
                Ok(V::Opt(
                    kumi_rt::time::DateTime::from_tz_local(fit(&args[0])?, fit(&args[1])?, fit(&args[2])?, fit(&args[3])?, fit(&args[4])?, fit(&args[5])?, tz)
                        .map(|t| Box::new(V::DateTime(t))),
                ))
            }
            ("Url", "parse", 1) => Ok(V::Opt(kumi_rt::fmt::Url::parse(as_str(&args[0])?).map(|u| Box::new(V::Url(u))))),
            ("Json", "parse", 1) => Ok(match kumi_rt::json::Json::parse(as_str(&args[0])?) {
                Ok(j) => V::ok(V::Json(j)),
                Err(e) => V::err(V::Str(e)),
            }),
            ("FileAnswer", "text" | "inline_text", 3) => {
                let (name, ty, V::Str(text)) = (as_str(&args[0])?, as_str(&args[1])?, &args[2]) else { return un("a FileAnswer of something that is no text") };
                let made = if last == "text" { kumi_rt::files::FileAnswer::text } else { kumi_rt::files::FileAnswer::inline_text };
                Ok(V::File(Box::new(made(name, ty, text.clone()))))
            }
            ("FileAnswer", "bytes", 3) => {
                let V::Vec(items) = &args[2] else { return un("a FileAnswer of something that is no bytes") };
                let byte = |x: &V| match x {
                    V::Int(n, _) => u8::try_from(*n).ok(),
                    _ => None,
                };
                let Some(bytes) = items.iter().map(byte).collect() else { return un("a FileAnswer of something that is no bytes") };
                Ok(V::File(Box::new(kumi_rt::files::FileAnswer::bytes(as_str(&args[0])?, as_str(&args[1])?, bytes))))
            }
            ("FileAnswer", "csv", 2) => match args.pop() {
                Some(V::Csv(csv)) => Ok(V::File(Box::new(kumi_rt::files::FileAnswer::csv(as_str(&args[0])?, *csv)))),
                _ => un("`FileAnswer::csv` of something that is no Csv"),
            },
            ("FileAnswer", "kept", 1) => match &args[0] {
                V::Int(n, IntTy::I64 | IntTy::Infer) if IntTy::I64.fits(*n) => Ok(V::File(Box::new(kumi_rt::files::FileAnswer::kept(*n as i64)))),
                other => un(format!("`FileAnswer::kept` of {}", other.kind())),
            },
            ("Csv", "new" | "default", 0) => Ok(V::Csv(Box::default())),
            ("Mail", "new", 3) => {
                let mail = kumi_rt::run::Mail::new(as_str(&args[0])?, as_str(&args[1])?, as_str(&args[2])?);
                Ok(V::Mail(Box::new(mail)))
            }
            ("Json", "from", 1) => Ok(V::Json(match &args[0] {
                V::Int(n, _) => (*n as i64).into(),
                V::Float(n) => (*n).into(),
                V::Bool(b) => (*b).into(),
                V::Str(s) => s.as_str().into(),
                other => return un(format!("Json::from({})", other.kind())),
            })),
            ("Json", "null", 0) => Ok(V::Json(kumi_rt::json::Json::Null)),
            ("Json", "bool", 1) | ("Json", "Bool", 1) => Ok(V::Json(kumi_rt::json::Json::Bool(truthy(&args[0])?))),
            ("Json", "int_val", 1) | ("Json", "Int", 1) => Ok(V::Json(kumi_rt::json::Json::Int(as_int(&args[0])? as i64))),
            ("Json", "float_val", 1) | ("Json", "Float", 1) => match &args[0] {
                V::Float(f) => Ok(V::Json(kumi_rt::json::Json::Float(*f))),
                other => un(format!("Json::Float({})", other.kind())),
            },
            ("Json", "str", 1) | ("Json", "Str", 1) => Ok(V::Json(kumi_rt::json::Json::Str(as_str(&args[0])?.to_string()))),
            ("Json", "array", 1) | ("Json", "Arr", 1) => match one(&mut args)? {
                V::Vec(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    for x in items {
                        match x {
                            V::Json(j) => out.push(j),
                            other => return un(format!("Json::Arr item {}", other.kind())),
                        }
                    }
                    Ok(V::Json(kumi_rt::json::Json::Arr(out)))
                }
                other => un(format!("Json::Arr({})", other.kind())),
            },
            ("Json", "object", 1) | ("Json", "Obj", 1) => match one(&mut args)? {
                V::Vec(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    for x in items {
                        match x {
                            V::Tuple(mut pair) if pair.len() == 2 => {
                                let v = pair.pop().unwrap();
                                let k = pair.pop().unwrap();
                                match (k, v) {
                                    (V::Str(ks), V::Json(jv)) => out.push((ks, jv)),
                                    (a, b) => return un(format!("Json::Obj entry ({}, {})", a.kind(), b.kind())),
                                }
                            }
                            other => return un(format!("Json::Obj entry {}", other.kind())),
                        }
                    }
                    Ok(V::Json(kumi_rt::json::Json::Obj(out)))
                }
                other => un(format!("Json::Obj({})", other.kind())),
            },
            ("String", "new", 0) => Ok(V::Str(String::new())),
            ("String", "with_capacity", 1) => Ok(V::Str(String::new())),
            ("String", "from", 1) => match one(&mut args)? {
                V::Str(s) => Ok(V::Str(s)),
                V::Char(c) => Ok(V::Str(c.to_string())),
                other => un(format!("String::from({})", other.kind())),
            },
            ("String", "from_utf8", 1) => match one(&mut args)? {
                V::Vec(items) => {
                    let mut bytes = Vec::with_capacity(items.len());
                    for x in items {
                        match x {
                            V::Int(n, _) if (0..=255).contains(&n) => bytes.push(n as u8),
                            other => return un(format!("String::from_utf8 with element {}", other.kind())),
                        }
                    }
                    Ok(match String::from_utf8(bytes) {
                        Ok(s) => V::ok(V::Str(s)),
                        Err(e) => V::err(opaque(e)),
                    })
                }
                other => un(format!("String::from_utf8({})", other.kind())),
            },
            ("String", "from_utf8_lossy", 1) => match one(&mut args)? {
                V::Vec(items) => {
                    let mut bytes = Vec::with_capacity(items.len());
                    for x in items {
                        match x {
                            V::Int(n, _) if (0..=255).contains(&n) => bytes.push(n as u8),
                            other => return un(format!("String::from_utf8_lossy with element {}", other.kind())),
                        }
                    }
                    Ok(V::Str(String::from_utf8_lossy(&bytes).into_owned()))
                }
                other => un(format!("String::from_utf8_lossy({})", other.kind())),
            },
            ("Vec", "new", 0) | ("Vec", "with_capacity", 1) => Ok(V::list(Vec::new())),
            ("Vec", "from", 1) => match one(&mut args)? {
                V::Vec(v) => Ok(V::Vec(v)),
                other => un(format!("Vec::from({})", other.kind())),
            },
            ("BTreeMap", "new", 0) => Ok(V::map(Vec::new(), 0)),
            ("BTreeSet", "new", 0) => Ok(V::map(Vec::new(), 1)),
            ("HashMap", "new", 0) | ("HashMap", "with_capacity", 1) => Ok(V::map(Vec::new(), 2)),
            ("HashSet", "new", 0) | ("HashSet", "with_capacity", 1) => Ok(V::map(Vec::new(), 3)),
            (t, "from", 1) if IntTy::parse(t).is_some() => {
                let target = IntTy::parse(t).unwrap_or(IntTy::I64);
                match one(&mut args)? {
                    V::Int(n, _) if target.fits(n) => Ok(V::Int(n, target)),
                    V::Bool(b) => Ok(V::Int(b as i128, target)),
                    V::Char(c) if target.bits() >= 32 => Ok(V::Int(c as i128, target)),
                    other => un(format!("{t}::from({})", other.kind())),
                }
            }
            (t, "try_from", 1) if IntTy::parse(t).is_some() => {
                let target = IntTy::parse(t).unwrap_or(IntTy::I64);
                match one(&mut args)? {
                    V::Int(n, _) if target.fits(n) => Ok(V::ok(V::Int(n, target))),
                    // The standard library's own error, matching direction (underflow vs overflow)
                    // so both Debug (1.98+) and Display (1.99+) match compiled code.
                    V::Int(n, _) => {
                        let err =
                            if n < 0 { u8::try_from(-1i8).expect_err("a negative number is no u8") } else { u8::try_from(256u16).expect_err("256 is no u8") };
                        Ok(V::err(opaque(err)))
                    }
                    other => un(format!("{t}::try_from({})", other.kind())),
                }
            }
            // `i64::abs(x)`, `str::len(s)`: a method named through its type.
            (t, _, n)
                if n >= 1
                    && (IntTy::parse(t).is_some()
                        || matches!(t, "str" | "String" | "char" | "bool" | "f64" | "Vec" | "Option" | "Result" | "Json" | "Date" | "DateTime")) =>
            {
                let recv = args.remove(0);
                self.method(recv, last, &[], args, None)
            }
            _ => un(format!("`{}`", path.join("::"))),
        }
    }

    // Named after what it makes; it needs the interpreter, so it takes `&mut self`.
    #[allow(clippy::wrong_self_convention)]
    fn to_iter(&mut self, v: V) -> E<It> {
        Ok(match v {
            V::Iter(it) => *it,
            V::Vec(items) => {
                let n = items.len();
                It::List(items, 0, n)
            }
            V::Range(Some(lo), Some(hi), t) => It::Range(lo, hi, t),
            V::Range(..) => return un("iterating a range without an end"),
            V::Between(ends, inclusive) => match *ends {
                (Some(V::Char(lo)), Some(V::Char(hi))) => It::Items(if inclusive { (lo..=hi).map(V::Char).collect() } else { (lo..hi).map(V::Char).collect() }),
                _ => return un("iterating a range of values that are no numbers"),
            },
            V::Opt(o) => It::Items(o.into_iter().map(|b| *b).collect()),
            V::Map(_, flags) if flags & 2 != 0 => {
                return un(
                    "iterating a HashMap or HashSet: its order is up to the standard library the script is compiled with; use a BTreeMap or BTreeSet, which go by the key",
                );
            }
            V::Map(items, flags) if flags & 1 == 1 => It::Items(items.into_iter().map(|(k, _)| k).collect()),
            V::Map(items, _) => It::Items(items.into_iter().map(|(k, v)| V::Tuple(vec![k, v])).collect()),
            other => return un(format!("iterating {}", other.kind())),
        })
    }

    fn next(&mut self, it: &mut It) -> E<Option<V>> {
        self.pull(it, false)
    }

    /// Pull through adapters in the requested direction. Draining and reversing
    /// the result would run closures in the wrong order and past a short circuit.
    fn pull(&mut self, it: &mut It, back: bool) -> E<Option<V>> {
        self.tick()?;
        Ok(match it {
            It::Rev(inner) => self.pull(inner, !back)?,
            It::Items(q) => {
                if back {
                    q.pop_back()
                } else {
                    q.pop_front()
                }
            }
            It::List(items, at, end) => (*at < *end).then(|| {
                if back {
                    *end -= 1;
                    items[*end].clone()
                } else {
                    *at += 1;
                    items[*at - 1].clone()
                }
            }),
            It::Range(lo, hi, t) => (*lo < *hi).then(|| {
                if back {
                    *hi -= 1;
                    V::Int(*hi, *t)
                } else {
                    *lo += 1;
                    V::Int(*lo - 1, *t)
                }
            }),
            It::Map(inner, f) => match self.pull(inner, back)? {
                Some(x) => Some(self.call_value(&f.clone(), vec![x])?),
                None => None,
            },
            It::Filter(inner, f) => loop {
                let Some(x) = self.pull(inner, back)? else { break None };
                if truthy(&self.call_value(&f.clone(), vec![x.clone()])?)? {
                    break Some(x);
                }
            },
            It::FilterMap(inner, f) => loop {
                let Some(x) = self.pull(inner, back)? else { break None };
                match self.call_value(&f.clone(), vec![x])? {
                    V::Opt(Some(y)) => break Some(*y),
                    V::Opt(None) => {}
                    other => return un(format!("filter_map over {}", other.kind())),
                }
            },
            It::Inspect(inner, f) => match self.pull(inner, back)? {
                Some(x) => {
                    self.call_value(&f.clone(), vec![x.clone()])?;
                    Some(x)
                }
                None => None,
            },
            It::Chain(a, b) => {
                let (first, second) = if back { (b, a) } else { (a, b) };
                match self.pull(first, back)? {
                    Some(x) => Some(x),
                    None => self.pull(second, back)?,
                }
            }
            _ if back => return un("reading this iterator adapter from the back"),
            It::FlatMap(inner, f, cur) => loop {
                if let Some(c) = cur {
                    if let Some(x) = self.next(c)? {
                        break Some(x);
                    }
                    *cur = None;
                }
                let Some(x) = self.next(inner)? else { break None };
                let produced = match f {
                    Some(f) => self.call_value(&f.clone(), vec![x])?,
                    None => x,
                };
                *cur = Some(Box::new(self.to_iter(produced)?));
            },
            It::Enumerate(inner, n) => match self.next(inner)? {
                Some(x) => {
                    *n += 1;
                    Some(V::Tuple(vec![V::Int(*n - 1, IntTy::Usize), x]))
                }
                None => None,
            },
            It::Zip(a, b) => match self.next(a)? {
                Some(x) => self.next(b)?.map(|y| V::Tuple(vec![x, y])),
                None => None,
            },
            It::Take(inner, n) => {
                if *n <= 0 {
                    None
                } else {
                    *n -= 1;
                    self.next(inner)?
                }
            }
            It::Skip(inner, n) => {
                while *n > 0 {
                    *n -= 1;
                    if self.next(inner)?.is_none() {
                        return Ok(None);
                    }
                }
                self.next(inner)?
            }
            It::TakeWhile(inner, f, done) => {
                if *done {
                    return Ok(None);
                }
                match self.next(inner)? {
                    Some(x) if truthy(&self.call_value(&f.clone(), vec![x.clone()])?)? => Some(x),
                    _ => {
                        *done = true;
                        None
                    }
                }
            }
            It::SkipWhile(inner, f, started) => loop {
                let Some(x) = self.next(inner)? else { break None };
                if *started || !truthy(&self.call_value(&f.clone(), vec![x.clone()])?)? {
                    *started = true;
                    break Some(x);
                }
            },
            It::StepBy(inner, step, first) => {
                if *first {
                    *first = false;
                    self.next(inner)?
                } else {
                    for _ in 1..*step {
                        if self.next(inner)?.is_none() {
                            return Ok(None);
                        }
                    }
                    self.next(inner)?
                }
            }
        })
    }

    fn drain(&mut self, mut it: It) -> E<Vec<V>> {
        let mut out = Vec::new();
        while let Some(x) = self.next(&mut it)? {
            out.push(x);
            if out.len() > 10_000_000 {
                return un("an iterator of more than ten million items");
            }
        }
        Ok(out)
    }

    fn collect(&mut self, it: It, target: Option<&Ty>) -> E<V> {
        let (name, args): (&str, &[Ty]) = match target {
            Some(Ty::Path(n, a)) => (n.as_str(), a.as_slice()),
            _ => ("", &[]),
        };
        match name {
            "Vec" => Ok(V::list(self.drain(it)?)),
            "String" => {
                let mut s = String::new();
                for x in self.drain(it)? {
                    match x {
                        V::Char(c) => s.push(c),
                        V::Str(t) => s.push_str(&t),
                        other => return un(format!("collecting {} into a String", other.kind())),
                    }
                }
                Ok(V::Str(s))
            }
            "Result" | "Option" => {
                // Stops at the first failure, like the compiled code: later items are never produced.
                let mut it = it;
                let mut items = VecDeque::new();
                loop {
                    match self.next(&mut it)? {
                        None => break,
                        Some(V::Res(Ok(x))) if name == "Result" => items.push_back(*x),
                        Some(V::Res(Err(e))) if name == "Result" => return Ok(V::Res(Err(e))),
                        Some(V::Opt(Some(x))) if name == "Option" => items.push_back(*x),
                        Some(V::Opt(None)) if name == "Option" => return Ok(V::none()),
                        Some(other) => return un(format!("collecting {} into a {name}", other.kind())),
                    }
                }
                let inner = self.collect(It::Items(items), args.first())?;
                Ok(if name == "Result" { V::ok(inner) } else { V::some(inner) })
            }
            "BTreeMap" | "HashMap" => {
                let mut items = Vec::new();
                for x in self.drain(it)? {
                    let V::Tuple(mut kv) = x else { return un("collecting something other than pairs into a map") };
                    if kv.len() != 2 {
                        return un("collecting something other than pairs into a map");
                    }
                    let v = kv.pop().unwrap_or(V::Unit);
                    let k = kv.pop().unwrap_or(V::Unit);
                    sorted_insert(&mut items, k, v)?;
                }
                Ok(V::map(items, if name == "HashMap" { 2 } else { 0 }))
            }
            "BTreeSet" | "HashSet" => {
                let mut items = Vec::new();
                for x in self.drain(it)? {
                    sorted_insert(&mut items, x, V::Unit)?;
                }
                Ok(V::map(items, if name == "HashSet" { 3 } else { 1 }))
            }
            _ => un("`collect()` without a type the interpreter can see: write `collect::<Vec<_>>()` or annotate the `let`"),
        }
    }

    /// Methods that change their receiver. `None`: `name` is not one for this value.
    // `args` is the call's own vector, and some methods take values out of it.
    #[allow(clippy::ptr_arg)]
    fn mutate(&mut self, target: &mut V, name: &str, args: &mut Vec<V>) -> E<Option<V>> {
        let argc = args.len();
        let mut arg = |i: usize| std::mem::replace(&mut args[i], V::Unit);
        Ok(Some(match (&mut *target, name, argc) {
            (V::Vec(v), "push", 1) => {
                v.push(arg(0));
                V::Unit
            }
            (V::Vec(v), "pop", 0) => V::Opt(v.pop().map(Box::new)),
            (V::Vec(v), "insert", 2) => {
                let i = as_int(&arg(0))?;
                if i < 0 || i as usize > v.len() {
                    return panic(format!("insertion index (is {i}) should be <= len (is {})", v.len()));
                }
                v.insert(i as usize, arg(1));
                V::Unit
            }
            (V::Vec(v), "remove", 1) => {
                let i = as_int(&arg(0))?;
                if i < 0 || i as usize >= v.len() {
                    return panic(format!("removal index (is {i}) should be < len (is {})", v.len()));
                }
                v.remove(i as usize)
            }
            (V::Vec(v), "clear", 0) => {
                v.clear();
                V::Unit
            }
            (V::Vec(v), "truncate", 1) => {
                v.truncate(as_int(&arg(0))?.max(0) as usize);
                V::Unit
            }
            (V::Vec(v), "reverse", 0) => {
                v.reverse();
                V::Unit
            }
            (V::Vec(v), "swap", 2) => {
                let (i, j) = (index_of(&arg(0), v.len())?, index_of(&arg(1), v.len())?);
                v.swap(i, j);
                V::Unit
            }
            (V::Vec(v), "dedup", 0) => {
                v.dedup_by(|a, b| equal(a, b) == Some(true));
                V::Unit
            }
            (V::Vec(_), "extend" | "extend_from_slice", 1) => {
                let it = self.to_iter(arg(0))?;
                let more = self.drain(it)?;
                if let V::Vec(v) = target {
                    v.extend(more);
                }
                V::Unit
            }
            (V::Vec(v), "sort" | "sort_unstable", 0) => {
                let mut bad = false;
                v.sort_by(|a, b| {
                    compare(a, b).unwrap_or_else(|| {
                        bad = true;
                        Ordering::Equal
                    })
                });
                if bad {
                    return un("sorting values the interpreter cannot order");
                }
                V::Unit
            }
            (V::Vec(_), "sort_by", 1) => {
                let f = arg(0);
                if !self.changes_nothing(&f) {
                    return un(
                        "`sort_by` with a comparator that changes a variable, calls `cx` or calls another closure: how often the compiled sort runs it is the sort's to decide",
                    );
                }
                let V::Vec(items) = std::mem::replace(target, V::Unit) else { return un("sort_by") };
                let sorted = self.merge_sort_by(items.into_vec(), &f)?;
                *target = V::list(sorted);
                V::Unit
            }
            (V::Vec(_), "sort_by_key", 1) => {
                let f = arg(0);
                // The compiled sort asks for an item's key whenever it compares it, as often
                // as its algorithm needs; here each key is worked out once. The two are the
                // same only for a key that changes nothing.
                if !self.changes_nothing(&f) {
                    return un(
                        "`sort_by_key` with a key that changes a variable, calls `cx` or calls another closure: how often the compiled sort runs it is the sort's to decide",
                    );
                }
                let V::Vec(items) = std::mem::replace(target, V::Unit) else { return un("sort_by_key") };
                let mut keyed = Vec::with_capacity(items.len());
                for x in items {
                    keyed.push((self.call_value(&f, vec![x.clone()])?, x));
                }
                let mut bad = false;
                keyed.sort_by(|a, b| {
                    compare(&a.0, &b.0).unwrap_or_else(|| {
                        bad = true;
                        Ordering::Equal
                    })
                });
                if bad {
                    return un("sorting by keys the interpreter cannot order");
                }
                *target = V::list(keyed.into_iter().map(|(_, x)| x).collect());
                V::Unit
            }
            (V::Vec(_), "retain", 1) => {
                let f = arg(0);
                let V::Vec(items) = std::mem::replace(target, V::Unit) else { return un("retain") };
                let mut kept = Vec::with_capacity(items.len());
                for x in items {
                    if truthy(&self.call_value(&f, vec![x.clone()])?)? {
                        kept.push(x);
                    }
                }
                *target = V::list(kept);
                V::Unit
            }
            (V::Str(s), "push_str", 1) => {
                s.push_str(as_str(&arg(0))?);
                V::Unit
            }
            (V::Str(s), "push", 1) => match arg(0) {
                V::Char(c) => {
                    s.push(c);
                    V::Unit
                }
                other => return un(format!("String::push({})", other.kind())),
            },
            (V::Str(s), "pop", 0) => V::Opt(s.pop().map(|c| Box::new(V::Char(c)))),
            (V::Str(s), "clear", 0) => {
                s.clear();
                V::Unit
            }
            (V::Str(s), "truncate", 1) => {
                let n = as_int(&arg(0))?.max(0) as usize;
                if n <= s.len() {
                    if !s.is_char_boundary(n) {
                        return panic("assertion failed: self.is_char_boundary(new_len)");
                    }
                    s.truncate(n);
                }
                V::Unit
            }
            (V::Str(s), "insert", 2) => {
                let n = as_int(&arg(0))?;
                if n < 0 || !s.is_char_boundary(n as usize) {
                    return panic("assertion failed: self.is_char_boundary(idx)");
                }
                let V::Char(c) = arg(1) else { return un("`insert` on text with something that is no character") };
                s.insert(n as usize, c);
                V::Unit
            }
            (V::Str(s), "remove", 1) => {
                let n = as_int(&arg(0))?;
                match usize::try_from(n).ok().and_then(|n| s.get(n..)) {
                    Some("") => return panic("cannot remove a char from the end of a string"),
                    Some(_) => V::Char(s.remove(n as usize)),
                    None => return un("`remove` on text at a place inside a character or past its end"),
                }
            }
            (V::Str(s), "make_ascii_uppercase", 0) => {
                s.make_ascii_uppercase();
                V::Unit
            }
            (V::Str(s), "make_ascii_lowercase", 0) => {
                s.make_ascii_lowercase();
                V::Unit
            }
            (V::Opt(o), "replace", 1) => V::Opt(o.replace(Box::new(arg(0)))),
            (V::Vec(v), "drain", 1) => {
                let V::Range(lo, hi, _) = arg(0) else { return un("`drain` with something that is no range") };
                let (lo, hi) = (lo.unwrap_or(0), hi.unwrap_or(v.len() as i128));
                if lo > hi {
                    return panic(format!("slice index starts at {lo} but ends at {hi}"));
                }
                if lo < 0 || hi > v.len() as i128 {
                    return panic(format!("range end index {hi} out of range for slice of length {}", v.len()));
                }
                V::Iter(Box::new(It::Items(v.drain(lo as usize..hi as usize).collect())))
            }
            (V::Vec(v), "append", 1) => match arg(0) {
                V::Vec(more) => {
                    v.extend(more);
                    V::Unit
                }
                other => return un(format!("`append` with {}", other.kind())),
            },
            (V::Str(s), "insert_str", 2) => {
                let n = as_int(&arg(0))?;
                if n < 0 || !s.is_char_boundary(n as usize) {
                    return panic("assertion failed: self.is_char_boundary(idx)");
                }
                s.insert_str(n as usize, as_str(&arg(1))?);
                V::Unit
            }
            (V::Map(items, flags), "insert", 2) if *flags & 1 == 0 => V::Opt(sorted_insert(items, arg(0), arg(1))?.map(Box::new)),
            (V::Map(items, flags), "insert", 1) if *flags & 1 == 1 => {
                let k = arg(0);
                if map_find(items, &k).is_some() {
                    V::Bool(false)
                } else {
                    sorted_insert(items, k, V::Unit)?;
                    V::Bool(true)
                }
            }
            (V::Map(items, flags), "remove", 1) => {
                let found = map_find(items, &arg(0)).map(|at| items.remove(at).1);
                if *flags & 1 == 1 { V::Bool(found.is_some()) } else { V::Opt(found.map(Box::new)) }
            }
            (V::Map(items, _), "clear", 0) => {
                items.clear();
                V::Unit
            }
            (V::Map(_, flags), "extend", 1) => {
                let is_set = *flags & 1 == 1;
                let it = self.to_iter(arg(0))?;
                let more = self.drain(it)?;
                if let V::Map(items, _) = target {
                    if is_set {
                        for k in more {
                            if map_find(items, &k).is_none() {
                                sorted_insert(items, k, V::Unit)?;
                            }
                        }
                    } else {
                        for entry in more {
                            match entry {
                                V::Tuple(mut kv) if kv.len() == 2 => {
                                    let v = kv.pop().unwrap();
                                    let k = kv.pop().unwrap();
                                    sorted_insert(items, k, v)?;
                                }
                                _ => return un("`extend` on a map with non-pair items"),
                            }
                        }
                    }
                }
                V::Unit
            }
            (V::Opt(o), "take", 0) => V::Opt(o.take()),
            (V::Csv(c), "row", 1) => {
                let V::Vec(cells) = arg(0) else { return un("`row` with something that is no list of texts") };
                let cells = cells.iter().map(as_str).collect::<E<Vec<&str>>>()?;
                c.row(&cells);
                // It hands the file out again, for the next `.row(..)`.
                V::Unit
            }
            // An unstable sort may leave items with equal keys in any order: only the compiler's own
            // algorithm says which, so the interpreter does not guess.
            (_, "sort_unstable_by_key" | "sort_unstable_by", _) => {
                return un(format!("the method `{name}`: the order of items with equal keys is the compiled code's to decide; use `sort_by_key`"));
            }
            (V::Vec(v), "resize", 2) => {
                let n = as_int(&arg(0))?;
                if n > MAX_ITEMS {
                    return un("`resize` to more than a million items");
                }
                v.resize(n.max(0) as usize, arg(1));
                V::Unit
            }
            (_, "append" | "drain" | "resize", _) => return un(format!("the method `{name}`")),
            _ => return Ok(None),
        }))
    }

    /// Infer the inner value type of an `Option<T>` or `Result<T, _>` expression so
    /// `unwrap_or_default()` works without requiring a redundant `let x: T = ...` annotation.
    fn infer_unwrap_target(&self, expr: &Expr) -> Option<Ty> {
        let unwrap_opt_res = |ty: Ty| -> Option<Ty> {
            match ty {
                Ty::Path(n, mut a) if (n == "Option" || n == "Result") && !a.is_empty() => Some(a.remove(0)),
                _ => None,
            }
        };
        match expr {
            Expr::Deref(inner) | Expr::Ref(inner) | Expr::Try(inner) => self.infer_unwrap_target(inner),
            Expr::Field(base, field) => {
                if let Expr::Path(p, _) = base.as_ref()
                    && p.len() == 1
                    && let Some((s, i)) = self.lookup(&p[0])
                    && let V::Struct(sname, _) = &self.scopes[s][i].1
                {
                    if let Some(ty) = self.host.field_ty(sname, field) {
                        return unwrap_opt_res(ty);
                    }
                    let lookup_file = if let Some(rest) = sname.strip_prefix("helpers::") {
                        let (stem, st) = rest.split_once("::")?;
                        let hf = self.helpers.iter().find(|(k, _)| k == stem)?.1.as_ref().ok()?;
                        Some((hf, st))
                    } else {
                        Some((self.file, sname.as_ref()))
                    };
                    if let Some((f, st)) = lookup_file
                        && let Some((_, Some(names))) = f.structs.iter().find(|(n, _)| n == st)
                        && let Some(idx) = names.iter().position(|n| n == field)
                        && let Some((_, tys)) = f.field_tys.iter().find(|(n, _)| n == st)
                        && let Some(ty) = tys.get(idx)
                    {
                        return unwrap_opt_res(ty.clone());
                    }
                }
                None
            }
            Expr::Method(inner, method, generics, arg_exprs) => match method.as_str() {
                "as_deref" | "as_ref" | "cloned" | "copied" | "clone" | "ok" => self.infer_unwrap_target(inner),
                "parse" if generics.len() == 1 => Some(generics[0].clone()),
                "and_then" if arg_exprs.len() == 1 => {
                    if let Expr::Path(p, _) = &arg_exprs[0] {
                        if p.len() == 1 {
                            return self.file.funcs.iter().find(|f| f.name == p[0]).and_then(|f| f.ret.clone()).and_then(unwrap_opt_res);
                        } else if p.len() == 3 && (p[0] == "helpers" || (p[0] == "super" && self.cur_helper.is_some())) {
                            return self.helper_func(&p[1], &p[2]).and_then(|f| f.ret.clone()).and_then(unwrap_opt_res);
                        }
                    }
                    None
                }
                "map" if arg_exprs.len() == 1 => {
                    if let Expr::Path(p, _) = &arg_exprs[0] {
                        if p.len() == 1 {
                            return self.file.funcs.iter().find(|f| f.name == p[0]).and_then(|f| f.ret.clone());
                        } else if p.len() == 3 && (p[0] == "helpers" || (p[0] == "super" && self.cur_helper.is_some())) {
                            return self.helper_func(&p[1], &p[2]).and_then(|f| f.ret.clone());
                        }
                    }
                    None
                }
                "get" => {
                    if let Expr::Field(cx, cap) = inner.as_ref()
                        && matches!(cx.as_ref(), Expr::Path(p, _) if p.len() == 1 && p[0] == "cx")
                        && cap == "env"
                    {
                        return Some(Ty::Path("String".into(), Vec::new()));
                    }
                    None
                }
                q => {
                    if let Expr::Field(cx, cap) = inner.as_ref()
                        && matches!(cx.as_ref(), Expr::Path(p, _) if p.len() == 1 && p[0] == "cx")
                        && cap == "db"
                    {
                        return self.host.query_return_ty(q);
                    }
                    None
                }
            },
            Expr::Call(callee, _) => {
                if let Expr::Path(p, _) = callee.as_ref() {
                    if p.len() == 1 {
                        if let Some(ret) = self.file.funcs.iter().find(|f| f.name == p[0]).and_then(|f| f.ret.clone()) {
                            return unwrap_opt_res(ret);
                        }
                    } else if p.len() == 3
                        && (p[0] == "helpers" || (p[0] == "super" && self.cur_helper.is_some()))
                        && let Some(ret) = self.helper_func(&p[1], &p[2]).and_then(|f| f.ret.clone())
                    {
                        return unwrap_opt_res(ret);
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn method_expr(&mut self, recv: &'static Expr, name: &'static str, generics: &'static [Ty], arg_exprs: &'static [Expr], hint: Option<&Ty>) -> E<V> {
        let inferred = if name == "unwrap_or_default" && hint.is_none() && generics.is_empty() { self.infer_unwrap_target(recv) } else { None };
        let hint = hint.or(inferred.as_ref());
        // Read-only Option methods on a `&mut` lookup like `map.get_mut(&k).is_some()` or `.copied()`.
        if refs::hands_out(recv)
            && matches!(name, "is_some" | "is_none" | "copied" | "cloned")
            && arg_exprs.is_empty()
            && let Some(refs::Held::Opt(opt)) = self.held(recv)?
        {
            return Ok(match name {
                "is_some" => V::Bool(opt.is_some()),
                "is_none" => V::Bool(opt.is_none()),
                _ => match opt {
                    Some(h) => V::some(self.seen(&h)?),
                    None => V::none(),
                },
            });
        }
        let file = self.file;
        let helpers = self.helpers;
        // A body's own method on a value in a variable: `self` is written back afterwards.
        let entry_fallback = match name {
            "push" | "extend" => Some(V::list(Vec::new())),
            "push_str" => Some(V::Str(String::new())),
            _ => None,
        };
        let place = if MUTATING.contains(&name) || ADVANCING.contains(&name) || !file.methods.is_empty() || !helpers.is_empty() {
            self.place_with_default(recv, entry_fallback)?
        } else {
            None
        };
        let place = match place {
            Some(pl) if self.place_mut(&pl).is_ok() => Some(pl),
            _ => None,
        };
        if let Some(pl) = &place {
            type UserMethod = (Option<(&'static str, &'static File)>, String, &'static Func);
            let user_method: Option<UserMethod> = match self.place_mut(pl)? {
                V::Struct(ty, _) | V::Enum(ty, _, _) => {
                    if let Some(rest) = ty.strip_prefix("helpers::")
                        && let Some((stem, st)) = rest.split_once("::")
                    {
                        let st = st.split("::").next().unwrap_or(st);
                        helpers.iter().find(|(k, _)| k == stem).and_then(|(s, r)| {
                            let hf = r.as_ref().ok()?;
                            hf.methods.iter().find(|(t, f)| t == st && f.name == name).map(|(t, f)| (Some((s.as_str(), hf)), t.clone(), f))
                        })
                    } else {
                        let ty = ty.split("::").next().unwrap_or("").to_string();
                        file.methods.iter().find(|(t, f)| *t == ty && f.name == name).map(|(t, f)| (None, t.clone(), f))
                    }
                }
                _ => None,
            };
            if let Some((h_ctx, self_ty, f)) = user_method {
                if f.params.is_empty() || f.params.len() != arg_exprs.len() + 1 {
                    return un(format!("`{}` called with another number of arguments than it takes", f.name));
                }
                let (mut args, outs) = self.arguments(f.params[1..].iter().map(|(_, t)| Some(t)), arg_exprs)?;
                // `&mut self` has the value to itself; with `&self` a closure among the arguments
                // may still look at it.
                let changes = is_out(&f.params[0].1);
                let this = if changes { std::mem::replace(self.place_mut(pl)?, V::Unit) } else { self.place_mut(pl)?.clone() };
                args.insert(0, this);
                let (saved_file, saved_helper, saved_self) = (self.file, self.cur_helper, self.cur_self.replace(self_ty));
                if let Some((h_stem, h_file)) = h_ctx {
                    self.file = h_file;
                    self.cur_helper = Some(h_stem);
                }
                let called = self.call_fn(f, args, true);
                self.file = saved_file;
                self.cur_helper = saved_helper;
                self.cur_self = saved_self;
                let (v, mut changed) = called?;
                if changes {
                    let Some(this) = changed.first_mut().and_then(Option::take) else { return un("internal: a method without its `self`") };
                    *self.place_mut(pl)? = this;
                }
                changed.remove(0);
                self.give_back(outs, changed)?;
                return Ok(v);
            }
            if ADVANCING.contains(&name) && matches!(self.place_mut(pl)?, V::Iter(_) | V::Range(Some(_), Some(_), _)) {
                if name == "by_ref" {
                    return un("`by_ref()` on an iterator in a variable: what is left of it afterwards depends on what was taken through it");
                }
                let mut args = Vec::with_capacity(arg_exprs.len());
                for a in arg_exprs {
                    args.push(self.eval(a, None)?);
                }
                let held = std::mem::replace(self.place_mut(pl)?, V::Unit);
                let range = matches!(held, V::Range(..));
                let mut it = self.to_iter(held)?;
                let got = self.take_from(&mut it, name, &args);
                *self.place_mut(pl)? = match it {
                    It::Range(lo, hi, t) if range => V::Range(Some(lo), Some(hi), t),
                    it => V::Iter(Box::new(it)),
                };
                return got?.map_or_else(|| un(format!("the method `{name}` with these arguments")), Ok);
            }
            if MUTATING.contains(&name) {
                let mut args = Vec::with_capacity(arg_exprs.len());
                for a in arg_exprs {
                    // `v.append(&mut w)` empties `w`.
                    if name == "append" {
                        let Some(refs::Held::Place(from)) = self.held(a)? else { return un("`append` with something that is no list in a variable") };
                        let from = self.place_mut(&from)?;
                        let V::Vec(_) = from else { return un(format!("`append` with {}", from.kind())) };
                        args.push(std::mem::replace(from, V::list(Vec::new())));
                        continue;
                    }
                    args.push(self.eval(a, None)?);
                }
                let mut taken = std::mem::replace(self.place_mut(pl)?, V::Unit);
                let r = self.mutate(&mut taken, name, &mut args);
                let copy = if matches!(r, Ok(None)) { Some(taken.clone()) } else { None };
                *self.place_mut(pl)? = taken;
                return match (r?, copy) {
                    (Some(v), _) => Ok(v),
                    (None, Some(value)) => self.method(value, name, generics, args, hint),
                    (None, None) => un("internal: a method with no receiver"),
                };
            }
        }
        // Read where it is: what stands in an index or a key is computed once.
        let value = match &place {
            Some(pl) => self.place_mut(pl)?.clone(),
            None => self.eval(recv, None)?,
        };
        let mut args = Vec::with_capacity(arg_exprs.len());
        for a in arg_exprs {
            args.push(self.eval(a, None)?);
        }
        if MUTATING.contains(&name) && place.is_none() {
            // On a temporary the change is lost with it, but the returned value counts.
            let mut temp = value.clone();
            if let Some(v) = self.mutate(&mut temp, name, &mut args)? {
                return Ok(v);
            }
        }
        self.method(value, name, generics, args, hint)
    }

    /// Methods that do not change their receiver.
    pub fn method(&mut self, recv: V, name: &str, generics: &[Ty], mut args: Vec<V>, hint: Option<&Ty>) -> E<V> {
        let file = self.file;
        let argc = args.len();
        macro_rules! arg {
            ($i:expr) => {
                std::mem::replace(&mut args[$i], V::Unit)
            };
        }
        let target: Option<&Ty> = generics.first().or(hint);
        // Capabilities.
        if recv.is_cap() {
            if matches!((&recv, name, argc), (V::CapHttp, "stream_post_json" | "stream_post_json_sse", 3)) {
                // Nothing goes out in a test, so all that is answered is there at once: the
                // request is made, then the closure is given each line or event until it has
                // had enough, as the runtime gives them.
                let each = args.pop().unwrap_or(V::Unit);
                let (answer, given) = self.host.http_stream(name == "stream_post_json_sse", args)?;
                for one in given {
                    if !truthy(&self.call_value(&each, one)?)? {
                        break;
                    }
                }
                return Ok(answer);
            }
            return self.host.cap_call(&recv, name, args);
        }
        // The body's or a helper module's own methods.
        if let V::Struct(ty, _) | V::Enum(ty, _, _) = &recv {
            if let Some(rest) = ty.strip_prefix("helpers::")
                && let Some((stem, st)) = rest.split_once("::")
            {
                let st = st.split("::").next().unwrap_or(st);
                if let Some((h_stem, h_file, self_ty, f)) = self.helpers.iter().find(|(k, _)| k == stem).and_then(|(s, r)| {
                    let hf = r.as_ref().ok()?;
                    hf.methods.iter().find(|(t, f)| t == st && f.name == name).map(|(t, f)| (s.as_str(), hf, t.clone(), f))
                }) {
                    let mut all = vec![recv.clone()];
                    all.append(&mut args);
                    let (saved_file, saved_helper, saved_self) = (self.file, self.cur_helper, self.cur_self.replace(self_ty));
                    self.file = h_file;
                    self.cur_helper = Some(h_stem);
                    let res = self.call_fn(f, all, false).map(|(v, _)| v);
                    self.file = saved_file;
                    self.cur_helper = saved_helper;
                    self.cur_self = saved_self;
                    return res;
                }
            }
            let ty = ty.split("::").next().unwrap_or("");
            if let Some((self_ty, f)) = file.methods.iter().find(|(t, f)| t == ty && f.name == name) {
                let mut all = vec![recv.clone()];
                all.append(&mut args);
                let saved_self = self.cur_self.replace(self_ty.clone());
                let res = self.call_fn(f, all, false).map(|(v, _)| v);
                self.cur_self = saved_self;
                return res;
            }
        }
        // What every value has.
        match (name, argc) {
            ("clone" | "to_owned" | "into_owned" | "as_ref" | "borrow" | "to_vec" | "into_boxed_str", 0) if !matches!(recv, V::Iter(_)) => {
                return Ok(recv);
            }
            ("as_str", 0) if matches!(recv, V::Str(_)) => return Ok(recv),
            ("into", 0) => return coerce_into(recv, target),
            ("try_into", 0) => {
                // A `let x: Result<u8, _>` names the type one level in.
                let to = match target {
                    Some(Ty::Path(n, a)) if n == "Result" => a.first(),
                    t => t,
                };
                return match (&recv, to) {
                    (V::Int(..), Some(Ty::Path(t, _))) if IntTy::parse(t).is_some() => self.construct(&[t.clone(), "try_from".to_string()], vec![recv]),
                    _ => un("`try_into()` without a type the interpreter can see: use the named conversion (`u8::try_from(..)`)"),
                };
            }
            (
                "iter_mut" | "as_mut" | "get_mut" | "last_mut" | "first_mut" | "values_mut" | "as_deref_mut" | "entry" | "get_or_insert" | "get_or_insert_with"
                | "peekable",
                _,
            ) => {
                return un(format!("the method `{name}` (it hands out a reference the interpreter does not model)"));
            }
            _ => {}
        }
        match recv {
            V::Int(n, t) => self.int_method(n, t, name, args),
            recv if argc == 1
                && matches!(name, "cmp" | "partial_cmp" | "eq" | "ne" | "lt" | "le" | "gt" | "ge")
                && !matches!(recv, V::Int(..) | V::Float(_) | V::Iter(_)) =>
            {
                let other = arg!(0);
                if matches!(name, "eq" | "ne") {
                    let same = equal(&recv, &other).map_or_else(|| un(format!("comparing {} with {}", recv.kind(), other.kind())), Ok)?;
                    return Ok(V::Bool(same == (name == "eq")));
                }
                let o = self.order(&recv, &other)?;
                Ok(match name {
                    "cmp" => ordering_value(o),
                    "partial_cmp" => V::some(ordering_value(o)),
                    "lt" => V::Bool(o.is_lt()),
                    "le" => V::Bool(o.is_le()),
                    "gt" => V::Bool(o.is_gt()),
                    _ => V::Bool(o.is_ge()),
                })
            }
            V::Bool(b) => match (name, argc) {
                ("then_some", 1) => Ok(if b { V::some(arg!(0)) } else { V::none() }),
                ("then", 1) => Ok(if b { V::some(self.call_value(&arg!(0), vec![])?) } else { V::none() }),
                ("to_string", 0) => Ok(V::Str(b.to_string())),
                _ => un(format!("the method `{name}` on a bool")),
            },
            V::Char(c) => Ok(match (name, argc) {
                ("is_whitespace", 0) => V::Bool(c.is_whitespace()),
                ("is_control", 0) => V::Bool(c.is_control()),
                ("is_alphabetic", 0) => V::Bool(c.is_alphabetic()),
                ("is_alphanumeric", 0) => V::Bool(c.is_alphanumeric()),
                ("is_numeric", 0) => V::Bool(c.is_numeric()),
                ("is_uppercase", 0) => V::Bool(c.is_uppercase()),
                ("is_lowercase", 0) => V::Bool(c.is_lowercase()),
                ("is_ascii", 0) => V::Bool(c.is_ascii()),
                ("is_ascii_digit", 0) => V::Bool(c.is_ascii_digit()),
                ("is_ascii_alphabetic", 0) => V::Bool(c.is_ascii_alphabetic()),
                ("is_ascii_alphanumeric", 0) => V::Bool(c.is_ascii_alphanumeric()),
                ("is_ascii_uppercase", 0) => V::Bool(c.is_ascii_uppercase()),
                ("is_ascii_lowercase", 0) => V::Bool(c.is_ascii_lowercase()),
                ("is_ascii_punctuation", 0) => V::Bool(c.is_ascii_punctuation()),
                ("is_ascii_whitespace", 0) => V::Bool(c.is_ascii_whitespace()),
                ("is_ascii_hexdigit", 0) => V::Bool(c.is_ascii_hexdigit()),
                ("to_ascii_uppercase", 0) => V::Char(c.to_ascii_uppercase()),
                ("to_ascii_lowercase", 0) => V::Char(c.to_ascii_lowercase()),
                ("to_uppercase", 0) => V::Iter(Box::new(It::Items(c.to_uppercase().map(V::Char).collect()))),
                ("to_lowercase", 0) => V::Iter(Box::new(It::Items(c.to_lowercase().map(V::Char).collect()))),
                ("to_string", 0) => V::Str(c.to_string()),
                ("len_utf8", 0) => V::usize(c.len_utf8()),
                ("to_digit", 1) => {
                    let radix = as_int(&args[0])?;
                    if !(2..=36).contains(&radix) {
                        return panic("to_digit: invalid radix -- radix must be in the range 2 to 36 inclusive");
                    }
                    V::Opt(c.to_digit(radix as u32).map(|d| Box::new(V::Int(d as i128, IntTy::U32))))
                }
                ("eq_ignore_ascii_case", 1) => match &args[0] {
                    V::Char(d) => V::Bool(c.eq_ignore_ascii_case(d)),
                    other => return un(format!("char::eq_ignore_ascii_case({})", other.kind())),
                },
                _ => return un(format!("the method `{name}` on a char")),
            }),
            V::Str(s) => self.str_method(s, name, args, target),
            V::Opt(o) => self.opt_method(o.map(|b| *b), name, args, target),
            V::Res(r) => self.res_method(r.map(|b| *b).map_err(|b| *b), name, args, target),
            V::Vec(v) => self.vec_method(v, name, args),
            V::Enum(ref ty, ref var, ref payload) if ty.as_ref() == "Ordering" && payload.is_empty() => {
                let ord = match var.as_ref() {
                    "Less" => Ordering::Less,
                    "Equal" => Ordering::Equal,
                    "Greater" => Ordering::Greater,
                    _ => return un(format!("unknown Ordering variant `{var}`")),
                };
                match (name, argc) {
                    ("reverse", 0) => Ok(ordering_value(ord.reverse())),
                    ("is_eq", 0) => Ok(V::Bool(ord.is_eq())),
                    ("is_ne", 0) => Ok(V::Bool(ord.is_ne())),
                    ("is_lt", 0) => Ok(V::Bool(ord.is_lt())),
                    ("is_le", 0) => Ok(V::Bool(ord.is_le())),
                    ("is_gt", 0) => Ok(V::Bool(ord.is_gt())),
                    ("is_ge", 0) => Ok(V::Bool(ord.is_ge())),
                    ("then", 1) => match ord {
                        Ordering::Equal => Ok(args.into_iter().next().unwrap()),
                        other => Ok(ordering_value(other)),
                    },
                    ("then_with", 1) => match ord {
                        Ordering::Equal => {
                            let f = args.into_iter().next().unwrap();
                            self.call_value(&f, Vec::new())
                        }
                        other => Ok(ordering_value(other)),
                    },
                    _ => un(format!("the method `{name}` on Ordering")),
                }
            }
            V::Tuple(_) | V::Struct(..) | V::Enum(..) | V::Unit => un(format!("the method `{name}` on {}", recv.kind())),
            V::DbErr(s) => match (name, argc) {
                ("to_string", 0) => Ok(V::Str(s)),
                _ => un(format!("the method `{name}` on a DbError")),
            },
            V::Map(items, flags) => {
                let set = flags & 1 == 1;
                Ok(match (name, argc) {
                    ("len", 0) => V::usize(items.len()),
                    ("is_empty", 0) => V::Bool(items.is_empty()),
                    ("get", 1) if !set => V::Opt(map_find(&items, &args[0]).map(|at| Box::new(items[at].1.clone()))),
                    ("contains_key", 1) if !set => V::Bool(map_find(&items, &args[0]).is_some()),
                    ("contains", 1) if set => V::Bool(map_find(&items, &args[0]).is_some()),
                    ("iter" | "into_iter", 0) => V::Iter(Box::new(self.to_iter(V::Map(items, flags))?)),
                    ("keys" | "into_keys", 0) if !set => {
                        self.to_iter(V::map(Vec::new(), flags))?;
                        V::Iter(Box::new(It::Items(items.into_iter().map(|(k, _)| k).collect())))
                    }
                    ("values" | "into_values", 0) if !set => {
                        self.to_iter(V::map(Vec::new(), flags))?;
                        V::Iter(Box::new(It::Items(items.into_iter().map(|(_, v)| v).collect())))
                    }
                    ("first_key_value", 0) if !set && flags & 2 == 0 => V::Opt(items.first().cloned().map(|(k, v)| Box::new(V::Tuple(vec![k, v])))),
                    ("last_key_value", 0) if !set && flags & 2 == 0 => V::Opt(items.last().cloned().map(|(k, v)| Box::new(V::Tuple(vec![k, v])))),
                    ("first", 0) if set && flags & 2 == 0 => V::Opt(items.first().cloned().map(|(k, _)| Box::new(k))),
                    ("last", 0) if set && flags & 2 == 0 => V::Opt(items.last().cloned().map(|(k, _)| Box::new(k))),
                    _ => return un(format!("the method `{name}` on a map or set")),
                })
            }
            V::Range(lo, hi, t) => match (name, argc) {
                ("contains", 1) => {
                    let n = as_int(&args[0])?;
                    Ok(V::Bool(lo.is_none_or(|l| n >= l) && hi.is_none_or(|h| n < h)))
                }
                ("is_empty", 0) => Ok(V::Bool(matches!((lo, hi), (Some(l), Some(h)) if l >= h))),
                ("len", 0) => match (lo, hi) {
                    (Some(l), Some(h)) => Ok(V::usize((h - l).max(0) as usize)),
                    _ => un("len of a range without an end"),
                },
                _ => {
                    let it = self.to_iter(V::Range(lo, hi, t))?;
                    self.iter_method(it, name, args, target)
                }
            },
            V::Iter(it) => self.iter_method(*it, name, args, target),
            V::Floats(lo, hi, inclusive) => match (name, args.as_slice()) {
                ("contains", [V::Float(x)]) => Ok(V::Bool(lo.is_none_or(|l| l <= *x) && hi.is_none_or(|h| if inclusive { *x <= h } else { *x < h }))),
                _ => un(format!("the method `{name}` on a range of floats")),
            },
            V::Between(ends, inclusive) => match (name, args.as_slice(), ends.as_ref()) {
                ("contains", [x], (lo, hi)) => {
                    let above = lo.as_ref().map_or(Ok(true), |lo| self.order(lo, x).map(Ordering::is_le))?;
                    let below = hi.as_ref().map_or(Ok(true), |hi| self.order(x, hi).map(|o| if inclusive { o.is_le() } else { o.is_lt() }))?;
                    Ok(V::Bool(above && below))
                }
                ("is_empty", [], (Some(lo), Some(hi))) => {
                    let o = self.order(lo, hi)?;
                    Ok(V::Bool(if inclusive { o.is_gt() } else { o.is_ge() }))
                }
                _ => {
                    let it = self.to_iter(V::Between(ends, inclusive))?;
                    self.iter_method(it, name, args, target)
                }
            },
            V::Mail(m) => Ok(match (name, args.as_slice()) {
                ("html", [V::Str(x)]) => V::Mail(Box::new(m.html(x))),
                ("from", [V::Str(x)]) => V::Mail(Box::new(m.from(x))),
                ("reply_to", [V::Str(x)]) => V::Mail(Box::new(m.reply_to(x))),
                ("list_unsubscribe", [V::Str(x)]) => V::Mail(Box::new(m.list_unsubscribe(x))),
                ("tag", [V::Str(x), V::Str(y)]) => V::Mail(Box::new(m.tag(x, y))),
                ("idempotency_key", [V::Str(x)]) => V::Mail(Box::new(m.idempotency_key(x))),
                ("contains", [V::Str(x)]) => V::Bool(m.contains(x)),
                _ => return un(format!("the method `{name}` on a Mail")),
            }),
            V::Payload(p) => payload_method(&p.0, name, &args),
            V::File(f) => Ok(match (name, args.as_slice()) {
                ("header", [V::Str(k), V::Str(x)]) => V::File(Box::new(f.header(k, x))),
                ("name", []) => V::Opt(f.name().map(|s| Box::new(V::str(s)))),
                ("content_type", []) => V::Opt(f.content_type().map(|s| Box::new(V::str(s)))),
                ("made", []) => V::Opt(f.made().map(|b| Box::new(V::list(b.iter().map(|b| V::Int((*b).into(), IntTy::U8)).collect())))),
                ("kept_id", []) => V::Opt(f.kept_id().map(|n| Box::new(V::int(n)))),
                _ => return un(format!("the method `{name}` on a FileAnswer")),
            }),
            V::Csv(c) => Ok(match (name, args.as_slice()) {
                ("rows", []) => V::usize(c.rows()),
                ("text", []) => V::str(c.text()),
                ("into_text", []) => V::Str(c.into_text()),
                _ => return un(format!("the method `{name}` on a Csv")),
            }),
            V::Opaque(_, shown) if name == "to_string" && argc == 0 => Ok(V::Str(shown.to_string())),
            // The methods of a date and of a time are the runtime's own, which never fail.
            V::Float(f) => {
                let flt = |i: usize| -> E<f64> {
                    match args.get(i) {
                        Some(V::Float(x)) => Ok(*x),
                        _ => un(format!("the method `{name}` on a float with these arguments")),
                    }
                };
                Ok(match (name, argc) {
                    ("abs", 0) => V::Float(f.abs()),
                    ("floor", 0) => V::Float(f.floor()),
                    ("ceil", 0) => V::Float(f.ceil()),
                    ("round", 0) => V::Float(f.round()),
                    ("trunc", 0) => V::Float(f.trunc()),
                    ("fract", 0) => V::Float(f.fract()),
                    ("sqrt", 0) => V::Float(f.sqrt()),
                    ("signum", 0) => V::Float(f.signum()),
                    // Both engines call the same mathematical library of the machine.
                    ("sin", 0) => V::Float(f.sin()),
                    ("cos", 0) => V::Float(f.cos()),
                    ("tan", 0) => V::Float(f.tan()),
                    ("asin", 0) => V::Float(f.asin()),
                    ("acos", 0) => V::Float(f.acos()),
                    ("atan", 0) => V::Float(f.atan()),
                    ("exp", 0) => V::Float(f.exp()),
                    ("ln", 0) => V::Float(f.ln()),
                    ("log2", 0) => V::Float(f.log2()),
                    ("log10", 0) => V::Float(f.log10()),
                    ("cbrt", 0) => V::Float(f.cbrt()),
                    ("recip", 0) => V::Float(f.recip()),
                    ("to_radians", 0) => V::Float(f.to_radians()),
                    ("to_degrees", 0) => V::Float(f.to_degrees()),
                    ("atan2", 1) => V::Float(f.atan2(flt(0)?)),
                    ("hypot", 1) => V::Float(f.hypot(flt(0)?)),
                    ("rem_euclid", 1) => V::Float(f.rem_euclid(flt(0)?)),
                    ("div_euclid", 1) => V::Float(f.div_euclid(flt(0)?)),
                    ("is_finite", 0) => V::Bool(f.is_finite()),
                    ("is_nan", 0) => V::Bool(f.is_nan()),
                    ("is_infinite", 0) => V::Bool(f.is_infinite()),
                    ("to_string", 0) => V::Str(f.to_string()),
                    ("min", 1) => V::Float(f.min(flt(0)?)),
                    ("max", 1) => V::Float(f.max(flt(0)?)),
                    ("partial_cmp", 1) => V::Opt(f.partial_cmp(&flt(0)?).map(|o| Box::new(ordering_value(o)))),
                    ("total_cmp", 1) => ordering_value(f.total_cmp(&flt(0)?)),
                    ("clamp", 2) => {
                        let (lo, hi) = (flt(0)?, flt(1)?);
                        if lo > hi {
                            return panic("min > max, or either was NaN");
                        }
                        V::Float(f.clamp(lo, hi))
                    }
                    ("powf", 1) => V::Float(f.powf(flt(0)?)),
                    ("powi", 1) => match args.first() {
                        Some(V::Int(n, _)) => V::Float(f.powi(*n as i32)),
                        _ => return un("`powi` with non-integer exponent"),
                    },
                    _ => return un(format!("the method `{name}` on a float")),
                })
            }
            V::Date(d) => {
                let whole = |v: &V| match v {
                    V::Int(n, IntTy::I64 | IntTy::Infer) if IntTy::I64.fits(*n) => Ok(*n as i64),
                    other => un(format!("the method `{name}` on a date with {}", other.kind())),
                };
                Ok(match (name, args.as_slice()) {
                    ("year", []) => V::int(d.year()),
                    ("month", []) => V::int(d.month()),
                    ("day", []) => V::int(d.day()),
                    ("weekday", []) => V::int(d.weekday()),
                    ("start_ms", []) => V::int(d.start_ms()),
                    ("start", []) => V::DateTime(d.start()),
                    ("to_string", []) => V::Str(d.to_string()),
                    ("plus_days", [n]) => V::Date(d.plus_days(whole(n)?)),
                    ("days_since", [V::Date(earlier)]) => V::int(d.days_since(*earlier)),
                    _ => return un(format!("the method `{name}` on a date")),
                })
            }
            V::DateTime(t) => {
                let whole = |v: &V| match v {
                    V::Int(n, IntTy::I64 | IntTy::Infer) if IntTy::I64.fits(*n) => Ok(*n as i64),
                    other => un(format!("the method `{name}` on a time with {}", other.kind())),
                };
                Ok(match (name, args.as_slice()) {
                    ("ms", []) => V::int(t.ms()),
                    ("date", []) => V::Date(t.date()),
                    ("year", []) => V::int(t.year()),
                    ("month", []) => V::int(t.month()),
                    ("day", []) => V::int(t.day()),
                    ("weekday", []) => V::int(t.weekday()),
                    ("hour", []) => V::int(t.hour()),
                    ("minute", []) => V::int(t.minute()),
                    ("second", []) => V::int(t.second()),
                    ("in_offset", [n]) => V::LocalDateTime(t.in_offset(whole(n)?)),
                    ("in_tz", [V::Str(tz)]) => V::Opt(t.in_tz(tz).map(|l| Box::new(V::LocalDateTime(l)))),
                    ("to_string", []) => V::Str(t.to_string()),
                    ("to_iso_ms", []) => V::Str(t.to_iso_ms()),
                    ("plus_ms", [n]) => V::DateTime(t.plus_ms(whole(n)?)),
                    ("ms_since", [V::DateTime(earlier)]) => V::int(t.ms_since(*earlier)),
                    _ => return un(format!("the method `{name}` on a time")),
                })
            }
            V::LocalDateTime(t) => Ok(match (name, args.as_slice()) {
                ("utc", []) => V::DateTime(t.utc()),
                ("offset_mins", []) => V::int(t.offset_mins()),
                ("date", []) => V::Date(t.date()),
                ("year", []) => V::int(t.year()),
                ("month", []) => V::int(t.month()),
                ("day", []) => V::int(t.day()),
                ("weekday", []) => V::int(t.weekday()),
                ("hour", []) => V::int(t.hour()),
                ("minute", []) => V::int(t.minute()),
                ("second", []) => V::int(t.second()),
                ("format_date", []) => V::Str(t.format_date()),
                ("format_hm", []) => V::Str(t.format_hm()),
                ("format_ymd_hm", []) => V::Str(t.format_ymd_hm()),
                ("to_string", []) => V::Str(t.to_string()),
                _ => return un(format!("the method `{name}` on a local time")),
            }),
            V::Json(j) => Ok(match (name, args.as_slice()) {
                ("get", [V::Str(k)]) => V::Opt(j.get(k).cloned().map(|v| Box::new(V::Json(v)))),
                ("path", [V::Str(p)]) => V::Opt(j.path(p).cloned().map(|v| Box::new(V::Json(v)))),
                ("text", [V::Str(p)]) => V::Opt(j.text(p).map(|s| Box::new(V::Str(s.to_string())))),
                ("int", [V::Str(p)]) => V::Opt(j.int(p).map(|n| Box::new(V::int(n)))),
                ("float", [V::Str(p)]) => V::Opt(j.float(p).map(|f| Box::new(V::Float(f)))),
                ("flag", [V::Str(p)]) => V::Opt(j.flag(p).map(|b| Box::new(V::Bool(b)))),
                ("items", []) | ("into_items", []) => V::list(j.items().iter().cloned().map(V::Json).collect()),
                ("path_items", [V::Str(p)]) => V::list(j.path_items(p).into_iter().map(V::Json).collect()),
                ("as_str", []) => V::Opt(j.as_str().map(|s| Box::new(V::Str(s.to_string())))),
                ("as_int", []) => V::Opt(j.as_int().map(|n| Box::new(V::int(n)))),
                ("as_float" | "as_f64", []) => V::Opt(j.as_float().map(|f| Box::new(V::Float(f)))),
                ("to_text" | "to_string", []) => V::Str(j.to_text()),
                ("to_pretty_text", []) => V::Str(j.to_pretty_text()),
                ("walk", [f]) => {
                    let f = f.clone();
                    let mut stack: Vec<(String, kumi_rt::json::Json)> = vec![(String::new(), j)];
                    while let Some((path, node)) = stack.pop() {
                        self.call_value(&f, vec![V::Str(path.clone()), V::Json(node.clone())])?;
                        if path.matches('.').count() >= 32 {
                            continue;
                        }
                        match node {
                            kumi_rt::json::Json::Obj(kv) => {
                                for (k, v) in kv.into_iter().rev() {
                                    let child = if path.is_empty() { k } else { format!("{path}.{k}") };
                                    stack.push((child, v));
                                }
                            }
                            kumi_rt::json::Json::Arr(arr) => {
                                for (i, v) in arr.into_iter().enumerate().rev() {
                                    let child = if path.is_empty() { i.to_string() } else { format!("{path}.{i}") };
                                    stack.push((child, v));
                                }
                            }
                            _ => {}
                        }
                    }
                    V::Unit
                }
                _ => return un(format!("the method `{name}` on a Json value")),
            }),
            V::Url(u) => Ok(match (name, args.as_slice()) {
                ("origin", []) => V::Str(u.origin()),
                ("as_string", []) | ("to_string", []) => V::Str(u.as_string()),
                ("resolve", [V::Str(r)]) => V::Opt(u.resolve(r).map(|n| Box::new(V::Url(n)))),
                ("query_param", [V::Str(k)]) => V::Opt(u.query_param(k).map(|s| Box::new(V::Str(s)))),
                _ => return un(format!("the method `{name}` on a Url")),
            }),
            V::HttpAnswer(a) => Ok(match (name, args.as_slice()) {
                ("ok", []) => V::Bool(a.ok()),
                ("json", []) => match a.json() {
                    Ok(j) => V::ok(V::Json(j)),
                    Err(e) => V::err(V::Str(e)),
                },
                ("header", [V::Str(n)]) => V::Opt(a.header(n).map(|s| Box::new(V::str(s)))),
                ("text", [V::Str(p)]) => V::Opt(a.text(p).map(|s| Box::new(V::Str(s)))),
                ("int", [V::Str(p)]) => V::Opt(a.int(p).map(|n| Box::new(V::int(n)))),
                ("flag" | "bool", [V::Str(p)]) => V::Opt(a.flag(p).map(|b| Box::new(V::Bool(b)))),
                ("items", [V::Str(p)]) => V::list(a.items(p).into_iter().map(V::Json).collect()),
                _ => return un(format!("the method `{name}` on an HttpAnswer")),
            }),
            other => un(format!("the method `{name}` on {}", other.kind())),
        }
    }

    fn int_method(&mut self, n: i128, t: IntTy, name: &str, args: Vec<V>) -> E<V> {
        // What a method of an integer does depends on the integer's type, except for these.
        if t == IntTy::Infer && !matches!(name, "to_string" | "min" | "max" | "clamp" | "cmp" | "partial_cmp" | "eq" | "ne" | "lt" | "le" | "gt" | "ge") {
            return un(format!(
                "the method `{name}` on a number written without a type: what it does depends on the type. Write the type (`5i64`, `let n: i64 = 5`)"
            ));
        }
        let other = |i: usize| -> E<(i128, IntTy)> {
            match args.get(i) {
                Some(V::Int(m, u)) => Ok((*m, unify(t, *u)?)),
                _ => un(format!("the method `{name}` on an integer with these arguments")),
            }
        };
        let fit = |r: Option<i128>, t: IntTy, what: &str| match r {
            Some(r) if t.fits(r) => Ok(V::Int(r, t)),
            _ => panic(format!("attempt to {what} with overflow")),
        };
        let opt = |r: Option<i128>, t: IntTy| V::Opt(r.filter(|r| t.fits(*r)).map(|r| Box::new(V::Int(r, t))));
        Ok(match (name, args.len()) {
            ("to_string", 0) => V::Str(n.to_string()),
            ("to_be_bytes", 0) => {
                let bytes = n.to_be_bytes();
                let start = bytes.len() - t.bits() as usize / 8;
                V::list(bytes[start..].iter().map(|&b| V::Int(b.into(), IntTy::U8)).collect())
            }
            ("abs", 0) => return fit(n.checked_abs(), t, "negate"),
            ("unsigned_abs", 0) => V::Int(n.abs(), unsigned_of(t)),
            ("signum", 0) => V::Int(n.signum(), t),
            ("count_ones" | "count_zeros" | "leading_zeros" | "trailing_zeros", 0) => {
                let width = t.bits();
                let bits = (n as u128) & (u128::MAX >> (128 - width));
                let count = match name {
                    "count_ones" => bits.count_ones(),
                    "count_zeros" => width - bits.count_ones(),
                    "leading_zeros" => bits.leading_zeros() - (128 - width),
                    _ => bits.trailing_zeros().min(width),
                };
                V::Int(count.into(), IntTy::U32)
            }
            ("is_power_of_two", 0) if !t.signed() => V::Bool(n.count_ones() == 1),
            ("overflowing_add" | "overflowing_sub" | "overflowing_mul", 1) => {
                let (m, t) = other(0)?;
                // The sum, the difference and the product of two 64-bit numbers fit.
                let r = match name {
                    "overflowing_add" => n.checked_add(m),
                    "overflowing_sub" => n.checked_sub(m),
                    _ => n.checked_mul(m),
                };
                let Some(r) = r else { return un(format!("the method `{name}` on numbers this large")) };
                V::Tuple(vec![V::Int(t.wrap(r), t), V::Bool(!t.fits(r))])
            }
            ("checked_neg", 0) => opt(n.checked_neg(), t),
            ("checked_abs", 0) => opt(n.checked_abs(), t),
            ("is_positive", 0) => V::Bool(n > 0),
            ("is_negative", 0) => V::Bool(n < 0),
            ("min", 1) => {
                let (m, t) = other(0)?;
                V::Int(n.min(m), t)
            }
            ("max", 1) => {
                let (m, t) = other(0)?;
                V::Int(n.max(m), t)
            }
            ("clamp", 2) => {
                let ((lo, t), (hi, _)) = (other(0)?, other(1)?);
                if lo > hi {
                    return panic("assertion failed: min <= max");
                }
                V::Int(n.clamp(lo, hi), t)
            }
            ("pow", 1) => {
                let e = as_int(&args[0])?;
                return fit(u32::try_from(e).ok().and_then(|e| n.checked_pow(e)), t, "multiply");
            }
            ("abs_diff", 1) => {
                let (m, _) = other(0)?;
                V::Int((n - m).abs(), unsigned_of(t))
            }
            ("saturating_add" | "saturating_sub" | "saturating_mul", 1) => {
                let (m, t) = other(0)?;
                let r = match name {
                    "saturating_add" => n.saturating_add(m),
                    "saturating_sub" => n.saturating_sub(m),
                    _ => n.saturating_mul(m),
                };
                V::Int(r.clamp(t.min(), t.max()), t)
            }
            ("wrapping_add" | "wrapping_sub" | "wrapping_mul", 1) => {
                let (m, t) = other(0)?;
                let r = match name {
                    "wrapping_add" => n.wrapping_add(m),
                    "wrapping_sub" => n.wrapping_sub(m),
                    _ => n.wrapping_mul(m),
                };
                V::Int(t.wrap(r), t)
            }
            ("checked_add" | "checked_sub" | "checked_mul" | "checked_div" | "checked_rem", 1) => {
                let (m, t) = other(0)?;
                let r = match name {
                    "checked_add" => n.checked_add(m),
                    "checked_sub" => n.checked_sub(m),
                    "checked_mul" => n.checked_mul(m),
                    "checked_div" => n.checked_div(m),
                    // The smallest number has no remainder by -1 at its own width: the division overflows.
                    _ if m == -1 && n == t.min() && t.signed() => None,
                    _ => n.checked_rem(m),
                };
                opt(r, t)
            }
            ("rem_euclid" | "div_euclid", 1) => {
                let (m, t) = other(0)?;
                if m == 0 {
                    return panic("attempt to divide by zero");
                }
                if m == -1 && n == t.min() && t.signed() {
                    return panic(if name == "rem_euclid" { "attempt to calculate the remainder with overflow" } else { "attempt to divide with overflow" });
                }
                return fit(if name == "rem_euclid" { n.checked_rem_euclid(m) } else { n.checked_div_euclid(m) }, t, "divide");
            }
            ("cmp" | "partial_cmp" | "eq" | "ne" | "lt" | "le" | "gt" | "ge", 1) => {
                let (m, _) = other(0)?;
                match name {
                    "cmp" => ordering_value(n.cmp(&m)),
                    "partial_cmp" => V::some(ordering_value(n.cmp(&m))),
                    "eq" => V::Bool(n == m),
                    "ne" => V::Bool(n != m),
                    "lt" => V::Bool(n < m),
                    "le" => V::Bool(n <= m),
                    "gt" => V::Bool(n > m),
                    _ => V::Bool(n >= m),
                }
            }
            // What a byte is, as a character of ASCII: the methods of `u8`, by `u8` itself.
            (
                "is_ascii"
                | "is_ascii_digit"
                | "is_ascii_alphabetic"
                | "is_ascii_alphanumeric"
                | "is_ascii_lowercase"
                | "is_ascii_uppercase"
                | "is_ascii_whitespace"
                | "is_ascii_punctuation"
                | "is_ascii_hexdigit"
                | "is_ascii_control"
                | "is_ascii_graphic",
                0,
            ) if t == IntTy::U8 => {
                let b = n as u8;
                V::Bool(match name {
                    "is_ascii" => b.is_ascii(),
                    "is_ascii_digit" => b.is_ascii_digit(),
                    "is_ascii_alphabetic" => b.is_ascii_alphabetic(),
                    "is_ascii_alphanumeric" => b.is_ascii_alphanumeric(),
                    "is_ascii_lowercase" => b.is_ascii_lowercase(),
                    "is_ascii_uppercase" => b.is_ascii_uppercase(),
                    "is_ascii_whitespace" => b.is_ascii_whitespace(),
                    "is_ascii_punctuation" => b.is_ascii_punctuation(),
                    "is_ascii_hexdigit" => b.is_ascii_hexdigit(),
                    "is_ascii_control" => b.is_ascii_control(),
                    _ => b.is_ascii_graphic(),
                })
            }
            ("to_ascii_lowercase" | "to_ascii_uppercase", 0) if t == IntTy::U8 => {
                let b = n as u8;
                V::Int(if name == "to_ascii_lowercase" { b.to_ascii_lowercase() } else { b.to_ascii_uppercase() } as i128, IntTy::U8)
            }
            _ => return un(format!("the method `{name}` on an integer")),
        })
    }

    fn pattern_arg(&mut self, arg: &V) -> E<StrPat> {
        Ok(match arg {
            V::Str(s) => StrPat::Str(s.clone()),
            V::Char(c) => StrPat::Char(*c),
            V::Vec(items) => {
                let mut cs = Vec::with_capacity(items.len());
                for x in items {
                    let V::Char(c) = x else {
                        return un(format!("a slice of {} as a text pattern", x.kind()));
                    };
                    cs.push(*c);
                }
                StrPat::Chars(cs)
            }
            V::Closure(_) | V::Func(_) | V::HelperFunc(..) | V::Ctor(_) => StrPat::Pred(arg.clone()),
            other => return un(format!("{} as a text pattern", other.kind())),
        })
    }

    /// Every match of a pattern in `s`, as byte ranges, in order and without overlap.
    fn matches_of(&mut self, s: &str, pat: &StrPat) -> E<Vec<(usize, usize)>> {
        Ok(match pat {
            StrPat::Str(p) => s.match_indices(p.as_str()).map(|(i, m)| (i, i + m.len())).collect(),
            StrPat::Char(c) => s.match_indices(*c).map(|(i, m)| (i, i + m.len())).collect(),
            StrPat::Chars(cs) => s.match_indices(|c| cs.contains(&c)).map(|(i, m)| (i, i + m.len())).collect(),
            StrPat::Pred(f) => {
                let mut out = Vec::new();
                for (i, c) in s.char_indices() {
                    if truthy(&self.call_value(f, vec![V::Char(c)])?)? {
                        out.push((i, i + c.len_utf8()));
                    }
                }
                out
            }
        })
    }

    fn str_method(&mut self, s: String, name: &str, mut args: Vec<V>, target: Option<&Ty>) -> E<V> {
        let argc = args.len();
        let strs = |v: Vec<&str>| V::Iter(Box::new(It::Items(v.into_iter().map(V::str).collect())));
        let places =
            |v: &mut dyn Iterator<Item = (usize, &str)>| V::Iter(Box::new(It::Items(v.map(|(i, m)| V::Tuple(vec![V::usize(i), V::str(m)])).collect())));
        Ok(match (name, argc) {
            ("len", 0) => V::usize(s.len()),
            ("is_empty", 0) => V::Bool(s.is_empty()),
            ("to_string" | "into_string" | "as_deref", 0) => V::Str(s),
            ("trim", 0) => V::str(s.trim()),
            ("trim_start", 0) => V::str(s.trim_start()),
            ("trim_end", 0) => V::str(s.trim_end()),
            ("to_lowercase", 0) => V::Str(s.to_lowercase()),
            ("to_uppercase", 0) => V::Str(s.to_uppercase()),
            ("to_ascii_lowercase", 0) => V::Str(s.to_ascii_lowercase()),
            ("to_ascii_uppercase", 0) => V::Str(s.to_ascii_uppercase()),
            ("is_ascii", 0) => V::Bool(s.is_ascii()),
            ("chars", 0) => V::Iter(Box::new(It::Items(s.chars().map(V::Char).collect()))),
            ("bytes", 0) => V::Iter(Box::new(It::Items(s.bytes().map(|b| V::Int(b as i128, IntTy::U8)).collect()))),
            ("encode_utf16", 0) => V::Iter(Box::new(It::Items(s.encode_utf16().map(|u| V::Int(u as i128, IntTy::U16)).collect()))),
            ("as_bytes" | "into_bytes", 0) => V::list(s.bytes().map(|b| V::Int(b as i128, IntTy::U8)).collect()),
            ("char_indices", 0) => V::Iter(Box::new(It::Items(s.char_indices().map(|(i, c)| V::Tuple(vec![V::usize(i), V::Char(c)])).collect()))),
            ("lines", 0) => strs(s.lines().collect()),
            ("split_whitespace", 0) => strs(s.split_whitespace().collect()),
            ("eq_ignore_ascii_case", 1) => V::Bool(s.eq_ignore_ascii_case(as_str(&args[0])?)),
            ("repeat", 1) => {
                let n = as_int(&args[0])?;
                if n < 0 || (n as usize).saturating_mul(s.len()) > 64 << 20 {
                    return un("a repeated string of more than 64 MB");
                }
                V::Str(s.repeat(n as usize))
            }
            ("cmp", 1) => ordering_value(s.as_str().cmp(as_str(&args[0])?)),
            ("split_ascii_whitespace", 0) => strs(s.split_ascii_whitespace().collect()),
            ("split_at" | "split_at_checked", 1) => {
                let mid = as_int(&args[0])? as usize;
                match s.split_at_checked(mid) {
                    Some((left, right)) => {
                        let pair = V::Tuple(vec![V::str(left), V::str(right)]);
                        if name == "split_at" { pair } else { V::some(pair) }
                    }
                    None if name == "split_at_checked" => V::none(),
                    None => return panic(format!("byte index {mid} is out of bounds or not on a character boundary")),
                }
            }
            ("is_char_boundary", 1) => V::Bool(s.is_char_boundary(as_int(&args[0])?.max(0) as usize)),
            ("get", 1) => match &args[0] {
                V::Range(lo, hi, _) => {
                    let (lo, hi) = (lo.unwrap_or(0).max(0) as usize, hi.map_or(s.len(), |h| h.max(0) as usize));
                    V::Opt(s.get(lo..hi).map(|x| Box::new(V::str(x))))
                }
                other => return un(format!("str::get({})", other.kind())),
            },
            (
                "contains" | "starts_with" | "ends_with" | "find" | "rfind" | "split" | "rsplit" | "split_once" | "rsplit_once" | "strip_prefix"
                | "strip_suffix" | "trim_matches" | "trim_start_matches" | "trim_end_matches" | "matches" | "match_indices" | "rmatch_indices"
                | "split_terminator",
                1,
            )
            | ("replace" | "splitn" | "replacen", 2..=3) => {
                let pat_at = if name == "splitn" { 1 } else { 0 };
                let pat = self.pattern_arg(&args[pat_at])?;
                // A text or a char to look for: the standard library's own method does it.
                // (From which end it searches, and what it makes of matches that overlap, is
                // not for a second implementation to get right.) A char is looked for as the
                // text of that one char, which is the same for each of these.
                let text: Option<String> = match &pat {
                    StrPat::Str(p) => Some(p.clone()),
                    StrPat::Char(c) => Some(c.to_string()),
                    StrPat::Chars(_) | StrPat::Pred(_) => None,
                };
                if let Some(p) = text.as_deref() {
                    let opt_str = |o: Option<&str>| V::Opt(o.map(|x| Box::new(V::str(x))));
                    let pair = |o: Option<(&str, &str)>| V::Opt(o.map(|(a, b)| Box::new(V::Tuple(vec![V::str(a), V::str(b)]))));
                    let index = |o: Option<usize>| V::Opt(o.map(|i| Box::new(V::usize(i))));
                    return Ok(match name {
                        "contains" => V::Bool(s.contains(p)),
                        "starts_with" => V::Bool(s.starts_with(p)),
                        "ends_with" => V::Bool(s.ends_with(p)),
                        "find" => index(s.find(p)),
                        "rfind" => index(s.rfind(p)),
                        "split" => strs(s.split(p).collect()),
                        "rsplit" => strs(s.rsplit(p).collect()),
                        "split_terminator" => strs(s.split_terminator(p).collect()),
                        "splitn" => {
                            let n = as_int(&args[0])?;
                            strs(s.splitn(usize::try_from(n).unwrap_or(0), p).collect())
                        }
                        "matches" => strs(s.matches(p).collect()),
                        "match_indices" => places(&mut s.match_indices(p)),
                        "rmatch_indices" => places(&mut s.rmatch_indices(p)),
                        "split_once" => pair(s.split_once(p)),
                        "rsplit_once" => pair(s.rsplit_once(p)),
                        "strip_prefix" => opt_str(s.strip_prefix(p)),
                        "strip_suffix" => opt_str(s.strip_suffix(p)),
                        "trim_start_matches" => V::str(s.trim_start_matches(p)),
                        "trim_end_matches" => V::str(s.trim_end_matches(p)),
                        "trim_matches" => match &pat {
                            StrPat::Char(c) => V::str(s.trim_matches(*c)),
                            _ => {
                                return un(
                                    "`trim_matches` with a text to look for (the compiler rejects this: use `trim_start_matches` and `trim_end_matches`)",
                                );
                            }
                        },
                        "replace" => V::Str(s.replace(p, as_str(&args[1])?)),
                        "replacen" => V::Str(s.replacen(p, as_str(&args[1])?, as_int(&args[2])?.max(0) as usize)),
                        _ => return un(format!("the method `{name}` on text")),
                    });
                }
                let found = self.matches_of(&s, &pat)?;
                let pieces = |limit: usize| -> Vec<&str> {
                    let mut out = Vec::new();
                    let mut from = 0;
                    for (a, b) in &found {
                        if out.len() + 1 >= limit {
                            break;
                        }
                        out.push(&s[from..*a]);
                        from = *b;
                    }
                    out.push(&s[from..]);
                    out
                };
                match name {
                    "contains" => V::Bool(!found.is_empty() || matches!(&pat, StrPat::Str(p) if p.is_empty())),
                    "starts_with" => V::Bool(match &pat {
                        StrPat::Str(p) => s.starts_with(p.as_str()),
                        _ => found.first().is_some_and(|(a, _)| *a == 0),
                    }),
                    "ends_with" => V::Bool(match &pat {
                        StrPat::Str(p) => s.ends_with(p.as_str()),
                        _ => found.last().is_some_and(|(_, b)| *b == s.len()),
                    }),
                    "find" => V::Opt(found.first().map(|(a, _)| Box::new(V::usize(*a)))),
                    "rfind" => match &pat {
                        StrPat::Str(p) => V::Opt(s.rfind(p.as_str()).map(|a| Box::new(V::usize(a)))),
                        _ => V::Opt(found.last().map(|(a, _)| Box::new(V::usize(*a)))),
                    },
                    "split" => strs(pieces(usize::MAX)),
                    "split_terminator" => {
                        let mut p = pieces(usize::MAX);
                        if p.last().is_some_and(|x| x.is_empty()) {
                            p.pop();
                        }
                        strs(p)
                    }
                    "rsplit" => {
                        let mut p = pieces(usize::MAX);
                        p.reverse();
                        strs(p)
                    }
                    "splitn" => {
                        let n = as_int(&args[0])?;
                        if n <= 0 { strs(Vec::new()) } else { strs(pieces(n as usize)) }
                    }
                    "matches" => strs(found.iter().map(|(a, b)| &s[*a..*b]).collect()),
                    "match_indices" => places(&mut found.iter().map(|(a, b)| (*a, &s[*a..*b]))),
                    "rmatch_indices" => places(&mut found.iter().rev().map(|(a, b)| (*a, &s[*a..*b]))),
                    "split_once" => V::Opt(found.first().map(|(a, b)| Box::new(V::Tuple(vec![V::str(&s[..*a]), V::str(&s[*b..])])))),
                    "rsplit_once" => {
                        let last = match &pat {
                            StrPat::Str(p) => s.rfind(p.as_str()).map(|a| (a, a + p.len())),
                            _ => found.last().copied(),
                        };
                        V::Opt(last.map(|(a, b)| Box::new(V::Tuple(vec![V::str(&s[..a]), V::str(&s[b..])]))))
                    }
                    "strip_prefix" => V::Opt(found.first().filter(|(a, _)| *a == 0).map(|(_, b)| Box::new(V::str(&s[*b..])))),
                    "strip_suffix" => match &pat {
                        StrPat::Str(p) => V::Opt(s.strip_suffix(p.as_str()).map(|x| Box::new(V::str(x)))),
                        _ => V::Opt(found.last().filter(|(_, b)| *b == s.len()).map(|(a, _)| Box::new(V::str(&s[..*a])))),
                    },
                    "trim_matches" | "trim_start_matches" | "trim_end_matches" => {
                        let (mut lo, mut hi) = (0, s.len());
                        if name != "trim_end_matches" {
                            for (a, b) in &found {
                                if *a != lo || a == b {
                                    break;
                                }
                                lo = *b;
                            }
                        }
                        if name != "trim_start_matches" {
                            for (a, b) in found.iter().rev() {
                                if *b != hi || a == b || *a < lo {
                                    break;
                                }
                                hi = *a;
                            }
                        }
                        V::str(&s[lo..hi.max(lo)])
                    }
                    "replace" | "replacen" => {
                        let with = as_str(&args[1])?.to_string();
                        let limit = if name == "replacen" { as_int(&args[2])?.max(0) as usize } else { usize::MAX };
                        let mut out = String::with_capacity(s.len());
                        let mut from = 0;
                        for (a, b) in found.iter().take(limit) {
                            out.push_str(&s[from..*a]);
                            out.push_str(&with);
                            from = *b;
                        }
                        out.push_str(&s[from..]);
                        V::Str(out)
                    }
                    _ => return un(format!("the method `{name}` on text")),
                }
            }
            ("parse", 0) => {
                let Some(Ty::Path(t, _)) = target else {
                    return un("`parse()` without a type the interpreter can see: write `parse::<i64>()` or annotate the `let`");
                };
                // A `let x: Result<i64, _>` names the type one level in.
                let t = match (t.as_str(), target) {
                    ("Result", Some(Ty::Path(_, a))) => match a.first() {
                        Some(Ty::Path(inner, _)) => inner.as_str(),
                        _ => return un("`parse()` into a type the interpreter cannot see"),
                    },
                    (t, _) => t,
                };
                // The standard parser of the very type, and its own error when it fails: which
                // error it is (empty, a bad digit, too large) is part of what a body can print.
                macro_rules! parsed {
                    ($ty:ty, $it:expr) => {
                        match s.parse::<$ty>() {
                            Ok(n) => V::ok(V::Int(n as i128, $it)),
                            Err(e) => V::err(opaque(e)),
                        }
                    };
                }
                match (IntTy::parse(t), t) {
                    (Some(it), _) => match it {
                        IntTy::I8 => parsed!(i8, it),
                        IntTy::I16 => parsed!(i16, it),
                        IntTy::I32 => parsed!(i32, it),
                        IntTy::I64 => parsed!(i64, it),
                        IntTy::I128 => parsed!(i128, it),
                        IntTy::Isize => parsed!(isize, it),
                        IntTy::U8 => parsed!(u8, it),
                        IntTy::U16 => parsed!(u16, it),
                        IntTy::U32 => parsed!(u32, it),
                        IntTy::U64 => parsed!(u64, it),
                        IntTy::Usize => parsed!(usize, it),
                        IntTy::U128 | IntTy::Infer => return un(format!("`parse::<{t}>()`")),
                    },
                    (None, "f64") => s.parse::<f64>().map_or_else(|e| V::err(opaque(e)), |f| V::ok(V::Float(f))),
                    (None, "bool") => s.parse::<bool>().map_or_else(|e| V::err(opaque(e)), |b| V::ok(V::Bool(b))),
                    (None, "char") => s.parse::<char>().map_or_else(|e| V::err(opaque(e)), |c| V::ok(V::Char(c))),
                    (None, "String") => V::ok(V::Str(s)),
                    _ => return un(format!("`parse::<{t}>()`")),
                }
            }
            _ => {
                let _ = args.drain(..);
                return un(format!("the method `{name}` on text"));
            }
        })
    }

    fn opt_method(&mut self, o: Option<V>, name: &str, mut args: Vec<V>, target: Option<&Ty>) -> E<V> {
        let argc = args.len();
        macro_rules! arg {
            ($i:expr) => {
                std::mem::replace(&mut args[$i], V::Unit)
            };
        }
        Ok(match (name, argc) {
            ("inspect", 1) => {
                if let Some(x) = &o {
                    self.call_value(&args[0], vec![x.clone()])?;
                }
                V::Opt(o.map(Box::new))
            }
            ("transpose", 0) => match o {
                None => V::ok(V::none()),
                Some(V::Res(Ok(x))) => V::ok(V::Opt(Some(x))),
                Some(V::Res(Err(e))) => V::Res(Err(e)),
                Some(other) => return un(format!("transpose on an Option of {}", other.kind())),
            },
            ("as_slice", 0) => V::list(o.into_iter().collect()),
            ("is_some", 0) => V::Bool(o.is_some()),
            ("is_none", 0) => V::Bool(o.is_none()),
            ("as_deref" | "cloned" | "copied", 0) => V::Opt(o.map(Box::new)),
            ("unwrap_or", 1) => o.unwrap_or(arg!(0)),
            ("unwrap_or_else", 1) => match o {
                Some(x) => x,
                None => self.call_value(&arg!(0), vec![])?,
            },
            ("unwrap_or_default", 0) => match o {
                Some(x) => x,
                None => self.default_of(target)?,
            },
            ("map", 1) => match o {
                Some(x) => V::some(self.call_value(&arg!(0), vec![x])?),
                None => V::none(),
            },
            ("and_then", 1) => match o {
                Some(x) => self.call_value(&arg!(0), vec![x])?,
                None => V::none(),
            },
            ("filter", 1) => match o {
                Some(x) if truthy(&self.call_value(&arg!(0), vec![x.clone()])?)? => V::some(x),
                _ => V::none(),
            },
            ("is_some_and", 1) => match o {
                Some(x) => V::Bool(truthy(&self.call_value(&arg!(0), vec![x])?)?),
                None => V::Bool(false),
            },
            ("is_none_or", 1) => match o {
                Some(x) => V::Bool(truthy(&self.call_value(&arg!(0), vec![x])?)?),
                None => V::Bool(true),
            },
            ("map_or", 2) => match o {
                Some(x) => self.call_value(&arg!(1), vec![x])?,
                None => arg!(0),
            },
            ("map_or_else", 2) => match o {
                Some(x) => self.call_value(&arg!(1), vec![x])?,
                None => self.call_value(&arg!(0), vec![])?,
            },
            ("ok_or", 1) => match o {
                Some(x) => V::ok(x),
                None => V::err(arg!(0)),
            },
            ("ok_or_else", 1) => match o {
                Some(x) => V::ok(x),
                None => V::err(self.call_value(&arg!(0), vec![])?),
            },
            ("or", 1) => match o {
                Some(x) => V::some(x),
                None => arg!(0),
            },
            ("or_else", 1) => match o {
                Some(x) => V::some(x),
                None => self.call_value(&arg!(0), vec![])?,
            },
            ("and", 1) => match o {
                Some(_) => arg!(0),
                None => V::none(),
            },
            ("xor", 1) => match (o, arg!(0)) {
                (Some(x), V::Opt(None)) => V::some(x),
                (None, V::Opt(Some(y))) => V::Opt(Some(y)),
                _ => V::none(),
            },
            ("zip", 1) => match (o, arg!(0)) {
                (Some(x), V::Opt(Some(y))) => V::some(V::Tuple(vec![x, *y])),
                _ => V::none(),
            },
            ("flatten", 0) => match o {
                Some(V::Opt(inner)) => V::Opt(inner),
                None => V::none(),
                Some(other) => return un(format!("flatten on an Option of {}", other.kind())),
            },
            ("iter" | "into_iter", 0) => V::Iter(Box::new(It::Items(o.into_iter().collect()))),
            ("is_empty" | "len" | "contains" | "trim" | "to_string", _) => return un(format!("the method `{name}` on an Option (the compiler rejects this)")),
            _ => return un(format!("the method `{name}` on an Option")),
        })
    }

    fn res_method(&mut self, r: Result<V, V>, name: &str, mut args: Vec<V>, target: Option<&Ty>) -> E<V> {
        let argc = args.len();
        macro_rules! arg {
            ($i:expr) => {
                std::mem::replace(&mut args[$i], V::Unit)
            };
        }
        Ok(match (name, argc) {
            ("as_deref" | "copied" | "cloned", 0) => V::Res(r.map(Box::new).map_err(Box::new)),
            ("inspect" | "inspect_err", 1) => {
                if let ("inspect", Ok(x)) | ("inspect_err", Err(x)) = (name, &r) {
                    self.call_value(&args[0], vec![x.clone()])?;
                }
                V::Res(r.map(Box::new).map_err(Box::new))
            }
            ("transpose", 0) => match r {
                Ok(V::Opt(None)) => V::none(),
                Ok(V::Opt(Some(x))) => V::some(V::Res(Ok(x))),
                Err(e) => V::some(V::err(e)),
                Ok(other) => return un(format!("transpose on a Result of {}", other.kind())),
            },
            ("and", 1) => match r {
                Ok(_) => arg!(0),
                Err(e) => V::err(e),
            },
            ("or", 1) => match r {
                Ok(x) => V::ok(x),
                Err(_) => arg!(0),
            },
            ("map_or_else", 2) => match r {
                Ok(x) => self.call_value(&args[1], vec![x])?,
                Err(e) => self.call_value(&args[0], vec![e])?,
            },
            ("is_ok", 0) => V::Bool(r.is_ok()),
            ("is_err", 0) => V::Bool(r.is_err()),
            ("ok", 0) => V::Opt(r.ok().map(Box::new)),
            ("err", 0) => V::Opt(r.err().map(Box::new)),
            ("unwrap_or", 1) => r.unwrap_or(arg!(0)),
            ("unwrap_or_else", 1) => match r {
                Ok(x) => x,
                Err(e) => self.call_value(&arg!(0), vec![e])?,
            },
            ("unwrap_or_default", 0) => match r {
                Ok(x) => x,
                Err(_) => self.default_of(target)?,
            },
            ("map", 1) => match r {
                Ok(x) => V::ok(self.call_value(&arg!(0), vec![x])?),
                Err(e) => V::err(e),
            },
            ("map_err", 1) => match r {
                Ok(x) => V::ok(x),
                Err(e) => V::err(self.call_value(&arg!(0), vec![e])?),
            },
            ("and_then", 1) => match r {
                Ok(x) => self.call_value(&arg!(0), vec![x])?,
                Err(e) => V::err(e),
            },
            ("or_else", 1) => match r {
                Ok(x) => V::ok(x),
                Err(e) => self.call_value(&arg!(0), vec![e])?,
            },
            ("is_ok_and", 1) => match r {
                Ok(x) => V::Bool(truthy(&self.call_value(&arg!(0), vec![x])?)?),
                Err(_) => V::Bool(false),
            },
            ("is_err_and", 1) => match r {
                Err(e) => V::Bool(truthy(&self.call_value(&arg!(0), vec![e])?)?),
                Ok(_) => V::Bool(false),
            },
            ("map_or", 2) => match r {
                Ok(x) => self.call_value(&arg!(1), vec![x])?,
                Err(_) => arg!(0),
            },
            ("iter" | "into_iter", 0) => V::Iter(Box::new(It::Items(r.ok().into_iter().collect()))),
            _ => return un(format!("the method `{name}` on a Result")),
        })
    }

    fn vec_method(&mut self, v: Shared<V>, name: &str, args: Vec<V>) -> E<V> {
        Ok(match (name, args.len()) {
            ("eq_ignore_ascii_case", 1) => {
                let V::Vec(rhs) = &args[0] else { return un("expected a byte slice") };
                let byte = |x: &V| match x {
                    V::Int(n, IntTy::U8) => Ok(*n as u8),
                    _ => un("expected a u8"),
                };
                if v.len() != rhs.len() {
                    return Ok(V::Bool(false));
                }
                for (a, b) in v.iter().zip(rhs.iter()) {
                    if !byte(a)?.eq_ignore_ascii_case(&byte(b)?) {
                        return Ok(V::Bool(false));
                    }
                }
                V::Bool(true)
            }
            ("len", 0) => V::usize(v.len()),
            ("is_empty", 0) => V::Bool(v.is_empty()),
            ("as_slice", 0) => V::Vec(v),
            ("iter" | "into_iter", 0) => V::Iter(Box::new(self.to_iter(V::Vec(v))?)),
            ("first", 0) => V::Opt(v.first().cloned().map(Box::new)),
            ("last", 0) => V::Opt(v.last().cloned().map(Box::new)),
            ("get", 1) => match &args[0] {
                V::Int(n, _) => V::Opt(usize::try_from(*n).ok().and_then(|i| v.get(i)).map(|x| Box::new(x.clone()))),
                V::Range(lo, hi, _) => {
                    let (lo, hi) = (lo.unwrap_or(0).max(0) as usize, hi.map_or(v.len(), |h| h.max(0) as usize));
                    V::Opt(v.get(lo..hi).map(|x| Box::new(V::list(x.to_vec()))))
                }
                other => return un(format!("get({}) on a Vec", other.kind())),
            },
            ("contains", 1) => {
                let mut found = false;
                for x in &v {
                    match equal(x, &args[0]) {
                        Some(true) => found = true,
                        Some(false) => {}
                        None => return un("contains() with a value of another kind than the items"),
                    }
                }
                V::Bool(found)
            }
            ("join", 1) => {
                let sep = as_str(&args[0])?;
                let mut parts = Vec::with_capacity(v.len());
                for x in &v {
                    parts.push(as_str(x)?);
                }
                V::Str(parts.join(sep))
            }
            ("concat", 0) => {
                let mut out = String::new();
                for x in &v {
                    out.push_str(as_str(x)?);
                }
                V::Str(out)
            }
            ("starts_with", 1) | ("ends_with", 1) => match &args[0] {
                V::Vec(w) if w.len() <= v.len() => {
                    let part = if name == "starts_with" { &v[..w.len()] } else { &v[v.len() - w.len()..] };
                    V::Bool(part.iter().zip(w).all(|(a, b)| equal(a, b) == Some(true)))
                }
                V::Vec(_) => V::Bool(false),
                other => return un(format!("{name}({}) on a Vec", other.kind())),
            },
            ("split_at" | "split_at_checked", 1) => {
                let mid = as_int(&args[0])? as usize;
                match v.split_at_checked(mid) {
                    Some((left, right)) => {
                        let pair = V::Tuple(vec![V::list(left.to_vec()), V::list(right.to_vec())]);
                        if name == "split_at" { pair } else { V::some(pair) }
                    }
                    None if name == "split_at_checked" => V::none(),
                    None => return panic("mid > len"),
                }
            }
            ("windows" | "chunks" | "chunks_exact" | "rchunks" | "rchunks_exact", 1) => {
                let n = as_int(&args[0])?;
                if n <= 0 {
                    return panic(if name == "windows" { "window size must be non-zero" } else { "chunk size must be non-zero" });
                }
                let n = n as usize;
                let part = |w: &[V]| V::list(w.to_vec());
                let parts = match name {
                    "windows" => v.windows(n).map(part).collect(),
                    "chunks" => v.chunks(n).map(part).collect(),
                    "chunks_exact" => v.chunks_exact(n).map(part).collect(),
                    "rchunks" => v.rchunks(n).map(part).collect(),
                    _ => v.rchunks_exact(n).map(part).collect(),
                };
                V::Iter(Box::new(It::Items(parts)))
            }
            ("split_first", 0) => match v.split_first() {
                Some((a, rest)) => V::some(V::Tuple(vec![a.clone(), V::list(rest.to_vec())])),
                None => V::none(),
            },
            ("split_last", 0) => match v.split_last() {
                Some((a, rest)) => V::some(V::Tuple(vec![a.clone(), V::list(rest.to_vec())])),
                None => V::none(),
            },
            // Anything else may be an iterator method the compiler would not find on a Vec.
            _ => return un(format!("the method `{name}` on a Vec (iterator methods need `.iter()` first)")),
        })
    }

    /// The methods that take what they need from an iterator and leave the rest in it: a
    /// variable that holds the iterator goes on from there. `None`: `name` is none of them.
    fn take_from(&mut self, it: &mut It, name: &str, args: &[V]) -> E<Option<V>> {
        Ok(Some(match (name, args) {
            ("next", []) => V::Opt(self.next(it)?.map(Box::new)),
            ("next_back", []) => V::Opt(self.pull(it, true)?.map(Box::new)),
            ("nth", [n]) => {
                for _ in 0..as_int(n)? {
                    if self.next(it)?.is_none() {
                        return Ok(Some(V::none()));
                    }
                }
                V::Opt(self.next(it)?.map(Box::new))
            }
            ("any" | "all", [f]) => {
                while let Some(x) = self.next(it)? {
                    let hit = truthy(&self.call_value(f, vec![x])?)?;
                    if hit == (name == "any") {
                        return Ok(Some(V::Bool(hit)));
                    }
                }
                V::Bool(name == "all")
            }
            ("find" | "rfind", [f]) => {
                while let Some(x) = self.pull(it, name == "rfind")? {
                    if truthy(&self.call_value(f, vec![x.clone()])?)? {
                        return Ok(Some(V::some(x)));
                    }
                }
                V::none()
            }
            ("find_map", [f]) => {
                while let Some(x) = self.next(it)? {
                    match self.call_value(f, vec![x])? {
                        V::Opt(Some(y)) => return Ok(Some(V::Opt(Some(y)))),
                        V::Opt(None) => {}
                        other => return un(format!("find_map over {}", other.kind())),
                    }
                }
                V::none()
            }
            ("position", [f]) => {
                let mut i = 0usize;
                while let Some(x) = self.next(it)? {
                    if truthy(&self.call_value(f, vec![x])?)? {
                        return Ok(Some(V::some(V::usize(i))));
                    }
                    i += 1;
                }
                V::none()
            }
            _ => return Ok(None),
        }))
    }

    fn iter_method(&mut self, mut it: It, name: &str, mut args: Vec<V>, target: Option<&Ty>) -> E<V> {
        if let Some(v) = self.take_from(&mut it, name, &args)? {
            return Ok(v);
        }
        let argc = args.len();
        macro_rules! arg {
            ($i:expr) => {
                std::mem::replace(&mut args[$i], V::Unit)
            };
        }
        let lazy = |it: It| Ok(V::Iter(Box::new(it)));
        let b = Box::new;
        match (name, argc) {
            ("iter" | "into_iter" | "cloned" | "copied" | "by_ref", 0) => lazy(it),
            ("map", 1) => lazy(It::Map(b(it), arg!(0))),
            ("filter", 1) => lazy(It::Filter(b(it), arg!(0))),
            ("filter_map", 1) => lazy(It::FilterMap(b(it), arg!(0))),
            ("flat_map", 1) => lazy(It::FlatMap(b(it), Some(arg!(0)), None)),
            ("flatten", 0) => lazy(It::FlatMap(b(it), None, None)),
            ("enumerate", 0) => lazy(It::Enumerate(b(it), 0)),
            ("zip", 1) => {
                let other = self.to_iter(arg!(0))?;
                lazy(It::Zip(b(it), b(other)))
            }
            ("chain", 1) => {
                let other = self.to_iter(arg!(0))?;
                lazy(It::Chain(b(it), b(other)))
            }
            ("take", 1) => lazy(It::Take(b(it), as_int(&args[0])?)),
            ("skip", 1) => lazy(It::Skip(b(it), as_int(&args[0])?)),
            ("take_while", 1) => lazy(It::TakeWhile(b(it), arg!(0), false)),
            ("skip_while", 1) => lazy(It::SkipWhile(b(it), arg!(0), false)),
            ("inspect", 1) => lazy(It::Inspect(b(it), arg!(0))),
            ("step_by", 1) => {
                let n = as_int(&args[0])?;
                if n <= 0 {
                    return panic("assertion failed: step != 0");
                }
                lazy(It::StepBy(b(it), n, true))
            }
            ("rev", 0) => match it {
                // Reversing needs the far end. For a list or a range that is free of effects.
                It::Items(mut q) => {
                    q.make_contiguous().reverse();
                    lazy(It::Items(q))
                }
                It::List(items, at, end) => lazy(It::Items(items[at..end].iter().rev().cloned().collect())),
                It::Range(lo, hi, _) if hi.saturating_sub(lo) > MAX_ITEMS => un("`rev()` on a range of more than a million numbers"),
                It::Range(lo, hi, t) => lazy(It::Items((lo..hi).rev().map(|n| V::Int(n, t)).collect())),
                It::Rev(inner) => lazy(*inner),
                other => lazy(It::Rev(b(other))),
            },
            ("collect", 0) => self.collect(it, target),
            // Item by item, as far as the two are the same.
            ("eq" | "ne" | "cmp", 1) => {
                let mut other = self.to_iter(arg!(0))?;
                let order = loop {
                    let (x, y) = match (self.next(&mut it)?, self.next(&mut other)?) {
                        (None, None) => break Ordering::Equal,
                        (None, Some(_)) => break Ordering::Less,
                        (Some(_), None) => break Ordering::Greater,
                        (Some(x), Some(y)) => (x, y),
                    };
                    let o = if name == "cmp" {
                        self.order(&x, &y)?
                    } else {
                        match equal(&x, &y) {
                            Some(same) => {
                                if same {
                                    Ordering::Equal
                                } else {
                                    Ordering::Less
                                }
                            }
                            None => return un(format!("comparing {} with {}", x.kind(), y.kind())),
                        }
                    };
                    if o != Ordering::Equal {
                        break o;
                    }
                };
                Ok(match name {
                    "cmp" => ordering_value(order),
                    _ => V::Bool((order == Ordering::Equal) == (name == "eq")),
                })
            }
            ("count", 0) => Ok(V::usize(self.drain(it)?.len())),
            ("last", 0) => Ok(V::Opt(self.drain(it)?.pop().map(Box::new))),
            // What is left of `chars()`: no other iterator a body can have offers this.
            ("as_str", 0) => match &it {
                It::Items(q) => match q.iter().map(|c| if let V::Char(c) = c { Some(*c) } else { None }).collect::<Option<String>>() {
                    Some(rest) => Ok(V::Str(rest)),
                    None => un("`as_str()` on an iterator that is not `chars()`"),
                },
                _ => un("`as_str()` on an iterator that is not `chars()`"),
            },
            ("sum" | "product", 0) => {
                let declared = target.and_then(ty_int);
                let mut t = declared.unwrap_or(IntTy::Infer);
                let mut acc: i128 = if name == "sum" { 0 } else { 1 };
                let mut it = it;
                let (mut floats, mut some) = (Vec::new(), false);
                while let Some(x) = self.next(&mut it)? {
                    some = true;
                    if let V::Float(f) = x {
                        floats.push(f);
                        continue;
                    }
                    let V::Int(n, u) = x else { return un(format!("`{name}()` over {}", x.kind())) };
                    t = unify(t, u)?;
                    let r = if name == "sum" { acc.checked_add(n) } else { acc.checked_mul(n) };
                    acc = match r {
                        Some(r) if t == IntTy::Infer && !untyped_ok(r, acc < 0 || n < 0) => return untyped_refused(),
                        Some(r) if t.fits(r) => r,
                        _ => return panic(format!("attempt to {} with overflow", if name == "sum" { "add" } else { "multiply" })),
                    };
                }
                let float = matches!(target, Some(Ty::Path(n, _)) if n == "f64");
                if float || !floats.is_empty() {
                    // The standard library's own: what it starts from shows in an empty sum (`-0`).
                    return Ok(V::Float(if name == "sum" { floats.iter().sum() } else { floats.iter().product() }));
                }
                if !some && declared.is_none() {
                    return un(format!("`{name}()` of nothing, without a type the interpreter can see: write `{name}::<i64>()` or annotate the `let`"));
                }
                Ok(V::Int(acc, t))
            }
            ("min" | "max", 0) => {
                let items = self.drain(it)?;
                let mut best: Option<V> = None;
                for x in items {
                    best = Some(match best {
                        None => x,
                        Some(cur) => {
                            let o = self.order(&x, &cur)?;
                            // `max` keeps the last of equal items, `min` the first.
                            if (name == "max" && o != Ordering::Less) || (name == "min" && o == Ordering::Less) { x } else { cur }
                        }
                    });
                }
                Ok(V::Opt(best.map(Box::new)))
            }
            ("min_by" | "max_by", 1) => {
                let mut best: Option<V> = None;
                while let Some(x) = self.next(&mut it)? {
                    let Some(cur) = best.take() else {
                        best = Some(x);
                        continue;
                    };
                    let ord = self.call_value(&args[0], vec![cur.clone(), x.clone()])?;
                    let V::Enum(en, var, _) = ord else { return un("expected Ordering") };
                    if en.as_ref() != "Ordering" {
                        return un("expected Ordering");
                    }
                    // min keeps the first equal item; max keeps the last.
                    best = Some(if (var.as_ref() == "Greater") == (name == "min_by") { x } else { cur });
                }
                Ok(V::Opt(best.map(Box::new)))
            }
            ("min_by_key" | "max_by_key", 1) => {
                let f = arg!(0);
                let mut it = it;
                let mut best: Option<(V, V)> = None;
                while let Some(x) = self.next(&mut it)? {
                    let k = self.call_value(&f, vec![x.clone()])?;
                    best = Some(match best {
                        None => (k, x),
                        Some((bk, bx)) => {
                            let o = self.order(&k, &bk)?;
                            if (name == "max_by_key" && o != Ordering::Less) || (name == "min_by_key" && o == Ordering::Less) { (k, x) } else { (bk, bx) }
                        }
                    });
                }
                Ok(V::Opt(best.map(|(_, x)| Box::new(x))))
            }
            ("reduce", 1) => {
                let Some(mut acc) = self.next(&mut it)? else { return Ok(V::none()) };
                while let Some(x) = self.next(&mut it)? {
                    acc = self.call_value(&args[0], vec![acc, x])?;
                }
                Ok(V::some(acc))
            }
            ("fold", 2) => {
                let (mut acc, f) = (arg!(0), arg!(1));
                let mut it = it;
                while let Some(x) = self.next(&mut it)? {
                    acc = self.call_value(&f, vec![acc, x])?;
                }
                Ok(acc)
            }
            ("for_each", 1) => {
                let f = arg!(0);
                let mut it = it;
                while let Some(x) = self.next(&mut it)? {
                    self.call_value(&f, vec![x])?;
                }
                Ok(V::Unit)
            }
            _ => un(format!("the method `{name}` on an iterator")),
        }
    }

    fn slice(&mut self, base: V, idx: V) -> E<V> {
        match (base, idx) {
            (V::Vec(v), V::Int(n, _)) => {
                let i = index_of(&V::Int(n, IntTy::Usize), v.len())?;
                Ok(v[i].clone())
            }
            (V::Vec(v), V::Range(lo, hi, _)) => {
                let (lo, hi) = (lo.unwrap_or(0), hi.unwrap_or(v.len() as i128));
                if lo > hi {
                    return panic(format!("slice index starts at {lo} but ends at {hi}"));
                }
                if lo < 0 || hi as usize > v.len() {
                    return panic(format!("range end index {hi} out of range for slice of length {}", v.len()));
                }
                Ok(V::list(v[lo as usize..hi as usize].to_vec()))
            }
            (V::Str(s), V::Range(lo, hi, _)) => {
                let (lo, hi) = (lo.unwrap_or(0), hi.unwrap_or(s.len() as i128));
                if lo < 0 || hi < 0 {
                    return panic("byte index out of range");
                }
                match s.get(lo as usize..hi as usize) {
                    Some(x) => Ok(V::str(x)),
                    // Out of range, begin past end, or inside a character: the compiled code panics on each.
                    None => panic(format!("byte range {lo}..{hi} of a string of {} bytes is out of bounds or not on a character boundary", s.len())),
                }
            }
            (V::Map(items, flags), k) if flags & 1 == 0 => match map_find(&items, &k) {
                Some(at) => Ok(items[at].1.clone()),
                None => panic("key not found in map"),
            },
            (b, i) => un(format!("indexing {} with {}", b.kind(), i.kind())),
        }
    }

    fn cast(&mut self, v: V, ty: &Ty) -> E<V> {
        let Ty::Path(name, _) = ty else { return un("a cast to this type") };
        if let Some(t) = IntTy::parse(name) {
            return match v {
                V::Int(n, _) => Ok(V::Int(t.wrap(n), t)),
                V::Float(f) => Ok(V::Int(
                    match t {
                        IntTy::I8 => f as i8 as i128,
                        IntTy::I16 => f as i16 as i128,
                        IntTy::I32 => f as i32 as i128,
                        IntTy::I64 | IntTy::Infer => f as i64 as i128,
                        IntTy::I128 => f as i128,
                        IntTy::Isize => f as isize as i128,
                        IntTy::U8 => f as u8 as i128,
                        IntTy::U16 => f as u16 as i128,
                        IntTy::U32 => f as u32 as i128,
                        IntTy::U64 => f as u64 as i128,
                        IntTy::U128 => f as u128 as i128,
                        IntTy::Usize => f as usize as i128,
                    },
                    t,
                )),
                V::Bool(b) => Ok(V::Int(b as i128, t)),
                V::Char(c) => Ok(V::Int(t.wrap(c as i128), t)),
                other => un(format!("a cast of {} to {name}", other.kind())),
            };
        }
        match (name.as_str(), v) {
            ("f64", V::Int(n, _)) => Ok(V::Float(n as f64)),
            ("f64", V::Float(f)) => Ok(V::Float(f)),
            ("char", V::Int(n, IntTy::U8)) => Ok(V::Char(n as u8 as char)),
            (_, other) => un(format!("a cast of {} to {name}", other.kind())),
        }
    }

    fn try_op(&mut self, v: V) -> E<V> {
        match v {
            V::Res(Ok(x)) => Ok(*x),
            V::Res(Err(e)) => {
                // `?` converts the error into the function's own: for a script that is `Error::Db`.
                let wants_error = matches!(self.ret, Some(Ty::Path(n, a)) if n == "Result" && matches!(a.get(1), Some(Ty::Path(e, _)) if e == "Error"));
                let e = match (*e, wants_error) {
                    (V::DbErr(msg), true) => V::Enum(Rc::from("Error"), Rc::from("Db"), vec![V::DbErr(msg)]),
                    (e, _) => e,
                };
                Err(Ctl::Return(V::err(e)))
            }
            V::Opt(Some(x)) => Ok(*x),
            V::Opt(None) => Err(Ctl::Return(V::none())),
            other => un(format!("`?` on {}", other.kind())),
        }
    }

    pub fn eval(&mut self, e: &'static Expr, hint: Option<&Ty>) -> E<V> {
        if self.nest >= MAX_NEST {
            return un(format!("expressions nested more than {MAX_NEST} deep"));
        }
        self.nest += 1;
        let r = self.eval_inner(e, hint);
        self.nest -= 1;
        if let Ok(v) = &r {
            self.weigh(v)?;
        }
        r
    }

    /// Count a large value an expression yielded, and stop where a call builds too much.
    fn weigh(&mut self, v: &V) -> E<()> {
        let size = match v {
            V::Str(s) => s.len(),
            V::Vec(items) => items.len().saturating_mul(ITEM),
            V::Map(items, _) => items.len().saturating_mul(2 * ITEM),
            _ => return Ok(()),
        };
        if size <= LARGE {
            return Ok(());
        }
        self.made = self.made.saturating_add(size);
        if size > MAX_VALUE {
            return un(format!("a text or list of more than {} MB", MAX_VALUE >> 20));
        }
        if self.made > MAX_MADE {
            return un(format!("a call that builds more than {} GB of large texts and lists", MAX_MADE >> 30));
        }
        Ok(())
    }

    fn eval_inner(&mut self, e: &'static Expr, hint: Option<&Ty>) -> E<V> {
        self.tick()?;
        // Numbers without a type, where the context names their type: computed in it.
        if let Some(t) = hint.and_then(ty_int).filter(|_| untyped_tree(e)) {
            return self.typed_tree(e, t);
        }
        match e {
            Expr::Lit(l) => self.lit_value(l),
            Expr::Path(path, generics) => {
                if path.len() == 1 && path[0] == "cx" && self.lookup("cx").is_none() {
                    return un("`cx` outside `run` (pass it as a parameter)");
                }
                let v = self.path_value(path)?;
                // `Vec::<i64>::new` and friends carry their types in the path; nothing to do with them here.
                let _ = generics;
                Ok(v)
            }
            Expr::Neg(inner) => match self.eval(inner, None)? {
                // A literal with a minus sign: whatever its type is, it is signed and holds it.
                V::Int(n, IntTy::Infer) if matches!(inner.as_ref(), Expr::Lit(_)) => Ok(V::Int(-n, IntTy::Infer)),
                // An unsigned number cannot be negated, so this one is signed.
                V::Int(n, IntTy::Infer) if !(-128..=127).contains(&-n) => untyped_refused(),
                V::Int(n, t) => match n.checked_neg() {
                    Some(r) if t.fits(r) => Ok(V::Int(r, t)),
                    _ => panic("attempt to negate with overflow"),
                },
                V::Float(f) => Ok(V::Float(-f)),
                other => un(format!("`-` on {}", other.kind())),
            },
            Expr::Not(inner) => match self.eval(inner, None)? {
                V::Bool(b) => Ok(V::Bool(!b)),
                V::Int(_, IntTy::Infer) => un("`!` on a number written without a type: its bits depend on the type. Write the type (`!0i64`)"),
                V::Int(n, t) => Ok(V::Int(t.wrap(!n), t)),
                other => un(format!("`!` on {}", other.kind())),
            },
            Expr::Deref(inner) | Expr::Ref(inner) => self.eval(inner, hint),
            Expr::RefMut(inner) => match self.eval(inner, hint)? {
                v if v.is_cap() => Ok(v),
                other => un(format!("`&mut` to {}: the interpreter passes values, so a change made through it would be lost", other.kind())),
            },
            Expr::Binary(op, l, r) => self.binary(*op, l, r, hint),
            Expr::Assign(lhs, op, rhs) => {
                if matches!(lhs.as_ref(), Expr::Path(p, _) if p.len() == 1 && p[0] == "_") {
                    self.eval(rhs, None)?;
                    return Ok(V::Unit);
                }
                // Numbers without a type assigned to a typed place are computed in its type.
                let entry_fallback = op.map(|_| V::Int(0, IntTy::Infer));
                let (new, pl) = if untyped_tree(rhs) {
                    let Some(pl) = self.place_with_default(lhs, entry_fallback)? else {
                        return un("assigning to something that is not a variable, a field or an index");
                    };
                    let new = match self.place_mut(&pl)? {
                        V::Int(_, t) if *t != IntTy::Infer => {
                            let t = *t;
                            self.typed_tree(rhs, t)?
                        }
                        _ => self.eval(rhs, None)?,
                    };
                    (new, pl)
                } else {
                    let new = self.eval(rhs, None)?;
                    let Some(pl) = self.place_with_default(lhs, entry_fallback.or_else(|| Self::default_like(&new)))? else {
                        return un("assigning to something that is not a variable, a field or an index");
                    };
                    (new, pl)
                };
                let value = match op {
                    Some(op) => {
                        let old = self.place_mut(&pl)?.clone();
                        self.arith(*op, &old, &new)?
                    }
                    None => {
                        // A typed variable keeps its type when a bare literal is assigned to it.
                        match (self.place_mut(&pl)?, new) {
                            (V::Int(_, t), V::Int(n, IntTy::Infer)) => V::Int(n, *t),
                            (_, new) => new,
                        }
                    }
                };
                *self.place_mut(&pl)? = value;
                Ok(V::Unit)
            }
            Expr::Call(callee, arg_exprs) => {
                if arg_exprs.is_empty()
                    && let Expr::Path(path, generics) = callee.as_ref()
                    && path.len() >= 2
                    && path[path.len() - 2] == "Default"
                    && path[path.len() - 1] == "default"
                {
                    return self.default_of(generics.first().or(hint));
                }
                let f = match callee.as_ref() {
                    Expr::Path(path, _) => self.path_value(path)?,
                    other => self.eval(other, None)?,
                };
                let file = self.file;
                // A function that changes something of its caller's.
                let called = match &f {
                    V::Func(name) => file.funcs.iter().find(|x| x.name == name.as_ref()).map(|x| (None, x)),
                    V::HelperFunc(stem, name) => self.helper_func(stem, name).map(|x| (Some(stem.clone()), x)),
                    _ => None,
                };
                if let Some((stem, f)) = called
                    && f.params.len() == arg_exprs.len()
                    && f.params.iter().any(|(_, t)| is_out(t))
                {
                    let (args, outs) = self.arguments(f.params.iter().map(|(_, t)| Some(t)), arg_exprs)?;
                    let saved = (self.file, self.cur_helper, self.cur_self.take());
                    if let Some(stem) = stem {
                        let (stem, file) = self.helper_entry(&stem)?;
                        self.file = file;
                        self.cur_helper = Some(stem);
                    }
                    let r = self.call_fn(f, args, true);
                    (self.file, self.cur_helper, self.cur_self) = saved;
                    let (v, changed) = r?;
                    self.give_back(outs, changed)?;
                    return Ok(v);
                }
                if let V::Closure(c) = &f
                    && c.tys.len() == arg_exprs.len()
                    && c.tys.iter().flatten().any(is_out)
                {
                    let (args, outs) = self.arguments(c.tys.iter().map(Option::as_ref), arg_exprs)?;
                    let (v, changed) = self.call_closure(c, args, true)?;
                    self.give_back(outs, changed)?;
                    return Ok(v);
                }
                let mut args = Vec::with_capacity(arg_exprs.len());
                // A function of the body or a helper (or a known Json constructor) names its parameter types: a hint for `collect` in an argument.
                let params = match &f {
                    V::Func(name) => file.funcs.iter().find(|x| x.name == name.as_ref()).map(|x| &x.params),
                    V::HelperFunc(stem, name) => self.helper_func(stem, name).map(|x| &x.params),
                    _ => None,
                };
                let ctor_hint: Option<Ty> = match &f {
                    V::Ctor(p) if p.len() >= 2 && p[p.len() - 2] == "Json" => match p[p.len() - 1].as_str() {
                        "Arr" | "Obj" | "array" | "object" => Some(Ty::Path("Vec".into(), Vec::new())),
                        "Str" | "str" => Some(Ty::Path("String".into(), Vec::new())),
                        _ => None,
                    },
                    _ => None,
                };
                for (i, a) in arg_exprs.iter().enumerate() {
                    let h = params.and_then(|p| p.get(i)).map(|(_, t)| t).or(if i == 0 { ctor_hint.as_ref() } else { None });
                    args.push(self.eval(a, h)?);
                }
                self.call_value(&f, args)
            }
            Expr::Method(recv, name, generics, args) => {
                if matches!(name.as_str(), "or_insert" | "or_insert_with" | "or_default" | "get_or_insert" | "get_or_insert_with")
                    && let Some(pl) = self.place_with_default(e, hint.and_then(|t| self.default_of(Some(t)).ok()))?
                {
                    return Ok(self.place_mut(&pl)?.clone());
                }
                // `list.iter_mut().for_each(|x| *x += 1)`: a loop, written as a call.
                if name == "for_each"
                    && iterates(recv)
                    && let [Expr::Closure(params, _, _, body, _)] = args.as_slice()
                    && let [pat] = params.as_slice()
                    && let Some(items) = self.items_to_change(recv)?
                {
                    let ret = self.ret.take();
                    let mut r = Ok(V::Unit);
                    for h in items {
                        self.tick()?;
                        let depth = self.scopes.len();
                        self.push_scope();
                        r = match self.bind_held(pat, &h) {
                            Ok(true) => self.eval(body, None),
                            Ok(false) => un("a closure parameter that does not match"),
                            Err(e) => Err(e),
                        };
                        self.truncate_scopes(depth);
                        if !matches!(r, Ok(_) | Err(Ctl::Return(_))) {
                            break;
                        }
                    }
                    self.ret = ret;
                    return match r {
                        Ok(_) | Err(Ctl::Return(_)) => Ok(V::Unit),
                        Err(e) => Err(e),
                    };
                }
                self.method_expr(recv, name, generics, args, hint)
            }
            Expr::Field(inner, name) => match self.eval(inner, None)? {
                V::Cx => self.host.cx_field(name),
                V::Struct(sname, fields) => match fields.iter().find(|(n, _)| n.as_ref() == name) {
                    Some((_, v)) => Ok(v.clone()),
                    None => un(format!("`{sname}` has no field `{name}` (the compiler rejects this)")),
                },
                V::Tuple(items) => match name.parse::<usize>().ok().and_then(|i| items.into_iter().nth(i)) {
                    Some(v) => Ok(v),
                    None => un(format!("no tuple field `{name}`")),
                },
                V::DbErr(s) if name == "0" => Ok(V::Str(s)),
                V::Url(u) => match name.as_str() {
                    "scheme" => Ok(V::Str(u.scheme)),
                    "host" => Ok(V::Str(u.host)),
                    "port" => Ok(V::Opt(u.port.map(|p| Box::new(V::Int(p as i128, IntTy::U16))))),
                    "path" => Ok(V::Str(u.path)),
                    "query" => Ok(V::Str(u.query)),
                    _ => un(format!("Url has no field `{name}`")),
                },
                V::HttpAnswer(a) => match name.as_str() {
                    "status" => Ok(V::int(a.status)),
                    "body" => Ok(V::str(&a.body)),
                    "headers" => Ok(V::list(a.headers.iter().map(|(k, v)| V::Tuple(vec![V::str(k), V::str(v)])).collect())),
                    "final_url" => Ok(V::str(&a.final_url)),
                    "ms" => Ok(V::int(a.ms)),
                    "error" => Ok(V::str(&a.error)),
                    _ => un(format!("HttpAnswer has no field `{name}`")),
                },
                other => un(format!("field `{name}` of {}", other.kind())),
            },
            Expr::Index(base, idx) => {
                let b = self.eval(base, None)?;
                let i = self.eval(idx, None)?;
                self.slice(b, i)
            }
            Expr::Try(inner) => {
                let v = self.eval(inner, None)?;
                self.try_op(v)
            }
            Expr::Cast(inner, ty) => {
                let v = self.eval(inner, None)?;
                self.cast(v, ty)
            }
            Expr::Let(pat, value) => {
                if let Some(h) = self.held(value)? {
                    return Ok(V::Bool(self.bind_held(pat, &h)?));
                }
                let v = self.eval(value, None)?;
                Ok(V::Bool(self.bind(pat, &v)?))
            }
            Expr::If(cond, then, els) => {
                // The condition's `let` bindings live in a scope around the then-block.
                let depth = self.scopes.len();
                self.push_scope();
                let c = self.eval(cond, None).and_then(|c| truthy(&c));
                let r = match c {
                    Ok(true) => self.block(then, hint),
                    Ok(false) => {
                        self.truncate_scopes(depth);
                        match els {
                            Some(e) => self.eval(e, hint),
                            None => Ok(V::Unit),
                        }
                    }
                    Err(e) => Err(e),
                };
                self.truncate_scopes(depth);
                r
            }
            Expr::Match(scrutinee, arms) => {
                let h = match self.held(scrutinee)? {
                    Some(h) => h,
                    None => Held::Value(self.eval(scrutinee, None)?),
                };
                for (pat, guard, body) in arms {
                    let depth = self.scopes.len();
                    self.push_scope();
                    let mut hit = self.bind_held(pat, &h);
                    if let (Ok(true), Some(g)) = (&hit, guard) {
                        hit = self.eval(g, None).and_then(|g| truthy(&g));
                    }
                    let r = match hit {
                        Ok(true) => Some(self.eval(body, hint)),
                        Ok(false) => None,
                        Err(e) => Some(Err(e)),
                    };
                    self.truncate_scopes(depth);
                    if let Some(r) = r {
                        return r;
                    }
                }
                un("a `match` in which no arm matched (the compiler rejects a match that is not exhaustive)")
            }
            Expr::Block(b) => self.block(b, hint),
            Expr::For(pat, iter, body) => {
                if let Some(items) = self.items_to_change(iter)? {
                    for h in items {
                        self.tick()?;
                        let depth = self.scopes.len();
                        self.push_scope();
                        let r = match self.bind_held(pat, &h) {
                            Ok(true) => self.block(body, None),
                            Ok(false) => un("a `for` pattern that does not match"),
                            Err(e) => Err(e),
                        };
                        self.truncate_scopes(depth);
                        match r {
                            Ok(_) | Err(Ctl::Continue) => {}
                            Err(Ctl::Break) => break,
                            Err(e) => return Err(e),
                        }
                    }
                    return Ok(V::Unit);
                }
                let source = self.eval(iter, None)?;
                let mut it = self.to_iter(source)?;
                // The loop of every interpreted `for`: its shape stays as it was measured.
                #[allow(clippy::while_let_loop)]
                loop {
                    let Some(x) = self.next(&mut it)? else { break };
                    let depth = self.scopes.len();
                    self.push_scope();
                    let r = match self.bind(pat, &x) {
                        Ok(true) => self.block(body, None),
                        Ok(false) => un("a `for` pattern that does not match"),
                        Err(e) => Err(e),
                    };
                    self.truncate_scopes(depth);
                    match r {
                        Ok(_) | Err(Ctl::Continue) => {}
                        Err(Ctl::Break) => break,
                        Err(e) => return Err(e),
                    }
                }
                Ok(V::Unit)
            }
            Expr::Closure(params, tys, ret, body, moves) => {
                self.ids.truncate(self.scopes.len());
                let captured = self.ids.iter().zip(&self.scopes).map(|(id, s)| (*id, s.len())).collect();
                // A `move` closure copies or takes what it uses when it is written. Taking
                // a copy of everything in sight is the same to any code the compiler accepts:
                // what was moved cannot be used outside again, and what was copied is apart.
                let own = if *moves {
                    let mut snap = self.scopes.clone();
                    let alias_list: Vec<((usize, usize), Place)> = self.aliases.iter().map(|(&k, v)| (k, v.clone())).collect();
                    for ((s, slot), pl) in alias_list {
                        if let Ok(v) = self.place_mut(&pl).map(|x| x.clone())
                            && let Some(scope) = snap.get_mut(s)
                            && let Some(entry) = scope.get_mut(slot)
                        {
                            entry.1 = v;
                        }
                    }
                    Some(Rc::new(std::cell::RefCell::new((snap, self.ids.clone()))))
                } else {
                    None
                };
                Ok(V::Closure(Rc::new(Closure { params, tys, ret: ret.as_ref(), body, frame: self.frame, captured, own })))
            }
            Expr::Return(v) => {
                let ret = self.ret;
                let v = match v {
                    Some(e) => self.eval(e, ret)?,
                    None => V::Unit,
                };
                Err(Ctl::Return(v))
            }
            Expr::Break => Err(Ctl::Break),
            Expr::Continue => Err(Ctl::Continue),
            Expr::Tuple(items) => {
                let mut out = Vec::with_capacity(items.len());
                for x in items {
                    out.push(self.eval(x, None)?);
                }
                Ok(if out.is_empty() { V::Unit } else { V::Tuple(out) })
            }
            Expr::Array(items, _) => {
                let mut out = Vec::with_capacity(items.len());
                for x in items {
                    out.push(self.eval(x, None)?);
                }
                Ok(V::list(out))
            }
            Expr::Repeat(item, n, _) => {
                let x = self.eval(item, None)?;
                let n = as_int(&self.eval(n, None)?)?;
                if !(0..=MAX_ITEMS).contains(&n) {
                    return un("a repeated list of more than a million items");
                }
                Ok(V::list(vec![x; n as usize]))
            }
            Expr::Struct(path, fields, base) => {
                let raw_name = path.join("::");
                let name = if raw_name == "Self"
                    && let Some(st) = &self.cur_self
                {
                    st.clone()
                } else {
                    raw_name.strip_prefix("types::").unwrap_or(&raw_name).to_string()
                };
                let mut out = Vec::with_capacity(fields.len());
                for (n, x) in fields {
                    let ty = self.spec_field_ty(&name, n).or_else(|| self.struct_field_ty(path, n));
                    let v = self.eval(x, ty.as_ref())?;
                    out.push((n.clone(), coerce(v, ty.as_ref())?));
                }
                if let Some(base_expr) = base {
                    let base_ty = Ty::Path(name.clone(), Vec::new());
                    let b = self.eval(base_expr, Some(&base_ty))?;
                    let V::Struct(_, bfields) = b else {
                        return un("struct update syntax (`..base`) with a non-struct base");
                    };
                    for (k, v) in bfields {
                        if !out.iter().any(|(n, _)| n == k.as_ref()) {
                            out.push((k.to_string(), v));
                        }
                    }
                }
                self.make_struct(&name, out)
            }
            Expr::Range(lo, hi, inclusive) => {
                let lo = lo.as_ref().map(|e| self.eval(e, None)).transpose()?;
                let hi = hi.as_ref().map(|e| self.eval(e, None)).transpose()?;
                match (&lo, &hi) {
                    (Some(V::Float(a)), Some(V::Float(b))) => return Ok(V::Floats(Some(*a), Some(*b), *inclusive)),
                    (Some(V::Float(a)), None) => return Ok(V::Floats(Some(*a), None, false)),
                    (None, Some(V::Float(b))) => return Ok(V::Floats(None, Some(*b), *inclusive)),
                    (Some(V::Char(_) | V::Str(_) | V::Date(_) | V::DateTime(_)), _) | (_, Some(V::Char(_) | V::Str(_) | V::Date(_) | V::DateTime(_))) => {
                        return Ok(V::Between(Box::new((lo, hi)), *inclusive));
                    }
                    _ => {}
                }
                let mut t = IntTy::Infer;
                let mut bound = |v: &Option<V>| -> E<Option<i128>> {
                    match v {
                        Some(V::Int(n, u)) => {
                            t = unify(t, *u)?;
                            Ok(Some(*n))
                        }
                        Some(other) => un(format!("a range of {}", other.kind())),
                        None => Ok(None),
                    }
                };
                let (lo, hi) = (bound(&lo)?, bound(&hi)?);
                Ok(V::Range(lo, hi.map(|h| if *inclusive { h + 1 } else { h }), t))
            }
            Expr::Format(pieces, pos, named) => {
                let mut values = Vec::with_capacity(pos.len());
                for x in pos {
                    values.push(self.eval(x, None)?);
                }
                let mut names = Vec::with_capacity(named.len());
                for (n, x) in named {
                    names.push((n.as_str(), self.eval(x, None)?));
                }
                let mut out = String::new();
                let mut given = |arg: &FmtArg| -> E<V> {
                    match arg {
                        FmtArg::Pos(i) => match values.get(*i) {
                            Some(v) => Ok(v.clone()),
                            None => un("a format string with more placeholders than arguments (the compiler rejects this)"),
                        },
                        FmtArg::Name(n) => match names.iter().find(|(x, _)| x == n) {
                            Some((_, v)) => Ok(v.clone()),
                            None => self.path_value(std::slice::from_ref(n)),
                        },
                    }
                };
                for p in pieces {
                    match p {
                        FmtPiece::Text(t) => out.push_str(t),
                        FmtPiece::Arg(arg, spec) if spec.width_from.is_some() || spec.precision_from.is_some() => {
                            let mut size = |from: &Option<FmtArg>, fixed: Option<usize>| -> E<Option<usize>> {
                                let Some(from) = from else { return Ok(fixed) };
                                let n = as_int(&given(from)?)?;
                                // The standard library holds a width and a precision in sixteen bits.
                                u16::try_from(n).map_or_else(|_| un("a width or a precision past 65535"), |n| Ok(Some(n.into())))
                            };
                            let mut spec = spec.clone();
                            (spec.width, spec.precision) = (size(&spec.width_from, spec.width)?, size(&spec.precision_from, spec.precision)?);
                            out.push_str(&format_one(&given(arg)?, &spec)?);
                        }
                        FmtPiece::Arg(arg, spec) => out.push_str(&format_one(&given(arg)?, spec)?),
                    }
                }
                Ok(V::Str(out))
            }
            Expr::Matches(value, pat, guard) => {
                let v = self.eval(value, None)?;
                let depth = self.scopes.len();
                self.push_scope();
                let mut hit = self.bind(pat, &v);
                if let (Ok(true), Some(g)) = (&hit, guard) {
                    hit = self.eval(g, None).and_then(|g| truthy(&g));
                }
                self.truncate_scopes(depth);
                Ok(V::Bool(hit?))
            }
        }
    }

    fn merge_sort_by(&mut self, mut items: Vec<V>, f: &V) -> E<Vec<V>> {
        if items.len() <= 1 {
            return Ok(items);
        }
        let mid = items.len() / 2;
        let right = items.split_off(mid);
        let left = self.merge_sort_by(items, f)?;
        let right = self.merge_sort_by(right, f)?;
        let mut out = Vec::with_capacity(left.len() + right.len());
        let (mut li, mut ri) = (0, 0);
        while li < left.len() && ri < right.len() {
            let ord = self.call_value(f, vec![left[li].clone(), right[ri].clone()])?;
            let is_gt = match ord {
                V::Enum(en, var, fields) if en.as_ref() == "Ordering" && fields.is_empty() => match var.as_ref() {
                    "Greater" => true,
                    "Less" | "Equal" => false,
                    _ => return un("`sort_by` comparator must return Ordering"),
                },
                other => return un(format!("`sort_by` comparator returned {}, expected Ordering", other.kind())),
            };
            if is_gt {
                out.push(right[ri].clone());
                ri += 1;
            } else {
                out.push(left[li].clone());
                li += 1;
            }
        }
        out.extend_from_slice(&left[li..]);
        out.extend_from_slice(&right[ri..]);
        Ok(out)
    }

    fn default_of(&self, target: Option<&Ty>) -> E<V> {
        self.default_of_depth(target, 0)
    }

    fn default_of_depth(&self, target: Option<&Ty>, depth: usize) -> E<V> {
        if depth > 16 {
            return un("recursive default type");
        }
        match target {
            Some(Ty::Ref(inner) | Ty::RefMut(inner)) => match inner.as_ref() {
                Ty::Path(n, _) if n == "str" => Ok(V::Str(String::new())),
                Ty::Slice(_) => Ok(V::list(Vec::new())),
                other => self.default_of_depth(Some(other), depth + 1),
            },
            Some(Ty::Tuple(tys)) => {
                let mut out = Vec::with_capacity(tys.len());
                for t in tys {
                    out.push(self.default_of_depth(Some(t), depth + 1)?);
                }
                Ok(if out.is_empty() { V::Unit } else { V::Tuple(out) })
            }
            Some(Ty::Path(n, _)) => Ok(match n.as_str() {
                "String" | "str" => V::Str(String::new()),
                "bool" => V::Bool(false),
                "char" => V::Char('\0'),
                "f64" | "f32" => V::Float(0.0),
                "Vec" => V::list(Vec::new()),
                "Option" => V::none(),
                "BTreeMap" => V::map(Vec::new(), 0),
                "BTreeSet" => V::map(Vec::new(), 1),
                "HashMap" => V::map(Vec::new(), 2),
                "HashSet" => V::map(Vec::new(), 3),
                "Json" => V::Json(kumi_rt::json::Json::Null),
                "Date" => V::Date(kumi_rt::time::Date::default()),
                "DateTime" => V::DateTime(kumi_rt::time::DateTime::default()),
                t => match IntTy::parse(t) {
                    Some(it) => V::Int(0, it),
                    None => {
                        if let Some((_, aliased)) = self.file.type_aliases.iter().find(|(a, _)| a == t) {
                            return self.default_of_depth(Some(aliased), depth + 1);
                        }
                        if let Some(layout) = self.spec_layout(t) {
                            let mut out = Vec::with_capacity(layout.fields.len());
                            for (f, ft) in &layout.fields {
                                out.push((f.clone(), self.default_of_depth(ft.as_ref(), depth + 1)?));
                            }
                            V::object(layout.name.clone(), out)
                        } else if let Some((_, Some(fields))) = self.file.structs.iter().find(|(sn, _)| sn == t) {
                            let tys = self.file.field_tys.iter().find(|(sn, _)| sn == t).map(|(_, ts)| ts.as_slice());
                            let mut out = Vec::with_capacity(fields.len());
                            for (i, f) in fields.iter().enumerate() {
                                let ft = tys.and_then(|ts| ts.get(i));
                                out.push((Rc::from(f.as_str()), self.default_of_depth(ft, depth + 1)?));
                            }
                            let q = self.qualify_type(t);
                            V::object(Rc::from(q.as_str()), out)
                        } else if let Some(rest) = t.strip_prefix("helpers::")
                            && let Some((stem, st)) = rest.split_once("::")
                            && let Some((_, Ok(hf))) = self.helpers.iter().find(|(k, _)| k == stem)
                        {
                            if let Some((_, aliased)) = hf.type_aliases.iter().find(|(a, _)| a == st) {
                                return self.default_of_depth(Some(aliased), depth + 1);
                            }
                            if let Some((_, Some(fields))) = hf.structs.iter().find(|(sn, _)| sn == st) {
                                let tys = hf.field_tys.iter().find(|(sn, _)| sn == st).map(|(_, ts)| ts.as_slice());
                                let mut out = Vec::with_capacity(fields.len());
                                for (i, f) in fields.iter().enumerate() {
                                    let ft = tys.and_then(|ts| ts.get(i));
                                    out.push((Rc::from(f.as_str()), self.default_of_depth(ft, depth + 1)?));
                                }
                                V::object(Rc::from(t), out)
                            } else {
                                return un(format!("the default of `{t}`"));
                            }
                        } else {
                            return un(format!("the default of `{t}`"));
                        }
                    }
                },
            }),
            _ => un("`Default::default()` without a type the interpreter can see: annotate the `let`, or use `Type::default()`"),
        }
    }
}

/// An error value of the standard library, kept as what it prints.
fn opaque<E: std::fmt::Debug + std::fmt::Display>(e: E) -> V {
    V::Opaque(Rc::from(format!("{e:?}").as_str()), Rc::from(e.to_string().as_str()))
}

/// The unsigned type of the same width: what `unsigned_abs` and `abs_diff` return.
fn unsigned_of(t: IntTy) -> IntTy {
    match t {
        IntTy::I8 => IntTy::U8,
        IntTy::I16 => IntTy::U16,
        IntTy::I32 => IntTy::U32,
        IntTy::I64 => IntTy::U64,
        IntTy::I128 => IntTy::U128,
        IntTy::Isize => IntTy::Usize,
        unsigned => unsigned,
    }
}

/// See `untyped_ok`.
fn untyped_refused<T>() -> E<T> {
    un(
        "arithmetic between numbers written without a type, with a result outside 0 to 127: which integer type the compiler gives them depends on every line that uses them, and past that range the types differ in what happens. Give one of the numbers its type (`let mut n: i64 = 0`, `60i64 * 1000`)",
    )
}

enum StrPat {
    Str(String),
    Char(char),
    Chars(Vec<char>),
    Pred(V),
}

/// What a script asks of a signed body, and of a token's claims.
pub fn payload_method(p: &kumi_rt::webhook::Payload, method: &str, args: &[V]) -> E<V> {
    Ok(match (method, args) {
        ("text", [V::Str(path)]) => V::Opt(p.text(path).map(|s| Box::new(V::Str(s)))),
        ("int", [V::Str(path)]) => V::Opt(p.int(path).map(|n| Box::new(V::int(n)))),
        ("flag" | "bool", [V::Str(path)]) => V::Opt(p.flag(path).map(|b| Box::new(V::Bool(b)))),
        ("json", [V::Str(path)]) => V::Opt(p.json(path).map(|j| Box::new(V::Json(j)))),
        ("raw", []) => V::Str(p.raw().to_string()),
        ("sha256", []) => V::Str(p.sha256().to_string()),
        _ => return un(format!("`{method}` of a payload with these arguments (the compiler rejects this)")),
    })
}

fn ordering_value(o: Ordering) -> V {
    V::Enum(
        Rc::from("Ordering"),
        Rc::from(match o {
            Ordering::Less => "Less",
            Ordering::Equal => "Equal",
            Ordering::Greater => "Greater",
        }),
        Vec::new(),
    )
}

fn coerce_into(v: V, target: Option<&Ty>) -> E<V> {
    let Some(Ty::Path(t, args)) = target else {
        return un("`into()` without a type the interpreter can see: annotate the `let`, or use the named conversion (`to_string()`, `i64::from(..)`)");
    };
    let int = IntTy::parse(t);
    match (v, t.as_str(), int) {
        (V::Int(n, _), _, Some(it)) if it.fits(n) => Ok(V::Int(n, it)),
        (V::Int(n, t), "f64", _) if t != IntTy::Infer && t.bits() <= 32 => Ok(V::Float(n as f64)),
        (V::Int(n, IntTy::U8), "char", _) => Ok(V::Char(n as u8 as char)),
        (V::Bool(b), _, Some(it)) => Ok(V::Int(b as i128, it)),
        (V::Char(c), _, Some(it)) if it.fits(c as i128) => Ok(V::Int(c as i128, it)),
        (v @ V::Str(_), "String", _) => Ok(v),
        (V::Char(c), "String", _) => Ok(V::Str(c.to_string())),
        // Into the very type it has.
        (v @ V::Float(_), "f64", _) | (v @ V::Bool(_), "bool", _) | (v @ V::Char(_), "char", _) => Ok(v),
        (v @ V::Json(_), "Json", _) | (v @ V::Date(_), "Date", _) | (v @ V::DateTime(_), "DateTime", _) => Ok(v),
        (v @ V::Vec(_), "Vec", _) => coerce(v, target),
        // `Some` around a value. What is an `Option` already may be meant as it is or one deeper.
        (v, "Option", _) if !matches!(v, V::Opt(_)) && args.len() == 1 => Ok(V::some(coerce_into(v, args.first())?)),
        (v, ..) => un(format!("`into()` of {} to `{t}`", v.kind())),
    }
}
