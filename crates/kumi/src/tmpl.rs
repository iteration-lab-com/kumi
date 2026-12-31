//! Page templates. `view.html` is compiled to plain Rust that appends to a String, and is
//! type-checked here against the page's output, so a wrong field name is an L0 error with the
//! valid names listed, not a compiler error in generated code.
//!
//! Syntax: `{{ path }}` (HTML-escaped), `{{ path | money }}` (also `date`, `datetime`, `url`),
//! `{% for row in rows %} ... {% end %}`, `{% if path %} ... {% else %} ... {% end %}`,
//! `{% if not path %}`, and a comparison of a field with a field or a fixed value:
//! `{% if status == "paid" %}`, `{% if line.owner_id != actor.id %}` (`==` and `!=` only; a
//! value is text in double quotes, a number, `true` or `false`). A loop may keep only the rows that belong to something outside it:
//! `{% for tag in tags where tag.article_id = card.id %}`, which is how a list inside a list
//! is written when a script's output is flat.
//!
//! A piece of HTML that several views share is a partial, a file under `partials/`:
//! `{% include "card.html" with card %}`. Inside it the value it was given has the file's name
//! (`card`), and nothing else is visible, so a partial is compiled where it is included,
//! against the type of what it is given there.
//!
//! A layout is the same language over three names: `{{ title }}`, `{{ content }}` and `actor`
//! (`{% if actor %}{{ actor.role }}{% end %}`).
//!
//! A page's `title` in `spec.toml` is written in the same language (`title = "Invoice {{ number }}"`)
//! and compiled by `compile_title`.
use crate::spec::{Col, Ty};
use std::cell::Cell;
use std::collections::BTreeMap;

#[derive(Debug)]
pub enum Node {
    Text(String),
    Expr {
        path: Vec<String>,
        filter: Option<String>,
        line: usize,
        at: Place,
    },
    For {
        var: String,
        path: Vec<String>,
        only: Option<(Vec<String>, Vec<String>)>,
        body: Vec<Node>,
        line: usize,
    },
    /// `{% if path %}`, `{% if not path %}`, and with `cmp` the comparison
    /// `{% if path <op> cmp %}` (`==`, `!=`, or numeric `<`, `<=`, `>`, `>=`).
    If {
        path: Vec<String>,
        not: bool,
        cmp: Option<(CmpOp, Operand)>,
        then: Vec<Node>,
        els: Vec<Node>,
        line: usize,
    },
    /// `{% include "card.html" with card %}` or `{% include "pager.html" with range=r, prev=p %}`.
    Include {
        file: String,
        with: IncludeWith,
        line: usize,
    },
}

/// Where in the page an expression stands. Escaping makes a text safe between tags and
/// between quotes, and nowhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Between tags, or in an element whose content is text (`<title>`, `<textarea>`).
    Text,
    /// Inside a tag and not in a value without quotes.
    Tag,
    /// The value of an attribute, without quotes around it: `<a title={{ name }}>`.
    Bare,
    /// In a `<script>` or `<style>`, or in a comment.
    Script,
}

/// Follows a view's own text to say where an expression in it stands.
#[derive(Clone, Debug, PartialEq)]
enum Html {
    Text,
    Comment,
    /// In a tag, between attributes or in a name; what the element is called.
    Tag(String),
    /// After the `=` of an attribute.
    Value(String),
    Bare(String),
    Quoted(String, u8),
    /// The content of an element that holds no tags, until its closing tag.
    Raw(String),
}

impl Html {
    fn read(&mut self, text: &str) {
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            let after_tag = |name: &str| match name {
                "script" | "style" | "title" | "textarea" => Html::Raw(name.to_string()),
                _ => Html::Text,
            };
            match self {
                Html::Text if c == b'<' => {
                    if b[i..].starts_with(b"<!--") {
                        *self = Html::Comment;
                        i += 4;
                        continue;
                    }
                    // A closing tag's name keeps its `/`, so it opens no element.
                    let len = b[i + 1..].iter().take_while(|c| !c.is_ascii_whitespace() && **c != b'>' && (**c != b'/' || b.get(i + 1) == Some(&b'/'))).count();
                    let name = &text[i + 1..i + 1 + len];
                    if name.trim_start_matches('/').starts_with(|c: char| c.is_ascii_alphabetic()) {
                        *self = Html::Tag(name.to_ascii_lowercase());
                        i += 1 + len;
                        continue;
                    }
                }
                Html::Text => {}
                Html::Comment => {
                    if b[i..].starts_with(b"-->") {
                        *self = Html::Text;
                        i += 3;
                        continue;
                    }
                }
                Html::Raw(name) => {
                    let end = i + 2 + name.len();
                    if b[i..].starts_with(b"</") && b.get(i + 2..end).is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes())) {
                        *self = Html::Tag(format!("/{name}"));
                        i = end;
                        continue;
                    }
                }
                Html::Tag(name) => match c {
                    b'>' => *self = after_tag(name),
                    b'=' => *self = Html::Value(std::mem::take(name)),
                    _ => {}
                },
                Html::Value(name) => match c {
                    b'>' => *self = after_tag(name),
                    b'"' | b'\'' => *self = Html::Quoted(std::mem::take(name), c),
                    c if c.is_ascii_whitespace() => {}
                    _ => *self = Html::Bare(std::mem::take(name)),
                },
                Html::Bare(name) => match c {
                    b'>' => *self = after_tag(name),
                    c if c.is_ascii_whitespace() => *self = Html::Tag(std::mem::take(name)),
                    _ => {}
                },
                Html::Quoted(name, q) => {
                    if c == *q {
                        *self = Html::Tag(std::mem::take(name));
                    }
                }
            }
            i += 1;
        }
    }
    /// Where a value printed here stands; one after `=` is the attribute's value from then on.
    fn print(&mut self) -> Place {
        if let Html::Value(name) = self {
            *self = Html::Bare(std::mem::take(name));
        }
        match self {
            Html::Text => Place::Text,
            Html::Raw(name) if name == "title" || name == "textarea" => Place::Text,
            Html::Comment | Html::Raw(_) => Place::Script,
            Html::Bare(_) => Place::Bare,
            Html::Tag(_) | Html::Value(_) | Html::Quoted(..) => Place::Tag,
        }
    }
}

/// Why a text may not be printed at `at`, when it may not. `inner`: the template is a
/// partial, whose first tag may stand anywhere in the page that includes it.
fn misplaced(at: Place, filter: Option<&str>, ty: Ty, inner: bool) -> Option<&'static str> {
    let made_markup = matches!(filter, Some("markdown" | "json_ld" | "json_str"));
    match at {
        Place::Bare if made_markup || (matches!(ty, Ty::Text | Ty::Json) && filter != Some("url")) => Some(
            "is printed as an attribute's value without quotes, where a space in it begins another attribute; put double quotes around it: name=\"{{ ... }}\"",
        ),
        Place::Tag if made_markup => {
            Some("is printed inside a tag, where the quotes this filter leaves in would end the attribute; print it without the filter")
        }
        Place::Text if !inner && matches!(filter, Some("json_ld" | "json_str")) => Some(
            "is printed between tags with a filter that leaves `<` in, which is safe only in a <script type=\"application/ld+json\">; print it without the filter",
        ),
        _ => None,
    }
}

/// One argument passed to a partial in `{% include ... with ... %}`.
#[derive(Debug, Clone)]
pub enum IncludeArg {
    Path(Vec<String>),
    Str(String),
    Int(i64),
    Bool(bool),
}

impl IncludeArg {
    fn shown(&self) -> String {
        match self {
            IncludeArg::Path(p) => p.join("."),
            IncludeArg::Str(s) => lit(s),
            IncludeArg::Int(n) => n.to_string(),
            IncludeArg::Bool(b) => b.to_string(),
        }
    }
}

/// What a caller passes to a partial: nothing, one positional value (bound under the file's
/// stem), or named key=value bindings (`range=page_range, tone="warn"`).
#[derive(Debug, Clone)]
pub enum IncludeWith {
    None,
    One(IncludeArg),
    Named(Vec<(String, IncludeArg)>),
}

/// Comparison operator in `{% if a <op> b %}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    pub fn symbol(self) -> &'static str {
        match self {
            CmpOp::Eq => "==",
            CmpOp::Ne => "!=",
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
        }
    }

    pub fn flip(self) -> CmpOp {
        match self {
            CmpOp::Eq => CmpOp::Eq,
            CmpOp::Ne => CmpOp::Ne,
            CmpOp::Lt => CmpOp::Gt,
            CmpOp::Le => CmpOp::Ge,
            CmpOp::Gt => CmpOp::Lt,
            CmpOp::Ge => CmpOp::Le,
        }
    }

    pub fn is_ordering(self) -> bool {
        matches!(self, CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge)
    }
}

/// The other side of a comparison in `{% if a == b %}`: a field, or a value written in the view.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    Path(Vec<String>),
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Operand {
    /// How the view writes it, for a message.
    pub fn shown(&self) -> String {
        match self {
            Operand::Path(p) => p.join("."),
            Operand::Text(t) => format!("\"{t}\""),
            Operand::Int(n) => n.to_string(),
            Operand::Float(f) => format!("{f:?}"),
            Operand::Bool(b) => b.to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum TTy {
    Scalar(Ty, bool),
    Row(Vec<Col>),
    OptRow(Vec<Col>),
    Rows(Vec<Col>),
    /// A declared `[types.<Name>]` object whose fields may be scalars, lists, or nested objects.
    Object(Vec<(String, TTy)>),
    OptObject(Vec<(String, TTy)>),
    Objects(Vec<(String, TTy)>),
    /// A list of plain values (`tags = "list:text"`): a loop's variable is then the value itself.
    List(Ty),
    /// HTML that is already made (a layout's `{{ title }}` and `{{ content }}`): printed as it is.
    Html,
    /// The fields of the forms a page holds (`form.<field>`, `invalid.<field>`): each is a text,
    /// read from the form's state by the method named.
    Form(Vec<String>, &'static str),
    /// Query-string parameters in layouts (`{{ query.provider }}`, `{% if query.tab %}`).
    Query,
    /// Optional page output fields visible inside layouts (`{{ page.badge }}`, `{% if page.lean_shell %}`).
    /// `None` during standalone layout validation (accepts any identifier); `Some(fields)` during per-page compilation.
    Page(Option<Vec<(String, String, TTy)>>),
    /// A `page.<field>` absent on the current page's `[output]` (falsy in conditions, empty when printed).
    Absent,
}

/// What the view of a page that holds a form can name besides its output: what was typed
/// into each field, why a field was refused, the sentence for the failed post, the form-wide
/// error (empty when field errors are present), and the failing action's script id.
pub fn form_scope(fields: &[String]) -> Scope {
    vec![
        ("form".into(), "form".into(), TTy::Form(fields.to_vec(), "value")),
        ("invalid".into(), "form".into(), TTy::Form(fields.to_vec(), "invalid")),
        ("form_error".into(), "form.error()".into(), TTy::Scalar(Ty::Text, false)),
        ("form_general_error".into(), "form.general_error()".into(), TTy::Scalar(Ty::Text, false)),
        ("form_action".into(), "form.action()".into(), TTy::Scalar(Ty::Text, false)),
        ("form_shown".into(), "form.shown()".into(), TTy::Scalar(Ty::Bool, false)),
    ]
}

/// The names `form_scope` adds.
pub const FORM_NAMES: [&str; 6] = ["form", "invalid", "form_error", "form_general_error", "form_action", "form_shown"];

/// What a template is compiled with besides its scope: the app's partials.
pub struct Cx<'a> {
    pub partials: &'a BTreeMap<String, String>,
    /// Set when the template read `actor` (a layout's name for who is signed in).
    pub actor: Cell<bool>,
    /// How many partials deep the compiler is.
    depth: Cell<usize>,
}

impl<'a> Cx<'a> {
    pub fn new(partials: &'a BTreeMap<String, String>) -> Cx<'a> {
        Cx { partials, actor: Cell::new(false), depth: Cell::new(0) }
    }
}

/// The expression a layout's `actor` stands for in generated code.
pub const ACTOR: &str = "actor";

/// What a layout can name: the page's title, head, and content (HTML), current request path, query parameters, page output fields (`page.<field>`), and who is signed in.
pub fn layout_scope_with(page_fields: Option<Vec<(String, String, TTy)>>) -> Scope {
    let cols = vec![
        Col { name: "id".into(), ty: Ty::Int, nullable: false },
        Col { name: "role".into(), ty: Ty::Text, nullable: false },
        Col { name: "sub".into(), ty: Ty::Text, nullable: false },
    ];
    vec![
        ("title".into(), "title".into(), TTy::Html),
        ("head".into(), "head".into(), TTy::Html),
        ("content".into(), "content".into(), TTy::Html),
        ("path".into(), "path".into(), TTy::Scalar(Ty::Text, false)),
        ("query".into(), "query".into(), TTy::Query),
        ("page".into(), "o".into(), TTy::Page(page_fields)),
        ("actor".into(), ACTOR.into(), TTy::OptRow(cols)),
    ]
}

/// True for a layout that is a shell and nothing more: it holds no tag but `{{ title }}` and
/// `{{ content }}`, so it is cut in two around the content, as layouts always were.
pub fn plain_layout(src: &str) -> bool {
    let rest = src.replace("{{ title }}", "").replace("{{ content }}", "");
    !rest.contains("{{") && !rest.contains("{%") && !rest.contains("{#")
}

/// Compile a layout that holds tags of its own. `Ok(true)` when it shows the actor.
pub fn compile_layout(src: &str, partials: &BTreeMap<String, String>, out: &mut String, depth: usize) -> Result<bool, String> {
    compile_layout_for(src, partials, None, out, depth)
}

/// Compile a layout for a specific page whose scalar `[output]` fields are exposed as `page.<field>`.
pub fn compile_layout_for(
    src: &str,
    partials: &BTreeMap<String, String>,
    page_fields: Option<Vec<(String, String, TTy)>>,
    out: &mut String,
    depth: usize,
) -> Result<bool, String> {
    let cx = Cx::new(partials);
    let nodes = parse(src)?;
    compile_in(&cx, &nodes, &mut layout_scope_with(page_fields), out, depth)?;
    Ok(cx.actor.get())
}

/// What to do about a layout that does not compile.
pub const LAYOUT_FIX: &str = "a layout can use {{ title }}, {{ head }}, {{ content }}, {{ path }}, {{ query.<name> }}, {{ page.<field> }} (from a page's [output]), who is signed in ({% if actor %}{{ actor.id }} {{ actor.sub }} {{ actor.role }}{% end %}, {% if not actor %}) and {% include \"file.html\" %} of a file in partials/; anything else belongs in view.html";

/// `"card.html"` as an include tag writes it: the file name, when it is one a partial can have.
fn partial_file(word: &str, line: usize) -> Result<String, String> {
    let name = word.strip_prefix('"').and_then(|w| w.strip_suffix('"')).unwrap_or("");
    let name = name.strip_prefix("partials/").unwrap_or(name);
    match name.strip_suffix(".html") {
        Some(stem) if crate::spec::is_ident(stem) => Ok(name.to_string()),
        _ => Err(format!(
            "line {line}: cannot read the partial `{word}`; name a file of partials/ in double quotes: {{% include \"card.html\" with card %}} (lower-case letters, digits and underscores, ending in .html)"
        )),
    }
}

/// name, Rust expression for the value, type
pub type Scope = Vec<(String, String, TTy)>;

fn split_path_segments(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'.' if depth == 0 => {
                parts.push(s[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(s[start..].trim().to_string());
    parts
}

fn path_of(s: &str, line: usize) -> Result<Vec<String>, String> {
    let parts = split_path_segments(s);
    // A name, or a name with a list item index (`lines[0]` or dynamic `lines[row.idx]` / `lines[loop.index]` for forms).
    let seg_ident = |idx: usize, name: &str| (idx == 0 && name == "loop") || crate::spec::is_ident(name);
    let part_ok = |(idx, p): (usize, &String)| {
        let (name, at) = p.split_once('[').map_or((p.as_str(), None), |(n, rest)| (n, Some(rest)));
        seg_ident(idx, name)
            && at.is_none_or(|rest| {
                rest.strip_suffix(']').is_some_and(|inner| {
                    let inner = inner.trim();
                    if inner.is_empty() {
                        return false;
                    }
                    if inner.len() <= 5 && inner.bytes().all(|b| b.is_ascii_digit()) {
                        return true;
                    }
                    inner.split('.').enumerate().all(|(j, seg)| seg_ident(j, seg))
                })
            })
    };
    if parts.iter().enumerate().any(|x| !part_ok(x)) {
        return Err(format!("line {line}: `{s}` is not a field path"));
    }
    Ok(parts)
}

/// How deep `for` and `if` blocks may nest.
const MAX_NESTING: usize = 64;

type CmpSpec = Option<(CmpOp, Operand)>;
type ParsedCond = (Vec<String>, bool, CmpSpec);

pub fn parse(src: &str) -> Result<Vec<Node>, String> {
    type Branch = (Vec<String>, bool, CmpSpec, usize, Vec<Node>);
    type OpenCond = (Vec<String>, bool, CmpSpec, usize);
    enum Open {
        For(String, Vec<String>, Option<(Vec<String>, Vec<String>)>, usize),
        // The last field: where in the page the block began, and so every branch of it.
        If { branches: Vec<Branch>, cur_cond: Option<OpenCond>, first_line: usize, html: Html },
    }
    let mut html = Html::Text;
    let mut stack: Vec<(Open, Vec<Node>)> = Vec::new();
    let mut cur: Vec<Node> = Vec::new();
    let (mut rest, mut line) = (src, 1usize);
    loop {
        #[derive(Clone, Copy)]
        enum Tok {
            Expr,
            Tag,
            Comment,
        }
        // A separate search for each opener rescans the rest of the page
        // after every expression when (for example) there are no comments.
        let next = rest.match_indices('{').find_map(|(at, _)| match rest.as_bytes().get(at + 1) {
            Some(b'{') => Some((at, Tok::Expr)),
            Some(b'%') => Some((at, Tok::Tag)),
            Some(b'#') => Some((at, Tok::Comment)),
            _ => None,
        });
        let Some((at, kind)) = next else {
            if !rest.is_empty() {
                // Nothing is printed after it: where it ends does not matter.
                cur.push(Node::Text(rest.to_string()));
            }
            break;
        };
        if at > 0 {
            html.read(&rest[..at]);
            cur.push(Node::Text(rest[..at].to_string()));
        }
        line += rest[..at].matches('\n').count();
        let close = match kind {
            Tok::Expr => "}}",
            Tok::Tag => "%}",
            Tok::Comment => "#}",
        };
        // The closing mark is looked for after the opening one: in `{%}` the two share a
        // character, and that is a tag that is never closed, not one of minus one characters.
        let Some(end) = rest[at + 2..].find(close).map(|e| e + 2) else {
            return Err(format!("line {line}: {} is never closed with {close}", if matches!(kind, Tok::Comment) { "comment" } else { "tag" }));
        };
        if matches!(kind, Tok::Comment) {
            line += rest[at + 2..at + end].matches('\n').count();
            rest = &rest[at + end + 2..];
            continue;
        }
        let inner = rest[at + 2..at + end].trim();
        rest = &rest[at + end + 2..];
        if matches!(kind, Tok::Expr) {
            let (p, filter) = match inner.split_once('|') {
                Some((p, f)) => (p.trim(), Some(f.trim().to_string())),
                None => (inner, None),
            };
            cur.push(Node::Expr { path: path_of(p, line)?, filter, line, at: html.print() });
            continue;
        }
        let words: Vec<&str> = inner.split_whitespace().collect();
        // What is built here is walked by recursion, so its depth is bounded here: a view
        // with forty thousand open blocks ended the whole check with a stack overflow.
        if stack.len() >= MAX_NESTING && matches!(words.first(), Some(&"for") | Some(&"if")) {
            return Err(format!("line {line}: blocks are nested more than {MAX_NESTING} deep; close some with {{% end %}}"));
        }
        match words.as_slice() {
            ["for", var, "in", p] => {
                if !crate::spec::is_ident(var) {
                    return Err(format!("line {line}: `{var}` is not a valid loop variable"));
                }
                stack.push((Open::For(var.to_string(), path_of(p, line)?, None, line), std::mem::take(&mut cur)));
            }
            ["for", var, "in", p, "where", a, "=", b] => {
                if !crate::spec::is_ident(var) {
                    return Err(format!("line {line}: `{var}` is not a valid loop variable"));
                }
                let only = Some((path_of(a, line)?, path_of(b, line)?));
                stack.push((Open::For(var.to_string(), path_of(p, line)?, only, line), std::mem::take(&mut cur)));
            }
            ["for", _, "in", _, "where", ..] => {
                return Err(format!(
                    "line {line}: cannot read `{{% {inner} %}}`; a `where` compares two fields with `=`, with spaces around it: {{% for tag in tags where tag.article_id = card.id %}}"
                ));
            }
            ["include", ..] => cur.push(parse_include(inner, line)?),
            ["if", ..] => {
                let (path, not, cmp) = condition(inner, line)?;
                stack.push((
                    Open::If { branches: Vec::new(), cur_cond: Some((path, not, cmp, line)), first_line: line, html: html.clone() },
                    std::mem::take(&mut cur),
                ));
            }
            ["else", "if", ..] => match stack.last_mut() {
                Some((Open::If { branches, cur_cond, html: began, .. }, _)) if cur_cond.is_some() => {
                    html = began.clone();
                    let (p, not, cmp, ln) = cur_cond.take().unwrap();
                    branches.push((p, not, cmp, ln, std::mem::take(&mut cur)));
                    let cond_text = inner.strip_prefix("else").unwrap_or(inner).trim();
                    let (np, nnot, ncmp) = condition(cond_text, line)?;
                    *cur_cond = Some((np, nnot, ncmp, line));
                }
                _ => return Err(format!("line {line}: else if without a matching if")),
            },
            ["else"] => match stack.last_mut() {
                Some((Open::If { branches, cur_cond, html: began, .. }, _)) if cur_cond.is_some() => {
                    html = began.clone();
                    let (p, not, cmp, ln) = cur_cond.take().unwrap();
                    branches.push((p, not, cmp, ln, std::mem::take(&mut cur)));
                }
                _ => return Err(format!("line {line}: else without a matching if")),
            },
            ["end"] => {
                let Some((open, parent)) = stack.pop() else { return Err(format!("line {line}: end without a matching for or if")) };
                let body = std::mem::replace(&mut cur, parent);
                cur.push(match open {
                    Open::For(var, path, only, line) => Node::For { var, path, only, body, line },
                    Open::If { mut branches, cur_cond, .. } => {
                        let mut els = match cur_cond {
                            Some((p, not, cmp, ln)) => {
                                branches.push((p, not, cmp, ln, body));
                                Vec::new()
                            }
                            None => body,
                        };
                        while let Some((p, not, cmp, ln, then)) = branches.pop() {
                            els = vec![Node::If { path: p, not, cmp, then, els, line: ln }];
                        }
                        els.pop().unwrap()
                    }
                });
            }
            ["elif", ..] => return Err(format!("line {line}: unknown tag `elif`; did you mean `{{% else if ... %}}` (two words)?")),
            _ => return Err(format!("line {line}: cannot read `{{% {inner} %}}`; tags are for, if, if not, else, else if, end, include")),
        }
    }
    if let Some((open, _)) = stack.last() {
        let line = match open {
            Open::For(_, _, _, l) | Open::If { first_line: l, .. } => *l,
        };
        return Err(format!("line {line}: this block is never closed with {{% end %}}"));
    }
    Ok(cur)
}

/// How a condition is written, for a message.
const CONDITIONS: &str =
    "{% if field %}, {% if not field %}, {% if field == \"text\" %}, {% if field != 0 %}, {% if count > 0 %}, {% if field == other.field %}";

/// The words of a condition, a text in double or single quotes being one word with its quotes.
fn cond_words(src: &str, line: usize) -> Result<Vec<&str>, String> {
    let mut words = Vec::new();
    let mut rest = src.trim_start();
    while !rest.is_empty() {
        let end = if let Some(after) = rest.strip_prefix('"') {
            match after.find('"') {
                Some(at) => at + 2,
                None => return Err(format!("line {line}: a text in a condition is closed with a double quote: {{% if status == \"paid\" %}}")),
            }
        } else if let Some(after) = rest.strip_prefix('\'') {
            match after.find('\'') {
                Some(at) => at + 2,
                None => return Err(format!("line {line}: a text in a condition is closed with a matching quote: {{% if status == \"paid\" %}}")),
            }
        } else {
            rest.find(char::is_whitespace).unwrap_or(rest.len())
        };
        words.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Ok(words)
}

/// One side of a comparison: a value written in the view, or a field path.
fn operand(word: &str, line: usize) -> Result<Operand, String> {
    if let Some(text) = word.strip_prefix('"') {
        return Ok(Operand::Text(text.strip_suffix('"').unwrap_or(text).to_string()));
    }
    if let Some(text) = word.strip_prefix('\'') {
        return Ok(Operand::Text(text.strip_suffix('\'').unwrap_or(text).to_string()));
    }
    match word {
        "true" => return Ok(Operand::Bool(true)),
        "false" => return Ok(Operand::Bool(false)),
        _ => {}
    }
    let digits = word.strip_prefix('-').unwrap_or(word);
    if digits.starts_with(|c: char| c.is_ascii_digit()) {
        let number = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
        let parsed = match digits.split_once('.') {
            None if number(digits) => word.parse::<i64>().ok().map(Operand::Int),
            Some((whole, frac)) if number(whole) && number(frac) => word.parse::<f64>().ok().filter(|f| f.is_finite()).map(Operand::Float),
            _ => None,
        };
        return parsed.ok_or_else(|| {
            format!("line {line}: `{word}` is not a number a view can compare with (an integer of at most 19 digits, or one with a decimal point: 2.5)")
        });
    }
    path_of(word, line).map(Operand::Path)
}

/// The condition of an `{% if ... %}` tag: the field it asks about, whether it is negated
/// (`not`), and an optional comparison (`==`, `!=`, `<`, `<=`, `>`, `>=`).
fn condition(inner: &str, line: usize) -> Result<ParsedCond, String> {
    let words = cond_words(inner.strip_prefix("if").unwrap_or(inner), line)?;
    let cannot = |why: &str| format!("line {line}: cannot read `{{% {inner} %}}`; {why}");
    match words.as_slice() {
        [p] if !p.contains('=') && !p.contains('<') && !p.contains('>') => Ok((path_of(p, line)?, false, None)),
        ["not", p] => Ok((path_of(p, line)?, true, None)),
        [a, op @ ("==" | "!=" | "<" | "<=" | ">" | ">="), b] => {
            let op = match *op {
                "==" => CmpOp::Eq,
                "!=" => CmpOp::Ne,
                "<" => CmpOp::Lt,
                "<=" => CmpOp::Le,
                ">" => CmpOp::Gt,
                ">=" => CmpOp::Ge,
                _ => unreachable!(),
            };
            match (operand(a, line)?, operand(b, line)?) {
                (Operand::Path(a), b) => Ok((a, false, Some((op, b)))),
                (a, Operand::Path(b)) => Ok((b, false, Some((op.flip(), a)))),
                (a, b) => Err(cannot(&format!(
                    "`{}` and `{}` are both written in the view, so the answer never changes; compare a field with a value: {{% if status == \"paid\" %}}",
                    a.shown(),
                    b.shown()
                ))),
            }
        }
        [_, "=", _] => Err(cannot("a condition compares with `==` (or `!=`), not `=`: {% if status == \"paid\" %}")),
        ["not", _, "==" | "!=" | "<" | "<=" | ">" | ">=", _] => Err(cannot("write `!=` instead of `not ... ==`: {% if status != \"paid\" %}")),
        w if w.iter().any(|w| matches!(*w, "and" | "or" | "&&" | "||")) => {
            Err(cannot("a condition asks one thing; put one {% if %} inside another for `and`, or compute a bool in body.rs and add it to [output]"))
        }
        w if w.iter().any(|w| matches!(*w, "+" | "-" | "*" | "/")) => {
            Err(cannot("a view does no arithmetic; compute the value in body.rs and add it to [output]"))
        }
        _ => Err(cannot(&format!("a condition is one of {CONDITIONS}, with spaces around `==`, `!=`, `<`, `<=`, `>`, `>=`"))),
    }
}

fn resolve(cx: &Cx, path: &[String], scope: &Scope, line: usize) -> Result<(String, TTy), String> {
    let Some((_, expr, ty)) = scope.iter().rev().find(|(n, _, _)| *n == path[0]) else {
        let mut names: Vec<&str> = scope.iter().map(|(n, _, _)| n.as_str()).collect();
        names.dedup();
        let names = if names.is_empty() { "nothing (this partial was included without `with`)".to_string() } else { names.join(", ") };
        return Err(format!("line {line}: `{}` is not a field here; available: {names}", path[0]));
    };
    if expr == ACTOR {
        cx.actor.set(true);
    }
    let (mut expr, mut ty) = (expr.clone(), ty.clone());
    for (i, seg) in path.iter().enumerate().skip(1) {
        match &ty {
            TTy::Row(cols) => match cols.iter().find(|c| c.name == *seg) {
                Some(c) => {
                    expr = format!("{expr}.{seg}");
                    ty = TTy::Scalar(c.ty, c.nullable);
                }
                None => {
                    let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
                    return Err(format!("line {line}: `{}` has no column `{seg}`; columns: {}", path[0], names.join(", ")));
                }
            },
            TTy::Object(fields) => match fields.iter().find(|(n, _)| n == seg) {
                Some((_, fty)) => {
                    expr = format!("{expr}.{seg}");
                    ty = fty.clone();
                }
                None => {
                    let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
                    return Err(format!("line {line}: `{}` has no field `{seg}`; fields: {}", path[..i].join("."), names.join(", ")));
                }
            },
            TTy::OptRow(_) | TTy::OptObject(_) => {
                return Err(format!("line {line}: `{}` may be absent; wrap this in {{% if {} %}} ... {{% end %}}", path[..i].join("."), path[..i].join(".")));
            }
            TTy::Rows(_) | TTy::Objects(_) => {
                return Err(format!("line {line}: `{}` is a list; use {{% for row in {} %}}", path[..i].join("."), path[..i].join(".")));
            }
            TTy::List(_) => {
                return Err(format!(
                    "line {line}: `{}` is a list of plain values; use {{% for item in {} %}}{{{{ item }}}}{{% end %}}",
                    path[..i].join("."),
                    path[..i].join(".")
                ));
            }
            TTy::Scalar(..) | TTy::Html => return Err(format!("line {line}: `{}` is a plain value and has no `.{seg}`", path.join("."))),
            TTy::Query => {
                let name = path[i..].join(".");
                expr = format!("::kumi_rt::http::query_value({expr}, {})", lit(&name));
                ty = TTy::Scalar(Ty::Text, false);
                break;
            }
            TTy::Page(fields) => match fields {
                None => {
                    expr = String::new();
                    ty = TTy::Absent;
                    break;
                }
                Some(list) => match list.iter().find(|(n, _, _)| n == seg) {
                    Some((_, fexpr, fty)) => {
                        expr = fexpr.clone();
                        ty = fty.clone();
                    }
                    None => {
                        expr = String::new();
                        ty = TTy::Absent;
                        break;
                    }
                },
            },
            TTy::Absent => {
                expr = String::new();
                ty = TTy::Absent;
                break;
            }
            TTy::Form(fields, method) => {
                // The rest of the path is the field's name as the form has it: `title`, or a
                // place inside a nested field (`lines[0].sku`, `qs[q.idx].text`, `ship_to.zip`).
                let name = path[i..].join(".");
                if !fields.contains(&form_place(&name)) {
                    return Err(format!("line {line}: `{}` has no field `{name}`; the fields of the forms on this page: {}", path[0], fields.join(", ")));
                }
                let mut fmt_parts = String::new();
                let mut fmt_args: Vec<String> = Vec::new();
                for (si, seg) in path[i..].iter().enumerate() {
                    if si > 0 {
                        fmt_parts.push('.');
                    }
                    if let Some((head, rest)) = seg.split_once('[')
                        && let Some(idx) = rest.strip_suffix(']')
                    {
                        let idx = idx.trim();
                        if idx.bytes().all(|b| b.is_ascii_digit()) {
                            fmt_parts.push_str(seg);
                        } else {
                            let idx_path = path_of(idx, line)?;
                            let (idx_expr, idx_ty) = resolve(cx, &idx_path, scope, line)?;
                            if !matches!(idx_ty, TTy::Scalar(Ty::Int, false)) {
                                return Err(format!("line {line}: form index `[{idx}]` must be a non-optional int field"));
                            }
                            fmt_parts.push_str(head);
                            fmt_parts.push_str("[{}]");
                            fmt_args.push(idx_expr);
                        }
                    } else {
                        fmt_parts.push_str(seg);
                    }
                }
                if fmt_args.is_empty() {
                    expr = format!("{expr}.{method}({})", lit(&name));
                } else {
                    expr = format!("{expr}.{method}(&format!({}, {}))", lit(&fmt_parts), fmt_args.join(", "));
                }
                ty = TTy::Scalar(Ty::Text, false);
                break;
            }
        }
    }
    Ok((expr, ty))
}

fn lit(s: &str) -> String {
    format!("{s:?}")
}

/// A form field's name with the list indices left out: `lines[2].sku` and `lines[q.idx].sku`
/// both normalize to `lines[].sku`.
pub fn form_place(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut inside = false;
    for c in name.chars() {
        match c {
            '[' => {
                inside = true;
                out.push('[');
            }
            ']' => {
                inside = false;
                out.push(']');
            }
            _ if inside => {}
            c => out.push(c),
        }
    }
    out
}

/// The condition of `{% for var in rows where a = b %}`: a Rust expression that is true for the
/// rows the loop keeps. Both sides are plain values of one type, and one of them is a column of
/// the loop's own row. An absent value equals nothing, as in SQL.
fn keep(cx: &Cx, var: &str, a: &[String], b: &[String], scope: &Scope, line: usize) -> Result<String, String> {
    let how = format!("write it as {{% for {var} in ... where {var}.<column> = <a field outside the loop> %}}");
    if (a[0] == var) == (b[0] == var) {
        return Err(format!("line {line}: a `where` compares a column of `{var}` with a field outside the loop; {how}"));
    }
    let mut sides = Vec::new();
    for path in [a, b] {
        let (e, ty) = resolve(cx, path, scope, line)?;
        let TTy::Scalar(ty, opt) = ty else {
            return Err(format!("line {line}: `{}` is not a plain value, so a `where` cannot compare it; {how}", path.join(".")));
        };
        sides.push((e, ty, opt));
    }
    let ((ea, ta, oa), (eb, tb, ob)) = (&sides[0], &sides[1]);
    if !eq_compatible(*ta, *tb) {
        return Err(format!(
            "line {line}: a `where` compares values of one type, and `{}` is {} while `{}` is {}",
            a.join("."),
            ta.name(),
            b.join("."),
            tb.name()
        ));
    }
    Ok(match (oa, ob) {
        (false, false) => format!("{ea} == {eb}"),
        (true, false) => format!("{ea}.as_ref() == Some(&{eb})"),
        (false, true) => format!("Some(&{ea}) == {eb}.as_ref()"),
        (true, true) => format!("{ea}.is_some() && {ea} == {eb}"),
    })
}

/// The filters of `{{ value | filter }}`, and what each prints, for a message.
pub const FILTERS: &str = "money (int cents, as 1,234.50), date (an int of Unix milliseconds, a date or a datetime, as 2026-12-04 in UTC or [locale]), datetime (an int of Unix milliseconds or a datetime, as 2026-12-04 09:30 in UTC or [locale]), year (4-digit UTC year of an int ms, date or datetime, as 2026), iso (an int of Unix milliseconds or a datetime in full UTC ISO, as 2026-12-04T09:30:00.000Z), url (text, percent-encoded for a link), file_url (the id of a kept file, as its signed address), json_ld (json or text, unescaped JSON with </ and <!-- broken for <script type=\"application/ld+json\">), json_str (text/uuid/date/datetime, JSON-quoted and escaped for inline JSON-LD), markdown (text, rendered to XSS-safe HTML: headings, lists, tables, code, emphasis, and safe links), number (int or float, formatted with [locale] separators)";

/// The names of the filters `FILTERS` describes.
const FILTER_NAMES: [&str; 11] = ["money", "number", "date", "datetime", "year", "iso", "url", "file_url", "json_ld", "json_str", "markdown"];

/// The types a condition may compare: values that are equal or not as they are written.
fn comparable(ty: Ty) -> bool {
    matches!(ty, Ty::Text | Ty::Uuid | Ty::Int | Ty::Float | Ty::Bool)
}

/// True when two scalar types may be compared for equality in a view (`text` and `uuid`
/// share canonical string representation, so `form.<field>` compares cleanly against UUID columns).
fn eq_compatible(a: Ty, b: Ty) -> bool {
    a == b || matches!((a, b), (Ty::Text, Ty::Uuid) | (Ty::Uuid, Ty::Text))
}

/// The Rust condition of `{% if path <op> other %}`. Both sides are plain values of one type
/// (for `<`/`<=`/`>`/`>=`: numbers `int` or `float` only); an absent value equals nothing, so
/// `!=` is true for it and `==`/`<`/`<=`/`>`/`>=` are false.
fn comparison(cx: &Cx, path: &[String], op: CmpOp, other: &Operand, scope: &Scope, line: usize) -> Result<String, String> {
    let sym = op.symbol();
    let shown = format!("{} {sym} {}", path.join("."), other.shown());
    let plain = |path: &[String]| -> Result<(String, Ty, bool), String> {
        match resolve(cx, path, scope, line)? {
            (e, TTy::Scalar(ty, opt)) if comparable(ty) => Ok((e, ty, opt)),
            (_, TTy::Scalar(ty, _)) => Err(format!(
                "line {line}: `{shown}` compares {} `{}`, and a view compares only text, int, float, bool and uuid values; compute the answer in body.rs and add a bool to [output]",
                ty.name(),
                path.join(".")
            )),
            _ => Err(format!(
                "line {line}: `{}` is not a plain value, so `{shown}` cannot compare it; compare one of its columns, or ask {{% if {} %}} whether it holds anything",
                path.join("."),
                path.join(".")
            )),
        }
    };
    let (e, ty, opt) = plain(path)?;
    if op.is_ordering() && !matches!(ty, Ty::Int | Ty::Float) {
        return Err(format!("line {line}: `{shown}` orders {} `{}`; `<`, `<=`, `>`, `>=` compare numbers (int or float) only", ty.name(), path.join(".")));
    }
    let copy = matches!(ty, Ty::Int | Ty::Float | Ty::Bool);
    let cond = match other {
        Operand::Path(b) => {
            let (eb, tb, ob) = plain(b)?;
            if !eq_compatible(ty, tb) {
                return Err(format!(
                    "line {line}: `{shown}` compares values of two types, `{}` is {} and `{}` is {}; compare values of one type",
                    path.join("."),
                    ty.name(),
                    b.join("."),
                    tb.name()
                ));
            }
            if op.is_ordering() {
                return Ok(match (opt, ob) {
                    (false, false) => format!("{e} {sym} {eb}"),
                    (true, false) => format!("{e}.is_some_and(|_a| _a {sym} {eb})"),
                    (false, true) => format!("{eb}.is_some_and(|_b| {e} {sym} _b)"),
                    (true, true) => format!("matches!(({e}, {eb}), (Some(_a), Some(_b)) if _a {sym} _b)"),
                });
            }
            match (opt, ob, copy) {
                (false, false, _) => format!("{e} == {eb}"),
                (true, false, true) => format!("{e} == Some({eb})"),
                (false, true, true) => format!("Some({e}) == {eb}"),
                (true, false, false) => format!("{e}.as_deref() == Some(&*{eb})"),
                (false, true, false) => format!("Some(&*{e}) == {eb}.as_deref()"),
                (true, true, _) => format!("{e}.is_some() && {e} == {eb}"),
            }
        }
        written => {
            let want = match (ty, written) {
                (Ty::Text | Ty::Uuid, Operand::Text(t)) => lit(t),
                (Ty::Int, Operand::Int(n)) => n.to_string(),
                (Ty::Float, Operand::Int(n)) => format!("{:?}", *n as f64),
                (Ty::Float, Operand::Float(f)) => format!("{f:?}"),
                (Ty::Bool, Operand::Bool(b)) => b.to_string(),
                _ => {
                    let like = match ty {
                        Ty::Text | Ty::Uuid => "text in double quotes (\"paid\")",
                        Ty::Int => "an integer (3)",
                        Ty::Float => "a number (2.5)",
                        _ => "true or false",
                    };
                    return Err(format!(
                        "line {line}: `{shown}` compares {} `{}` with {}, which is never equal; compare it with {like}",
                        ty.name(),
                        path.join("."),
                        match written {
                            Operand::Text(_) => "a text",
                            Operand::Int(_) => "an integer",
                            Operand::Float(_) => "a number with a decimal point",
                            _ => "a bool",
                        }
                    ));
                }
            };
            if op.is_ordering() {
                return Ok(if opt { format!("{e}.is_some_and(|_a| _a {sym} {want})") } else { format!("{e} {sym} {want}") });
            }
            match (opt, ty) {
                // `flag == true` is `flag`, and `flag != true` is `!flag`.
                (false, Ty::Bool) => return Ok(if (want == "true") != (op == CmpOp::Ne) { e } else { format!("!{e}") }),
                (false, _) => format!("{e} == {want}"),
                (true, Ty::Text | Ty::Uuid) => format!("{e}.as_deref() == Some({want})"),
                (true, _) => format!("{e} == Some({want})"),
            }
        }
    };
    Ok(if op == CmpOp::Ne { format!("!({cond})") } else { cond })
}

/// What to do about a view that does not compile (`E020`), for the page `page` (`shard/name`),
/// given the actions of its shard: when the view names a form's state that no action shows
/// again, the key to add and where.
pub fn view_fix(err: &str, page: &str, actions: &[&str]) -> String {
    // The view itself named `form`, `invalid` or `form_error`, and the page holds no form (in
    // a partial they are never visible, whatever the page holds).
    let unknown = |name: &str| err.contains(&format!("`{name}` is not a field here")) && !err.contains("in partials/");
    if !FORM_NAMES.iter().any(|n| unknown(n)) {
        return "fix that line of view.html; it can print the fields of [output], a column of a row inside {% for row in rows %} or {% if row %}, and what a partial is given ({% include \"file.html\" with value %})".to_string();
    }
    let shard = page.split('/').next().unwrap_or(page);
    let which = match actions {
        [] => format!("(an action in scripts/{shard}/; there is none yet)"),
        [one] => format!("(scripts/{one}/spec.toml, the action of shard `{shard}`)"),
        many => format!("(one of scripts/{}/spec.toml)", many.join("/spec.toml, scripts/")),
    };
    format!(
        "add form = \"{page}\" to the spec.toml of the action this page's form posts to {which}; then form.<field>, invalid.<field> and form_error hold what was typed and why it was refused when that post fails. Without such an action, take form, invalid and form_error out of the view"
    )
}

/// Emit Rust statements appending to `s: String`, for a template that includes no partial.
#[cfg(test)]
pub fn compile(nodes: &[Node], scope: &mut Scope, out: &mut String, depth: usize) -> Result<(), String> {
    compile_in(&Cx::new(&BTreeMap::new()), nodes, scope, out, depth)
}

/// The deepest partials may include each other. Deeper is taken for a circle.
const MAX_PARTIALS: usize = 8;

/// Error pages have their own small renderer. Inline includes before checking its
/// vocabulary, preserving all other tags verbatim. Bound repeated expansion as
/// well as depth, since a partial can include another more than once.
pub fn expand_error(
    src: &str,
    partials: &std::collections::BTreeMap<String, String>,
    direct: &mut std::collections::BTreeSet<String>,
) -> Result<String, String> {
    struct Expansion<'a> {
        partials: &'a std::collections::BTreeMap<String, String>,
        direct: &'a mut std::collections::BTreeSet<String>,
        out: String,
        count: usize,
    }
    impl Expansion<'_> {
        fn append(&mut self, src: &str, depth: usize) -> Result<(), String> {
            let mut rest = src;
            while let Some(at) = rest.find("{%") {
                let Some(end) = rest[at + 2..].find("%}").map(|n| at + n + 4) else { break };
                let tag = rest[at + 2..end - 2].trim();
                if tag.split_whitespace().next() == Some("include") {
                    let line = 1 + src[..src.len() - rest.len() + at].matches('\n').count();
                    let Node::Include { file, with: IncludeWith::None, .. } = parse_include(tag, line)? else {
                        return Err("include an error partial without `with`: it shares message, status, code and back".into());
                    };
                    if depth == 0 {
                        self.direct.insert(file.clone());
                    }
                    if depth >= MAX_PARTIALS {
                        return Err(format!("partial cycle or more than {MAX_PARTIALS} nested includes at {file}"));
                    }
                    self.count += 1;
                    if self.count > 4096 {
                        return Err("too many includes in the error page".into());
                    }
                    let body = self.partials.get(&file).ok_or_else(|| format!("missing partial partials/{file}"))?;
                    self.out.push_str(&rest[..at]);
                    self.append(body, depth + 1)?;
                } else {
                    self.out.push_str(&rest[..end]);
                }
                rest = &rest[end..];
            }
            self.out.push_str(rest);
            if self.out.len() > 8 * 1024 * 1024 {
                return Err("expanded error page exceeds 8 MiB".into());
            }
            Ok(())
        }
    }
    let mut expansion = Expansion { partials, direct, out: String::new(), count: 0 };
    expansion.append(src, 0)?;
    Ok(expansion.out)
}

fn parse_include(inner: &str, line: usize) -> Result<Node, String> {
    let usage = "a partial is included as {% include \"card.html\" with card %}, {% include \"pager.html\" with range=page_range, tone=\"warn\" %}, or {% include \"footer.html\" %}";
    let rest = inner
        .strip_prefix("include")
        .map(str::trim_start)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("line {line}: cannot read `{{% {inner} %}}`; {usage}"))?;
    let (file_tok, after_file) = if let Some(after_q) = rest.strip_prefix('"') {
        let Some(end) = after_q.find('"') else {
            return Err(format!("line {line}: cannot read `{{% {inner} %}}`; the partial name is not closed with a double quote"));
        };
        (&rest[..end + 2], after_q[end + 1..].trim())
    } else {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        (&rest[..end], rest[end..].trim())
    };
    let file = partial_file(file_tok, line)?;
    if after_file.is_empty() {
        return Ok(Node::Include { file, with: IncludeWith::None, line });
    }
    let args_raw = after_file
        .strip_prefix("with")
        .filter(|s| s.starts_with(char::is_whitespace))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("line {line}: cannot read `{{% {inner} %}}`; {usage}"))?;
    let parts = split_include_args(args_raw, line)?;
    let has_named = parts.iter().any(|p| find_unquoted_eq(p).is_some());
    if !has_named {
        if parts.len() != 1 {
            return Err(format!(
                "line {line}: cannot read `{{% {inner} %}}`; multiple values passed to a partial need names: {{% include \"{file}\" with a=first, b=second %}}"
            ));
        }
        return Ok(Node::Include { file, with: IncludeWith::One(parse_include_arg(parts[0], line)?), line });
    }
    let mut pairs: Vec<(String, IncludeArg)> = Vec::with_capacity(parts.len());
    for part in parts {
        let Some(eq) = find_unquoted_eq(part) else {
            return Err(format!("line {line}: cannot read `{part}` in `{{% {inner} %}}`; when passing named values, write every argument as `name=value`"));
        };
        let key = part[..eq].trim();
        let val = part[eq + 1..].trim();
        if !crate::spec::is_ident(key) {
            return Err(format!("line {line}: invalid partial argument name `{key}`; use lower-case letters, digits and underscores"));
        }
        if pairs.iter().any(|(k, _)| k == key) {
            return Err(format!("line {line}: duplicate partial argument `{key}` in `{{% {inner} %}}`"));
        }
        if val.is_empty() {
            return Err(format!("line {line}: missing value after `{key}=` in `{{% {inner} %}}`"));
        }
        pairs.push((key.to_string(), parse_include_arg(val, line)?));
    }
    Ok(Node::Include { file, with: IncludeWith::Named(pairs), line })
}

fn split_include_args(s: &str, line: usize) -> Result<Vec<&str>, String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut in_str = false;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 2,
            b'"' => {
                in_str = !in_str;
                i += 1;
            }
            b',' if !in_str => {
                let seg = s[start..i].trim();
                if seg.is_empty() {
                    return Err(format!("line {line}: empty argument near `,` in include tag"));
                }
                out.push(seg);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if in_str {
        return Err(format!("line {line}: string literal in include tag is not closed with a double quote"));
    }
    let tail = s[start..].trim();
    if tail.is_empty() {
        return Err(format!("line {line}: trailing `,` in include tag"));
    }
    out.push(tail);
    Ok(out)
}

fn find_unquoted_eq(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut in_str = false;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 2,
            b'"' => {
                in_str = !in_str;
                i += 1;
            }
            b'=' if !in_str => return Some(i),
            _ => i += 1,
        }
    }
    None
}

fn parse_include_arg(raw: &str, line: usize) -> Result<IncludeArg, String> {
    if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => return Err(format!("line {line}: unfinished escape in `{raw}`")),
                }
            } else if c == '"' {
                return Err(format!("line {line}: unexpected `\"` inside `{raw}`"));
            } else {
                out.push(c);
            }
        }
        return Ok(IncludeArg::Str(out));
    }
    if raw == "true" {
        return Ok(IncludeArg::Bool(true));
    }
    if raw == "false" {
        return Ok(IncludeArg::Bool(false));
    }
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return raw.parse::<i64>().map(IncludeArg::Int).map_err(|_| format!("line {line}: `{raw}` is not a 64-bit integer"));
    }
    Ok(IncludeArg::Path(path_of(raw, line)?))
}

fn eval_include_arg(cx: &Cx, arg: &IncludeArg, scope: &Scope, line: usize) -> Result<(String, TTy), String> {
    match arg {
        IncludeArg::Path(path) => resolve(cx, path, scope, line),
        IncludeArg::Str(s) => Ok((lit(s), TTy::Scalar(Ty::Text, false))),
        IncludeArg::Int(n) => Ok((format!("{n}i64"), TTy::Scalar(Ty::Int, false))),
        IncludeArg::Bool(b) => Ok((if *b { "true" } else { "false" }.to_string(), TTy::Scalar(Ty::Bool, false))),
    }
}

/// True when any expression or loop inside `nodes` reads `loop.*` (index, first, last).
fn uses_loop(nodes: &[Node]) -> bool {
    let path_uses = |p: &[String]| p.first().is_some_and(|s| s == "loop") || p.iter().any(|s| s.contains("[loop."));
    nodes.iter().any(|n| match n {
        Node::Text(_) => false,
        Node::Expr { path, .. } => path_uses(path),
        Node::Include { with, .. } => match with {
            IncludeWith::None => false,
            IncludeWith::One(IncludeArg::Path(p)) => path_uses(p),
            IncludeWith::One(_) => false,
            IncludeWith::Named(pairs) => pairs.iter().any(|(_, a)| matches!(a, IncludeArg::Path(p) if path_uses(p))),
        },
        Node::If { path, cmp, then, els, .. } => {
            path_uses(path) || matches!(cmp, Some((_, Operand::Path(b))) if path_uses(b)) || uses_loop(then) || uses_loop(els)
        }
        Node::For { path, only, .. } => path_uses(path) || only.as_ref().is_some_and(|(a, b)| path_uses(a) || path_uses(b)),
    })
}

/// Emit Rust statements appending to `s: String`.
pub fn compile_in(cx: &Cx, nodes: &[Node], scope: &mut Scope, out: &mut String, depth: usize) -> Result<(), String> {
    let pad = "    ".repeat(depth);
    for n in nodes {
        match n {
            Node::Text(t) => out.push_str(&format!("{pad}s.push_str({});\n", lit(t))),
            Node::Include { file, with, line } => {
                let Some(src) = cx.partials.get(file) else {
                    let have: Vec<&str> = cx.partials.keys().map(String::as_str).collect();
                    let have =
                        if have.is_empty() { "the app has no partials/ folder with .html files".to_string() } else { format!("partials: {}", have.join(", ")) };
                    return Err(format!("line {line}: there is no partial `{file}`; {have}"));
                };
                let name = file.trim_end_matches(".html");
                let mut inner: Scope = Vec::new();
                match with {
                    IncludeWith::None => {}
                    IncludeWith::One(arg) => {
                        let (e, ty) = eval_include_arg(cx, arg, scope, *line)?;
                        inner.push((name.to_string(), e, ty));
                    }
                    IncludeWith::Named(pairs) => {
                        for (k, arg) in pairs {
                            let (e, ty) = eval_include_arg(cx, arg, scope, *line)?;
                            inner.push((k.clone(), e, ty));
                        }
                    }
                }
                if cx.depth.get() >= MAX_PARTIALS {
                    return Err(format!(
                        "line {line}: partials include each other more than {MAX_PARTIALS} deep (`{file}` again?); a partial cannot include itself"
                    ));
                }
                cx.depth.set(cx.depth.get() + 1);
                let done = parse(src).and_then(|nodes| compile_in(cx, &nodes, &mut inner, out, depth));
                cx.depth.set(cx.depth.get() - 1);
                done.map_err(|e| {
                    let given = match with {
                        IncludeWith::None => "given nothing".to_string(),
                        IncludeWith::One(arg) => format!("given `{}` as `{name}`", arg.shown()),
                        IncludeWith::Named(pairs) => {
                            let list: Vec<String> = pairs.iter().map(|(k, a)| format!("{k}={}", a.shown())).collect();
                            format!("given {}", list.join(", "))
                        }
                    };
                    format!("line {line}: in partials/{file} ({given}): {e}")
                })?;
            }
            Node::Expr { path, filter, line, at } => {
                let (e, ty) = resolve(cx, path, scope, *line)?;
                if matches!(ty, TTy::Absent) {
                    if let Some(f) = filter.as_deref()
                        && !FILTER_NAMES.contains(&f)
                    {
                        return Err(format!("line {line}: there is no filter `{f}`; the filters: {FILTERS}"));
                    }
                    continue;
                }
                if matches!(ty, TTy::Html) {
                    if let Some(f) = filter {
                        return Err(format!("line {line}: `{}` is HTML already and takes no filter (`{f}`)", path.join(".")));
                    }
                    out.push_str(&format!("{pad}s.push_str(&{e});\n"));
                    continue;
                }
                let TTy::Scalar(ty, opt) = ty else {
                    return Err(format!("line {line}: `{}` is not a plain value; use a column of it, or a for/if block", path.join(".")));
                };
                if let Some(why) = misplaced(*at, filter.as_deref(), ty, cx.depth.get() > 0) {
                    return Err(format!("line {line}: `{}` {why}", path.join(".")));
                }
                let v = if opt { "(*v)".to_string() } else { e.clone() };
                let emit = match (filter.as_deref(), ty) {
                    (None, Ty::Int) => format!("kumi_rt::fmt::int_into(&mut s, {v});"),
                    (None, Ty::Float) => format!("kumi_rt::fmt::float_into(&mut s, {v});"),
                    (None, Ty::Text | Ty::Uuid | Ty::Json) => format!("kumi_rt::fmt::esc(&mut s, &{v});"),
                    (None, Ty::Bool) => format!("s.push_str(if {v} {{ \"true\" }} else {{ \"false\" }});"),
                    (Some("money"), Ty::Int) => format!("kumi_rt::fmt::money_into(&mut s, {v});"),
                    (Some("number"), Ty::Int) => format!("kumi_rt::fmt::number_into(&mut s, {v});"),
                    (Some("number"), Ty::Float) => format!("kumi_rt::fmt::float_locale_into(&mut s, {v});"),
                    (Some("date"), Ty::Int) => format!("kumi_rt::fmt::date_into(&mut s, {v});"),
                    (Some("datetime"), Ty::Int) => format!("kumi_rt::fmt::datetime_into(&mut s, {v});"),
                    (Some("year"), Ty::Int) => format!("kumi_rt::fmt::year_into(&mut s, {v});"),
                    (Some("url"), Ty::Text | Ty::Uuid) => format!("kumi_rt::fmt::url_into(&mut s, &{v});"),
                    (Some("json_ld"), Ty::Json | Ty::Text) => format!("kumi_rt::fmt::json_ld(&mut s, &{v});"),
                    (Some("json_str"), Ty::Text | Ty::Uuid) => format!("kumi_rt::fmt::json_str_into(&mut s, &{v});"),
                    (Some("json_str"), Ty::Date | Ty::DateTime) => format!("kumi_rt::fmt::json_str_into(&mut s, &{v}.to_string());"),
                    (Some("markdown"), Ty::Text) => format!("kumi_rt::fmt::markdown_into(&mut s, &{v});"),
                    // The signed address of a kept file, by its id.
                    (Some("file_url"), Ty::Int) => format!("kumi_rt::fmt::esc(&mut s, &kumi_rt::files::url({v}));"),
                    // A file is an input of an action: no output holds one, so no view prints one.
                    (None, Ty::File | Ty::Nested) => String::new(),
                    // A date prints as 2026-12-04, a time as 2026-12-04 09:30 (UTC or [locale]); `iso` is always UTC ISO.
                    (None | Some("date"), Ty::Date) => format!("kumi_rt::time::date_into(&mut s, {v});"),
                    (Some("year"), Ty::Date | Ty::DateTime) => format!("kumi_rt::fmt::int_into(&mut s, {v}.year());"),
                    (None | Some("datetime"), Ty::DateTime) => format!("kumi_rt::time::datetime_into(&mut s, {v});"),
                    (Some("date"), Ty::DateTime) => format!("kumi_rt::time::datetime_date_into(&mut s, {v});"),
                    (Some("iso"), Ty::Int) => format!("kumi_rt::time::iso_into(&mut s, kumi_rt::time::DateTime::from_ms({v}));"),
                    (Some("iso"), Ty::DateTime) => format!("kumi_rt::time::iso_into(&mut s, {v});"),
                    (Some(f), _) if !FILTER_NAMES.contains(&f) => {
                        return Err(format!("line {line}: there is no filter `{f}`; the filters: {FILTERS}"));
                    }
                    (Some(f), _) => {
                        return Err(format!("line {line}: filter `{f}` does not apply to {} `{}`; the filters: {FILTERS}", ty.name(), path.join(".")));
                    }
                };
                if opt {
                    out.push_str(&format!("{pad}if let Some(v) = &{e} {{ {emit} }}\n"));
                } else {
                    out.push_str(&format!("{pad}{emit}\n"));
                }
            }
            Node::For { var, path, only, body, line } => {
                let (e, ty) = resolve(cx, path, scope, *line)?;
                // A row of a list of rows, an object of a list of objects, or a plain value.
                let item = match ty {
                    TTy::Rows(cols) => (format!("v_{var}"), TTy::Row(cols)),
                    TTy::Objects(fields) => (format!("v_{var}"), TTy::Object(fields)),
                    TTy::List(item) => (format!("(*v_{var})"), TTy::Scalar(item, false)),
                    _ => return Err(format!("line {line}: `{}` is not a list", path.join("."))),
                };
                scope.push((var.clone(), item.0, item.1));
                let cond_opt = match only {
                    Some((a, b)) => match keep(cx, var, a, b, scope, *line) {
                        Ok(c) => Some(c),
                        Err(e) => {
                            scope.pop();
                            return Err(e);
                        }
                    },
                    None => None,
                };
                if uses_loop(body) {
                    let loop_ty = TTy::Object(vec![
                        ("index".into(), TTy::Scalar(Ty::Int, false)),
                        ("first".into(), TTy::Scalar(Ty::Bool, false)),
                        ("last".into(), TTy::Scalar(Ty::Bool, false)),
                    ]);
                    let loop_var = format!("_kumi_loop_{depth}");
                    scope.push(("loop".into(), loop_var.clone(), loop_ty));
                    if let Some(cond) = cond_opt {
                        out.push_str(&format!(
                            "{pad}{{\n{pad}    let _kumi_kept_{depth}: Vec<_> = (&{e}).iter().filter(|&v_{var}| {cond}).collect();\n{pad}    let _kumi_len_{depth} = _kumi_kept_{depth}.len();\n{pad}    for (_kumi_i_{depth}, v_{var}) in _kumi_kept_{depth}.into_iter().enumerate() {{\n{pad}        let {loop_var} = kumi_rt::fmt::LoopMeta {{ index: _kumi_i_{depth} as i64, first: _kumi_i_{depth} == 0, last: _kumi_i_{depth} + 1 == _kumi_len_{depth} }};\n"
                        ));
                    } else {
                        out.push_str(&format!(
                            "{pad}{{\n{pad}    let _kumi_len_{depth} = (&{e}).len();\n{pad}    for (_kumi_i_{depth}, v_{var}) in (&{e}).iter().enumerate() {{\n{pad}        let {loop_var} = kumi_rt::fmt::LoopMeta {{ index: _kumi_i_{depth} as i64, first: _kumi_i_{depth} == 0, last: _kumi_i_{depth} + 1 == _kumi_len_{depth} }};\n"
                        ));
                    }
                    let done = compile_in(cx, body, scope, out, depth + 2);
                    scope.pop();
                    scope.pop();
                    done?;
                    out.push_str(&format!("{pad}    }}\n{pad}}}\n"));
                } else {
                    out.push_str(&format!("{pad}for v_{var} in &{e} {{\n"));
                    if let Some(cond) = cond_opt {
                        out.push_str(&format!("{pad}    if !({cond}) {{\n{pad}        continue;\n{pad}    }}\n"));
                    }
                    let done = compile_in(cx, body, scope, out, depth + 1);
                    scope.pop();
                    done?;
                    out.push_str(&format!("{pad}}}\n"));
                }
            }
            Node::If { path, cmp: Some((op, other)), then, els, line, .. } => {
                let lhs_absent = matches!(resolve(cx, path, scope, *line)?, (_, TTy::Absent));
                let rhs_absent = match other {
                    Operand::Path(b) => matches!(resolve(cx, b, scope, *line)?, (_, TTy::Absent)),
                    _ => false,
                };
                if lhs_absent || rhs_absent {
                    // An absent `page.<field>` equals nothing (`!=` is true; `==`, `<`, `<=`, `>`, `>=` are false).
                    if *op == CmpOp::Ne {
                        compile_in(cx, then, scope, out, depth)?;
                    } else {
                        compile_in(cx, els, scope, out, depth)?;
                    }
                    continue;
                }
                let cond = comparison(cx, path, *op, other, scope, *line)?;
                out.push_str(&format!("{pad}if {cond} {{\n"));
                compile_in(cx, then, scope, out, depth + 1)?;
                if !els.is_empty() {
                    out.push_str(&format!("{pad}}} else {{\n"));
                    compile_in(cx, els, scope, out, depth + 1)?;
                }
                out.push_str(&format!("{pad}}}\n"));
            }
            Node::If { path, not, cmp: None, then, els, line } => {
                let (e, ty) = resolve(cx, path, scope, *line)?;
                if matches!(ty, TTy::Absent) {
                    if *not {
                        compile_in(cx, then, scope, out, depth)?;
                    } else {
                        compile_in(cx, els, scope, out, depth)?;
                    }
                    continue;
                }
                let mut bound_var: Option<String> = None;
                let cond = match (&ty, not) {
                    (TTy::OptRow(cols), false) => {
                        let b = format!("v_{}", path.join("_"));
                        scope.push((path[0].clone(), b.clone(), TTy::Row(cols.clone())));
                        bound_var = Some(b.clone());
                        format!("let Some({b}) = &{e}")
                    }
                    (TTy::OptObject(fields), false) => {
                        let b = format!("v_{}", path.join("_"));
                        scope.push((path.last().cloned().unwrap_or_else(|| path[0].clone()), b.clone(), TTy::Object(fields.clone())));
                        bound_var = Some(b.clone());
                        format!("let Some({b}) = &{e}")
                    }
                    (TTy::OptRow(_) | TTy::OptObject(_), true) => format!("{e}.is_none()"),
                    (TTy::Scalar(_, true), false) => format!("{e}.is_some()"),
                    (TTy::Scalar(_, true), true) => format!("{e}.is_none()"),
                    (TTy::Scalar(Ty::Bool, false), false) => e.clone(),
                    (TTy::Scalar(Ty::Bool, false), true) => format!("!{e}"),
                    (TTy::Scalar(Ty::Int, false), false) => format!("{e} != 0"),
                    (TTy::Scalar(Ty::Int, false), true) => format!("{e} == 0"),
                    (TTy::Scalar(Ty::Float, false), false) => format!("{e} != 0.0"),
                    (TTy::Scalar(Ty::Float, false), true) => format!("{e} == 0.0"),
                    (TTy::Scalar(Ty::Text, false), false) | (TTy::Rows(_), false) | (TTy::Objects(_), false) | (TTy::List(_), false) | (TTy::Html, false) => {
                        format!("!{e}.is_empty()")
                    }
                    (TTy::Scalar(Ty::Text, false), true) | (TTy::Rows(_), true) | (TTy::Objects(_), true) | (TTy::List(_), true) | (TTy::Html, true) => {
                        format!("{e}.is_empty()")
                    }
                    (TTy::Row(_) | TTy::Object(_), _) | (TTy::Scalar(Ty::Date | Ty::DateTime | Ty::Uuid | Ty::Json | Ty::File | Ty::Nested, false), _) => {
                        return Err(format!("line {line}: `{}` is always present, so this `if` is not needed", path.join(".")));
                    }
                    (TTy::Form(..), _) => {
                        return Err(format!(
                            "line {line}: `{0}` is a form's fields; ask about one of them ({{% if {0}.<field> %}}), or about `form_error`",
                            path.join(".")
                        ));
                    }
                    (TTy::Query, _) => {
                        return Err(format!("line {line}: `query` is the request's query parameters; ask about one of them ({{% if query.<name> %}})"));
                    }
                    (TTy::Page(_), _) => {
                        return Err(format!("line {line}: `page` is the page's output fields; ask about one of them ({{% if page.<field> %}})"));
                    }
                    (TTy::Absent, _) => unreachable!(),
                };
                out.push_str(&format!("{pad}if {cond} {{\n"));
                if let Some(ref b) = bound_var {
                    // A block that asks only whether the row is there names none of its
                    // columns: the binding is then unused, and the compiler would say so.
                    out.push_str(&format!("{pad}    let _ = {b};\n"));
                }
                let done = compile_in(cx, then, scope, out, depth + 1);
                if bound_var.is_some() {
                    scope.pop();
                }
                done?;
                if !els.is_empty() {
                    out.push_str(&format!("{pad}}} else {{\n"));
                    compile_in(cx, els, scope, out, depth + 1)?;
                }
                out.push_str(&format!("{pad}}}\n"));
            }
        }
    }
    Ok(())
}

/// True when a page's `title` holds a tag, so that it is a template and not a fixed text.
pub fn has_tags(title: &str) -> bool {
    title.contains("{{") || title.contains("{%")
}

/// A title's own text is plain text, where a view's own text is HTML: escape it, once, here.
fn escape_text(nodes: &mut [Node]) {
    for n in nodes {
        match n {
            Node::Text(t) => {
                let mut out = String::with_capacity(t.len() + 8);
                kumi_rt::fmt::esc(&mut out, t);
                *t = out;
            }
            // A title is one text: a `<` in it opens no tag.
            Node::Expr { at, .. } => *at = Place::Text,
            Node::Include { .. } => {}
            Node::For { body, .. } => escape_text(body),
            Node::If { then, els, .. } => {
                escape_text(then);
                escape_text(els);
            }
        }
    }
}

/// Compile a page's `title` to Rust statements appending to `s: String`. The language and the
/// checks are those of `view.html`; what a tag prints is escaped at run time by the same
/// function, and the text around the tags is escaped here, as a title without tags is.
pub fn compile_title(src: &str, scope: &mut Scope, out: &mut String, depth: usize) -> Result<(), String> {
    // A title is one line of text: it includes no partial.
    compile_in(&Cx::new(&BTreeMap::new()), &parse_title(src)?, scope, out, depth)
}

/// A title parsed, with its own text escaped: what `compile_title` compiles.
pub fn parse_title(src: &str) -> Result<Vec<Node>, String> {
    let mut nodes = parse(src)?;
    escape_text(&mut nodes);
    Ok(nodes)
}

/// What a title (or a view) can print from this scope, for a fix line: `paid`, `invoice.id`, ...
pub fn printable(scope: &Scope) -> String {
    let mut names = Vec::new();
    for (name, _, ty) in scope {
        match ty {
            TTy::Scalar(..) => names.push(format!("{{{{ {name} }}}}")),
            TTy::Row(cols) => names.extend(cols.iter().map(|c| format!("{{{{ {name}.{} }}}}", c.name))),
            TTy::OptRow(cols) => {
                names.extend(cols.first().map(|c| format!("{{% if {name} %}}{{{{ {name}.{} }}}}{{% end %}} (and its other columns)", c.name)));
            }
            TTy::Object(fields) => {
                names.extend(fields.iter().filter(|(_, t)| matches!(t, TTy::Scalar(..))).map(|(f, _)| format!("{{{{ {name}.{f} }}}}")));
            }
            TTy::OptObject(fields) => {
                names.extend(
                    fields
                        .iter()
                        .find(|(_, t)| matches!(t, TTy::Scalar(..)))
                        .map(|(f, _)| format!("{{% if {name} %}}{{{{ {name}.{f} }}}}{{% end %}} (and its other fields)")),
                );
            }
            TTy::Rows(_) | TTy::Objects(_) | TTy::List(_) | TTy::Html | TTy::Form(..) | TTy::Query | TTy::Page(_) | TTy::Absent => {}
        }
    }
    if names.is_empty() { "nothing: [output] has no plain value and no single row".to_string() } else { names.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_openers_skip_literal_braces_and_keep_source_lines() {
        let nodes = parse("π { color: red }\n{# {{ ignored }} #}{{ a }}{% if a %}x{% end %}{").unwrap();
        assert!(matches!(
            nodes.as_slice(),
            [Node::Text(literal), Node::Expr { line: 2, .. }, Node::If { line: 2, .. }, Node::Text(end)]
                if literal == "π { color: red }\n" && end == "{"
        ));
        assert!(parse("{ nope }\n{# text #}\n{{").unwrap_err().contains("line 3"));
    }

    #[test]
    fn an_expression_knows_where_in_the_page_it_stands() {
        fn places(nodes: &[Node], out: &mut Vec<Place>) {
            for n in nodes {
                match n {
                    Node::Expr { at, .. } => out.push(*at),
                    Node::For { body, .. } => places(body, out),
                    Node::If { then, els, .. } => {
                        places(then, out);
                        places(els, out);
                    }
                    _ => {}
                }
            }
        }
        use Place::*;
        for (src, want) in [
            ("{{ x }} a < b {{ x }} a <3 {{ x }}", vec![Text, Text, Text]),
            ("<a title={{ x }}>{{ x }}</a>", vec![Bare, Text]),
            ("<a title = {{ x }} href=/a/{{ x }} {{ x }}>{{ x }}", vec![Bare, Bare, Tag, Text]),
            ("<a title=\"a > b {{ x }}\" b='\"{{ x }}'>{{ x }}", vec![Tag, Tag, Text]),
            ("<a title={{ x }}{{ x }}/{{ x }}>", vec![Bare, Bare, Bare]),
            ("<{{ x }} a={{ x }}>", vec![Text, Text]),
            ("<img src=/a/{{ x }}/>{{ x }}<br/>{{ x }}", vec![Bare, Text, Text]),
            ("<!-- <a b={{ x }} -->{{ x }}", vec![Script, Text]),
            ("<SCRIPT type=\"a\">if (a<b) \"</p>\" {{ x }}</Script>{{ x }}", vec![Script, Text]),
            ("<textarea><a b={{ x }}</textarea>{{ x }}", vec![Text, Text]),
            // Each branch begins where its block did.
            ("<a {% if x %}b=\"{{ x }}\"{% else if y %}c={{ x }}{% else %}d='{{ x }}'{% end %}>{{ x }}", vec![Tag, Bare, Tag, Text]),
            ("{% if x %}<a href=\"{% else %}<b title=\"{% end %}{{ x }}\">{{ x }}", vec![Tag, Text]),
            ("<ul>{% for t in ts %}<li id={{ t }}>{{ t }}</li>{% end %}</ul>{{ x }}", vec![Bare, Text, Text]),
        ] {
            let mut got = Vec::new();
            places(&parse(src).unwrap(), &mut got);
            assert_eq!(got, want, "{src}");
        }
    }

    /// `{%}`: the opening and the closing mark share a character. It was read as a tag of
    /// minus one characters, and the checker stopped with a panic (found by the spec fuzz
    /// target when its generated views changed).
    #[test]
    fn a_tag_whose_marks_overlap_is_a_tag_that_is_never_closed() {
        for src in ["{%}", "a {%} b", "{%}{% end %}", "{{}", "<p>{%}</p>\n{{ x }}"] {
            assert!(parse(src).is_err_and(|e| e.contains("never closed") || e.contains("line")), "{src}");
        }
        // Tags as they are written are still read.
        assert!(parse("{{ x }}").is_ok());
        assert!(parse("{% if x %}y{% end %}").is_ok());
    }

    #[test]
    fn a_title_is_the_same_language_with_its_own_text_escaped() {
        let cols = vec![Col { name: "id".into(), ty: Ty::Int, nullable: false }, Col { name: "name".into(), ty: Ty::Text, nullable: true }];
        let mut scope: Scope = vec![
            ("invoice".into(), "o.invoice".into(), TTy::Row(cols.clone())),
            ("latest".into(), "o.latest".into(), TTy::OptRow(cols.clone())),
            ("lines".into(), "o.lines".into(), TTy::Rows(cols)),
            ("owed".into(), "o.owed".into(), TTy::Scalar(Ty::Int, false)),
        ];
        assert!(!has_tags("Invoices & more") && has_tags("Invoice {{ invoice.id }}") && has_tags("{% if owed %}Owed{% end %}"));
        let mut out = String::new();
        compile_title("R&D <{{ invoice.id }}> {{ invoice.name }}{% if owed %} \"{{ owed | money }}\"{% end %}", &mut scope, &mut out, 0).unwrap();
        // The text around the tags is escaped at compile time, a text value at run time, by the same function.
        assert!(out.contains(r#"s.push_str("R&amp;D &lt;");"#), "{out}");
        assert!(out.contains("kumi_rt::fmt::int_into(&mut s, o.invoice.id);"), "{out}");
        assert!(out.contains("if let Some(v) = &o.invoice.name { kumi_rt::fmt::esc(&mut s, &(*v)); }"), "{out}");
        assert!(out.contains(r#"s.push_str(" &quot;");"#) && out.contains("kumi_rt::fmt::money_into(&mut s, o.owed);"), "{out}");
        // The same reports as in a view.
        let err = |src: &str, scope: &mut Scope| compile_title(src, scope, &mut String::new(), 0).unwrap_err();
        assert!(err("{{ number }}", &mut scope).contains("`number` is not a field here; available: invoice, latest, lines, owed"));
        assert!(err("{{ invoice.total }}", &mut scope).contains("columns: id, name"));
        assert!(err("{{ latest.id }}", &mut scope).contains("may be absent"));
        assert!(err("{{ lines }}", &mut scope).contains("not a plain value"));
        assert!(err("{{ owed | date", &mut scope).contains("never closed"));
        assert_eq!(printable(&scope), "{{ invoice.id }}, {{ invoice.name }}, {% if latest %}{{ latest.id }}{% end %} (and its other columns), {{ owed }}");
        assert!(printable(&Vec::new()).starts_with("nothing"));
    }

    #[test]
    fn compiles_and_reports() {
        let cols = vec![Col { name: "id".into(), ty: Ty::Int, nullable: false }, Col { name: "note".into(), ty: Ty::Text, nullable: true }];
        let mut scope: Scope = vec![("rows".into(), "o.rows".into(), TTy::Rows(cols.clone())), ("one".into(), "o.one".into(), TTy::OptRow(cols))];
        let nodes = parse("<ul>{% for r in rows %}<li>{{ r.id }} {{ r.note }}</li>{% end %}</ul>{% if one %}{{ one.id }}{% else %}none{% end %}").unwrap();
        let mut out = String::new();
        compile(&nodes, &mut scope, &mut out, 0).unwrap();
        assert!(out.contains("for v_r in &o.rows {"));
        assert!(out.contains("if let Some(v) = &v_r.note { kumi_rt::fmt::esc(&mut s, &(*v)); }"));
        assert!(out.contains("if let Some(v_one) = &o.one {"));
        let bad = parse("{{ rows.nope }}").unwrap();
        assert!(compile(&bad, &mut scope, &mut String::new(), 0).unwrap_err().contains("is a list"));
        let bad = parse("{% for r in rows %}{{ r.nope }}{% end %}").unwrap();
        assert!(compile(&bad, &mut scope, &mut String::new(), 0).unwrap_err().contains("columns: id, note"));
        assert!(parse("{% if x %}").unwrap_err().contains("never closed"));
    }

    #[test]
    fn a_loop_keeps_the_rows_of_the_row_around_it() {
        let cards = vec![Col { name: "id".into(), ty: Ty::Int, nullable: false }, Col { name: "title".into(), ty: Ty::Text, nullable: false }];
        let tags = vec![
            Col { name: "article_id".into(), ty: Ty::Int, nullable: false },
            Col { name: "name".into(), ty: Ty::Text, nullable: false },
            Col { name: "parent".into(), ty: Ty::Int, nullable: true },
        ];
        let mut scope: Scope = vec![
            ("cards".into(), "o.cards".into(), TTy::Rows(cards)),
            ("tags".into(), "o.tags".into(), TTy::Rows(tags)),
            ("chosen".into(), "o.chosen".into(), TTy::Scalar(Ty::Int, false)),
        ];
        let gen_ = |src: &str, scope: &mut Scope| {
            let mut out = String::new();
            parse(src).and_then(|nodes| compile(&nodes, scope, &mut out, 0)).map(|()| out)
        };
        let out = gen_("{% for card in cards %}{% for tag in tags where tag.article_id = card.id %}{{ tag.name }}{% end %}{% end %}", &mut scope).unwrap();
        assert!(out.contains("for v_tag in &o.tags {\n        if !(v_tag.article_id == v_card.id) {\n            continue;"), "{out}");
        // Either side may be the loop's own column; the other is anything outside it, an output field too.
        let out = gen_("{% for tag in tags where chosen = tag.parent %}x{% end %}", &mut scope).unwrap();
        assert!(out.contains("if !(Some(&o.chosen) == v_tag.parent.as_ref()) {"), "{out}");
        let err = |src: &str, scope: &mut Scope| gen_(src, scope).unwrap_err();
        assert!(err("{% for tag in tags where tag.article_id == chosen %}x{% end %}", &mut scope).contains("compares two fields with `=`"));
        assert!(err("{% for tag in tags where tag.name = chosen %}x{% end %}", &mut scope).contains("`tag.name` is text while `chosen` is int"));
        assert!(err("{% for tag in tags where tag.article_id = tag.parent %}x{% end %}", &mut scope).contains("with a field outside the loop"));
        assert!(err("{% for tag in tags where tag.nope = chosen %}x{% end %}", &mut scope).contains("columns: article_id, name, parent"));
        assert!(err("{% for tag in tags where tag.article_id = cards %}x{% end %}", &mut scope).contains("not a plain value"));
        // The scope is as it was after an error inside a loop.
        assert_eq!(scope.len(), 3);
    }

    #[test]
    fn a_condition_compares_a_field_with_a_field_or_a_written_value() {
        let cols = vec![Col { name: "id".into(), ty: Ty::Int, nullable: false }, Col { name: "owner".into(), ty: Ty::Int, nullable: true }];
        let mut scope: Scope = vec![
            ("status".into(), "o.status".into(), TTy::Scalar(Ty::Text, false)),
            ("note".into(), "o.note".into(), TTy::Scalar(Ty::Text, true)),
            ("count".into(), "o.count".into(), TTy::Scalar(Ty::Int, false)),
            ("ratio".into(), "o.ratio".into(), TTy::Scalar(Ty::Float, false)),
            ("done".into(), "o.done".into(), TTy::Scalar(Ty::Bool, false)),
            ("me".into(), "o.me".into(), TTy::Scalar(Ty::Int, false)),
            ("when".into(), "o.when".into(), TTy::Scalar(Ty::Date, false)),
            ("rows".into(), "o.rows".into(), TTy::Rows(cols)),
        ];
        let gen_ = |src: &str, scope: &mut Scope| {
            let mut out = String::new();
            parse(src).and_then(|nodes| compile(&nodes, scope, &mut out, 0)).map(|()| out)
        };
        let ok = |src: &str, want: &str, scope: &mut Scope| {
            let out = gen_(src, scope).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert!(out.contains(want), "{src}:\n{out}");
        };
        ok(r#"{% if status == "in review" %}a{% else %}b{% end %}"#, "if o.status == \"in review\" {", &mut scope);
        ok(r#"{% if "paid" != status %}a{% end %}"#, "if !(o.status == \"paid\") {", &mut scope);
        ok(r#"{% if note == "x" %}a{% end %}"#, "if o.note.as_deref() == Some(\"x\") {", &mut scope);
        ok("{% if count == -3 %}a{% end %}", "if o.count == -3 {", &mut scope);
        ok("{% if ratio == 1 %}a{% end %}", "if o.ratio == 1.0 {", &mut scope);
        ok("{% if ratio != 0.25 %}a{% end %}", "if !(o.ratio == 0.25) {", &mut scope);
        ok("{% if done == true %}a{% end %}", "if o.done {", &mut scope);
        ok("{% if done != true %}a{% end %}", "if !o.done {", &mut scope);
        ok("{% if done == false %}a{% end %}", "if !o.done {", &mut scope);
        ok("{% for r in rows %}{% if r.id == me %}a{% end %}{% end %}", "if v_r.id == o.me {", &mut scope);
        ok("{% for r in rows %}{% if r.owner != me %}a{% end %}{% end %}", "if !(v_r.owner == Some(o.me)) {", &mut scope);
        ok("{% for r in rows %}{% if me == r.owner %}a{% end %}{% end %}", "if Some(o.me) == v_r.owner {", &mut scope);
        // Mistakes are said with the way to write it.
        let err = |src: &str, scope: &mut Scope| gen_(src, scope).unwrap_err();
        assert!(
            err(r#"{% if count == "3" %}a{% end %}"#, &mut scope)
                .contains("compares int `count` with a text, which is never equal; compare it with an integer (3)")
        );
        assert!(err("{% if status == 3 %}a{% end %}", &mut scope).contains("compare it with text in double quotes"));
        assert!(err("{% if count == 2.5 %}a{% end %}", &mut scope).contains("with a number with a decimal point"));
        assert!(err("{% if done == 1 %}a{% end %}", &mut scope).contains("compare it with true or false"));
        assert!(err("{% if status == count %}a{% end %}", &mut scope).contains("`status` is text and `count` is int"));
        assert!(err("{% if when == me %}a{% end %}", &mut scope).contains("a view compares only text, int, float, bool and uuid values"));
        assert!(err("{% if rows == 1 %}a{% end %}", &mut scope).contains("`rows` is not a plain value"));
        assert!(err("{% if nope == 1 %}a{% end %}", &mut scope).contains("`nope` is not a field here"));
        assert!(err("{% if status = \"a\" %}a{% end %}", &mut scope).contains("with `==` (or `!=`), not `=`"));
        ok("{% if count > 3 %}a{% end %}", "if o.count > 3 {", &mut scope);
        ok("{% if count <= 3 %}a{% end %}", "if o.count <= 3 {", &mut scope);
        ok("{% if 10 >= count %}a{% end %}", "if o.count <= 10 {", &mut scope);
        ok("{% if ratio < 1.5 %}a{% end %}", "if o.ratio < 1.5 {", &mut scope);
        ok("{% for r in rows %}{% if loop.first %}F{% end %}{{ loop.index }}{% if loop.last %}L{% end %}{% end %}", "_kumi_loop_0.first", &mut scope);
        assert!(err("{% if count + 1 %}a{% end %}", &mut scope).contains("does no arithmetic"));
        assert!(err(r#"{% if status > "a" %}a{% end %}"#, &mut scope).contains("compare numbers (int or float) only"));
        assert!(err("{% if done and count %}a{% end %}", &mut scope).contains("asks one thing"));
        assert!(err("{% if not count == 3 %}a{% end %}", &mut scope).contains("write `!=`"));
        assert!(err("{% if 1 == 1 %}a{% end %}", &mut scope).contains("both written in the view"));
        assert!(err("{% if status == \"open %}a{% end %}", &mut scope).contains("closed with a double quote"));
        assert!(err("{% if status==\"a\" %}a{% end %}", &mut scope).contains("with spaces around `==`"));
        assert!(err("{% if count == 99999999999999999999 %}a{% end %}", &mut scope).contains("is not a number a view can compare with"));
        assert!(err("{% if count == 1.5.2 %}a{% end %}", &mut scope).contains("is not a number"));
        assert!(err("{% if count %}a{% elif done %}b{% end %}", &mut scope).contains("did you mean `{% else if ... %}`"));
        assert!(err("{% if %}a{% end %}", &mut scope).contains("a condition is one of"));
        // `{% if x %}` and `{% if not x %}` read as they did.
        ok("{% if not status %}a{% end %}", "if o.status.is_empty() {", &mut scope);
        assert_eq!(scope.len(), 8);
        // Every arrangement of up to four of these words is read or refused, never a panic,
        // and what is read compiles or is refused with a line.
        let words = ["status", "==", "!=", "\"", "\"a b\"", "-", "-1", "1.", ".5", "1.5", "true", "not", "=", "and", "%", "note", "rows", "r.id", "\"\""];
        let mut tried = 0;
        for a in &words {
            for b in &words {
                for c in &words {
                    for d in ["", "status", "\"x\""] {
                        let src = format!("{{% if {a} {b} {c} {d} %}}x{{% else %}}y{{% end %}}");
                        if let Err(e) = gen_(&src, &mut scope) {
                            assert!(e.starts_with("line 1: "), "{src}: {e}");
                        }
                        tried += 1;
                    }
                }
            }
        }
        assert!(tried > 20_000 && scope.len() == 8);
    }

    #[test]
    fn an_unknown_filter_lists_the_filters_and_a_view_naming_a_form_says_which_key_to_add() {
        let mut scope: Scope = vec![("total".into(), "o.total".into(), TTy::Scalar(Ty::Int, false))];
        let err = |src: &str, scope: &mut Scope| parse(src).and_then(|nodes| compile(&nodes, scope, &mut String::new(), 0)).unwrap_err();
        let e = err("{{ total | cents }}", &mut scope);
        assert!(e.contains("there is no filter `cents`; the filters: money (int cents, as 1,234.50), date ("), "{e}");
        assert!(e.contains("UTC") && e.contains("file_url"), "{e}");
        assert!(err("{{ total | url }}", &mut scope).contains("filter `url` does not apply to int `total`; the filters: money"));
        // `form` on a page no action shows again: the key, the value and the files to put it in.
        let e = err("{{ form.title }}", &mut scope);
        let fix = view_fix(&e, "notes/edit", &["notes/save"]);
        assert!(fix.starts_with("add form = \"notes/edit\" to the spec.toml of the action this page's form posts to (scripts/notes/save/spec.toml"), "{fix}");
        let fix = view_fix(&err("{% if invalid.title %}x{% end %}", &mut scope), "notes/edit", &["notes/save", "notes/drop"]);
        assert!(fix.contains("(one of scripts/notes/save/spec.toml, scripts/notes/drop/spec.toml)"), "{fix}");
        let fix = view_fix(&err("{{ form_error }}", &mut scope), "notes/edit", &[]);
        assert!(fix.contains("an action in scripts/notes/; there is none yet"), "{fix}");
        // Another name gets the fix it always had.
        assert!(view_fix(&err("{{ nope }}", &mut scope), "notes/edit", &["notes/save"]).starts_with("fix that line of view.html"));
    }

    #[test]
    fn named_multi_arg_partials_and_literals_compile_and_validate() {
        let mut partials = BTreeMap::new();
        partials.insert(
            "pager.html".to_string(),
            "<nav data-tone=\"{{ tone }}\">{{ range }}{% if prev %}<a href=\"{{ prev }}\">Prev</a>{% end %}{% if active %}{{ limit }}{% end %}</nav>"
                .to_string(),
        );
        partials.insert("badge.html".to_string(), "<span>{{ badge }}</span>".to_string());
        partials.insert("row_item.html".to_string(), "{% if first %}FIRST:{% end %}{{ item.id }}".to_string());
        let cx = Cx::new(&partials);
        let cols = vec![Col { name: "id".into(), ty: Ty::Int, nullable: false }];
        let mut scope: Scope = vec![
            ("page_range".into(), "o.page_range".into(), TTy::Scalar(Ty::Text, false)),
            ("prev_url".into(), "o.prev_url".into(), TTy::Scalar(Ty::Text, true)),
            ("rows".into(), "o.rows".into(), TTy::Rows(cols)),
        ];

        let mut code = String::new();
        let nodes = parse(r#"{% include "pager.html" with range=page_range, prev=prev_url, tone="warn, high", limit=25, active=true %}"#).unwrap();
        compile_in(&cx, &nodes, &mut scope, &mut code, 0).unwrap();
        assert!(code.contains("kumi_rt::fmt::esc(&mut s, &\"warn, high\")"), "{code}");
        assert!(code.contains("kumi_rt::fmt::esc(&mut s, &o.page_range)"), "{code}");
        assert!(code.contains("kumi_rt::fmt::int_into(&mut s, 25i64)"), "{code}");

        // Single literal positional include works too.
        let mut code2 = String::new();
        let nodes2 = parse(r#"{% include "badge.html" with "Live now" %}"#).unwrap();
        compile_in(&cx, &nodes2, &mut scope, &mut code2, 0).unwrap();
        assert!(code2.contains("kumi_rt::fmt::esc(&mut s, &\"Live now\")"), "{code2}");

        // Passing loop.first into a named partial enables loop metadata.
        let mut code3 = String::new();
        let nodes3 = parse(r#"{% for r in rows %}{% include "row_item.html" with item=r, first=loop.first %}{% end %}"#).unwrap();
        compile_in(&cx, &nodes3, &mut scope, &mut code3, 0).unwrap();
        assert!(code3.contains("_kumi_loop_0.first"), "{code3}");

        // Duplicate or unnamed multi-args produce clear errors.
        assert!(parse(r#"{% include "pager.html" with a, b %}"#).unwrap_err().contains("multiple values passed to a partial need names"));
        assert!(parse(r#"{% include "pager.html" with a=page_range, a=prev_url %}"#).unwrap_err().contains("duplicate partial argument `a`"));
        assert!(parse(r#"{% include "pager.html" with a=page_range, prev_url %}"#).unwrap_err().contains("write every argument as `name=value`"));
    }
}
