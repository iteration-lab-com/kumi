//! Zero-dependency, linear-time, bounded HTML parser and CSS selector engine for scripts.
//!
//! Designed for scraping and metadata extraction (`title`, `meta[name="description"]`,
//! `html[lang]`, `a[href^="tel:"]`, `script[src]`, visible page text without `<script>`/`<style>`)
//! with strict memory/depth caps so arbitrary third-party HTML cannot panic or exhaust resources.

use std::sync::Arc;

const MAX_HTML_BYTES: usize = 4 * 1024 * 1024;
const MAX_NODES: usize = 100_000;
const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone)]
enum NodeKind {
    Root,
    Element { tag: String, attrs: Vec<(String, String)> },
    Text(String),
}

#[derive(Debug, Clone)]
struct NodeData {
    kind: NodeKind,
    parent: Option<usize>,
    children: Vec<usize>,
}

#[derive(Debug)]
struct Doc {
    nodes: Vec<NodeData>,
}

/// A parsed HTML document.
#[derive(Debug, Clone)]
pub struct Html {
    doc: Arc<Doc>,
}

/// An element inside a parsed [`Html`] document.
#[derive(Debug, Clone)]
pub struct HtmlNode {
    doc: Arc<Doc>,
    id: usize,
}

impl Html {
    /// Parse an HTML document into a queryable DOM tree.
    /// Never panics on malformed input; input larger than 4 MiB is truncated on a UTF-8 boundary.
    pub fn parse(input: &str) -> Html {
        let slice = if input.len() > MAX_HTML_BYTES {
            let mut end = MAX_HTML_BYTES;
            while end > 0 && !input.is_char_boundary(end) {
                end -= 1;
            }
            &input[..end]
        } else {
            input
        };
        // HTML5 §13.2.3.5 input-stream preprocessing: normalize CR LF and lone CR to LF before
        // tokenizing (so character references like `&#13;` still decode to `\r`).
        let normalized;
        let slice = if slice.contains('\r') {
            normalized = normalize_newlines(slice);
            normalized.as_str()
        } else {
            slice
        };
        let nodes = parse_nodes(slice);
        Html { doc: Arc::new(Doc { nodes }) }
    }

    /// Return the trimmed text of the first `<title>` element, if non-empty.
    pub fn title(&self) -> Option<String> {
        self.select_one("title").map(|n| collapse_ws(&n.raw_text())).filter(|s| !s.is_empty())
    }

    /// Extract visible text from the document, skipping `<script>`, `<style>`, `<noscript>`,
    /// and `<template>` subtrees and collapsing runs of whitespace to single spaces.
    pub fn text(&self) -> String {
        let mut out = String::new();
        collect_visible_text(&self.doc, 0, &mut out);
        collapse_ws(&out)
    }

    /// Select all elements matching a CSS selector list (e.g. `meta[name="description"]`,
    /// `a[href^="tel:"]`, `main a[href]`, `head > title`, `h1, h2`).
    pub fn select(&self, selector: &str) -> Vec<HtmlNode> {
        let sels = parse_selector_list(selector);
        if sels.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for id in 1..self.doc.nodes.len() {
            if matches!(self.doc.nodes[id].kind, NodeKind::Element { .. }) && sels.iter().any(|sel| matches_selector(&self.doc, id, sel, 0)) {
                out.push(HtmlNode { doc: Arc::clone(&self.doc), id });
            }
        }
        out
    }

    /// Select the first element matching a CSS selector list.
    pub fn select_one(&self, selector: &str) -> Option<HtmlNode> {
        let sels = parse_selector_list(selector);
        if sels.is_empty() {
            return None;
        }
        for id in 1..self.doc.nodes.len() {
            if matches!(self.doc.nodes[id].kind, NodeKind::Element { .. }) && sels.iter().any(|sel| matches_selector(&self.doc, id, sel, 0)) {
                return Some(HtmlNode { doc: Arc::clone(&self.doc), id });
            }
        }
        None
    }
}

impl HtmlNode {
    /// Lowercase tag name of this element (e.g. `"a"`, `"meta"`).
    pub fn tag(&self) -> &str {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Element { tag, .. } => tag.as_str(),
            _ => "",
        }
    }

    /// Look up an attribute value by name (case-insensitive, HTML-entity decoded).
    pub fn attr(&self, name: &str) -> Option<&str> {
        let NodeKind::Element { attrs, .. } = &self.doc.nodes[self.id].kind else {
            return None;
        };
        attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// All `(name, value)` attributes on this element.
    pub fn attrs(&self) -> Vec<(&str, &str)> {
        let NodeKind::Element { attrs, .. } = &self.doc.nodes[self.id].kind else {
            return Vec::new();
        };
        attrs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }

    /// Visible text inside this element, skipping `<script>`, `<style>`, `<noscript>`,
    /// and `<template>` descendants and collapsing whitespace.
    pub fn text(&self) -> String {
        let mut out = String::new();
        collect_visible_text(&self.doc, self.id, &mut out);
        collapse_ws(&out)
    }

    /// Raw text inside this element (including `<script>`/`<style>` content), without collapsing.
    pub fn raw_text(&self) -> String {
        let mut out = String::new();
        collect_raw_text(&self.doc, self.id, &mut out);
        out
    }

    /// Select descendant elements of this node matching `selector`.
    pub fn select(&self, selector: &str) -> Vec<HtmlNode> {
        let sels = parse_selector_list(selector);
        if sels.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.doc.nodes[self.id].children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if matches!(self.doc.nodes[id].kind, NodeKind::Element { .. }) && sels.iter().any(|sel| matches_selector(&self.doc, id, sel, self.id)) {
                out.push(HtmlNode { doc: Arc::clone(&self.doc), id });
            }
            for &ch in self.doc.nodes[id].children.iter().rev() {
                stack.push(ch);
            }
        }
        out
    }

    /// Select the first descendant element of this node matching `selector`.
    pub fn select_one(&self, selector: &str) -> Option<HtmlNode> {
        let sels = parse_selector_list(selector);
        if sels.is_empty() {
            return None;
        }
        let mut stack: Vec<usize> = self.doc.nodes[self.id].children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if matches!(self.doc.nodes[id].kind, NodeKind::Element { .. }) && sels.iter().any(|sel| matches_selector(&self.doc, id, sel, self.id)) {
                return Some(HtmlNode { doc: Arc::clone(&self.doc), id });
            }
            for &ch in self.doc.nodes[id].children.iter().rev() {
                stack.push(ch);
            }
        }
        None
    }
}

fn is_void_tag(tag: &str) -> bool {
    matches!(tag, "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta" | "param" | "source" | "track" | "wbr")
}

fn is_raw_text_tag(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "textarea" | "title")
}

fn is_hidden_text_tag(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "noscript" | "template")
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "br"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "tr"
            | "ul"
    )
}

fn collect_visible_text(doc: &Doc, id: usize, out: &mut String) {
    match &doc.nodes[id].kind {
        NodeKind::Text(t) => out.push_str(t),
        NodeKind::Element { tag, .. } => {
            if is_hidden_text_tag(tag) {
                return;
            }
            let block = is_block_tag(tag);
            if block && !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            for &ch in &doc.nodes[id].children {
                collect_visible_text(doc, ch, out);
            }
            if block && !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        }
        NodeKind::Root => {
            for &ch in &doc.nodes[id].children {
                collect_visible_text(doc, ch, out);
            }
        }
    }
}

fn collect_raw_text(doc: &Doc, id: usize, out: &mut String) {
    match &doc.nodes[id].kind {
        NodeKind::Text(t) => out.push_str(t),
        NodeKind::Element { .. } | NodeKind::Root => {
            for &ch in &doc.nodes[id].children {
                collect_raw_text(doc, ch, out);
            }
        }
    }
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(4096));
    let mut in_ws = true;
    for ch in s.chars() {
        if ch.is_whitespace() || ch == '\u{00a0}' {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn parse_nodes(s: &str) -> Vec<NodeData> {
    let mut nodes = Vec::with_capacity(64);
    nodes.push(NodeData { kind: NodeKind::Root, parent: None, children: Vec::new() });
    let mut stack: Vec<usize> = vec![0];
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len && nodes.len() < MAX_NODES {
        let Some(rel_lt) = s[i..].find('<') else {
            push_text(&mut nodes, *stack.last().unwrap_or(&0), &s[i..]);
            break;
        };
        if rel_lt > 0 {
            push_text(&mut nodes, *stack.last().unwrap_or(&0), &s[i..i + rel_lt]);
            i += rel_lt;
        }
        if i + 1 >= len {
            push_text(&mut nodes, *stack.last().unwrap_or(&0), "<");
            break;
        }
        // Comment: <!-- ... -->
        if s[i..].starts_with("<!--") {
            if let Some(end) = s[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        // CDATA: <![CDATA[ ... ]]>
        if s[i..].starts_with("<![CDATA[") {
            if let Some(end) = s[i + 9..].find("]]>") {
                push_raw_text(&mut nodes, *stack.last().unwrap_or(&0), &s[i + 9..i + 9 + end]);
                i = i + 9 + end + 3;
            } else {
                break;
            }
            continue;
        }
        // Doctype or processing instruction: <! ... > or <? ... >
        if matches!(bytes[i + 1], b'!' | b'?') {
            if let Some(end) = s[i + 2..].find('>') {
                i = i + 2 + end + 1;
            } else {
                break;
            }
            continue;
        }
        // Closing tag: </tag ...>
        if bytes[i + 1] == b'/' {
            let mut j = i + 2;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let name_start = j;
            while j < len && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'_' | b':')) {
                j += 1;
            }
            let close_tag = s[name_start..j].to_ascii_lowercase();
            let next_gt = s[j..].find('>').map(|k| j + k + 1).unwrap_or(len);
            if !close_tag.is_empty()
                && let Some(pos) = stack.iter().rposition(|&nid| matches!(&nodes[nid].kind, NodeKind::Element { tag, .. } if *tag == close_tag))
                && pos > 0
            {
                stack.truncate(pos);
            }
            i = next_gt;
            continue;
        }
        // Opening tag: <tag attr="val" ...>
        if !bytes[i + 1].is_ascii_alphabetic() {
            push_text(&mut nodes, *stack.last().unwrap_or(&0), "<");
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < len && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'_' | b':')) {
            j += 1;
        }
        let tag = s[i + 1..j].to_ascii_lowercase();
        let (attrs, self_closing, after_tag) = parse_attrs(s, j);
        i = after_tag;

        let parent = *stack.last().unwrap_or(&0);
        let id = nodes.len();
        nodes.push(NodeData { kind: NodeKind::Element { tag: tag.clone(), attrs }, parent: Some(parent), children: Vec::new() });
        nodes[parent].children.push(id);

        if is_void_tag(&tag) || self_closing {
            continue;
        }
        if is_raw_text_tag(&tag) {
            // Read verbatim until matching `</tag` (case-insensitive).
            let raw_start = i;
            let mut scan = i;
            let mut close_at = None;
            while let Some(rel) = s[scan..].find("</") {
                let pos = scan + rel;
                let after = pos + 2;
                if bytes[after..].get(..tag.len()).is_some_and(|name| name.eq_ignore_ascii_case(tag.as_bytes())) {
                    let after_name = after + tag.len();
                    if after_name >= len || bytes[after_name].is_ascii_whitespace() || bytes[after_name] == b'>' || bytes[after_name] == b'/' {
                        close_at = Some((pos, s[after_name..].find('>').map(|k| after_name + k + 1).unwrap_or(len)));
                        break;
                    }
                }
                scan = after;
            }
            let (raw_end, next_i) = close_at.unwrap_or((len, len));
            let content = &s[raw_start..raw_end];
            if !content.is_empty() {
                if tag == "title" || tag == "textarea" {
                    push_text(&mut nodes, id, content);
                } else {
                    push_raw_text(&mut nodes, id, content);
                }
            }
            i = next_i;
            continue;
        }
        if stack.len() < MAX_DEPTH {
            stack.push(id);
        }
    }
    nodes
}

fn push_text(nodes: &mut Vec<NodeData>, parent: usize, raw: &str) {
    if raw.is_empty() || nodes.len() >= MAX_NODES {
        return;
    }
    let decoded = decode_entities(raw);
    if decoded.is_empty() {
        return;
    }
    let id = nodes.len();
    nodes.push(NodeData { kind: NodeKind::Text(decoded), parent: Some(parent), children: Vec::new() });
    nodes[parent].children.push(id);
}

fn push_raw_text(nodes: &mut Vec<NodeData>, parent: usize, raw: &str) {
    if raw.is_empty() || nodes.len() >= MAX_NODES {
        return;
    }
    let id = nodes.len();
    nodes.push(NodeData { kind: NodeKind::Text(raw.to_string()), parent: Some(parent), children: Vec::new() });
    nodes[parent].children.push(id);
}

fn parse_attrs(s: &str, mut i: usize) -> (Vec<(String, String)>, bool, usize) {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut attrs = Vec::new();
    let mut self_closing = false;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' {
            if bytes.get(i + 1) == Some(&b'>') {
                self_closing = true;
                i += 2;
                break;
            }
            i += 1;
            continue;
        }
        let name_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = s[name_start..i].to_ascii_lowercase();
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let v_start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                let raw = &s[v_start..i];
                if i < len {
                    i += 1;
                }
                decode_entities(raw)
            } else {
                let v_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                decode_entities(&s[v_start..i])
            }
        } else {
            String::new()
        };
        if attrs.len() < 128 && !attrs.iter().any(|(k, _)| k == &name) {
            attrs.push((name, val));
        }
    }
    (attrs, self_closing, i)
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i] == b'&'
            // Only as far as a name can reach: a text of nothing but `&` is read once, not once per `&`.
            && let Some(semi) = bytes[i + 1..].iter().take(crate::html_entities::MAX_ENTITY_NAME_LEN + 1).position(|&b| b == b';').filter(|&k| k > 0)
        {
            let ent = &s[i + 1..i + 1 + semi];
            if let Some(num) = ent.strip_prefix('#') {
                let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    num.parse::<u32>().ok()
                };
                if let Some(ch) = code.and_then(crate::html_entities::map_numeric) {
                    out.push(ch);
                    i += semi + 2;
                    continue;
                }
            } else if let Some(rep) = crate::html_entities::lookup_named(ent) {
                out.push_str(rep);
                i += semi + 2;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

// ---------------------------------------------------------------------------
// CSS Selector Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum AttrOp {
    Present,
    Eq,
    Prefix,
    Suffix,
    Contains,
    Word,
}

#[derive(Debug, Clone)]
struct AttrCheck {
    name: String,
    op: AttrOp,
    val: String,
    ignore_case: bool,
}

#[derive(Debug, Clone, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<AttrCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
}

#[derive(Debug, Clone)]
struct Selector {
    /// Sequence of compounds from left to right with the combinator preceding each step after index 0.
    parts: Vec<(Option<Combinator>, Compound)>,
}

fn parse_selector_list(input: &str) -> Vec<Selector> {
    let mut out = Vec::new();
    for raw in split_top_level_commas(input) {
        if let Some(sel) = parse_selector(raw.trim()) {
            out.push(sel);
        }
    }
    out
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut bracket = 0usize;
    let mut quote: Option<u8> = None;
    let mut start = 0;
    for (i, b) in s.bytes().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b',' if bracket == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn parse_selector(s: &str) -> Option<Selector> {
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut parts: Vec<(Option<Combinator>, Compound)> = Vec::new();
    let mut pending_comb: Option<Combinator> = None;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            if !parts.is_empty() && pending_comb.is_none() {
                pending_comb = Some(Combinator::Descendant);
            }
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'>' {
            if parts.is_empty() {
                return None;
            }
            pending_comb = Some(Combinator::Child);
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                return None;
            }
        }
        let (comp, next_i) = parse_compound(s, i)?;
        parts.push((pending_comb.take(), comp));
        i = next_i;
    }
    if parts.is_empty() { None } else { Some(Selector { parts }) }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')
}

fn parse_compound(s: &str, mut i: usize) -> Option<(Compound, usize)> {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut c = Compound::default();
    let start = i;

    if i < len && bytes[i] == b'*' {
        i += 1;
    } else if i < len && bytes[i].is_ascii_alphabetic() {
        let ts = i;
        while i < len && is_ident_byte(bytes[i]) {
            i += 1;
        }
        c.tag = Some(s[ts..i].to_ascii_lowercase());
    }

    while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
        match bytes[i] {
            b'#' => {
                i += 1;
                let ns = i;
                while i < len && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                if i == ns {
                    return None;
                }
                c.id = Some(s[ns..i].to_string());
            }
            b'.' => {
                i += 1;
                let ns = i;
                while i < len && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                if i == ns {
                    return None;
                }
                c.classes.push(s[ns..i].to_string());
            }
            b'[' => {
                i += 1;
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let ns = i;
                while i < len && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                if i == ns {
                    return None;
                }
                let name = s[ns..i].to_ascii_lowercase();
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < len && bytes[i] == b']' {
                    i += 1;
                    c.attrs.push(AttrCheck { name, op: AttrOp::Present, val: String::new(), ignore_case: false });
                    continue;
                }
                let op = if i + 1 < len && bytes[i + 1] == b'=' {
                    let o = match bytes[i] {
                        b'^' => AttrOp::Prefix,
                        b'$' => AttrOp::Suffix,
                        b'*' => AttrOp::Contains,
                        b'~' => AttrOp::Word,
                        _ => return None,
                    };
                    i += 2;
                    o
                } else if i < len && bytes[i] == b'=' {
                    i += 1;
                    AttrOp::Eq
                } else {
                    return None;
                };
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let val = if i < len && matches!(bytes[i], b'"' | b'\'') {
                    let q = bytes[i];
                    i += 1;
                    let vs = i;
                    while i < len && bytes[i] != q {
                        i += 1;
                    }
                    if i >= len {
                        return None;
                    }
                    let v = s[vs..i].to_string();
                    i += 1;
                    v
                } else {
                    let vs = i;
                    while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b']' {
                        i += 1;
                    }
                    s[vs..i].to_string()
                };
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let mut ignore_case = false;
                if i < len && matches!(bytes[i], b'i' | b'I') {
                    ignore_case = true;
                    i += 1;
                    while i < len && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                }
                if i >= len || bytes[i] != b']' {
                    return None;
                }
                i += 1;
                c.attrs.push(AttrCheck { name, op, val, ignore_case });
            }
            _ => return None,
        }
    }
    if i == start { None } else { Some((c, i)) }
}

fn matches_compound(doc: &Doc, id: usize, comp: &Compound) -> bool {
    let NodeKind::Element { tag, attrs } = &doc.nodes[id].kind else {
        return false;
    };
    if let Some(want_tag) = &comp.tag
        && tag != want_tag
    {
        return false;
    }
    if let Some(want_id) = &comp.id
        && attrs.iter().find(|(k, _)| k == "id").map(|(_, v)| v.as_str()) != Some(want_id.as_str())
    {
        return false;
    }
    if !comp.classes.is_empty() {
        let Some(cls) = attrs.iter().find(|(k, _)| k == "class").map(|(_, v)| v.as_str()) else {
            return false;
        };
        for want in &comp.classes {
            if !cls.split_ascii_whitespace().any(|tok| tok == want) {
                return false;
            }
        }
    }
    for ac in &comp.attrs {
        let Some((_, raw_val)) = attrs.iter().find(|(k, _)| k == &ac.name) else {
            return false;
        };
        let ok = match ac.op {
            AttrOp::Present => true,
            AttrOp::Eq => {
                if ac.ignore_case {
                    raw_val.eq_ignore_ascii_case(&ac.val)
                } else {
                    raw_val == &ac.val
                }
            }
            AttrOp::Prefix => {
                if ac.val.is_empty() {
                    false
                } else if ac.ignore_case {
                    raw_val.to_ascii_lowercase().starts_with(&ac.val.to_ascii_lowercase())
                } else {
                    raw_val.starts_with(&ac.val)
                }
            }
            AttrOp::Suffix => {
                if ac.val.is_empty() {
                    false
                } else if ac.ignore_case {
                    raw_val.to_ascii_lowercase().ends_with(&ac.val.to_ascii_lowercase())
                } else {
                    raw_val.ends_with(&ac.val)
                }
            }
            AttrOp::Contains => {
                if ac.val.is_empty() {
                    false
                } else if ac.ignore_case {
                    raw_val.to_ascii_lowercase().contains(&ac.val.to_ascii_lowercase())
                } else {
                    raw_val.contains(&ac.val)
                }
            }
            AttrOp::Word => {
                !ac.val.is_empty() && raw_val.split_ascii_whitespace().any(|w| if ac.ignore_case { w.eq_ignore_ascii_case(&ac.val) } else { w == ac.val })
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

fn matches_selector(doc: &Doc, id: usize, sel: &Selector, scope_root: usize) -> bool {
    matches_from(doc, id, &sel.parts, sel.parts.len() - 1, scope_root)
}

fn matches_from(doc: &Doc, id: usize, parts: &[(Option<Combinator>, Compound)], idx: usize, scope_root: usize) -> bool {
    if !matches_compound(doc, id, &parts[idx].1) {
        return false;
    }
    if idx == 0 {
        return true;
    }
    let comb = parts[idx].0.unwrap_or(Combinator::Descendant);
    match comb {
        Combinator::Child => match doc.nodes[id].parent {
            Some(p) if p != scope_root => matches_from(doc, p, parts, idx - 1, scope_root),
            _ => false,
        },
        Combinator::Descendant => {
            let mut cur = doc.nodes[id].parent;
            while let Some(p) = cur {
                if p == scope_root {
                    return false;
                }
                if matches_from(doc, p, parts, idx - 1, scope_root) {
                    return true;
                }
                cur = doc.nodes[p].parent;
            }
            false
        }
    }
}

fn normalize_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_world_company_page_and_selectors() {
        let html = r#"<!DOCTYPE html>
<html lang="da">
<head>
  <meta charset="utf-8">
  <title>  Nordic &amp; Co &ndash; B&aelig;redygtig Tech  </title>
  <meta name="description" content="Vi bygger fremtidens l&#248;sninger.">
  <script src="https://cdn.example.com/gtag.js"></script>
  <style>.hidden { display: none; }</style>
</head>
<body>
  <header><h1>Velkommen</h1></header>
  <main class="container primary">
    <p>Ring til os p&aring; <a href="tel:+4512345678">+45 12 34 56 78</a> eller skriv til <a href="mailto:hej@nordic.dk">hej@nordic.dk</a>.</p>
    <script>const secret = "should not appear in visible text"; if (a < b) {}</script>
    <noscript>Enable JS</noscript>
  </main>
</body>
</html>"#;
        let doc = Html::parse(html);
        assert_eq!(doc.title().as_deref(), Some("Nordic & Co \u{2013} B\u{00e6}redygtig Tech"));
        assert_eq!(doc.select_one("html[lang]").and_then(|n| n.attr("lang").map(str::to_string)).as_deref(), Some("da"));
        assert_eq!(
            doc.select_one(r#"meta[name="description"]"#).and_then(|n| n.attr("content").map(str::to_string)).as_deref(),
            Some("Vi bygger fremtidens l\u{00f8}sninger.")
        );
        let tels: Vec<String> = doc.select(r#"a[href^="tel:"]"#).into_iter().filter_map(|n| n.attr("href").map(str::to_string)).collect();
        assert_eq!(tels, vec!["tel:+4512345678"]);
        let scripts: Vec<String> = doc.select("script[src]").into_iter().filter_map(|n| n.attr("src").map(str::to_string)).collect();
        assert_eq!(scripts, vec!["https://cdn.example.com/gtag.js"]);
        assert_eq!(doc.select("main.container a[href]").len(), 2);
        assert_eq!(doc.select("head > title").len(), 1);
        assert_eq!(doc.select("body > title").len(), 0);
        let text = doc.text();
        assert!(text.contains("Velkommen") && text.contains("Ring til os p\u{00e5} +45 12 34 56 78"), "{text}");
        assert!(!text.contains("should not appear") && !text.contains(".hidden") && !text.contains("Enable JS"), "{text}");
    }

    #[test]
    fn survives_malformed_and_deeply_nested_html() {
        let mut deep = String::new();
        for _ in 0..300 {
            deep.push_str("<div>");
        }
        deep.push_str("hi<!-- unclosed");
        let doc = Html::parse(&deep);
        assert_eq!(doc.text(), "hi");
    }

    #[test]
    fn decodes_full_html5_named_and_numeric_entities_in_one_pass() {
        let html = r#"<html><head><title>Caf&eacute; &rsaquo; Cr&egrave;me &amp;eacute;</title></head><body><p data-label="R&eacute;sum&eacute; &#128;50">Soft&shy;hyphen &ldquo;quote&rdquo; &bull; &uuml; &szlig; &#151; &bne;</p></body></html>"#;
        let doc = Html::parse(html);
        // Single-pass decoding preserves `&amp;eacute;` as `&eacute;` instead of double-decoding.
        assert_eq!(doc.title().as_deref(), Some("Caf\u{00e9} \u{203a} Cr\u{00e8}me &eacute;"));
        let p = doc.select_one("p").unwrap();
        assert_eq!(p.attr("data-label"), Some("R\u{00e9}sum\u{00e9} \u{20ac}50"));
        assert_eq!(p.raw_text(), "Soft\u{00ad}hyphen \u{201c}quote\u{201d} \u{2022} \u{00fc} \u{00df} \u{2014} =\u{20e5}");
        assert!(doc.text().contains("Soft\u{00ad}hyphen"));
    }

    #[test]
    fn normalizes_crlf_and_cr_before_tokenizing_while_keeping_char_ref_cr() {
        let html = "<html><head><meta name=\"description\" content=\"a\r\nb\rc&#13;d&#x0D;e\"></head><body><p>line1\r\nline2\rline3&#13;end</p></body></html>";
        let doc = Html::parse(html);
        assert_eq!(doc.select_one(r#"meta[name="description"]"#).and_then(|n| n.attr("content").map(str::to_string)).as_deref(), Some("a\nb\nc\rd\re"));
        assert_eq!(doc.select_one("p").unwrap().raw_text(), "line1\nline2\nline3\rend");
    }

    #[test]
    fn a_closing_tag_cut_inside_a_character_closes_nothing() {
        for (page, inside) in [
            ("<script>x</scrip\u{e9}</script>", "x</scrip\u{e9}"),
            ("<style>x</styl\u{20ac}", "x</styl\u{20ac}"),
            ("<title>x</\u{1f600}</TITLE>", "x</\u{1f600}"),
        ] {
            let parsed = Html::parse(page);
            let tag = page[1..].split('>').next().unwrap();
            assert_eq!(parsed.select_one(tag).unwrap().raw_text(), inside, "{page}");
        }
    }

    /// The end of a name was looked for in all of the text that was left, once per `&`: a page
    /// of a megabyte held a thread for minutes.
    #[test]
    fn a_text_of_ampersands_is_read_once() {
        let text = "&".repeat(1 << 20);
        let started = std::time::Instant::now();
        assert_eq!(decode_entities(&text), text);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
        // The longest name still reads, and one byte more is no name.
        let most = crate::html_entities::MAX_ENTITY_NAME_LEN;
        assert_eq!(decode_entities(&format!("&#{}65;", "0".repeat(most - 3))), "A");
        let beyond = format!("&#{}65;", "0".repeat(most - 2));
        assert_eq!(decode_entities(&beyond), beyond);
        assert_eq!(decode_entities("a &amp;&lt; b &; &nosuch; \u{e9}&gt;"), "a &< b &; &nosuch; \u{e9}>");
    }
}
