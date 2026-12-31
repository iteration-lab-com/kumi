//! What a body leaves for the compiler to work out.
//!
//! `Default::default()`, `collect()`, `parse()`, `into()` and a number written without a type
//! mean what the rest of the function makes of them, often a line further down. The evaluator
//! runs line by line and cannot look ahead, so before a body or a helper runs, its functions
//! are read once here the way the compiler reads them: every expression gets a type, unknown
//! at first, and every use says something about it. What is known at the end is written into
//! the tree where the source left it out (a turbofish, a number's suffix), and the evaluator
//! finds it there as if the author had written it.
//!
//! Three rules keep this from ever saying something the compiler would not:
//!
//! - Only what holds for every program the compiler accepts is taken as known. A method that
//!   is not in the table below, a trait, a macro: nothing is said, and the type stays open.
//! - A reference and what it refers to are one type here, and so are `str` and `String`, a
//!   slice and a `Vec`: the evaluator holds them as the same value. An array of a fixed length
//!   is kept apart, because its default is not an empty one.
//! - Where two things said about a function contradict each other, all that was found in that
//!   function is dropped, and the evaluator refuses there what it refused before.
use super::ast::*;
use super::value::IntTy;
use crate::codegen::canonical_row_name;
use crate::spec::{ActorRule, App, ErrorPayload, Field, Kind, OutTy, Returns, Spec, Ty as SpecTy, camel};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

/// What a tuple is called here, with its items as arguments; `()` is one without items.
const TUPLE: &str = "(";

/// The methods and functions whose types are known, by what they are called on: a method
/// `name(arguments)->result` of the type at the start of the line, or, after `fn` or `Type::`,
/// a function. A single capital letter is any type, the same one everywhere in the rule; the
/// letters of the type at the start are its own. `S` is the receiver, `_` says nothing,
/// `in<T>` is anything a `for` can go over that yields `T`, and `pat` is what can be looked
/// for in a text.
const RULES: &str = "
any: clone|to_owned|into_owned|borrow|by_ref()->S; to_string()->String; cmp(S)->Ordering; partial_cmp(S)->Option<Ordering>; eq|ne|lt|le|gt|ge(S)->bool; min|max(S)->S; clamp(S,S)->S
Option<T>: as_slice()->Vec<T>; is_some|is_none()->bool; is_some_and|is_none_or(fn(T)->bool)->bool; as_ref|as_deref|as_mut|as_deref_mut|cloned|copied|take()->S; unwrap|unwrap_unchecked()->T; expect(String)->T; unwrap_or(T)->T; unwrap_or_else(fn()->T)->T; map(fn(T)->U)->Option<U>; and_then(fn(T)->Option<U>)->Option<U>; filter(fn(T)->bool)->S; map_or(U,fn(T)->U)->U; map_or_else(fn()->U,fn(T)->U)->U; ok_or(E)->Result<T,E>; ok_or_else(fn()->E)->Result<T,E>; or|xor(S)->S; or_else(fn()->S)->S; and(Option<U>)->Option<U>; zip(Option<U>)->Option<(T,U)>; iter|into_iter|iter_mut()->iter<T>; insert|get_or_insert(T)->T; get_or_insert_with(fn()->T)->T; replace(T)->S; inspect(fn(T)->_)->S
Result<T,E>: is_ok|is_err()->bool; ok()->Option<T>; err()->Option<E>; as_ref|as_deref|as_mut|cloned|copied()->S; unwrap()->T; expect(String)->T; unwrap_or(T)->T; unwrap_or_else(fn(E)->T)->T; map(fn(T)->U)->Result<U,E>; map_err(fn(E)->F)->Result<T,F>; and_then(fn(T)->Result<U,E>)->Result<U,E>; or_else(fn(E)->Result<T,F>)->Result<T,F>; is_ok_and(fn(T)->bool)->bool; is_err_and(fn(E)->bool)->bool; map_or(U,fn(T)->U)->U; map_or_else(fn(E)->U,fn(T)->U)->U; and(Result<U,E>)->Result<U,E>; or(Result<T,F>)->Result<T,F>; iter|into_iter()->iter<T>; inspect(fn(T)->_)->S; inspect_err(fn(E)->_)->S
String: len|capacity()->usize; is_empty|is_ascii()->bool; contains|starts_with|ends_with(pat)->bool; find|rfind(pat)->Option<usize>; trim|trim_start|trim_end|to_lowercase|to_uppercase|to_ascii_lowercase|to_ascii_uppercase|as_str|into_string|into_boxed_str()->String; trim_matches|trim_start_matches|trim_end_matches(pat)->String; strip_prefix|strip_suffix(pat)->Option<String>; replace(pat,String)->String; replacen(pat,String,usize)->String; repeat(usize)->String; chars()->iter<char>; bytes()->iter<u8>; char_indices()->iter<(usize,char)>; encode_utf16()->iter<u16>; lines|split_whitespace|split_ascii_whitespace()->iter<String>; split|rsplit|split_terminator|split_inclusive|matches(pat)->iter<String>; splitn|rsplitn(usize,pat)->iter<String>; split_once|rsplit_once(pat)->Option<(String,String)>; match_indices|rmatch_indices(pat)->iter<(usize,String)>; split_at(usize)->(String,String); split_at_checked(usize)->Option<(String,String)>; as_bytes|into_bytes()->Vec<u8>; get(Range<usize>)->Option<String>; is_char_boundary(usize)->bool; eq_ignore_ascii_case(String)->bool; push(char)->(); push_str(String)->(); pop()->Option<char>; truncate(usize)->(); clear()->(); insert(usize,char)->(); insert_str(usize,String)->(); remove(usize)->char; extend(_)->()
int: to_be_bytes()->Array<u8>; abs|signum|isqrt|wrapping_abs|wrapping_neg|saturating_abs|saturating_neg|swap_bytes|reverse_bits|to_ascii_lowercase|to_ascii_uppercase()->S; rem_euclid|div_euclid|saturating_add|saturating_sub|saturating_mul|saturating_div|wrapping_add|wrapping_sub|wrapping_mul|wrapping_div|wrapping_rem|div_ceil|next_multiple_of(S)->S; pow|saturating_pow|wrapping_pow|rotate_left|rotate_right|wrapping_shl|wrapping_shr(u32)->S; checked_add|checked_sub|checked_mul|checked_div|checked_rem|checked_div_euclid|checked_rem_euclid|checked_next_multiple_of(S)->Option<S>; checked_pow|checked_shl|checked_shr(u32)->Option<S>; checked_abs|checked_neg()->Option<S>; is_positive|is_negative|is_power_of_two()->bool; is_multiple_of|eq_ignore_ascii_case(S)->bool; count_ones|count_zeros|leading_zeros|trailing_zeros|leading_ones|trailing_ones|ilog2|ilog10()->u32; overflowing_add|overflowing_sub|overflowing_mul(S)->(S,bool); is_ascii|is_ascii_digit|is_ascii_alphabetic|is_ascii_alphanumeric|is_ascii_lowercase|is_ascii_uppercase|is_ascii_whitespace|is_ascii_punctuation|is_ascii_hexdigit|is_ascii_control|is_ascii_graphic()->bool
f64: abs|floor|ceil|round|trunc|fract|sqrt|cbrt|signum|sin|cos|tan|asin|acos|atan|sinh|cosh|tanh|exp|exp2|ln|log2|log10|recip|to_degrees|to_radians()->S; powf|atan2|hypot|log|copysign|rem_euclid|div_euclid(S)->S; mul_add(S,S)->S; powi(i32)->S; is_finite|is_nan|is_infinite|is_sign_negative|is_sign_positive()->bool; total_cmp(S)->Ordering; to_bits()->u64
char: to_ascii_lowercase|to_ascii_uppercase()->char; to_lowercase|to_uppercase()->iter<char>; is_whitespace|is_control|is_alphabetic|is_alphanumeric|is_numeric|is_uppercase|is_lowercase|is_ascii|is_ascii_digit|is_ascii_alphabetic|is_ascii_alphanumeric|is_ascii_uppercase|is_ascii_lowercase|is_ascii_punctuation|is_ascii_whitespace|is_ascii_hexdigit|is_ascii_control|is_ascii_graphic()->bool; is_digit(u32)->bool; to_digit(u32)->Option<u32>; len_utf8|len_utf16()->usize; eq_ignore_ascii_case(char)->bool
bool: then(fn()->T)->Option<T>; then_some(T)->Option<T>
Vec<T>: eq_ignore_ascii_case(Vec<u8>)->bool; len|capacity()->usize; is_empty|is_sorted()->bool; iter|into_iter|iter_mut()->iter<T>; first|last|first_mut|last_mut|pop()->Option<T>; push(T)->(); insert(usize,T)->(); remove|swap_remove(usize)->T; truncate|reserve|rotate_left|rotate_right(usize)->(); extend(in<T>)->(); extend_from_slice|append(Vec<T>)->(); contains(T)->bool; starts_with|ends_with(Vec<T>)->bool; windows|chunks|chunks_exact|rchunks|rchunks_exact(usize)->iter<Vec<T>>; split_first|split_last()->Option<(T,Vec<T>)>; sort|sort_unstable|reverse|clear|dedup|shrink_to_fit()->(); sort_by|sort_unstable_by(fn(T,T)->Ordering)->(); sort_by_key|sort_unstable_by_key|sort_by_cached_key|dedup_by_key(fn(T)->_)->(); dedup_by(fn(T,T)->bool)->(); retain|retain_mut(fn(T)->bool)->(); resize(usize,T)->(); swap(usize,usize)->(); split_at(usize)->(Vec<T>,Vec<T>); split_at_checked(usize)->Option<(Vec<T>,Vec<T>)>; split_off(usize)->Vec<T>; repeat(usize)->Vec<T>; binary_search(T)->Result<usize,usize>; binary_search_by(fn(T)->Ordering)->Result<usize,usize>; as_slice|as_mut_slice|to_vec|into_vec|into_boxed_slice()->Vec<T>; drain(Range<usize>)->iter<T>; fill(T)->(); split(fn(T)->bool)->iter<Vec<T>>
Map<K,V>: len()->usize; is_empty()->bool; get|get_mut|remove(K)->Option<V>; contains_key(K)->bool; insert(K,V)->Option<V>; iter|into_iter|iter_mut()->iter<(K,V)>; keys|into_keys()->iter<K>; values|into_values|values_mut()->iter<V>; entry(K)->Entry<K,V>; first_key_value|last_key_value|pop_first|pop_last()->Option<(K,V)>; get_key_value|remove_entry(K)->Option<(K,V)>; extend(in<(K,V)>)->(); retain(fn(K,V)->bool)->(); append(S)->(); clear()->()
Entry<K,V>: or_insert(V)->V; or_insert_with(fn()->V)->V; and_modify(fn(V)->_)->S; key()->K
Set<T>: len()->usize; is_empty()->bool; contains|insert|remove(T)->bool; iter|into_iter()->iter<T>; first|last|pop_first|pop_last()->Option<T>; get|take(T)->Option<T>; union|intersection|difference|symmetric_difference(S)->iter<T>; is_subset|is_superset|is_disjoint(S)->bool; extend(in<T>)->(); retain(fn(T)->bool)->(); append(S)->(); clear()->()
iter<T>: map(fn(T)->U)->iter<U>; filter|take_while|skip_while(fn(T)->bool)->iter<T>; filter_map|map_while(fn(T)->Option<U>)->iter<U>; flat_map(fn(T)->in<U>)->iter<U>; enumerate()->iter<(usize,T)>; zip(in<U>)->iter<(T,U)>; chain(in<T>)->iter<T>; take|skip|step_by(usize)->iter<T>; inspect(fn(T)->_)->iter<T>; rev|cloned|copied|by_ref|fuse|cycle|peekable|iter|into_iter()->iter<T>; count|len()->usize; next|next_back|last|peek|min|max()->Option<T>; nth(usize)->Option<T>; min_by_key|max_by_key(fn(T)->_)->Option<T>; min_by|max_by(fn(T,T)->Ordering)->Option<T>; any|all(fn(T)->bool)->bool; find|rfind(fn(T)->bool)->Option<T>; find_map(fn(T)->Option<U>)->Option<U>; position|rposition(fn(T)->bool)->Option<usize>; fold(A,fn(A,T)->A)->A; reduce(fn(T,T)->T)->Option<T>; for_each(fn(T)->_)->(); eq|ne|lt|le|gt|ge(in<T>)->bool; cmp(in<T>)->Ordering
Range<T>: contains(T)->bool; is_empty()->bool
Ordering: reverse()->Ordering; then(Ordering)->Ordering; then_with(fn()->Ordering)->Ordering; is_eq|is_ne|is_lt|is_le|is_gt|is_ge()->bool
Json: get|path(String)->Option<Json>; text(String)->Option<String>; int(String)->Option<i64>; float(String)->Option<f64>; flag(String)->Option<bool>; items|into_items()->Vec<Json>; path_items(String)->Vec<Json>; walk(fn(String,Json)->_)->(); as_str()->Option<String>; as_int()->Option<i64>; as_float|as_f64()->Option<f64>; to_text|to_pretty_text()->String
Date: year|month|day|weekday|start_ms()->i64; plus_days(i64)->Date; days_since(Date)->i64; start()->DateTime
DateTime: ms|year|month|day|weekday|hour|minute|second()->i64; date()->Date; in_offset(i64)->LocalDateTime; in_tz(String)->Option<LocalDateTime>; plus_ms(i64)->DateTime; ms_since(DateTime)->i64; to_iso_ms()->String
LocalDateTime: utc()->DateTime; offset_mins|year|month|day|weekday|hour|minute|second()->i64; date()->Date; format_date|format_hm|format_ymd_hm()->String
Url: origin|as_string()->String; resolve(String)->Option<Url>; query_param(String)->Option<String>
HttpAnswer: ok()->bool; json()->Result<Json,String>; header|text(String)->Option<String>; int(String)->Option<i64>; flag|bool(String)->Option<bool>; items(String)->Vec<Json>
cx.mail: live()->bool; send_mail(Mail)->()
Mail: html|from|reply_to|list_unsubscribe|idempotency_key(String)->Mail; tag(String,String)->Mail; contains(String)->bool
Mail::: new(String,String,String)->Mail
FileAnswer: header(String,String)->FileAnswer; name|content_type()->Option<String>; made()->Option<Vec<u8>>; kept_id()->Option<i64>
FileAnswer::: text|inline_text(String,String,String)->FileAnswer; bytes(String,String,Vec<u8>)->FileAnswer; csv(String,Csv)->FileAnswer; kept(i64)->FileAnswer
Csv: row(Vec<String>)->Csv; rows()->usize; text|into_text()->String
Csv::: new|default()->Csv
cx.http: header(String,String)->cx.http; bearer|authorization|key(String)->cx.http; retries(i64)->cx.http; get|delete(String)->HttpAnswer; post_json|put_json|patch_json|delete_json(String,String)->HttpAnswer; post_text|put_text(String,String,String)->HttpAnswer; post_form(String,Vec<(String,String)>)->HttpAnswer
cx.secrets: equals(String,String)->bool; is_set(String)->bool; hmac_sha256_hex|hmac_sha256_base64|hmac_sha256_base64_key(String,String)->Option<String>; sign_rs256_jwt(String,String)->Result<String,String>
cx.env: get(String)->Option<String>
cx.flags: on(String)->bool; on_for_user|on_for_team(String,i64)->bool
cx.cookies: get(String)->Option<String>; set(String,String,i64)->(); clear(String)->()
cx.password: hash(String)->String; verify(String,String)->bool; verify_absent|outdated(String)->bool
cx.crypto: seal(String)->String; open(String)->Option<String>; is_sealed(String)->bool
cx.payload: text(String)->Option<String>; int(String)->Option<i64>; flag|bool(String)->Option<bool>; json(String)->Option<Json>; raw|sha256()->String
cx.rng: range(i64,i64)->i64; token()->String; next()->u64
cx.job: attempt|max_attempts|elapsed_ms()->i64; is_last_attempt()->bool
cx.session: sign_in(i64,String)->(); end_all(i64)->()
cx.files: keep_text(String,String,String)->Result<i64,DbError>; keep_bytes(String,String,Vec<u8>)->Result<i64,DbError>; presign_upload(String,i64,i64)->Result<PresignedUpload,DbError>; confirm_upload(String,String,String,i64)->Result<i64,DbError>; forget(i64)->(); url|public_url(i64)->String
fn: money|date|datetime|file_url|public_file_url(i64)->String; sha256_hex|sha256_base64url|totp_secret|json_text|url_encode(String)->String; hmac_sha256_hex(String,String)->String; totp(String,i64)->String; tz_offset_mins(String,i64)->Option<i64>; url_decode(String)->Option<String>; base64_encode(Vec<u8>)->String; base64_decode(String)->Option<Vec<u8>>; pg_vector(Vec<f64>)->String; jwt_claims_unverified(String)->cx.payload; verify_jwt|verify_rs256_jwt(String,String,String,Option<String>,i64)->Result<VerifiedJwt,String>; verify_jwt_with_leeway|verify_rs256_jwt_with_leeway(String,String,String,Option<String>,i64,i64)->Result<VerifiedJwt,String>
Option::: Some(T)->Option<T>
Result::: Ok(T)->Result<T,_>; Err(E)->Result<_,E>
Json::: from(_)->Json; parse(String)->Result<Json,String>; null()->Json; bool|Bool(bool)->Json; int_val|Int(i64)->Json; float_val|Float(f64)->Json; str|Str(String)->Json; array|Arr(Vec<Json>)->Json; object|Obj(Vec<(String,Json)>)->Json
Date::: new(i64,i64,i64)->Option<Date>; parse(String)->Option<Date>; from_ms(i64)->Date
DateTime::: parse(String)->Option<DateTime>; from_ms(i64)->DateTime; from_local(i64,i64,i64,i64,i64,i64,i64)->Option<DateTime>; from_tz_local(i64,i64,i64,i64,i64,i64,String)->Option<DateTime>
Url::: parse(String)->Option<Url>
String::: new()->String; with_capacity(usize)->String; from(_)->String; from_utf8(Vec<u8>)->Result<String,_>; from_utf8_lossy(Vec<u8>)->String
Vec::: new()->Vec<T>; with_capacity(usize)->Vec<T>
BTreeMap::: new()->BTreeMap<K,V>
HashMap::: new()->HashMap<K,V>; with_capacity(usize)->HashMap<K,V>
BTreeSet::: new()->BTreeSet<T>
HashSet::: new()->HashSet<T>; with_capacity(usize)->HashSet<T>
";

/// A type in a rule.
#[derive(Debug, PartialEq)]
enum R {
    Any,
    Letter(u8),
    /// `in<T>`
    Yields(Box<R>),
    /// `pat`
    Pattern,
    Fn(Vec<R>, Box<R>),
    Con(&'static str, Vec<R>),
}

struct Rule {
    args: Vec<R>,
    ret: R,
}

/// The rules by what they are called on, their name and how many arguments they take.
type Rules = HashMap<(&'static str, &'static str, usize), Arc<Rule>>;

/// Types up to `close`, with commas between them, and what follows it.
fn rule_tys(mut s: &'static str, close: char) -> (Vec<R>, &'static str) {
    let mut v = Vec::new();
    loop {
        s = s.trim_start_matches([' ', ',']);
        if let Some(rest) = s.strip_prefix(close) {
            return (v, rest);
        }
        let (r, rest) = rule_ty(s);
        v.push(r);
        s = rest;
    }
}

/// `arguments)->result`, after the opening parenthesis.
fn rule_fn(s: &'static str) -> (Vec<R>, R, &'static str) {
    let (args, rest) = rule_tys(s, ')');
    let (ret, rest) = rule_ty(rest.strip_prefix("->").unwrap_or(rest));
    (args, ret, rest)
}

fn rule_ty(s: &'static str) -> (R, &'static str) {
    if let Some(rest) = s.strip_prefix("fn(") {
        let (args, ret, rest) = rule_fn(rest);
        return (R::Fn(args, Box::new(ret)), rest);
    }
    if let Some(rest) = s.strip_prefix('(') {
        let (items, rest) = rule_tys(rest, ')');
        return (R::Con(TUPLE, items), rest);
    }
    let end = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).unwrap_or(s.len());
    let (name, rest) = s.split_at(end);
    // A rule that is written wrong; a unit test reads them all.
    assert!(!name.is_empty(), "a type rule that cannot be read at `{s}`");
    let (args, rest) = match rest.strip_prefix('<') {
        Some(rest) => rule_tys(rest, '>'),
        None => (Vec::new(), rest),
    };
    let r = match name {
        "_" => R::Any,
        "pat" => R::Pattern,
        "in" => R::Yields(Box::new(args.into_iter().next().unwrap_or(R::Any))),
        n if n.len() == 1 && n.as_bytes()[0].is_ascii_uppercase() => R::Letter(n.as_bytes()[0]),
        n => R::Con(n, args),
    };
    (r, rest)
}

fn rules() -> &'static Rules {
    static ALL: OnceLock<Rules> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = Rules::new();
        for line in RULES.lines() {
            let Some((head, rest)) = line.split_once(": ") else { continue };
            let head = head.split('<').next().unwrap_or(head);
            for rule in rest.split("; ") {
                let Some((names, sig)) = rule.split_once('(') else { continue };
                let (args, ret, _) = rule_fn(sig);
                let rule = Arc::new(Rule { args, ret });
                for n in names.split('|') {
                    all.insert((head, n, rule.args.len()), rule.clone());
                }
            }
        }
        all
    })
}

type Id = usize;

/// What is known of one type.
#[derive(Debug, Clone)]
enum T {
    Open,
    /// A number written without a type: some integer type.
    Int,
    /// The same with a decimal point.
    Float,
    /// The same type as another one.
    Is(Id),
    Con(Rc<str>, Vec<Id>),
}

/// The names of the code `kumi` generates around a body: its structs, its queries, `cx`.
#[derive(Default)]
pub struct Names {
    structs: BTreeMap<String, Vec<(String, Ty)>>,
    /// Row types that are another name for an earlier one with the same columns.
    same: BTreeMap<String, String>,
    /// A method of a capability: `(cx.db, list)`, its arguments and its result.
    calls: BTreeMap<(&'static str, String), (Vec<Ty>, Ty)>,
    cx: BTreeMap<&'static str, Ty>,
    /// The variants of `Error` that hold a text.
    said: Vec<String>,
    /// Whether this is the script's side: `Error`, `cx` and the generated types are in reach.
    script: bool,
}

fn path(name: &str) -> Ty {
    Ty::Path(name.to_string(), Vec::new())
}

fn of(name: &str, args: Vec<Ty>) -> Ty {
    Ty::Path(name.to_string(), args)
}

fn scalar(ty: SpecTy, optional: bool) -> Ty {
    let t = match ty {
        SpecTy::Int => path("i64"),
        SpecTy::Float => path("f64"),
        SpecTy::Text | SpecTy::Uuid | SpecTy::Json => path("String"),
        SpecTy::Bool => path("bool"),
        SpecTy::Date => path("Date"),
        SpecTy::DateTime => path("DateTime"),
        SpecTy::File => path("UploadedFile"),
        SpecTy::Nested => Ty::Infer,
    };
    if optional { of("Option", vec![t]) } else { t }
}

/// The type of a field of the input or of a declared type, as `Field::rust` writes it.
fn field_ty(f: &Field) -> Ty {
    let item = match (&f.obj, f.ty) {
        (Some(o), SpecTy::Nested) => path(o),
        (_, ty) => scalar(ty, false),
    };
    match (f.list, f.nullable, f.optional) {
        (true, _, true) => of("Option", vec![of("Vec", vec![item])]),
        (true, ..) => of("Vec", vec![item]),
        (_, true, _) => of("Option", vec![of("Option", vec![item])]),
        (_, _, true) => of("Option", vec![item]),
        _ => item,
    }
}

impl Names {
    /// What a helper module sees: the types all scripts share.
    pub fn shared(app: &App) -> Names {
        let structs = app.shared_types.iter().map(|t| (t.name.clone(), t.fields.iter().map(|f| (f.name.clone(), field_ty(f))).collect())).collect();
        Names { structs, ..Names::default() }
    }

    pub fn of(app: &App, s: &Spec) -> Names {
        let mut n = Names { script: true, ..Names::shared(app) };
        for t in &s.types {
            n.structs.insert(t.name.clone(), t.fields.iter().map(|f| (f.name.clone(), field_ty(f))).collect());
        }
        n.structs.insert("Input".into(), s.input.iter().map(|f| (f.name.clone(), field_ty(f))).collect());
        let row = |q: &str| path(&canonical_row_name(s, q));
        let out = |ty: &OutTy| match ty {
            OutTy::Scalar(ty, opt) => scalar(*ty, *opt),
            OutTy::Row(q) => row(q),
            OutTy::OptRow(q) => of("Option", vec![row(q)]),
            OutTy::Rows(q) => of("Vec", vec![row(q)]),
            OutTy::List(item) => of("Vec", vec![scalar(*item, false)]),
            OutTy::Obj(o, false) => path(o),
            OutTy::Obj(o, true) => of("Option", vec![path(o)]),
            OutTy::Objs(o) => of("Vec", vec![path(o)]),
        };
        if s.file_out.is_some() {
            n.structs.insert("Output".into(), vec![("file".into(), path("FileAnswer"))]);
        } else {
            n.structs.insert("Output".into(), s.output.iter().map(|f| (f.name.clone(), out(&f.ty))).collect());
        }
        n.structs.insert(
            "Actor".into(),
            vec![
                ("id".into(), path("i64")),
                ("role".into(), path("String")),
                ("sub".into(), path("String")),
                ("key_id".into(), of("Option", vec![path("String")])),
                ("by_key".into(), path("bool")),
            ],
        );
        n.structs.insert("ApiKey".into(), vec![("id".into(), path("i64")), ("scope".into(), path("String"))]);
        let texts = ["user_agent", "referer", "origin", "ip_hash", "client_ip", "accept_language"].map(|f| (f.to_string(), path("String")));
        n.structs.insert("RequestMeta".into(), texts.into_iter().chain(["dnt", "sec_gpc"].map(|f| (f.to_string(), path("bool")))).collect());
        for q in &s.queries {
            if !q.cols.is_empty() {
                let (name, canonical) = (q.rust_row(), canonical_row_name(s, &q.name));
                if name != canonical {
                    n.same.insert(name, canonical);
                } else {
                    n.structs.insert(name, q.cols.iter().map(|c| (c.name.clone(), scalar(c.ty, c.nullable))).collect());
                }
            }
            let args = q.args.iter().map(|(a, ty, opt)| if q.lists.contains(a) { of("Vec", vec![scalar(*ty, false)]) } else { scalar(*ty, *opt) }).collect();
            let ret = match q.returns {
                Returns::Exec | Returns::Id => path("i64"),
                Returns::Many => of("Vec", vec![row(&q.name)]),
                Returns::OneOpt => of("Option", vec![row(&q.name)]),
                Returns::One => row(&q.name),
                Returns::Scalar(ty, opt) => scalar(ty, opt),
            };
            n.calls.insert(("cx.db", q.name.clone()), (args, of("Result", vec![ret, path("DbError")])));
        }
        for id in &s.jobs {
            let Some(job) = app.specs.iter().find(|x| &x.id == id) else { continue };
            let base = id.replace('/', "_");
            let input = || job.input.iter().map(field_ty);
            let times = |keyed: bool| std::iter::once(path("i64")).chain(keyed.then(|| path("String"))).chain(input()).collect::<Vec<Ty>>();
            for (suffix, keyed) in [("", false), ("_at", false), ("_once", true), ("_once_at", true)] {
                n.calls.insert(("cx.jobs", format!("{base}{suffix}")), (times(keyed), Ty::Infer));
            }
        }
        for (name, ty) in [
            ("db", path("cx.db")),
            ("now", path("i64")),
            ("rng", path("cx.rng")),
            ("mail", path("cx.mail")),
            ("jobs", path("cx.jobs")),
            ("session", path("cx.session")),
            ("password", path("cx.password")),
            ("crypto", path("cx.crypto")),
            ("meta", path("RequestMeta")),
            ("secrets", path("cx.secrets")),
            ("env", path("cx.env")),
            ("flags", path("cx.flags")),
            ("cookies", path("cx.cookies")),
            ("payload", path("cx.payload")),
            ("http", path("cx.http")),
            ("job", path("cx.job")),
            ("auth_refused", path("bool")),
            ("auth_refused_kind", of("Option", vec![path("String")])),
        ] {
            n.cx.insert(name, ty);
        }
        n.said = vec!["Invalid".into(), "Redirect".into()];
        n.said
            .extend(s.errors.iter().filter(|(e, _)| matches!(s.error_payloads.get(e), Some(ErrorPayload::Detail | ErrorPayload::Json))).map(|(e, _)| camel(e)));
        if s.kind != Kind::Job {
            n.cx.insert("api_key", of("Option", vec![path("ApiKey")]));
            n.cx.insert("actor", if s.actor == ActorRule::Public { of("Option", vec![path("Actor")]) } else { path("Actor") });
        }
        n
    }
}

/// Whether `name` is a function every body can call: one of the runtime's.
pub fn is_builtin(name: &str) -> bool {
    rules().keys().any(|(head, n, _)| *head == "fn" && *n == name)
}

/// Whether `name` means something in a body or a helper without being declared there. An item
/// of that name inside one function would, kept with the file's own, take its place everywhere.
pub fn means_something(name: &str) -> bool {
    is_builtin(name)
        || rules().keys().any(|(head, _, _)| head.strip_suffix("::").unwrap_or(head) == name)
        || IntTy::parse(name).is_some()
        || matches!(
            name,
            "drop"
                | "Input"
                | "Output"
                | "Error"
                | "Cx"
                | "Actor"
                | "ApiKey"
                | "BTreeMap"
                | "BTreeSet"
                | "HashMap"
                | "HashSet"
                | "VecDeque"
                | "VerifiedJwt"
                | "DbError"
                | "UploadedFile"
                | "Reverse"
                | "Some"
                | "None"
                | "Ok"
                | "Err"
                | "PI"
                | "TAU"
                | "FRAC_PI_2"
                | "FRAC_PI_4"
                | "E"
                | "SQRT_2"
                | "LN_2"
                | "LN_10"
        )
}

/// Where a name is written: the body (`stem` is `None`) or a helper module.
#[derive(Clone, Copy)]
struct At<'w> {
    file: &'w File,
    stem: Option<&'w str>,
}

pub type Helpers = [(String, Result<File, String>)];

/// Something a type has to answer once it is known.
enum Ask<'w> {
    Method {
        recv: Id,
        name: &'w str,
        args: Vec<Id>,
        ret: Id,
        named: Id,
    },
    Call {
        of: Id,
        args: Vec<Id>,
        is: Id,
    },
    Field {
        of: Id,
        name: &'w str,
        is: Id,
    },
    Index {
        of: Id,
        by: Id,
        is: Id,
    },
    /// `is` is what a `for` over `over` yields.
    Item {
        over: Id,
        is: Id,
    },
    Try {
        of: Id,
        is: Id,
    },
    Collect {
        item: Id,
        into: Id,
    },
    Sum {
        item: Id,
        into: Id,
    },
    /// A tuple pattern with `..`: the types before it and after it.
    Ends {
        of: Id,
        first: Vec<Id>,
        last: Vec<Id>,
    },
}

/// A place in the tree where a type is left out, and the type it has.
type Gap<'w> = (&'w Expr, Id);

struct Infer<'w> {
    names: &'w Names,
    helpers: &'w Helpers,
    at: At<'w>,
    types: Vec<T>,
    vars: Vec<(&'w str, Id)>,
    asks: Vec<Ask<'w>>,
    gaps: Vec<Gap<'w>>,
    /// What the function, and each closure being read, returns.
    rets: Vec<Id>,
    this: Option<Id>,
    generics: Vec<(&'w str, Id)>,
    clash: bool,
    depth: usize,
}

/// Where `e` stands in memory: the tree is not moved between reading it and writing into it.
fn spot(e: &Expr) -> usize {
    std::ptr::from_ref(e).addr()
}

impl<'w> Infer<'w> {
    fn new(names: &'w Names, helpers: &'w Helpers, at: At<'w>) -> Infer<'w> {
        Infer {
            names,
            helpers,
            at,
            types: Vec::new(),
            vars: Vec::new(),
            asks: Vec::new(),
            gaps: Vec::new(),
            rets: Vec::new(),
            this: None,
            generics: Vec::new(),
            clash: false,
            depth: 0,
        }
    }

    fn push(&mut self, t: T) -> Id {
        self.types.push(t);
        self.types.len() - 1
    }

    fn open(&mut self) -> Id {
        self.push(T::Open)
    }

    fn con(&mut self, name: &str, args: Vec<Id>) -> Id {
        self.push(T::Con(Rc::from(name), args))
    }

    fn plain(&mut self, name: &str) -> Id {
        self.con(name, Vec::new())
    }

    fn root(&self, mut id: Id) -> Id {
        while let T::Is(next) = self.types[id] {
            id = next;
        }
        id
    }

    /// `a` and `b` are the same type.
    fn same(&mut self, a: Id, b: Id) {
        let (a, b) = (self.root(a), self.root(b));
        if a == b || self.clash {
            return;
        }
        // A type that holds itself would never end; no program the compiler accepts has one.
        if self.depth > 60 {
            self.clash = true;
            return;
        }
        let number = |n: &str| IntTy::parse(n).is_some();
        match (&self.types[a], &self.types[b]) {
            (T::Open, _) => self.types[a] = T::Is(b),
            (_, T::Open) => self.types[b] = T::Is(a),
            (T::Int, T::Int) | (T::Float, T::Float) => self.types[a] = T::Is(b),
            (T::Int, T::Con(n, _)) if number(n) => self.types[a] = T::Is(b),
            (T::Con(n, _), T::Int) if number(n) => self.types[b] = T::Is(a),
            (T::Float, T::Con(n, _)) if matches!(n.as_ref(), "f64" | "f32") => self.types[a] = T::Is(b),
            (T::Con(n, _), T::Float) if matches!(n.as_ref(), "f64" | "f32") => self.types[b] = T::Is(a),
            (T::Con(n, x), T::Con(m, y)) => {
                // An array where a slice is wanted: the items are the same, the two are not.
                let array = matches!((n.as_ref(), m.as_ref()), ("Array", "Vec") | ("Vec", "Array"));
                if (n != m && !array) || x.len() != y.len() {
                    self.clash = true;
                    return;
                }
                let pairs: Vec<(Id, Id)> = x.iter().copied().zip(y.iter().copied()).collect();
                if !array {
                    self.types[a] = T::Is(b);
                }
                self.depth += 1;
                for (x, y) in pairs {
                    self.same(x, y);
                }
                self.depth -= 1;
            }
            _ => self.clash = true,
        }
    }

    fn known(&self, id: Id) -> Option<(Rc<str>, Vec<Id>)> {
        match &self.types[self.root(id)] {
            T::Con(n, a) => Some((n.clone(), a.clone())),
            _ => None,
        }
    }

    fn is(&mut self, id: Id, name: &str) {
        let c = self.plain(name);
        self.same(id, c);
    }

    /// The type `ty`, written at `at`.
    fn read(&mut self, ty: &Ty, at: At<'w>) -> Id {
        self.depth += 1;
        let id = if self.depth > 60 { self.open() } else { self.read_inner(ty, at) };
        self.depth -= 1;
        id
    }

    fn read_inner(&mut self, ty: &Ty, at: At<'w>) -> Id {
        match ty {
            Ty::Ref(t) | Ty::RefMut(t) => self.read(t, at),
            Ty::Tuple(ts) => {
                let args = ts.iter().map(|t| self.read(t, at)).collect();
                self.con(TUPLE, args)
            }
            Ty::Slice(t) => {
                let item = self.read(t, at);
                self.con("Vec", vec![item])
            }
            Ty::Array(t) => {
                let item = self.read(t, at);
                self.con("Array", vec![item])
            }
            Ty::Infer | Ty::Other => self.open(),
            Ty::Path(name, args) => {
                if let Some((_, id)) = self.generics.iter().rev().find(|(n, _)| n == name) {
                    return *id;
                }
                let takes = match name.as_str() {
                    "Vec" | "Option" | "BTreeSet" | "HashSet" | "VecDeque" => 1,
                    "Result" | "BTreeMap" | "HashMap" => 2,
                    "Box" | "Rc" | "Arc" | "Cow" => {
                        return match args.first() {
                            Some(t) => self.read(t, at),
                            None => self.open(),
                        };
                    }
                    "String" | "str" => return self.plain("String"),
                    "Self" => return self.this.unwrap_or_else(|| self.open()),
                    "bool" | "char" | "f64" | "f32" => return self.plain(name),
                    n if IntTy::parse(n).is_some() => return self.plain(n),
                    _ => return self.named(name, at),
                };
                let mut ids: Vec<Id> = args.iter().map(|t| self.read(t, at)).collect();
                while ids.len() < takes {
                    let id = self.open();
                    ids.push(id);
                }
                self.con(name, ids)
            }
        }
    }

    /// A type of the app's own or of the runtime's by its name. The parser keeps only the last
    /// part of a path, so a name that more than one module declares stays open.
    fn named(&mut self, name: &str, at: At<'w>) -> Id {
        let declares =
            |f: &File| f.structs.iter().any(|(n, _)| n == name) || f.enums.iter().any(|(n, _)| n == name) || f.type_aliases.iter().any(|(n, _)| n == name);
        if let Some((_, stem, item)) = at.file.imports.iter().find(|(local, _, item)| local == name && item != name) {
            let (stem, item) = (stem.as_str(), item.as_str());
            return match self.helpers.iter().find(|(s, _)| s == stem) {
                Some((s, Ok(f))) => self.named(item, At { file: f, stem: Some(s) }),
                _ => self.open(),
            };
        }
        let mut found: Vec<Option<At<'w>>> = self
            .helpers
            .iter()
            .filter_map(|(s, f)| Some((s.as_str(), f.as_ref().ok()?)))
            .filter(|(_, f)| declares(f))
            .map(|(s, f)| Some(At { file: f, stem: Some(s) }))
            .collect();
        if at.stem.is_none() && declares(at.file) {
            found.push(Some(at));
        }
        let of_host = self.names.structs.contains_key(name) || self.names.same.contains_key(name);
        if of_host {
            found.push(None);
        }
        match found.as_slice() {
            [Some(place)] => {
                let place = *place;
                if let Some((_, ty)) = place.file.type_aliases.iter().find(|(n, _)| n == name) {
                    return self.read(ty, place);
                }
                match place.stem {
                    Some(stem) => self.plain(&format!("helpers::{stem}::{name}")),
                    None => self.plain(name),
                }
            }
            [None] => {
                let names = self.names;
                self.plain(names.same.get(name).map_or(name, String::as_str))
            }
            [] => match name {
                "Json" | "Date" | "DateTime" | "LocalDateTime" | "Url" | "HttpAnswer" | "DbError" | "Ordering" | "VerifiedJwt" | "Mail" | "FileAnswer"
                | "Csv" => self.plain(name),
                "Cx" if self.names.script => self.plain("cx"),
                // A capability: no name a body can write, only `Names` says it.
                n if n.starts_with("cx.") => self.plain(n),
                "Error" if self.names.script => self.plain("Error"),
                _ => self.open(),
            },
            _ => self.open(),
        }
    }

    /// The file and the plain name of a type of the app's own.
    fn owner(&self, name: &str) -> Option<(At<'w>, String)> {
        match name.strip_prefix("helpers::").and_then(|r| r.split_once("::")) {
            Some((stem, item)) => {
                let (s, f) = self.helpers.iter().find(|(s, _)| s == stem)?;
                Some((At { file: f.as_ref().ok()?, stem: Some(s) }, item.to_string()))
            }
            None if self.at.stem.is_none() => Some((self.at, name.to_string())),
            None => None,
        }
    }

    /// The fields of a struct, each with its type: by name, or by number for a tuple struct.
    fn fields(&mut self, name: &str) -> Option<Vec<(String, Id)>> {
        let names = self.names;
        if let Some(fields) = names.structs.get(name) {
            return Some(fields.iter().map(|(n, t)| (n.clone(), self.read(t, self.at))).collect());
        }
        let (at, item) = self.owner(name)?;
        let (_, fields) = at.file.structs.iter().find(|(n, _)| *n == item)?;
        let tys = at.file.field_tys.iter().find(|(n, _)| *n == item).map_or(&[][..], |(_, t)| t.as_slice());
        Some(
            tys.iter().enumerate().map(|(i, t)| (fields.as_ref().and_then(|f| f.get(i)).cloned().unwrap_or_else(|| i.to_string()), self.read(t, at))).collect(),
        )
    }

    /// What a function takes and returns, with its own generic parameters open.
    fn signature(&mut self, f: &'w Func, at: At<'w>, this: Option<Id>) -> (Vec<Id>, Id) {
        let (saved, depth) = (std::mem::replace(&mut self.this, this), self.generics.len());
        for g in &f.generics {
            let id = self.open();
            self.generics.push((g, id));
        }
        let args = f
            .params
            .iter()
            .map(|(p, t)| if matches!(p, Pat::Bind(n, None) if n == "self") { this.unwrap_or_else(|| self.open()) } else { self.read(t, at) })
            .collect();
        let ret = match &f.ret {
            Some(t) => self.read(t, at),
            None => self.con(TUPLE, Vec::new()),
        };
        self.generics.truncate(depth);
        self.this = saved;
        (args, ret)
    }

    fn function(&mut self, args: Vec<Id>, ret: Id) -> Id {
        let mut all = args;
        all.push(ret);
        self.con("fn", all)
    }

    /// The types of a rule for a receiver `this`, whose own types are `own` (`T` of an
    /// `Option<T>`): the arguments and the result.
    fn apply(&mut self, rule: &Rule, this: Id, head: &str, own: &[Id]) -> (Vec<Id>, Id) {
        let mut letters: Vec<(u8, Id)> = vec![(b'S', this)];
        let names: &[u8] = match head {
            "Result" => b"TE",
            "Map" | "Entry" => b"KV",
            _ => b"T",
        };
        letters.extend(names.iter().copied().zip(own.iter().copied()));
        let args = rule.args.iter().map(|r| self.open_rule(r, &mut letters)).collect();
        (args, self.open_rule(&rule.ret, &mut letters))
    }

    fn open_rule(&mut self, r: &R, letters: &mut Vec<(u8, Id)>) -> Id {
        match r {
            R::Any | R::Pattern => self.open(),
            R::Letter(l) => match letters.iter().find(|(x, _)| x == l) {
                Some((_, id)) => *id,
                None => {
                    let id = self.open();
                    letters.push((*l, id));
                    id
                }
            },
            R::Yields(item) => {
                let (over, is) = (self.open(), self.open_rule(item, letters));
                self.ask(Ask::Item { over, is });
                over
            }
            R::Fn(args, ret) => {
                let args = args.iter().map(|a| self.open_rule(a, letters)).collect();
                let ret = self.open_rule(ret, letters);
                self.function(args, ret)
            }
            R::Con(n, args) => {
                let args = args.iter().map(|a| self.open_rule(a, letters)).collect();
                self.con(n, args)
            }
        }
    }

    fn ask(&mut self, a: Ask<'w>) {
        if !self.answered(&a) {
            self.asks.push(a);
        }
    }

    /// Ask again what could not be answered, for as long as answers bring answers.
    fn settle(&mut self) {
        let mut more = true;
        while more && !self.clash {
            more = false;
            for a in std::mem::take(&mut self.asks) {
                if self.answered(&a) {
                    more = true;
                } else {
                    self.asks.push(a);
                }
            }
        }
    }

    /// `false`: the type it is asked of is not known yet.
    fn answered(&mut self, a: &Ask<'w>) -> bool {
        match a {
            Ask::Method { recv, name, args, ret, named } => return self.method(*recv, name, args, *ret, *named),
            Ask::Call { of, args, is } => {
                let Some((con, own)) = self.known(*of) else { return false };
                if con.as_ref() == "fn" && own.len() == args.len() + 1 {
                    for (p, a) in own.iter().zip(args) {
                        self.same(*p, *a);
                    }
                    self.same(own[args.len()], *is);
                }
            }
            Ask::Field { of, name, is } => {
                let Some((con, own)) = self.known(*of) else { return false };
                let found = match con.as_ref() {
                    TUPLE => name.parse::<usize>().ok().and_then(|i| own.get(i).copied()),
                    "cx" => {
                        let names = self.names;
                        names.cx.get(name).map(|t| self.read(t, self.at))
                    }
                    "DbError" => Some(self.plain("String")),
                    "Url" => match *name {
                        "port" => {
                            let n = self.plain("u16");
                            Some(self.con("Option", vec![n]))
                        }
                        _ => Some(self.plain("String")),
                    },
                    "HttpAnswer" => match *name {
                        "status" | "ms" => Some(self.plain("i64")),
                        "headers" => None,
                        _ => Some(self.plain("String")),
                    },
                    "Range" => own.first().copied(),
                    con => self.fields(con).and_then(|f| f.into_iter().find(|(n, _)| n == name).map(|(_, id)| id)),
                };
                if let Some(id) = found {
                    self.same(id, *is);
                }
            }
            Ask::Index { of, by, is } => {
                let Some((con, own)) = self.known(*of) else { return false };
                match con.as_ref() {
                    "Vec" | "Array" | "String" => {
                        let at = match &self.types[self.root(*by)] {
                            T::Open => return false,
                            T::Con(n, _) if n.as_ref() == "Range" => {
                                let n = self.plain("usize");
                                let range = self.con("Range", vec![n]);
                                self.same(*by, range);
                                // A part of an array is a slice.
                                let part = if con.as_ref() == "String" { self.plain("String") } else { self.con("Vec", own) };
                                self.same(*is, part);
                                return true;
                            }
                            _ => self.plain("usize"),
                        };
                        self.same(*by, at);
                        if let Some(item) = own.first() {
                            self.same(*is, *item);
                        }
                    }
                    "BTreeMap" | "HashMap" => {
                        self.same(own[0], *by);
                        self.same(own[1], *is);
                    }
                    _ => {}
                }
            }
            Ask::Item { over, is } => {
                let Some((con, own)) = self.known(*over) else { return false };
                match (con.as_ref(), own.as_slice()) {
                    ("Vec" | "Array" | "Option" | "iter" | "Range" | "BTreeSet" | "HashSet" | "VecDeque" | "Result", [item, ..]) => self.same(*item, *is),
                    ("BTreeMap" | "HashMap", [k, v]) => {
                        let pair = self.con(TUPLE, vec![*k, *v]);
                        self.same(pair, *is);
                    }
                    _ => {}
                }
            }
            Ask::Try { of, is } => {
                let Some((con, own)) = self.known(*of) else { return false };
                if let ("Option" | "Result", Some(t)) = (con.as_ref(), own.first()) {
                    self.same(*t, *is);
                }
            }
            Ask::Collect { item, into } => {
                let Some((con, own)) = self.known(*into) else { return false };
                match (con.as_ref(), own.as_slice()) {
                    ("Vec" | "BTreeSet" | "HashSet" | "VecDeque", [t]) => self.same(*t, *item),
                    ("BTreeMap" | "HashMap", [k, v]) => {
                        let pair = self.con(TUPLE, vec![*k, *v]);
                        self.same(pair, *item);
                    }
                    ("Option", [c]) => {
                        let inner = self.open();
                        let one = self.con("Option", vec![inner]);
                        self.same(one, *item);
                        self.ask(Ask::Collect { item: inner, into: *c });
                    }
                    ("Result", [c, e]) => {
                        let inner = self.open();
                        let one = self.con("Result", vec![inner, *e]);
                        self.same(one, *item);
                        self.ask(Ask::Collect { item: inner, into: *c });
                    }
                    _ => {}
                }
            }
            Ask::Sum { item, into } => {
                let number = |s: &Self, id: Id| match &s.types[s.root(id)] {
                    T::Open => None,
                    T::Con(n, _) => Some(IntTy::parse(n).is_some() || matches!(n.as_ref(), "f64" | "f32")),
                    _ => Some(true),
                };
                match (number(self, *item), number(self, *into)) {
                    (Some(true), Some(true) | None) | (None, Some(true)) => self.same(*item, *into),
                    (None, None) => return false,
                    _ => {}
                }
            }
            Ask::Ends { of, first, last } => {
                let Some((con, own)) = self.known(*of) else { return false };
                if con.as_ref() == TUPLE && own.len() >= first.len() + last.len() {
                    let tail = own.len() - last.len();
                    for (a, b) in first.iter().zip(&own).chain(last.iter().zip(&own[tail..])) {
                        self.same(*a, *b);
                    }
                }
            }
        }
        true
    }

    /// A method of an own type: where it is declared.
    fn own_method(&self, con: &str, name: &str) -> Option<(&'w Func, At<'w>)> {
        let (at, item) = self.owner(con)?;
        at.file.methods.iter().find(|(t, f)| *t == item && f.name == name).map(|(_, f)| (f, at))
    }

    /// `named` is the type a turbofish names, or would.
    fn method(&mut self, recv: Id, name: &str, args: &[Id], ret: Id, named: Id) -> bool {
        let this = self.root(recv);
        let (con, own) = match &self.types[this] {
            T::Con(n, own) => (n.clone(), own.clone()),
            // What every integer has whatever its type is; the rest waits for the type.
            T::Int if matches!(name, "min" | "max" | "clamp" | "clone" | "to_string" | "cmp" | "partial_cmp" | "eq" | "ne" | "lt" | "le" | "gt" | "ge") => {
                (Rc::from("int"), Vec::new())
            }
            T::Float => (Rc::from("f64"), Vec::new()),
            _ => return false,
        };
        if let Some((f, at)) = self.own_method(&con, name) {
            let (params, result) = self.signature(f, at, Some(this));
            if params.len() == args.len() + 1 {
                for (p, a) in params[1..].iter().zip(args) {
                    self.same(*p, *a);
                }
                self.same(result, ret);
            }
            return true;
        }
        let names = self.names;
        if let Some(cap) = ["cx.db", "cx.jobs"].into_iter().find(|c| *c == con.as_ref()) {
            if let Some((params, result)) = names.calls.get(&(cap, name.to_string()))
                && params.len() == args.len()
            {
                for (p, a) in params.iter().zip(args) {
                    let p = self.read(p, self.at);
                    self.same(p, *a);
                }
                let result = self.read(result, self.at);
                self.same(result, ret);
            }
            return true;
        }
        let head = match con.as_ref() {
            "Array" => "Vec",
            "BTreeMap" | "HashMap" => "Map",
            "BTreeSet" | "HashSet" => "Set",
            n if n == "int" || IntTy::parse(n).is_some() => "int",
            "f32" => "f64",
            n => n,
        };
        // An iterator's methods are a range's too.
        let head = if head == "Range" && !matches!(name, "contains" | "is_empty") { "iter" } else { head };
        let first = own.first().copied();
        match (head, name, args) {
            (_, "into", []) => self.same(ret, named),
            (_, "try_into", []) => {
                let e = self.open();
                let r = self.con("Result", vec![named, e]);
                self.same(ret, r);
            }
            ("String", "parse", []) => {
                let e = self.open();
                let r = self.con("Result", vec![named, e]);
                self.same(ret, r);
            }
            ("Option" | "Result", "unwrap_or_default", []) => {
                self.same(own[0], named);
                self.same(ret, named);
            }
            ("Entry", "or_default", []) => {
                self.same(own[1], named);
                self.same(ret, named);
            }
            ("iter", "collect", []) => {
                self.same(ret, named);
                self.ask(Ask::Collect { item: own[0], into: named });
            }
            ("iter", "sum" | "product", []) => {
                self.same(ret, named);
                self.ask(Ask::Sum { item: own[0], into: named });
            }
            ("iter", "flatten", []) => {
                let item = self.open();
                let it = self.con("iter", vec![item]);
                self.same(ret, it);
                self.ask(Ask::Item { over: own[0], is: item });
            }
            ("Option", "flatten", []) => {
                let t = self.open();
                let inner = self.con("Option", vec![t]);
                self.same(own[0], inner);
                self.same(ret, inner);
            }
            ("Result", "transpose", []) => {
                let t = self.open();
                let inner = self.con("Option", vec![t]);
                self.same(own[0], inner);
                let result = self.con("Result", vec![t, own[1]]);
                let some = self.con("Option", vec![result]);
                self.same(ret, some);
            }
            ("Option", "transpose", []) => {
                let (t, e) = (self.open(), self.open());
                let inner = self.con("Result", vec![t, e]);
                self.same(own[0], inner);
                let some = self.con("Option", vec![t]);
                let r = self.con("Result", vec![some, e]);
                self.same(ret, r);
            }
            ("int", "unsigned_abs", []) | ("int", "abs_diff", [_]) => {
                if let Some(t) = IntTy::parse(&con) {
                    if let [other] = args {
                        self.same(*other, this);
                    }
                    let unsigned = format!("{}{}", if t.signed() { "u" } else { "" }, if t.signed() { &con[1..] } else { &con });
                    self.is(ret, &unsigned);
                }
            }
            ("Vec", "get" | "get_mut", [by]) => match &self.types[self.root(*by)] {
                T::Open => return false,
                T::Con(n, _) if n.as_ref() == "Range" => {
                    let n = self.plain("usize");
                    let range = self.con("Range", vec![n]);
                    self.same(*by, range);
                    let part = self.con("Vec", own);
                    let r = self.con("Option", vec![part]);
                    self.same(ret, r);
                }
                _ => {
                    self.is(*by, "usize");
                    let r = self.con("Option", vec![own[0]]);
                    self.same(ret, r);
                }
            },
            ("Vec", "join", [_]) | ("Vec", "concat", []) => match first.and_then(|t| self.known(t)) {
                None => return false,
                Some((n, inner)) => match n.as_ref() {
                    "String" => self.is(ret, "String"),
                    "Vec" | "Array" => {
                        let list = self.con("Vec", inner);
                        self.same(ret, list);
                    }
                    _ => {}
                },
            },
            _ => {
                let find = |head: &str| rules().get(&(head, name, args.len())).cloned();
                let Some(rule) = find(head).or_else(|| find("any")) else { return true };
                let (params, result) = self.apply(&rule, this, head, &own);
                for ((p, a), r) in params.iter().zip(args).zip(&rule.args) {
                    if *r == R::Pattern {
                        // A closure or a function that looks at each character.
                        if self.known(*a).is_some_and(|(n, _)| n.as_ref() == "fn") {
                            let (c, b) = (self.plain("char"), self.plain("bool"));
                            let f = self.function(vec![c], b);
                            self.same(*a, f);
                        }
                        continue;
                    }
                    self.same(*p, *a);
                }
                self.same(result, ret);
            }
        }
        true
    }
}

/// What a path in an expression or a pattern builds: its type, and its fields by name (by
/// number for a tuple struct or variant).
type Shape = (Id, Vec<(String, Id)>);

fn is_module(p: &str) -> bool {
    p == "helpers" || p == "super"
}

impl<'w> Infer<'w> {
    /// The type `helpers::<stem>::<name>`.
    fn helper_type(&mut self, stem: &str, name: &str) -> Id {
        match self.helpers.iter().find(|(s, _)| s == stem) {
            Some((s, Ok(f))) if f.structs.iter().any(|(n, _)| n == name) || f.enums.iter().any(|(n, _)| n == name) => {
                self.plain(&format!("helpers::{s}::{name}"))
            }
            _ => self.open(),
        }
    }

    fn struct_shape(&mut self, id: Id) -> Option<Shape> {
        let (con, _) = self.known(id)?;
        Some((id, self.fields(&con)?))
    }

    fn variant_shape(&mut self, id: Id, variant: &str) -> Option<Shape> {
        let (con, _) = self.known(id)?;
        if con.as_ref() == "Error" {
            let names = self.names;
            let held = match variant {
                "Db" => Some("DbError"),
                v if names.said.iter().any(|x| x == v) => Some("String"),
                _ => None,
            };
            let fields = held.map(|t| ("0".to_string(), self.plain(t))).into_iter().collect();
            return Some((id, fields));
        }
        if con.as_ref() == "Json" {
            let text = || Ty::Path("String".into(), Vec::new());
            let json = || Ty::Path("Json".into(), Vec::new());
            let held = match variant {
                "Bool" => Ty::Path("bool".into(), Vec::new()),
                "Int" => Ty::Path("i64".into(), Vec::new()),
                "Float" => Ty::Path("f64".into(), Vec::new()),
                "Str" => text(),
                "Arr" => Ty::Path("Vec".into(), vec![json()]),
                "Obj" => Ty::Path("Vec".into(), vec![Ty::Tuple(vec![text(), json()])]),
                "Null" => return Some((id, Vec::new())),
                _ => return None,
            };
            let held = self.read(&held, self.at);
            return Some((id, vec![("0".to_string(), held)]));
        }
        let (at, item) = self.owner(&con)?;
        let (_, variants) = at.file.enums.iter().find(|(n, _)| *n == item)?;
        let (_, kind) = variants.iter().find(|(n, _)| n == variant)?;
        let full = format!("{item}::{variant}");
        let tys = at.file.field_tys.iter().find(|(n, _)| *n == full).map_or(&[][..], |(_, t)| t.as_slice());
        let fields = tys.iter().enumerate().map(|(i, t)| {
            let name = match kind {
                VariantKind::Named(names) => names.get(i).cloned(),
                _ => None,
            };
            (name.unwrap_or_else(|| i.to_string()), self.read(t, at))
        });
        Some((id, fields.collect()))
    }

    fn shape(&mut self, p: &'w [String]) -> Option<Shape> {
        let parts: Vec<&str> = p.iter().map(String::as_str).collect();
        match parts.as_slice() {
            ["Self"] => {
                let id = self.this?;
                self.struct_shape(id)
            }
            [x] | ["types", x] => {
                let id = self.named(x, self.at);
                self.struct_shape(id)
            }
            [m, stem, x] if is_module(m) => {
                let id = self.helper_type(stem, x);
                self.struct_shape(id)
            }
            ["Self", v] => {
                let id = self.this?;
                self.variant_shape(id, v)
            }
            [e, v] => {
                let id = self.named(e, self.at);
                self.variant_shape(id, v)
            }
            [m, stem, e, v] if is_module(m) => {
                let id = self.helper_type(stem, e);
                self.variant_shape(id, v)
            }
            _ => None,
        }
    }

    /// A rule's function as a value: with `recv`, the method named through its type.
    fn rule_value(&mut self, head: &'static str, name: &str, argc: Option<usize>, recv: Option<Id>) -> Option<Id> {
        let less = usize::from(recv.is_some());
        let rule = match argc {
            Some(n) => rules().get(&(head, name, n.checked_sub(less)?)),
            None => (0..8).find_map(|n| rules().get(&(head, name, n))),
        }?
        .clone();
        let own = recv.and_then(|r| self.known(r)).map_or(Vec::new(), |(_, own)| own);
        let this = recv.unwrap_or_else(|| self.open());
        let (args, ret) = self.apply(&rule, this, head.trim_end_matches("::"), &own);
        Some(self.function(recv.into_iter().chain(args).collect(), ret))
    }

    fn own_function(&mut self, f: &'w Func, at: At<'w>, this: Option<Id>) -> Id {
        let (args, ret) = self.signature(f, at, this);
        self.function(args, ret)
    }

    /// A function, a constant or a value without fields that a module declares.
    fn item(&mut self, at: At<'w>, name: &str) -> Option<Id> {
        if let Some((_, ty, _)) = at.file.consts.iter().find(|(n, _, _)| n == name) {
            return Some(self.read(ty, at));
        }
        if let Some(f) = at.file.funcs.iter().find(|f| f.name == name) {
            return Some(self.own_function(f, at, None));
        }
        let (_, fields) = at.file.structs.iter().find(|(n, _)| n == name)?;
        let id = match at.stem {
            Some(stem) => self.helper_type(stem, name),
            None => self.named(name, at),
        };
        let (id, tys) = self.struct_shape(id)?;
        Some(if fields.is_none() { self.function(tys.into_iter().map(|(_, t)| t).collect(), id) } else { id })
    }

    /// The type of what a path names as a value; `argc` is how many arguments it is called with.
    fn value(&mut self, p: &'w [String], generics: &'w [Ty], argc: Option<usize>) -> Id {
        self.value_known(p, generics, argc).unwrap_or_else(|| self.open())
    }

    fn value_known(&mut self, p: &'w [String], generics: &'w [Ty], argc: Option<usize>) -> Option<Id> {
        let parts: Vec<&str> = p.iter().map(String::as_str).collect();
        match parts.as_slice() {
            [name] => {
                if let Some((_, id)) = self.vars.iter().rev().find(|(n, _)| n == name) {
                    return Some(*id);
                }
                if let Some(id) = self.item(self.at, name) {
                    return Some(id);
                }
                match *name {
                    "None" => {
                        let t = self.open();
                        return Some(self.con("Option", vec![t]));
                    }
                    "Some" => return self.rule_value("Option::", name, Some(1), None),
                    "Ok" | "Err" => return self.rule_value("Result::", name, Some(1), None),
                    _ => {}
                }
                let at = self.at;
                let from = at.file.imports.iter().find(|(local, _, _)| local == name).map(|(_, stem, item)| (stem.as_str(), item.as_str()));
                let modules: Vec<(&'w str, &str)> =
                    from.into_iter().chain(at.file.imports.iter().filter(|(local, _, _)| local == "*").map(|(_, stem, _)| (stem.as_str(), *name))).collect();
                for (stem, item) in modules {
                    if let Some((s, Ok(f))) = self.helpers.iter().find(|(s, _)| s == stem)
                        && let Some(id) = self.item(At { file: f, stem: Some(s) }, item)
                    {
                        return Some(id);
                    }
                }
                if let Some(id) = self.rule_value("fn", name, argc, None) {
                    return Some(id);
                }
                matches!(*name, "PI" | "TAU" | "FRAC_PI_2" | "FRAC_PI_4" | "E" | "SQRT_2" | "LN_2" | "LN_10").then(|| self.plain("f64"))
            }
            [m, stem, name] if is_module(m) => match self.helpers.iter().find(|(s, _)| s == stem) {
                Some((s, Ok(f))) => self.item(At { file: f, stem: Some(s) }, name),
                _ => None,
            },
            [ty, name] => {
                let id = match *ty {
                    "Self" => self.this?,
                    // The traits, as functions of what they are for.
                    "ToString" if *name == "to_string" => {
                        let (t, s) = (self.open(), self.plain("String"));
                        return Some(self.function(vec![t], s));
                    }
                    "Clone" if *name == "clone" => {
                        let t = self.open();
                        return Some(self.function(vec![t], t));
                    }
                    _ => {
                        let written = Ty::Path(ty.to_string(), generics.to_vec());
                        self.read(&written, self.at)
                    }
                };
                self.of_type(id, name, argc)
            }
            [m, stem, ty, name] if is_module(m) => {
                let id = self.helper_type(stem, ty);
                self.of_type(id, name, argc)
            }
            _ => None,
        }
    }

    /// `Type::name`: a constant, a variant or a function of the type.
    fn of_type(&mut self, id: Id, name: &str, argc: Option<usize>) -> Option<Id> {
        let (con, own) = self.known(id)?;
        if let Some((f, at)) = self.own_method(&con, name) {
            return Some(self.own_function(f, at, Some(id)));
        }
        if let Some((at, item)) = self.owner(&con)
            && let Some((_, ty, _)) = at.file.consts.iter().find(|(n, _, _)| *n == format!("{item}::{name}"))
        {
            let ty = self.read(ty, at);
            return Some(ty);
        }
        if let Some((id, fields)) = self.variant_shape(id, name) {
            return Some(if fields.is_empty() { id } else { self.function(fields.into_iter().map(|(_, t)| t).collect(), id) });
        }
        if name == "default" {
            return Some(self.function(Vec::new(), id));
        }
        let int = IntTy::parse(&con).is_some();
        match (con.as_ref(), name) {
            ("Ordering", "Less" | "Equal" | "Greater") => return Some(id),
            (_, "MAX" | "MIN") if int => return Some(id),
            ("f64", "MAX" | "MIN" | "INFINITY" | "NEG_INFINITY" | "NAN" | "EPSILON" | "MIN_POSITIVE") => return Some(id),
            (_, "from") if int || con.as_ref() == "f64" => {
                let any = self.open();
                return Some(self.function(vec![any], id));
            }
            (_, "try_from") if int => {
                let (any, e) = (self.open(), self.open());
                let r = self.con("Result", vec![id, e]);
                return Some(self.function(vec![any], r));
            }
            ("BTreeMap" | "HashMap" | "BTreeSet" | "HashSet", "from") => {
                let item = if own.len() == 2 { self.con(TUPLE, own.clone()) } else { own[0] };
                let list = self.con("Vec", vec![item]);
                return Some(self.function(vec![list], id));
            }
            _ => {}
        }
        let made: Option<&'static str> = ["Json", "Date", "DateTime", "Url", "String", "Vec", "BTreeMap", "HashMap", "BTreeSet", "HashSet", "Option", "Result"]
            .into_iter()
            .find(|n| *n == con.as_ref());
        if let Some(head) = made
            && let Some(head) = rules().keys().map(|(h, _, _)| *h).find(|h| h.strip_suffix("::") == Some(head))
            && let Some(f) = self.rule_value(head, name, argc, None)
        {
            // What it makes is this very type.
            if let Some((_, parts)) = self.known(f)
                && let Some(ret) = parts.last()
                && self.known(*ret).is_some_and(|(n, _)| n == con)
            {
                self.same(*ret, id);
            }
            return Some(f);
        }
        let head = match con.as_ref() {
            "String" => "String",
            "char" => "char",
            "f64" => "f64",
            "bool" => "bool",
            "Option" => "Option",
            "Result" => "Result",
            "Vec" => "Vec",
            "Json" => "Json",
            _ if int => "int",
            _ => return None,
        };
        self.rule_value(head, name, argc, Some(id)).or_else(|| self.rule_value("any", name, argc, Some(id)))
    }

    fn literal(&mut self, l: &Lit) -> Id {
        match l {
            Lit::Int(_, None) => self.push(T::Int),
            Lit::Int(_, Some(t)) => self.plain(t),
            Lit::Float(_) => self.push(T::Float),
            Lit::Str(_) => self.plain("String"),
            Lit::Bytes(_) => {
                let b = self.plain("u8");
                self.con("Array", vec![b])
            }
            Lit::Char(_) => self.plain("char"),
            Lit::Bool(_) => self.plain("bool"),
        }
    }

    /// `pat` is matched against a value of type `id`.
    fn bind(&mut self, pat: &'w Pat, id: Id) {
        match pat {
            Pat::Wild | Pat::Rest => {}
            Pat::Bind(name, sub) => {
                if sub.is_none() && !self.vars_only(name) {
                    let v = if name == "None" {
                        let t = self.open();
                        Some(self.con("Option", vec![t]))
                    } else {
                        self.item(self.at, name)
                    };
                    if let Some(v) = v {
                        self.same(v, id);
                    }
                    return;
                }
                match sub.as_deref() {
                    // `rest @ ..` in a slice pattern: a slice of the same items.
                    Some(Pat::Rest) => {}
                    Some(p) => self.bind(p, id),
                    None => {}
                }
                self.vars.push((name, id));
            }
            Pat::Lit(l) => {
                let t = self.literal(l);
                self.same(t, id);
            }
            Pat::Range(lo, hi, _) => {
                for l in [lo, hi].into_iter().flatten() {
                    let t = self.literal(l);
                    self.same(t, id);
                }
            }
            Pat::Tuple(ps) => {
                let types: Vec<Id> = ps.iter().map(|_| self.open()).collect();
                match ps.iter().position(|p| matches!(p, Pat::Rest)) {
                    None => {
                        let t = self.con(TUPLE, types.clone());
                        self.same(t, id);
                    }
                    Some(at) => self.ask(Ask::Ends { of: id, first: types[..at].to_vec(), last: types[at + 1..].to_vec() }),
                }
                for (p, t) in ps.iter().zip(types) {
                    self.bind(p, t);
                }
            }
            Pat::Path(p) => {
                let v = self.value(p, &[], None);
                self.same(v, id);
            }
            Pat::TupleStruct(p, ps) => {
                let last = p.last().map_or("", String::as_str);
                let std = p.len() == 1 || matches!(p[0].as_str(), "Option" | "Result");
                let held: Option<Vec<Id>> = match (std, last) {
                    (true, "Some") => {
                        let t = self.open();
                        let o = self.con("Option", vec![t]);
                        self.same(o, id);
                        Some(vec![t])
                    }
                    (true, "Ok" | "Err") => {
                        let (t, e) = (self.open(), self.open());
                        let r = self.con("Result", vec![t, e]);
                        self.same(r, id);
                        Some(vec![if last == "Ok" { t } else { e }])
                    }
                    _ => self.shape(p).map(|(of, fields)| {
                        self.same(of, id);
                        fields.into_iter().map(|(_, t)| t).collect()
                    }),
                };
                let held = held.unwrap_or_default();
                let rest = ps.iter().position(|p| matches!(p, Pat::Rest));
                for (i, p) in ps.iter().enumerate() {
                    let from_end = rest.is_some_and(|r| i > r);
                    let t = if from_end { (held.len() + i).checked_sub(ps.len()).and_then(|i| held.get(i)) } else { held.get(i) };
                    let t = t.copied().unwrap_or_else(|| self.open());
                    self.bind(p, t);
                }
            }
            Pat::Struct(p, fields) => {
                let shape = self.shape(p);
                if let Some((of, _)) = &shape {
                    self.same(*of, id);
                }
                for (name, p) in fields {
                    let t = shape.as_ref().and_then(|(_, f)| f.iter().find(|(n, _)| n == name)).map(|(_, t)| *t);
                    let t = t.unwrap_or_else(|| self.open());
                    self.bind(p, t);
                }
            }
            Pat::Or(ps) => {
                // Every alternative binds the same names, each with the same type.
                let start = self.vars.len();
                for (i, p) in ps.iter().enumerate() {
                    let from = self.vars.len();
                    self.bind(p, id);
                    if i > 0 {
                        for (name, t) in self.vars.split_off(from) {
                            if let Some((_, first)) = self.vars[start..].iter().find(|(n, _)| *n == name).copied() {
                                self.same(first, t);
                            }
                        }
                    }
                }
            }
            Pat::Ref(p) => self.bind(p, id),
            Pat::Slice(ps) => {
                let item = self.open();
                let list = self.con("Vec", vec![item]);
                self.same(list, id);
                for p in ps {
                    if matches!(p, Pat::Bind(_, Some(sub)) if matches!(sub.as_ref(), Pat::Rest)) {
                        self.bind(p, list);
                    } else {
                        self.bind(p, item);
                    }
                }
            }
        }
    }

    /// Whether a lone name in a pattern is a new variable: not a constant or a value without fields.
    fn vars_only(&self, name: &str) -> bool {
        let f = self.at.file;
        name != "None"
            && !f.consts.iter().any(|(n, _, _)| n == name)
            && !f.structs.iter().any(|(n, fields)| n == name && fields.as_ref().is_some_and(|f| f.is_empty()))
    }

    fn block(&mut self, b: &'w Block) -> Id {
        let start = self.vars.len();
        let mut last = None;
        for s in &b.stmts {
            last = None;
            match s {
                Stmt::Let(pat, ty, init, els) => {
                    let id = match init {
                        Some(e) => self.expr(e),
                        None => self.open(),
                    };
                    if let Some(ty) = ty {
                        let t = self.read(ty, self.at);
                        self.same(id, t);
                        // What is declared is the variable's type: a slice of what was an array.
                        if let Some(b) = els {
                            self.block(b);
                        }
                        self.bind(pat, t);
                        continue;
                    }
                    if let Some(b) = els {
                        self.block(b);
                    }
                    self.bind(pat, id);
                }
                Stmt::Expr(e, semi) => {
                    let id = self.expr(e);
                    if !semi {
                        last = Some(id);
                    }
                }
            }
        }
        self.vars.truncate(start);
        // A block without a last expression is `()`, or never ends: nothing is said of it.
        last.unwrap_or_else(|| self.open())
    }

    fn exprs(&mut self, es: &'w [Expr]) -> Vec<Id> {
        es.iter().map(|e| self.expr(e)).collect()
    }

    fn expr(&mut self, e: &'w Expr) -> Id {
        match e {
            Expr::Lit(l) => {
                let id = self.literal(l);
                if matches!(l, Lit::Int(_, None)) {
                    self.gaps.push((e, id));
                }
                id
            }
            Expr::Path(p, generics) => self.value(p, generics, None),
            Expr::Neg(x) | Expr::Not(x) | Expr::Deref(x) | Expr::Ref(x) | Expr::RefMut(x) => self.expr(x),
            Expr::Binary(op, l, r) => {
                let (a, b) = (self.expr(l), self.expr(r));
                match op {
                    BinOp::Shl | BinOp::Shr => a,
                    BinOp::And | BinOp::Or => {
                        self.is(a, "bool");
                        self.is(b, "bool");
                        a
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        self.same(a, b);
                        self.plain("bool")
                    }
                    _ => {
                        self.same(a, b);
                        a
                    }
                }
            }
            Expr::Assign(l, op, r) => {
                let (a, b) = (self.expr(l), self.expr(r));
                if !matches!(op, Some(BinOp::Shl | BinOp::Shr)) && !matches!(l.as_ref(), Expr::Path(p, _) if p.len() == 1 && p[0] == "_") {
                    self.same(a, b);
                }
                self.open()
            }
            Expr::Call(callee, args) => {
                if let Expr::Path(p, generics) = callee.as_ref() {
                    if let [ty, name] = p.as_slice()
                        && ty == "Default"
                        && name == "default"
                    {
                        let id = self.open();
                        if generics.is_empty() {
                            self.gaps.push((callee, id));
                        }
                        return id;
                    }
                    if p.len() == 1 && p[0] == "drop" {
                        self.exprs(args);
                        return self.open();
                    }
                }
                let f = match callee.as_ref() {
                    Expr::Path(p, generics) => self.value(p, generics, Some(args.len())),
                    other => self.expr(other),
                };
                let args = self.exprs(args);
                let is = self.open();
                self.ask(Ask::Call { of: f, args, is });
                is
            }
            Expr::Method(recv, name, generics, args) => {
                let r = self.expr(recv);
                let args = self.exprs(args);
                let named = match generics.first() {
                    Some(t) => self.read(t, self.at),
                    None => {
                        let id = self.open();
                        if matches!(name.as_str(), "collect" | "parse" | "into" | "try_into" | "unwrap_or_default" | "or_default" | "sum" | "product") {
                            self.gaps.push((e, id));
                        }
                        id
                    }
                };
                let ret = self.open();
                self.ask(Ask::Method { recv: r, name, args, ret, named });
                ret
            }
            Expr::Field(x, name) => {
                let (of, is) = (self.expr(x), self.open());
                self.ask(Ask::Field { of, name, is });
                is
            }
            Expr::Index(x, by) => {
                let (of, by, is) = (self.expr(x), self.expr(by), self.open());
                self.ask(Ask::Index { of, by, is });
                is
            }
            Expr::Try(x) => {
                let (of, is) = (self.expr(x), self.open());
                self.ask(Ask::Try { of, is });
                is
            }
            Expr::Cast(x, ty) => {
                self.expr(x);
                self.read(ty, self.at)
            }
            Expr::Let(pat, x) => {
                let id = self.expr(x);
                self.bind(pat, id);
                self.plain("bool")
            }
            Expr::If(cond, then, els) => {
                let start = self.vars.len();
                let c = self.expr(cond);
                self.is(c, "bool");
                let t = self.block(then);
                self.vars.truncate(start);
                if let Some(x) = els {
                    let u = self.expr(x);
                    self.join(t, u)
                } else {
                    self.open()
                }
            }
            Expr::Match(x, arms) => {
                let of = self.expr(x);
                let mut all: Option<Id> = None;
                for (pat, guard, body) in arms {
                    let start = self.vars.len();
                    self.bind(pat, of);
                    if let Some(g) = guard {
                        self.expr(g);
                    }
                    let t = self.expr(body);
                    self.vars.truncate(start);
                    all = Some(match all {
                        Some(a) => self.join(a, t),
                        None => t,
                    });
                }
                all.unwrap_or_else(|| self.open())
            }
            Expr::Block(b) => self.block(b),
            Expr::For(pat, it, body) => {
                let (over, is) = (self.expr(it), self.open());
                self.ask(Ask::Item { over, is });
                let start = self.vars.len();
                self.bind(pat, is);
                self.block(body);
                self.vars.truncate(start);
                self.open()
            }
            Expr::Closure(params, tys, written, body, _) => {
                let start = self.vars.len();
                let mut args = Vec::with_capacity(params.len());
                for (p, ty) in params.iter().zip(tys) {
                    let id = match ty {
                        Some(t) => self.read(t, self.at),
                        None => self.open(),
                    };
                    self.bind(p, id);
                    args.push(id);
                }
                let ret = match written {
                    Some(t) => self.read(t, self.at),
                    None => self.open(),
                };
                self.rets.push(ret);
                let t = self.expr(body);
                self.rets.pop();
                self.vars.truncate(start);
                self.same(t, ret);
                self.function(args, ret)
            }
            Expr::Return(x) => {
                if let Some(x) = x {
                    let id = self.expr(x);
                    if let Some(ret) = self.rets.last().copied() {
                        self.same(id, ret);
                    }
                }
                self.open()
            }
            Expr::Break | Expr::Continue => self.open(),
            Expr::Tuple(es) => {
                let ids = self.exprs(es);
                self.con(TUPLE, ids)
            }
            Expr::Array(es, fixed) => {
                let item = self.open();
                for x in es {
                    let id = self.expr(x);
                    self.same(item, id);
                }
                self.con(if *fixed { "Array" } else { "Vec" }, vec![item])
            }
            Expr::Repeat(x, n, fixed) => {
                let (item, n) = (self.expr(x), self.expr(n));
                self.is(n, "usize");
                self.con(if *fixed { "Array" } else { "Vec" }, vec![item])
            }
            Expr::Struct(p, fields, base) => {
                let shape = self.shape(p);
                for (name, x) in fields {
                    let id = self.expr(x);
                    if let Some((_, t)) = shape.as_ref().and_then(|(_, f)| f.iter().find(|(n, _)| n == name)) {
                        self.same(*t, id);
                    }
                }
                let of = match shape {
                    Some((of, _)) => of,
                    None => self.open(),
                };
                if let Some(b) = base {
                    let id = self.expr(b);
                    self.same(of, id);
                }
                of
            }
            Expr::Range(lo, hi, _) => {
                let n = self.open();
                for x in [lo, hi].into_iter().flatten() {
                    let id = self.expr(x);
                    self.same(n, id);
                }
                self.con("Range", vec![n])
            }
            Expr::Format(_, pos, named) => {
                self.exprs(pos);
                for (_, x) in named {
                    self.expr(x);
                }
                self.plain("String")
            }
            Expr::Matches(x, pat, guard) => {
                let of = self.expr(x);
                let start = self.vars.len();
                self.bind(pat, of);
                if let Some(g) = guard {
                    self.expr(g);
                }
                self.vars.truncate(start);
                self.plain("bool")
            }
        }
    }

    /// The type two branches have in common.
    fn join(&mut self, a: Id, b: Id) -> Id {
        self.same(a, b);
        // An array and a slice of the same items: what the two make together is not said.
        match (self.known(a), self.known(b)) {
            (Some((x, _)), Some((y, _))) if x != y => self.open(),
            _ => a,
        }
    }

    /// The type as it is written in the source, when enough of it is known.
    fn written(&self, id: Id) -> Option<Ty> {
        let T::Con(name, args) = &self.types[self.root(id)] else { return None };
        // A generic parameter, an array, and what has no name in a body.
        if name.starts_with('<') || name.starts_with("cx") || matches!(name.as_ref(), "Array" | "fn" | "iter" | "Entry" | "Range") {
            return None;
        }
        let args = args.iter().map(|a| self.written(*a).unwrap_or(Ty::Infer)).collect();
        Some(if name.as_ref() == TUPLE { Ty::Tuple(args) } else { Ty::Path(name.to_string(), args) })
    }

    /// What was found, by the place in the tree it belongs to.
    fn found(mut self) -> Vec<(usize, Ty)> {
        self.settle();
        if self.clash {
            return Vec::new();
        }
        self.gaps.iter().filter_map(|(e, id)| Some((spot(e), self.written(*id)?))).collect()
    }
}

/// The types left out in one file, by where they belong.
fn of_file(file: &File, stem: Option<&str>, helpers: &Helpers, names: &Names) -> HashMap<usize, Ty> {
    let at = At { file, stem };
    let mut all = HashMap::new();
    let functions = file.funcs.iter().map(|f| (None, f)).chain(file.methods.iter().map(|(t, f)| (Some(t.as_str()), f)));
    for (owner, f) in functions {
        if f.unsupported.is_some() {
            continue;
        }
        let mut i = Infer::new(names, helpers, at);
        i.this = owner.map(|t| i.named(t, at));
        // Inside the function a generic parameter is a type of its own.
        for g in &f.generics {
            let id = i.plain(&format!("<{g}>"));
            i.generics.push((g, id));
        }
        for (p, t) in &f.params {
            let id = match (p, i.this) {
                (Pat::Bind(n, None), Some(this)) if n == "self" => this,
                _ => i.read(t, at),
            };
            i.bind(p, id);
        }
        let ret = match &f.ret {
            Some(t) => i.read(t, at),
            None => i.open(),
        };
        i.rets.push(ret);
        let body = i.block(&f.body);
        i.same(body, ret);
        all.extend(i.found());
    }
    for (_, ty, e) in &file.consts {
        let mut i = Infer::new(names, helpers, at);
        let (declared, is) = (i.read(ty, at), i.expr(e));
        i.same(declared, is);
        all.extend(i.found());
    }
    all
}

/// Write the types of a body into it, and mark the functions that keep a `&mut` where the
/// interpreter would lose it. `Err`: a name inside a function that also means something else.
pub fn fill(file: &mut File, helpers: &Helpers, names: &Names) -> Result<(), String> {
    if let Some((n, line)) = file.nested.iter().find(|(n, _)| names.structs.contains_key(n) || names.same.contains_key(n)) {
        return Err(format!("line {line}: unsupported: an item inside a function whose name is used elsewhere (`{n}`)"));
    }
    let found = of_file(file, None, helpers, names);
    write_file(file, &found);
    let kept = kept_references(file, helpers);
    mark(file, kept);
    Ok(())
}

/// Which functions of a file keep a `&mut`: in order, the functions and then the methods.
fn kept_references(file: &File, helpers: &Helpers) -> Vec<bool> {
    let known = super::eval::Known { file, helpers };
    file.funcs.iter().chain(file.methods.iter().map(|(_, f)| f)).map(|f| super::eval::misuse(f, &known).is_some()).collect()
}

fn mark(file: &mut File, kept: Vec<bool>) {
    for (f, kept) in file.funcs.iter_mut().chain(file.methods.iter_mut().map(|(_, f)| f)).zip(kept) {
        if kept {
            f.unsupported.get_or_insert("a `&mut` that is kept in another variable or inside a value: the interpreter would change a copy");
        }
    }
}

/// Write the types of the helper modules into them.
pub fn fill_helpers(helpers: &mut Helpers, names: &Names) {
    let found: Vec<HashMap<usize, Ty>> =
        helpers.iter().map(|(stem, f)| f.as_ref().map_or_else(|_| HashMap::new(), |f| of_file(f, Some(stem), helpers, names))).collect();
    let kept: Vec<Vec<bool>> = helpers.iter().map(|(_, f)| f.as_ref().map_or_else(|_| Vec::new(), |f| kept_references(f, helpers))).collect();
    for (((_, f), found), kept) in helpers.iter_mut().zip(&found).zip(kept) {
        if let Ok(f) = f {
            write_file(f, found);
            mark(f, kept);
        }
    }
}

fn write_file(file: &mut File, found: &HashMap<usize, Ty>) {
    if found.is_empty() {
        return;
    }
    for f in file.funcs.iter_mut().chain(file.methods.iter_mut().map(|(_, f)| f)) {
        write_block(&mut f.body, found);
    }
    for (_, _, e) in &mut file.consts {
        write_expr(e, found);
    }
}

fn write_block(b: &mut Block, found: &HashMap<usize, Ty>) {
    for s in &mut b.stmts {
        match s {
            Stmt::Let(_, _, init, els) => {
                if let Some(e) = init {
                    write_expr(e, found);
                }
                if let Some(b) = els {
                    write_block(b, found);
                }
            }
            Stmt::Expr(e, _) => write_expr(e, found),
        }
    }
}

fn write_expr(e: &mut Expr, found: &HashMap<usize, Ty>) {
    if let Some(ty) = found.get(&spot(e)) {
        match (&mut *e, ty) {
            (Expr::Lit(Lit::Int(n, suffix)), Ty::Path(t, _)) => {
                // One that does not fit stays as it is: `-128i8` is written `128` here.
                if IntTy::parse(t).is_some_and(|t| t.fits(*n)) {
                    *suffix = Some(t.clone());
                }
            }
            (Expr::Method(_, _, generics, _) | Expr::Path(_, generics), ty) => *generics = vec![ty.clone()],
            _ => {}
        }
    }
    let one = |e: &mut Box<Expr>| write_expr(e, found);
    match e {
        Expr::Lit(_) | Expr::Path(..) | Expr::Break | Expr::Continue | Expr::Return(None) => {}
        Expr::Neg(x)
        | Expr::Not(x)
        | Expr::Deref(x)
        | Expr::Ref(x)
        | Expr::RefMut(x)
        | Expr::Try(x)
        | Expr::Field(x, _)
        | Expr::Cast(x, _)
        | Expr::Let(_, x)
        | Expr::Closure(_, _, _, x, _)
        | Expr::Return(Some(x)) => write_expr(x, found),
        Expr::Binary(_, a, b) | Expr::Assign(a, _, b) | Expr::Index(a, b) | Expr::Repeat(a, b, _) => {
            write_expr(a, found);
            write_expr(b, found);
        }
        Expr::Call(f, args) | Expr::Method(f, _, _, args) => {
            write_expr(f, found);
            args.iter_mut().for_each(|a| write_expr(a, found));
        }
        Expr::If(c, then, els) => {
            write_expr(c, found);
            write_block(then, found);
            els.iter_mut().for_each(one);
        }
        Expr::Match(x, arms) => {
            write_expr(x, found);
            for (_, guard, body) in arms {
                guard.iter_mut().for_each(|g| write_expr(g, found));
                write_expr(body, found);
            }
        }
        Expr::Block(b) => write_block(b, found),
        Expr::For(_, it, body) => {
            write_expr(it, found);
            write_block(body, found);
        }
        Expr::Tuple(es) | Expr::Array(es, _) => es.iter_mut().for_each(|x| write_expr(x, found)),
        Expr::Struct(_, fields, base) => {
            fields.iter_mut().for_each(|(_, x)| write_expr(x, found));
            base.iter_mut().for_each(one);
        }
        Expr::Range(lo, hi, _) => {
            lo.iter_mut().for_each(one);
            hi.iter_mut().for_each(one);
        }
        Expr::Format(_, pos, named) => {
            pos.iter_mut().for_each(|x| write_expr(x, found));
            named.iter_mut().for_each(|(_, x)| write_expr(x, found));
        }
        Expr::Matches(x, _, guard) => {
            write_expr(x, found);
            guard.iter_mut().for_each(one);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::parse::parse_file;

    /// Every rule of the table can be read, and says what is written there.
    #[test]
    fn the_rules_can_be_read() {
        let written: usize =
            RULES.lines().filter_map(|l| l.split_once(": ")).flat_map(|(_, r)| r.split("; ")).map(|r| r.split('(').next().unwrap().split('|').count()).sum();
        assert_eq!(rules().len(), written, "a method is in the table twice for the same type");
        assert!(written > 500, "{written}");
        let map = &rules()[&("Option", "map", 1)];
        assert_eq!(map.args, [R::Fn(vec![R::Letter(b'T')], Box::new(R::Letter(b'U')))]);
        assert_eq!(map.ret, R::Con("Option", vec![R::Letter(b'U')]));
    }

    /// The body with what was found written into it, as the types in order.
    fn gaps(src: &str) -> Vec<String> {
        let mut f = parse_file(src).unwrap_or_else(|e| panic!("{}: {}", e.line, e.msg));
        let found = of_file(&f, None, &[], &Names::default());
        let mut out = Vec::new();
        // In the order they stand in the source: the same walk that writes them, on a copy
        // that keeps its place.
        write_file(&mut f, &found);
        fn show(t: &Ty) -> String {
            match t {
                Ty::Path(n, a) if a.is_empty() => n.clone(),
                Ty::Path(n, a) => format!("{n}<{}>", a.iter().map(show).collect::<Vec<_>>().join(", ")),
                Ty::Tuple(a) => format!("({})", a.iter().map(show).collect::<Vec<_>>().join(", ")),
                _ => "_".into(),
            }
        }
        let text = format!("{:?}", f.funcs);
        for piece in text.split("Lit(Int(").skip(1) {
            let inside = &piece[..piece.find("))").unwrap_or(piece.len())];
            out.push(inside.split("Some(\"").nth(1).map_or("?".into(), |t| t.trim_end_matches(['"', ')']).to_string()));
        }
        let mut made: Vec<String> = found.values().filter(|t| !matches!(t, Ty::Path(n, _) if IntTy::parse(n).is_some())).map(show).collect();
        made.sort();
        out.extend(made);
        out
    }

    #[test]
    fn a_type_is_found_where_a_later_line_gives_it() {
        assert_eq!(gaps("fn f() -> i64 { let mut n = 0; n += 5; n }"), ["i64", "i64"]);
        assert_eq!(gaps("fn f(v: &[String]) -> usize { let mut n = 0; for x in v { if x.len() > 300 { n += 1; } } n }"), ["usize", "usize", "usize"]);
        assert_eq!(
            gaps("fn f(v: Vec<i64>) -> Vec<i64> { let mut w = v.iter().map(|x| x * 2).collect(); g(&mut w); w } fn g(w: &mut Vec<i64>) {}"),
            ["i64", "Vec<i64>"]
        );
        assert_eq!(gaps("fn f(o: Option<&str>) -> String { let s = o.unwrap_or_default(); s.to_string() }"), ["String"]);
        assert_eq!(gaps("fn f(s: &str) -> i32 { s.parse().unwrap_or(-1) }"), ["i32"]);
        assert_eq!(gaps("struct P { x: u8, tags: Vec<String> } fn f() -> P { P { x: 7, tags: Default::default() } }"), ["u8", "Vec<String>"]);
    }

    #[test]
    fn what_is_not_known_is_left_open() {
        // Nothing gives `n` a type here: the compiler takes `i32`, and that is not guessed.
        assert_eq!(gaps("fn f() -> String { let n = 5; format!(\"{n}\") }"), ["?"]);
        // The default of an array is not an empty list.
        assert_eq!(gaps("fn f(o: Option<i64>) -> i64 { let a = o.map(|x| [x, x]).unwrap_or_default(); a[0] }"), ["usize"]);
        // A contradiction, which only a mistake in the rules or a body that does not compile makes.
        assert_eq!(gaps("fn f(s: String) -> i64 { let n = 5; let m: i64 = n; let k: bool = s; m }"), ["?"]);
        // A generic parameter has no name outside its function.
        assert_eq!(gaps("fn f<T: Default>(o: Option<T>) -> T { o.unwrap_or_default() }"), Vec::<String>::new());
    }
}
