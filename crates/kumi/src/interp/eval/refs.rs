//! Values changed through a `&mut`.
//!
//! The evaluator holds values, not addresses. A `&mut` is a place: the variable a value is in
//! and the way from there to the part that is meant (a field, an item, what a map holds under
//! a key). While a name stands for a place, reading it reads there and changing it changes
//! there. What the borrow checker allows is what makes this enough: as long as the reference
//! is in use, nobody else looks at the value or moves it.
//!
//! - `let r = &mut x`, `if let Some(r) = list.last_mut()`, `match list.iter_mut().find(..)`,
//!   `for r in list.iter_mut()`: the pattern is matched against places (`held`, `bind_held`).
//! - `add(&mut list, x)`: the value is moved into the call and what it has become is moved
//!   back when the call is over (`arguments`, `give_back`).
//!
//! A reference that goes anywhere else (into a list, a struct, another variable) would be a
//! copy here, and a change made through it lost. `misuse` finds those before a function runs,
//! and the function is not run by the interpreter.
use super::*;

/// What an expression that hands out a `&mut` comes to.
#[derive(Debug, Clone)]
pub(super) enum Held {
    Value(V),
    Place(Place),
    Opt(Option<Box<Held>>),
    Tuple(Vec<Held>),
}

/// The places a call's `&mut` arguments were taken from, each with its argument's number.
pub(super) type Outs = Vec<(usize, Place)>;

/// A parameter through which a function changes something of its caller's: a `&mut` to
/// anything but `cx`.
pub(super) fn is_out(ty: &Ty) -> bool {
    matches!(ty, Ty::RefMut(inner) if !matches!(inner.as_ref(), Ty::Path(n, _) if n == "Cx"))
}

/// Whether `e` goes over the items of a list or a map to change them.
pub(super) fn iterates(e: &Expr) -> bool {
    match e {
        Expr::Method(r, name, _, args) => match (name.as_str(), args.as_slice()) {
            ("iter_mut" | "values_mut", []) => true,
            ("enumerate" | "rev", []) | ("take" | "skip", [_]) => iterates(r),
            ("zip", [other]) => iterates(r) || iterates(other),
            _ => false,
        },
        _ => false,
    }
}

/// Whether `e` comes to a `&mut`, or to an `Option` or a tuple with one in it, as far as that
/// can be read from the expression alone.
pub(super) fn hands_out(e: &Expr) -> bool {
    match e {
        Expr::RefMut(_) => true,
        Expr::Method(r, name, _, args) => match (name.as_str(), args.as_slice()) {
            ("last_mut" | "first_mut" | "as_mut" | "as_deref_mut", []) | ("get_mut", [_]) => true,
            ("or_insert" | "or_insert_with" | "get_or_insert" | "get_or_insert_with", [_]) | ("or_default", []) => true,
            ("find" | "nth", [_]) | ("next" | "last", []) => iterates(r),
            _ => false,
        },
        Expr::Try(x) => hands_out(x),
        Expr::Tuple(xs) => xs.iter().any(hands_out),
        _ => false,
    }
}

impl Interp<'_> {
    /// The place a name stands for, when `e` is one that does: a `&mut` in a variable.
    pub(super) fn reference(&self, e: &Expr) -> Option<Place> {
        match e {
            Expr::Path(p, _) if p.len() == 1 && !self.aliases.is_empty() => self.aliases.get(&self.lookup(&p[0])?).cloned(),
            _ => None,
        }
    }

    /// What `e` hands out. `None`: it is no `&mut` to a place the interpreter can follow.
    pub(super) fn held(&mut self, e: &'static Expr) -> E<Option<Held>> {
        if let Some(pl) = self.reference(e) {
            return Ok(Some(Held::Place(pl)));
        }
        if !hands_out(e) {
            return Ok(None);
        }
        Ok(match e {
            Expr::RefMut(x) => match self.place(x)? {
                // A capability is no value in a variable; it is passed on as it is.
                Some(pl) if self.place_mut(&pl).is_ok() => Some(Held::Place(pl)),
                _ => None,
            },
            Expr::Tuple(xs) => {
                let mut all = Vec::with_capacity(xs.len());
                for x in xs {
                    let one = if hands_out(x) { self.held(x)? } else { Some(Held::Value(self.eval(x, None)?)) };
                    let Some(one) = one else { return Ok(None) };
                    all.push(one);
                }
                Some(Held::Tuple(all))
            }
            Expr::Try(x) => match self.held(x)? {
                Some(Held::Opt(Some(h))) => Some(*h),
                Some(Held::Opt(None)) => return Err(Ctl::Return(V::none())),
                _ => None,
            },
            Expr::Method(r, name, _, args) => match (name.as_str(), args.as_slice()) {
                ("or_insert" | "or_insert_with" | "or_default" | "get_or_insert" | "get_or_insert_with", _) => match self.place(e)? {
                    Some(pl) => {
                        self.place_mut(&pl)?;
                        Some(Held::Place(pl))
                    }
                    None => None,
                },
                ("last_mut" | "first_mut" | "as_mut" | "as_deref_mut", []) | ("get_mut", [_]) => {
                    let Some(pl) = self.place(r)? else { return Ok(None) };
                    let by = match args.first() {
                        Some(x) => Some(self.eval(x, None)?),
                        None => None,
                    };
                    let there = match (self.place_mut(&pl)?, name.as_str(), &by) {
                        (V::Vec(v), "last_mut", _) => v.len().checked_sub(1).map(Proj::Index),
                        (V::Vec(v), "first_mut", _) => (!v.is_empty()).then_some(Proj::Index(0)),
                        (V::Vec(v), "get_mut", Some(V::Int(n, _))) => (0..v.len() as i128).contains(n).then_some(Proj::Index(*n as usize)),
                        (V::Map(items, flags), "get_mut", Some(k)) if *flags & 1 == 0 => map_find(items, k).map(|_| Proj::Entry(k.clone(), V::Unit)),
                        (V::Opt(o), "as_mut" | "as_deref_mut", _) => o.is_some().then_some(Proj::Inner),
                        (other, ..) => {
                            let kind = other.kind();
                            return un(format!("the method `{name}` on {kind} (it hands out a reference the interpreter does not model)"));
                        }
                    };
                    Some(Held::Opt(there.map(|to| Box::new(Held::Place(inside(pl, to))))))
                }
                ("find" | "nth", [_]) | ("next" | "last", []) => {
                    let Some(items) = self.items_to_change(r)? else { return Ok(None) };
                    let found = match (name.as_str(), args.first()) {
                        ("find", Some(f)) => {
                            let f = self.eval(f, None)?;
                            let mut found = None;
                            for h in items {
                                self.tick()?;
                                let v = self.seen(&h)?;
                                if truthy(&self.call_value(&f, vec![v])?)? {
                                    found = Some(h);
                                    break;
                                }
                            }
                            found
                        }
                        ("nth", Some(n)) => {
                            let n = as_int(&self.eval(n, None)?)?;
                            usize::try_from(n).ok().and_then(|n| items.into_iter().nth(n))
                        }
                        ("last", _) => items.into_iter().last(),
                        _ => items.into_iter().next(),
                    };
                    Some(Held::Opt(found.map(Box::new)))
                }
                _ => None,
            },
            _ => None,
        })
    }

    /// The items `e` goes over, each as the place it is in. `None`: not a form that is followed.
    pub(super) fn items_to_change(&mut self, e: &'static Expr) -> E<Option<Vec<Held>>> {
        let (of, how, args): (&'static Expr, &str, &'static [Expr]) = match e {
            // `for x in &mut list` is `for x in list.iter_mut()`, and so is `for x in r` with
            // an `r` that is a `&mut` to a list.
            Expr::RefMut(x) => (x, "iter_mut", &[]),
            _ if self.reference(e).is_some() => (e, "iter_mut", &[]),
            Expr::Method(r, name, _, args) if iterates(e) => (r, name, args),
            _ => return Ok(None),
        };
        if let "iter_mut" | "values_mut" = how {
            let Some(pl) = self.place(of)? else { return Ok(None) };
            let one = |to: Proj| Held::Place(inside(pl.clone(), to));
            return Ok(Some(match self.place_mut(&pl)? {
                V::Vec(v) if how == "iter_mut" => {
                    let n = v.len();
                    (0..n).map(|i| one(Proj::Index(i))).collect()
                }
                V::Opt(o) if how == "iter_mut" => o.iter().map(|_| one(Proj::Inner)).collect(),
                V::Map(_, flags) if *flags & 2 != 0 => {
                    return un(
                        "iterating a HashMap or HashSet: its order is up to the standard library the script is compiled with; use a BTreeMap or BTreeSet, which go by the key",
                    );
                }
                V::Map(items, flags) if *flags & 1 == 0 => {
                    let keys: Vec<V> = items.iter().map(|(k, _)| k.clone()).collect();
                    let pair = |k: V| {
                        let to = one(Proj::Entry(k.clone(), V::Unit));
                        if how == "values_mut" { to } else { Held::Tuple(vec![Held::Value(k), to]) }
                    };
                    keys.into_iter().map(pair).collect()
                }
                other => {
                    let kind = other.kind();
                    return un(format!("the method `{how}` on {kind} (it hands out a reference the interpreter does not model)"));
                }
            }));
        }
        let Some(items) = self.sides(of)? else { return Ok(None) };
        let count = match args.first() {
            Some(n) if how != "zip" => usize::try_from(as_int(&self.eval(n, None)?)?).unwrap_or(0),
            _ => 0,
        };
        Ok(Some(match (how, args) {
            ("enumerate", _) => items.into_iter().enumerate().map(|(i, h)| Held::Tuple(vec![Held::Value(V::usize(i)), h])).collect(),
            ("rev", _) => items.into_iter().rev().collect(),
            ("take", _) => items.into_iter().take(count).collect(),
            ("skip", _) => items.into_iter().skip(count).collect(),
            ("zip", [other]) => {
                let Some(others) = self.sides(other)? else { return Ok(None) };
                items.into_iter().zip(others).map(|(a, b)| Held::Tuple(vec![a, b])).collect()
            }
            _ => return Ok(None),
        }))
    }

    /// One side of a `zip`: items to change, or a list that is only read.
    fn sides(&mut self, e: &'static Expr) -> E<Option<Vec<Held>>> {
        if iterates(e) {
            return self.items_to_change(e);
        }
        let v = self.eval(e, None)?;
        match self.to_iter(v)? {
            It::Items(items) => Ok(Some(items.into_iter().map(Held::Value).collect())),
            It::List(items, at, end) => Ok(Some(items[at..end].iter().cloned().map(Held::Value).collect())),
            // With an adapter in between, how far it is read decides how often a closure runs.
            _ => un("`zip` of items that are changed with an iterator that has an adapter: collect it into a list first"),
        }
    }

    /// What reading `h` gives.
    pub(super) fn seen(&mut self, h: &Held) -> E<V> {
        Ok(match h {
            Held::Value(v) => v.clone(),
            Held::Place(pl) => self.place_mut(pl)?.clone(),
            Held::Opt(None) => V::none(),
            Held::Opt(Some(h)) => V::some(self.seen(h)?),
            Held::Tuple(hs) => V::Tuple(hs.iter().map(|h| self.seen(h)).collect::<E<Vec<V>>>()?),
        })
    }

    /// Match what was handed out against `pat`: a name in it stands for the place from then on.
    pub(super) fn bind_held(&mut self, pat: &Pat, h: &Held) -> E<bool> {
        let named = |p: &Pat| matches!(p, Pat::Bind(n, None) if n != "None");
        match (pat, h) {
            (Pat::Wild | Pat::Rest, _) => Ok(true),
            (_, Held::Value(v)) => self.bind(pat, v),
            (Pat::Bind(n, None), Held::Place(pl)) if !self.is_unit_name(n) => {
                self.declare_alias(n, pl.clone());
                Ok(true)
            }
            // `whole @ Some(x)` would name the value twice.
            (Pat::Bind(_, Some(_)), _) => un("`@` in a pattern for a `&mut`"),
            (Pat::Bind(n, None), Held::Opt(o)) if n == "None" => Ok(o.is_none()),
            (Pat::Path(p), Held::Opt(o)) if p.last().is_some_and(|n| n == "None") => Ok(o.is_none()),
            (Pat::TupleStruct(p, ps), Held::Opt(o)) if ps.len() == 1 && p.last().is_some_and(|n| n == "Some") => match o {
                Some(h) => self.bind_held(&ps[0], h),
                None => Ok(false),
            },
            (Pat::Tuple(ps), Held::Tuple(hs)) if ps.len() == hs.len() && !ps.iter().any(|p| matches!(p, Pat::Rest)) => {
                for (p, h) in ps.iter().zip(hs) {
                    if !self.bind_held(p, h)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            // A `&mut` to a tuple, a struct or an `Option` taken apart: each name stands for its part.
            (Pat::Tuple(ps), Held::Place(pl)) if !ps.iter().any(|p| matches!(p, Pat::Rest)) => {
                for (i, p) in ps.iter().enumerate() {
                    if !self.bind_held(p, &Held::Place(inside(pl.clone(), Proj::Field(i.to_string()))))? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Pat::TupleStruct(p, ps), Held::Place(pl)) if !ps.iter().any(|p| matches!(p, Pat::Rest)) => {
                let name = p.last().map_or("", String::as_str);
                // The compiler has checked that the pattern is one of the value's type.
                let (hit, held, part): (bool, usize, fn(usize) -> Proj) = match self.place_mut(pl)? {
                    V::Opt(o) => (o.is_some() == (name == "Some"), 1, |_| Proj::Inner),
                    V::Enum(_, variant, held) => (variant.as_ref() == name, held.len(), Proj::Part),
                    V::Struct(_, fields) => (true, fields.len(), |i| Proj::Field(i.to_string())),
                    other => {
                        let kind = other.kind();
                        return un(format!("a pattern against a `&mut` to {kind}"));
                    }
                };
                if hit && held != ps.len() {
                    return un("a pattern with another number of parts than the value has");
                }
                for (i, p) in ps.iter().enumerate().filter(|_| hit) {
                    if !self.bind_held(p, &Held::Place(inside(pl.clone(), part(i))))? {
                        return Ok(false);
                    }
                }
                Ok(hit)
            }
            (Pat::Struct(p, fields), Held::Place(pl)) => {
                let V::Struct(name, _) = self.place_mut(pl)? else { return un("a pattern with fields against a `&mut` to a value without") };
                // `Enum::Variant { .. }` may be another variant than the value is; a struct is itself.
                if variant_of(name).is_some_and(|v| p.last().is_none_or(|p| p != v)) {
                    return Ok(false);
                }
                for (name, p) in fields {
                    if !self.bind_held(p, &Held::Place(inside(pl.clone(), Proj::Field(name.clone()))))? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            // Nothing is bound: only whether it matches counts.
            (Pat::Lit(_) | Pat::Range(..) | Pat::Path(_), _) => {
                let v = self.seen(h)?;
                self.bind(pat, &v)
            }
            (Pat::Bind(n, None), Held::Place(_)) if self.is_unit_name(n) => {
                let v = self.seen(h)?;
                self.bind(pat, &v)
            }
            (Pat::Or(ps), _) if !ps.iter().any(named) => {
                for p in ps {
                    if self.bind_held(p, h)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            _ => un("a `&mut` matched against this pattern"),
        }
    }

    /// The arguments of a call to a function with these parameters. What goes into a `&mut`
    /// parameter is moved out of its place, which is returned with the argument's number.
    pub(super) fn arguments(&mut self, params: impl Iterator<Item = Option<&'static Ty>>, exprs: &'static [Expr]) -> E<(Vec<V>, Outs)> {
        let (mut args, mut outs) = (Vec::with_capacity(exprs.len()), Vec::new());
        for (i, (e, ty)) in exprs.iter().zip(params).enumerate() {
            if !ty.is_some_and(is_out) {
                args.push(self.eval(e, ty)?);
                continue;
            }
            // `&mut x`, or a name that stands for a place already.
            let of = match e {
                Expr::RefMut(x) => x.as_ref(),
                e => e,
            };
            let pl = match self.place(of)? {
                Some(pl) if self.place_mut(&pl).is_ok() => Some(pl),
                _ => None,
            };
            match pl {
                Some(pl) => {
                    outs.push((i, pl));
                    args.push(V::Unit);
                }
                None => args.push(match self.eval(of, ty)? {
                    v if v.is_cap() => v,
                    // A value nobody else has a name for: what is changed in it is gone with it.
                    v if matches!(e, Expr::RefMut(_)) => v,
                    other => return un(format!("a `&mut` to {} that the interpreter cannot follow", other.kind())),
                }),
            }
        }
        for (i, pl) in &outs {
            args[*i] = std::mem::replace(self.place_mut(pl)?, V::Unit);
        }
        Ok((args, outs))
    }

    /// Put back what the call made of the values that were moved into it.
    pub(super) fn give_back(&mut self, outs: Outs, mut changed: Vec<Option<V>>) -> E<()> {
        for (i, pl) in outs {
            let Some(v) = changed.get_mut(i).and_then(Option::take) else { return un("a `&mut` parameter that is a pattern") };
            *self.place_mut(&pl)? = v;
        }
        Ok(())
    }
}

pub(super) fn inside(mut pl: Place, to: Proj) -> Place {
    pl.proj.push(to);
    pl
}

/// How the value of an expression is used.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// Looked at, copied, or changed on the spot.
    Read,
    /// Kept under another name or inside something: a reference would have to go with it.
    Kept,
}

/// What a name in a pattern stands for.
enum Is {
    Value,
    Ref,
    Opt(Box<Is>),
    Tuple(Vec<Is>),
}

impl<'w> Walk<'w> {
    /// A name that is a `&mut` as it stands.
    fn is_ref(&self, e: &Expr) -> bool {
        matches!(e, Expr::Path(p, _) if p.len() == 1 && self.names.iter().rev().find(|(n, _)| *n == p[0]).is_some_and(|(_, r)| *r))
    }

    fn item_of(&self, e: &Expr) -> Is {
        if self.is_ref(e) { Is::Ref } else { item_of(e) }
    }

    fn is_of(&self, e: &Expr) -> Is {
        if self.is_ref(e) { Is::Ref } else { is_of(e) }
    }

    /// The parameters' types of the closure `e` names, if it names one.
    fn closure(&self, e: &Expr) -> Option<&'w [Option<Ty>]> {
        let Expr::Path(p, _) = e else { return None };
        let [name] = p.as_slice() else { return None };
        let (n, _) = self.names.iter().rev().find(|(n, _)| n == name)?;
        self.closures.iter().find(|(at, _)| *at == n.as_ptr()).map(|(_, tys)| *tys)
    }

    /// What is matched or gone over on the spot: a reference is followed there.
    fn followed(&mut self, e: &'w Expr) {
        self.expr(e, if self.is_ref(e) { Use::Read } else { Use::Kept });
    }
}

fn item_of(e: &Expr) -> Is {
    match e {
        Expr::Method(r, name, _, args) => match (name.as_str(), args.as_slice()) {
            ("enumerate", []) => Is::Tuple(vec![Is::Value, item_of(r)]),
            ("rev", []) | ("take" | "skip", [_]) => item_of(r),
            ("zip", [other]) => Is::Tuple(vec![item_of(r), item_of(other)]),
            ("iter_mut" | "values_mut", []) => Is::Ref,
            _ => Is::Value,
        },
        Expr::RefMut(_) => Is::Ref,
        _ => Is::Value,
    }
}

fn is_of(e: &Expr) -> Is {
    match e {
        Expr::Tuple(xs) => Is::Tuple(xs.iter().map(is_of).collect()),
        Expr::Method(r, name, _, _) => match name.as_str() {
            "or_insert" | "or_insert_with" | "or_default" | "get_or_insert" | "get_or_insert_with" => Is::Ref,
            "find" | "nth" | "next" | "last" if iterates(r) => Is::Opt(Box::new(item_of(r))),
            "last_mut" | "first_mut" | "as_mut" | "as_deref_mut" | "get_mut" => Is::Opt(Box::new(Is::Ref)),
            _ => Is::Value,
        },
        Expr::Try(x) => inner(is_of(x)),
        Expr::RefMut(_) => Is::Ref,
        _ => Is::Value,
    }
}

fn holds_a_reference(is: &Is) -> bool {
    match is {
        Is::Value => false,
        Is::Ref => true,
        Is::Opt(x) => holds_a_reference(x),
        Is::Tuple(xs) => xs.iter().any(holds_a_reference),
    }
}

fn inner(is: Is) -> Is {
    match is {
        Is::Opt(x) => *x,
        other => other,
    }
}

/// The functions `misuse` can look up: those of the file, and those of the helper modules.
pub(in crate::interp) struct Known<'w> {
    pub file: &'w File,
    pub helpers: &'w [(String, Result<File, String>)],
}

impl<'w> Known<'w> {
    /// The function of the app a path names, if it names one.
    pub fn function(&self, p: &[String]) -> Option<&'w Func> {
        let in_helper = |stem: &str, name: &str| self.helpers.iter().find(|(s, _)| s == stem)?.1.as_ref().ok()?.funcs.iter().find(|f| f.name == name);
        match p {
            [name] => self.file.funcs.iter().find(|f| f.name == *name).or_else(|| {
                self.file.imports.iter().find_map(|(local, stem, item)| {
                    if local == name {
                        in_helper(stem, item)
                    } else if local == "*" {
                        in_helper(stem, name)
                    } else {
                        None
                    }
                })
            }),
            [m, stem, name] if m == "helpers" || m == "super" => in_helper(stem, name),
            _ => None,
        }
    }

    /// Every method of the app's own types with this name.
    pub fn methods(&self, name: &str) -> impl Iterator<Item = &'w Func> {
        let name = name.to_string();
        let files = std::iter::once(self.file).chain(self.helpers.iter().filter_map(|(_, f)| f.as_ref().ok()));
        files.flat_map(|f| f.methods.iter()).map(|(_, f)| f).filter(move |f| f.name == name)
    }
}

struct Walk<'w> {
    known: &'w Known<'w>,
    /// The names in reach, and whether each is a `&mut`.
    names: Vec<(&'w str, bool)>,
    /// Which of them are closures with their parameters' types written: `let add = |v: &mut Vec<i64>| ..`.
    /// Known by where its name is written, which no other name shares.
    closures: Vec<(*const u8, &'w [Option<Ty>])>,
    /// How many of them a `move` closure being read has around it: it has a copy of each.
    copied: usize,
    found: Option<&'w str>,
}

/// A name in `f` that is a `&mut` and is kept somewhere the interpreter would copy it to.
pub(in crate::interp) fn misuse<'w>(f: &'w Func, known: &'w Known<'w>) -> Option<&'w str> {
    let mut w = Walk { known, names: Vec::new(), closures: Vec::new(), copied: 0, found: None };
    for (p, t) in &f.params {
        w.name(p, &if is_out(t) { Is::Ref } else { Is::Value });
    }
    w.block(&f.body, Use::Read);
    w.found
}

impl<'w> Walk<'w> {
    fn name(&mut self, p: &'w Pat, is: &Is) {
        match (p, is) {
            (Pat::Bind(n, sub), is) => {
                self.names.push((n, holds_a_reference(is)));
                if let Some(p) = sub {
                    self.name(p, is);
                }
            }
            (Pat::Tuple(ps), Is::Tuple(parts)) if ps.len() == parts.len() => ps.iter().zip(parts).for_each(|(p, is)| self.name(p, is)),
            (Pat::TupleStruct(_, ps), Is::Opt(is)) => ps.iter().for_each(|p| self.name(p, is)),
            (Pat::Tuple(ps) | Pat::TupleStruct(_, ps) | Pat::Or(ps) | Pat::Slice(ps), is) => ps.iter().for_each(|p| self.name(p, is)),
            (Pat::Struct(_, fields), is) => fields.iter().for_each(|(_, p)| self.name(p, is)),
            (Pat::Ref(p), is) => self.name(p, is),
            (Pat::Wild | Pat::Rest | Pat::Lit(_) | Pat::Range(..) | Pat::Path(_), _) => {}
        }
    }

    fn block(&mut self, b: &'w Block, last: Use) {
        let start = self.names.len();
        for (i, s) in b.stmts.iter().enumerate() {
            match s {
                Stmt::Let(pat, _, init, els) => {
                    if let Some(e) = init {
                        self.followed(e);
                    }
                    if let Some(b) = els {
                        self.block(b, Use::Read);
                    }
                    let is = init.as_ref().map_or(Is::Value, |e| self.is_of(e));
                    self.name(pat, &is);
                    if let (Pat::Bind(n, None), Some(Expr::Closure(_, tys, ..))) = (pat, init) {
                        self.closures.push((n.as_ptr(), tys));
                    }
                }
                Stmt::Expr(e, semi) => self.expr(e, if !semi && i + 1 == b.stmts.len() { last } else { Use::Read }),
            }
        }
        self.names.truncate(start);
    }

    fn all(&mut self, es: &'w [Expr], how: Use) {
        es.iter().for_each(|e| self.expr(e, how));
    }

    fn call(&mut self, f: Option<&'w Func>, skip: usize, args: &'w [Expr], otherwise: Use) {
        for (i, a) in args.iter().enumerate() {
            let how = match f.and_then(|f| Some((f, &f.params.get(i + skip)?.1))) {
                // A type parameter takes the reference itself.
                Some((f, Ty::Path(n, _))) if f.generics.contains(n) => Use::Kept,
                Some((_, Ty::Other | Ty::Infer)) => Use::Kept,
                Some(_) => Use::Read,
                None => otherwise,
            };
            self.expr(a, how);
        }
    }

    fn expr(&mut self, e: &'w Expr, how: Use) {
        match e {
            Expr::Path(p, _) => {
                if let [name] = p.as_slice()
                    && let Some((at, (n, true))) = self.names.iter().enumerate().rev().find(|(_, (n, _))| n == name)
                    && (how == Use::Kept || at < self.copied)
                {
                    self.found.get_or_insert(n);
                }
            }
            Expr::Lit(_) | Expr::Break | Expr::Continue | Expr::Return(None) => {}
            Expr::Neg(x) | Expr::Not(x) | Expr::Deref(x) | Expr::Ref(x) | Expr::RefMut(x) | Expr::Field(x, _) | Expr::Cast(x, _) => self.expr(x, Use::Read),
            Expr::Return(Some(x)) => self.expr(x, Use::Read),
            Expr::Try(x) => self.expr(x, how),
            Expr::Binary(_, a, b) | Expr::Index(a, b) | Expr::Repeat(a, b, _) => {
                self.expr(a, if matches!(e, Expr::Repeat(..)) { Use::Kept } else { Use::Read });
                self.expr(b, Use::Read);
            }
            Expr::Assign(a, _, b) => {
                // `r = ..` makes the name point elsewhere, `*r = ..` changes what it points to.
                self.expr(a, Use::Kept);
                self.expr(b, Use::Kept);
            }
            Expr::Call(callee, args) => {
                self.expr(callee, Use::Read);
                if let Some(tys) = self.closure(callee) {
                    for (i, a) in args.iter().enumerate() {
                        self.expr(a, if matches!(tys.get(i), Some(Some(t)) if !matches!(t, Ty::Other | Ty::Infer)) { Use::Read } else { Use::Kept });
                    }
                    return;
                }
                let f = match callee.as_ref() {
                    Expr::Path(p, _) if !(p.len() == 1 && self.names.iter().any(|(n, _)| *n == p[0])) => self.known.function(p),
                    _ => None,
                };
                // The runtime's own functions read what they are given.
                let builtin = f.is_none() && matches!(callee.as_ref(), Expr::Path(p, _) if p.len() == 1 && super::super::infer::is_builtin(&p[0]));
                self.call(f, 0, args, if builtin { Use::Read } else { Use::Kept });
            }
            // Each item is changed where it is.
            Expr::Method(recv, name, _, args) if name == "for_each" && iterates(recv) => {
                self.expr(recv, Use::Read);
                for a in args {
                    let Expr::Closure(params, _, _, body, _) = a else {
                        self.expr(a, Use::Kept);
                        continue;
                    };
                    let start = self.names.len();
                    params.iter().for_each(|p| self.name(p, &item_of(recv)));
                    self.expr(body, Use::Read);
                    self.names.truncate(start);
                }
            }
            Expr::Method(recv, name, _, args) => {
                // By value on a `&mut`: `into_iter` goes over references to the items.
                self.expr(recv, if matches!(name.as_str(), "into_iter" | "by_ref") { Use::Kept } else { Use::Read });
                let mut own = self.known.methods(name).peekable();
                if own.peek().is_some() {
                    // Which of them it is depends on the receiver: an argument has to be fine for each.
                    let own: Vec<&'w Func> = own.collect();
                    for f in own {
                        self.call(Some(f), 1, args, Use::Kept);
                    }
                    return;
                }
                let reads = matches!(
                    name.as_str(),
                    "push_str"
                        | "append"
                        | "extend_from_slice"
                        | "contains"
                        | "contains_key"
                        | "starts_with"
                        | "ends_with"
                        | "join"
                        | "get"
                        | "eq"
                        | "ne"
                        | "cmp"
                        | "min"
                        | "max"
                        | "replace"
                        | "insert_str"
                        | "find"
                        | "split"
                );
                // A capability takes values and references it only reads.
                let cap = matches!(recv.as_ref(), Expr::Field(cx, _) if matches!(cx.as_ref(), Expr::Path(p, _) if p.len() == 1 && p[0] == "cx"));
                self.all(args, if reads || cap { Use::Read } else { Use::Kept });
            }
            Expr::Let(pat, x) => {
                self.followed(x);
                let is = self.is_of(x);
                self.name(pat, &is);
            }
            Expr::If(c, then, els) => {
                let start = self.names.len();
                self.expr(c, Use::Read);
                self.block(then, how);
                self.names.truncate(start);
                if let Some(x) = els {
                    self.expr(x, how);
                }
            }
            Expr::Match(x, arms) => {
                self.followed(x);
                let is = self.is_of(x);
                for (pat, guard, body) in arms {
                    let start = self.names.len();
                    self.name(pat, &is);
                    if let Some(g) = guard {
                        self.expr(g, Use::Read);
                    }
                    self.expr(body, how);
                    self.names.truncate(start);
                }
            }
            Expr::Block(b) => self.block(b, how),
            Expr::For(pat, it, body) => {
                self.followed(it);
                let is = self.item_of(it);
                let start = self.names.len();
                self.name(pat, &is);
                self.block(body, Use::Read);
                self.names.truncate(start);
            }
            Expr::Closure(params, tys, _, body, moves) => {
                let start = self.names.len();
                let around = self.copied;
                if *moves {
                    self.copied = start;
                }
                for (p, ty) in params.iter().zip(tys) {
                    self.name(p, &if ty.as_ref().is_some_and(is_out) { Is::Ref } else { Is::Value });
                }
                self.expr(body, Use::Kept);
                self.copied = around;
                self.names.truncate(start);
            }
            Expr::Tuple(es) | Expr::Array(es, _) => self.all(es, Use::Kept),
            Expr::Struct(_, fields, base) => {
                fields.iter().for_each(|(_, x)| self.expr(x, Use::Kept));
                if let Some(b) = base {
                    self.expr(b, Use::Read);
                }
            }
            Expr::Range(lo, hi, _) => [lo, hi].into_iter().flatten().for_each(|x| self.expr(x, Use::Read)),
            Expr::Format(_, pos, named) => {
                self.all(pos, Use::Read);
                named.iter().for_each(|(_, x)| self.expr(x, Use::Read));
            }
            Expr::Matches(x, pat, guard) => {
                let start = self.names.len();
                self.expr(x, Use::Read);
                self.name(pat, &Is::Value);
                if let Some(g) = guard {
                    self.expr(g, Use::Read);
                }
                self.names.truncate(start);
            }
        }
    }
}
