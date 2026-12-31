//! Built-in zero-Node utility CSS / Tailwind compiler (`[ui] tailwind = true` or `css = true`).
//!
//! Scans all `view.html`, `layouts/*.html`, `partials/*.html`, and `island.ts*` files in the app
//! for class tokens and emits a content-hashed static asset (`/_kumi/app.<hash>.css`).
//!
//! - Tier 2 (optional external CLI): if `styles/app.css` exists and `tailwindcss` is on `PATH`,
//!   runs `tailwindcss -i styles/app.css -o <out> --minify`.
//! - Tier 1 (default zero-dependency built-in compiler): works completely offline with zero Node
//!   or external binaries, emitting a compact modern reset plus exact minified CSS for every
//!   Tailwind-compatible utility class actually used in the app.
use crate::spec::App;
use kumi_rt::sha;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

const RESET: &str = concat!(
    "*,::before,::after{box-sizing:border-box;border:0 solid #e5e7eb}",
    "html{line-height:1.5;-webkit-text-size-adjust:100%;font-family:var(--font-sans,ui-sans-serif,system-ui,-apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,\"Helvetica Neue\",Arial,sans-serif)}",
    "body{margin:0;line-height:inherit}",
    "h1,h2,h3,h4,h5,h6{font-size:inherit;font-weight:inherit;margin:0}",
    "p,figure,blockquote,dl,dd{margin:0}",
    "ol,ul,menu{list-style:none;margin:0;padding:0}",
    "a{color:inherit;text-decoration:inherit}",
    "button,input,optgroup,select,textarea{font-family:inherit;font-size:100%;line-height:inherit;color:inherit;margin:0;padding:0}",
    "button,[type=button],[type=reset],[type=submit]{-webkit-appearance:button;background-color:transparent;background-image:none}",
    "button,[role=button]{cursor:pointer}",
    "table{border-collapse:collapse}",
    "img,svg,video,canvas{display:block;max-width:100%}"
);

/// Compute a fast content hash of every file that can contribute to built-in utility CSS, and of
/// the command that makes it: another version may know more classes or write another rule.
fn css_inputs_key(app: &App) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("{}\0pf={}", crate::driver::BUILD, app.ui_preflight));
    for (k, v) in &app.layouts {
        parts.push(format!("L:{k}\0{}", sha::hex(&sha::sha256(v.as_bytes()))));
    }
    if let Some(err) = &app.error_page {
        parts.push(format!("E:{}", sha::hex(&sha::sha256(err.as_bytes()))));
    }
    for (k, v) in &app.partials {
        parts.push(format!("P:{k}\0{}", sha::hex(&sha::sha256(v.as_bytes()))));
    }
    for (k, v) in &app.helpers {
        parts.push(format!("H:{k}\0{}", sha::hex(&sha::sha256(v.as_bytes()))));
    }
    for s in &app.specs {
        if let Some(v) = &s.view {
            parts.push(format!("V:{}\0{}", s.id, sha::hex(&sha::sha256(v.as_bytes()))));
        }
        if let Some(island) = &s.island
            && let Ok(src) = std::fs::read(island)
        {
            parts.push(format!("I:{}\0{}", s.id, sha::hex(&sha::sha256(&src))));
        }
    }
    for (url, path, mime) in &app.statics {
        if *mime == "text/css"
            && !url.starts_with("/_kumi/app.")
            && let Ok(src) = std::fs::read(path)
        {
            parts.push(format!("C:{url}\0{}", sha::hex(&sha::sha256(&src))));
        }
    }
    let joined = parts.join("\n");
    sha::hex(&sha::sha256(joined.as_bytes()))[..16].to_string()
}

/// Build (or reuse cached) utility CSS for the app when `[ui] tailwind = true` or `css = true`.
/// Registers the compiled file in `app.statics` and sets `app.ui_css_href`.
pub fn prepare(app: &mut App) {
    if !app.ui_css || app.ui_css_href.is_some() {
        return;
    }
    let dir = app.root.join(".kumi").join("css");
    let has_external_tw = app.root.join("styles/app.css").is_file();
    let cache_key = if !has_external_tw { Some(css_inputs_key(app)) } else { None };
    if let Some(ck) = &cache_key {
        let meta = dir.join(format!("cache.{ck}.txt"));
        if let Ok(saved) = std::fs::read_to_string(&meta) {
            let mut lines = saved.lines();
            if let Some(hash) = lines.next().filter(|h| h.len() == 12 && h.bytes().all(|b| b.is_ascii_hexdigit())) {
                let path = dir.join(format!("app.{hash}.css"));
                if path.is_file() {
                    for note in lines {
                        if !note.is_empty() {
                            eprintln!("{note}");
                        }
                    }
                    let url = format!("/_kumi/app.{hash}.css");
                    if !app.statics.iter().any(|(u, _, _)| u == &url) {
                        app.statics.push((url.clone(), path, "text/css"));
                    }
                    app.ui_css_href = Some(url);
                    return;
                }
            }
        }
    }
    let mut notes: Vec<String> = Vec::new();
    let css = try_external_tailwind(&app.root).unwrap_or_else(|| {
        let tokens = scan_app(app);
        let matched = tokens.iter().any(|tok| compile_class(tok).is_some());
        if app.ui_preflight && !matched {
            let msg = "kumi: note: [ui] tailwind = true matched 0 utility classes, so only the preflight reset (which zeroes h1-h6, p and list margins) is linked; set `preflight = false` or remove `tailwind = true` if this app uses its own stylesheet".to_string();
            eprintln!("{msg}");
            notes.push(msg);
        }
        let unmatched_tw: Vec<&String> = tokens
            .iter()
            .filter(|tok| looks_like_unmatched_tailwind(tok) && compile_class(tok).is_none())
            .take(8)
            .collect();
        if !unmatched_tw.is_empty() {
            let list: Vec<&str> = unmatched_tw.iter().map(|s| s.as_str()).collect();
            let msg = format!(
                "kumi: note: [ui] tailwind did not generate rules for: {} (use arbitrary values like `w-[...]`/`grid-cols-[...]` or define custom classes in app CSS)",
                list.join(", ")
            );
            eprintln!("{msg}");
            notes.push(msg);
        }
        let collisions = find_css_selector_collisions(app, &tokens);
        if !collisions.is_empty() {
            let list: Vec<String> = collisions.iter().take(6).map(|(cls, file)| format!(".{cls} ({file})")).collect();
            let msg = format!(
                "kumi: note: [ui] tailwind emitted utility class{} {} that also appear in app CSS (/_kumi/app.*.css loads after layout stylesheets, so the utility wins; rename the custom class or override its property)",
                if list.len() == 1 { "" } else { "es" },
                list.join(", ")
            );
            eprintln!("{msg}");
            notes.push(msg);
        }
        compile_tokens_with(&tokens, app.ui_preflight)
    });
    let hash = sha::hex(&sha::sha256(css.as_bytes()))[..12].to_string();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("app.{hash}.css"));
    if !path.is_file() {
        let _ = std::fs::write(&path, css.as_bytes());
    }
    if let Some(ck) = &cache_key {
        let mut meta_body = String::from(&hash);
        for n in &notes {
            meta_body.push('\n');
            meta_body.push_str(n);
        }
        let _ = std::fs::write(dir.join(format!("cache.{ck}.txt")), meta_body);
    }
    let url = format!("/_kumi/app.{hash}.css");
    if !app.statics.iter().any(|(u, _, _)| u == &url) {
        app.statics.push((url.clone(), path, "text/css"));
    }
    app.ui_css_href = Some(url);
}

/// Tier 2: if `styles/app.css` exists and `tailwindcss` is on PATH, compile via the external CLI.
fn try_external_tailwind(root: &Path) -> Option<String> {
    let input = root.join("styles/app.css");
    if !input.is_file() {
        return None;
    }
    let dir = root.join(".kumi").join("css");
    let _ = std::fs::create_dir_all(&dir);
    let out = dir.join(format!("tw-tmp-{}.css", std::process::id()));
    let status = Command::new("tailwindcss").current_dir(root).args(["-i", "styles/app.css", "-o"]).arg(&out).arg("--minify").output().ok()?;
    let compiled = if status.status.success() { std::fs::read_to_string(&out).ok() } else { None };
    let _ = std::fs::remove_file(&out);
    compiled
}

/// Scan every `view.html`, `layouts/*.html`, `partials/*.html`, and `island.ts*` file in the app.
pub fn scan_app(app: &App) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    for src in app.layouts.values() {
        extract_html_classes(src, &mut tokens);
    }
    if let Some(err) = &app.error_page {
        extract_html_classes(err, &mut tokens);
    }
    for src in app.partials.values() {
        extract_html_classes(src, &mut tokens);
    }
    for (_, src) in &app.helpers {
        extract_script_classes(src, &mut tokens);
    }
    for s in &app.specs {
        if let Some(v) = &s.view {
            extract_html_classes(v, &mut tokens);
        }
        if let Some(island) = &s.island
            && let Ok(src) = std::fs::read_to_string(island)
        {
            extract_script_classes(&src, &mut tokens);
        }
    }
    tokens
}

/// Extract class tokens from HTML (`class="..."`, `class='...'`, and `data-class:<name>=`).
pub fn extract_html_classes(src: &str, out: &mut BTreeSet<String>) {
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // Match `data-class:<token>=` on raw bytes so multi-byte UTF-8 (æ, ø, å, emoji)
        // never causes a char-boundary slice panic.
        if b[i..].starts_with(b"data-class:") {
            let start = i + "data-class:".len();
            let mut end = start;
            while end < b.len() && !matches!(b[end], b'=' | b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'"' | b'\'') {
                end += 1;
            }
            if end > start
                && let Ok(tok) = std::str::from_utf8(&b[start..end])
            {
                out.insert(tok.to_string());
            }
            i = end;
            continue;
        }
        // Match attribute `class=` or `className=` preceded by whitespace or quote
        let prefix_len = if b[i..].starts_with(b"class=") {
            Some(6)
        } else if b[i..].starts_with(b"className=") {
            Some(10)
        } else {
            None
        };
        if let Some(plen) = prefix_len {
            let boundary = i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'\n' | b'\r' | b'\'' | b'"');
            if boundary {
                let mut p = i + plen;
                while p < b.len() && b[p].is_ascii_whitespace() {
                    p += 1;
                }
                if p < b.len() && (b[p] == b'"' || b[p] == b'\'') {
                    let quote = b[p];
                    p += 1;
                    let start = p;
                    while p < b.len() && b[p] != quote {
                        // Skip template tags (`{% ... %}` / `{{ ... }}`) so string-literal quotes
                        // inside `{% if x == "live" %}` do not truncate the `class="..."` attribute.
                        if b[p] == b'{' && p + 1 < b.len() && (b[p + 1] == b'%' || b[p + 1] == b'{') {
                            let close = if b[p + 1] == b'%' { b"%}" } else { b"}}" };
                            p += 2;
                            while p + 1 < b.len() && &b[p..p + 2] != close {
                                p += 1;
                            }
                            p = (p + 2).min(b.len());
                            continue;
                        }
                        p += 1;
                    }
                    if let Ok(val) = std::str::from_utf8(&b[start..p]) {
                        push_class_attr(val, out);
                    }
                    i = (p + 1).min(b.len());
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// Extract class tokens from TypeScript / JSX island sources (`class="..."`, `className="..."`,
/// `className={'...'}`, `classList.add/toggle/remove('...')`).
fn extract_script_classes(src: &str, out: &mut BTreeSet<String>) {
    extract_html_classes(src, out);
    // Also scan string literals in className={...} or classList calls by checking quoted strings
    // whose whitespace-separated words look like utility classes.
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let q = b[i];
        if q == b'"' || q == b'\'' || q == b'`' {
            i += 1;
            let start = i;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' && i + 1 < b.len() {
                    // Advance past backslash and the full following UTF-8 character.
                    i += 1;
                    if let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) {
                        i += ch.len_utf8();
                    } else {
                        i += 1;
                    }
                    continue;
                }
                i += 1;
            }
            if let Ok(slice) = std::str::from_utf8(&b[start..i]) {
                for word in slice.split_whitespace() {
                    if compile_class(word).is_some() {
                        out.insert(word.to_string());
                    }
                }
            }
            i = (i + 1).min(b.len());
        } else {
            i += 1;
        }
    }
}

/// Split an HTML `class="..."` value into tokens, skipping `{{ ... }}` and `{% ... %}` tags
/// while keeping literal classes around and between template branches.
fn push_class_attr(val: &str, out: &mut BTreeSet<String>) {
    let mut cleaned = String::with_capacity(val.len());
    let mut rest = val;
    while !rest.is_empty() {
        let next_expr = rest.find("{{");
        let next_tag = rest.find("{%");
        let next = match (next_expr, next_tag) {
            (Some(a), Some(b)) => Some((a.min(b), if a <= b { "}}" } else { "%}" })),
            (Some(a), None) => Some((a, "}}")),
            (None, Some(b)) => Some((b, "%}")),
            (None, None) => None,
        };
        match next {
            Some((at, close)) => {
                cleaned.push_str(&rest[..at]);
                cleaned.push(' ');
                let after = &rest[at + 2..];
                if let Some(end) = after.find(close) {
                    rest = &after[end + 2..];
                } else {
                    break;
                }
            }
            None => {
                cleaned.push_str(rest);
                break;
            }
        }
    }
    for tok in cleaned.split_whitespace() {
        if !tok.is_empty() {
            out.insert(tok.to_string());
        }
    }
}

/// Compile a set of utility class tokens into clean, minified CSS with reset + utilities
/// ordered by cascade priority (base -> dark -> sm -> md -> lg -> xl -> 2xl).
#[cfg(test)]
pub fn compile_tokens(tokens: &BTreeSet<String>) -> String {
    compile_tokens_with(tokens, true)
}

/// Compile utility class tokens with optional built-in preflight/reset (`preflight = false` omits `RESET`).
pub fn compile_tokens_with(tokens: &BTreeSet<String>, preflight: bool) -> String {
    let mut base = Vec::new();
    let mut dark = Vec::new();
    let mut media: BTreeMap<u8, Vec<String>> = BTreeMap::new();
    let mut dark_media: BTreeMap<u8, Vec<String>> = BTreeMap::new();

    for tok in tokens {
        if let Some(rule) = compile_class(tok) {
            match (rule.breakpoint, rule.dark) {
                (None, false) => base.push(rule.css),
                (None, true) => dark.push(rule.css),
                (Some(bp), false) => media.entry(bp).or_default().push(rule.css),
                (Some(bp), true) => dark_media.entry(bp).or_default().push(rule.css),
            }
        }
    }

    let mut out = String::with_capacity((if preflight { RESET.len() + 48 } else { 0 }) + tokens.len() * 48);
    if preflight {
        // Wrap preflight in `@layer base` so unlayered app CSS always beats the reset, while
        // `[hidden]` stays unlayered with `!important` so the HTML `hidden` attribute always wins
        // over component display classes (e.g. `.btn { display: inline-flex }`).
        out.push_str("@layer base{");
        out.push_str(RESET);
        out.push_str("}[hidden]{display:none!important}");
    }
    let uses_tw_shadow_vars = base
        .iter()
        .chain(dark.iter())
        .chain(media.values().flatten())
        .chain(dark_media.values().flatten())
        .any(|r| r.contains("--tw-shadow") || r.contains("--tw-ring-"));
    if uses_tw_shadow_vars {
        // Register --tw-* shadow/ring variables as non-inheriting so a `ring-1` child inside a
        // `shadow-*` parent never inherits and re-paints the parent's shadow.
        out.push_str(
            "@property --tw-shadow{syntax:\"*\";inherits:false;initial-value:0 0 #0000}@property --tw-ring-shadow{syntax:\"*\";inherits:false;initial-value:0 0 #0000}@property --tw-ring-color{syntax:\"*\";inherits:false}@property --tw-ring-inset{syntax:\"*\";inherits:false}",
        );
    }
    for r in base {
        out.push_str(&r);
    }
    if !dark.is_empty() {
        out.push_str("@media (prefers-color-scheme:dark){");
        for r in dark {
            out.push_str(&r);
        }
        out.push('}');
    }
    for (bp, rules) in media {
        out.push_str("@media (min-width:");
        out.push_str(breakpoint_px(bp));
        out.push_str("){");
        for r in rules {
            out.push_str(&r);
        }
        out.push('}');
    }
    for (bp, rules) in dark_media {
        out.push_str("@media (min-width:");
        out.push_str(breakpoint_px(bp));
        out.push_str("){@media (prefers-color-scheme:dark){");
        for r in rules {
            out.push_str(&r);
        }
        out.push_str("}}");
    }
    out
}

fn breakpoint_px(bp: u8) -> &'static str {
    match bp {
        0 => "640px",
        1 => "768px",
        2 => "1024px",
        3 => "1280px",
        _ => "1536px",
    }
}

struct CompiledRule {
    breakpoint: Option<u8>,
    dark: bool,
    css: String,
}

enum RuleShape {
    /// Standard declarations directly on the selector: `.cls{decls}`.
    Direct(String),
    /// Child combinator (for `space-y-*`, `space-x-*`, `divide-y`, `divide-x`, `divide-*`):
    /// `.cls>:not([hidden])~:not([hidden]){decls}`.
    Children(String),
    /// Placeholder pseudo-element: `.cls::placeholder{decls}`.
    Placeholder(String),
}

/// Extract class selector names (e.g. `outline` from `.btn.outline { ... }`) from a CSS file,
/// skipping comments, string literals, parenthesized expressions, and declaration blocks.
fn extract_css_class_selectors(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    // Stack of open `{ ... }` blocks: `true` = nested rule group (`@media`, `@layer`, ...),
    // `false` = declaration block (`{ color: red; }`).
    let mut blocks: Vec<bool> = Vec::new();
    let mut seg_start = 0usize;
    while i < b.len() {
        // Comments `/* ... */`
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            continue;
        }
        // Quoted strings
        if b[i] == b'"' || b[i] == b'\'' {
            let q = b[i];
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                    if let Some(ch) = src.get(i..).and_then(|s| s.chars().next()) {
                        i += ch.len_utf8();
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            i = (i + 1).min(b.len());
            continue;
        }
        match b[i] {
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            b'{' => {
                let in_rule = blocks.last().copied().unwrap_or(true);
                let header = src[seg_start..i].trim_start();
                let is_at_group = in_rule && header.starts_with('@') && !header.starts_with("@font-face") && !header.starts_with("@property");
                blocks.push(is_at_group);
                i += 1;
                seg_start = i;
            }
            b'}' => {
                blocks.pop();
                i += 1;
                seg_start = i;
            }
            b';' => {
                i += 1;
                seg_start = i;
            }
            b'.' if paren_depth == 0 && blocks.last().copied().unwrap_or(true) => {
                let start = i + 1;
                if start < b.len() && b[start].is_ascii_alphabetic() {
                    let mut end = start + 1;
                    while end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'-' || b[end] == b'_') {
                        end += 1;
                    }
                    out.insert(src[start..end].to_string());
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// Find bare-word utility classes emitted by Kumi's built-in Tailwind compiler (e.g. `outline`,
/// `border`, `shadow`) that also appear as selectors in the app's own `static/*.css` stylesheets.
fn find_css_selector_collisions(app: &App, tokens: &BTreeSet<String>) -> Vec<(String, String)> {
    let emitted_bare: BTreeSet<&str> =
        tokens.iter().map(String::as_str).filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase()) && compile_class(t).is_some()).collect();
    if emitted_bare.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let mut seen = BTreeSet::new();
    for (url, path, ctype) in &app.statics {
        if *ctype != "text/css" || !url.starts_with("/static/") {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(path) else { continue };
        let selectors = extract_css_class_selectors(&src);
        let rel = url.trim_start_matches('/');
        for &cls in &emitted_bare {
            if selectors.contains(cls) && seen.insert(cls) {
                hits.push((cls.to_string(), rel.to_string()));
            }
        }
    }
    hits
}

fn looks_like_unmatched_tailwind(tok: &str) -> bool {
    if tok.contains("-[") && tok.ends_with(']') {
        return true;
    }
    if tok.starts_with('!') && tok.len() > 1 {
        return true;
    }
    let before_bracket = tok.split_once('[').map_or(tok, |(h, _)| h);
    if let Some((pref, _)) = before_bracket.split_once(':') {
        return matches!(
            pref,
            "sm" | "md"
                | "lg"
                | "xl"
                | "2xl"
                | "dark"
                | "hover"
                | "focus"
                | "focus-visible"
                | "focus-within"
                | "active"
                | "disabled"
                | "group-hover"
                | "group-focus"
                | "group-focus-within"
                | "group-active"
                | "first"
                | "last"
                | "odd"
                | "even"
        );
    }
    false
}

fn add_important(decls: String) -> String {
    decls
        .split(';')
        .filter(|d| !d.is_empty())
        .map(|d| if d.ends_with("!important") { d.to_string() } else { format!("{d}!important") })
        .collect::<Vec<_>>()
        .join(";")
}

/// Hard bounds on a single utility token so hostile 100 KB class lists or deep variant chains
/// (`hover:hover:...`) cannot trigger quadratic CPU or memory blowups.
const MAX_CLASS_LEN: usize = 320;
const MAX_VARIANTS: usize = 8;

fn compile_class(raw: &str) -> Option<CompiledRule> {
    if raw.is_empty() || raw.len() > MAX_CLASS_LEN {
        return None;
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return None;
    }
    let mut breakpoint: Option<u8> = None;
    let mut dark = false;
    let mut group_prefix: Option<&'static str> = None;
    let mut pseudos: Vec<&'static str> = Vec::new();
    let mut variants = 0usize;

    let mut rest = raw;
    // Split variant prefixes only before any `[` arbitrary value so `bg-[url(https://...)]` or
    // `[text-wrap:balance]` never splits colons inside brackets.
    while let Some(colon) = rest.find(':') {
        if rest[..colon].contains('[') {
            break;
        }
        variants += 1;
        if variants > MAX_VARIANTS {
            return None;
        }
        let prefix = &rest[..colon];
        let tail = &rest[colon + 1..];
        let mut push_pseudo = |p: &'static str| {
            if !pseudos.contains(&p) {
                pseudos.push(p);
            }
        };
        match prefix {
            "sm" => breakpoint = Some(0),
            "md" => breakpoint = Some(1),
            "lg" => breakpoint = Some(2),
            "xl" => breakpoint = Some(3),
            "2xl" => breakpoint = Some(4),
            "dark" => dark = true,
            "group-hover" => group_prefix = Some(".group:hover "),
            "group-focus" => group_prefix = Some(".group:focus "),
            "group-focus-within" => group_prefix = Some(".group:focus-within "),
            "group-active" => group_prefix = Some(".group:active "),
            "hover" => push_pseudo(":hover"),
            "focus" => push_pseudo(":focus"),
            "focus-visible" => push_pseudo(":focus-visible"),
            "focus-within" => push_pseudo(":focus-within"),
            "active" => push_pseudo(":active"),
            "disabled" => push_pseudo(":disabled"),
            "first" => push_pseudo(":first-child"),
            "last" => push_pseudo(":last-child"),
            "odd" => push_pseudo(":nth-child(odd)"),
            "even" => push_pseudo(":nth-child(even)"),
            _ => return None,
        }
        rest = tail;
    }

    let (important, rest) = match rest.strip_prefix('!') {
        Some(r) => (true, r),
        None => (false, rest),
    };

    let shape = utility_decls(rest)?;
    let mut sel = String::with_capacity(raw.len() + 32);
    if let Some(gp) = group_prefix {
        sel.push_str(gp);
    }
    sel.push('.');
    escape_selector(raw, &mut sel);
    for p in pseudos {
        sel.push_str(p);
    }
    let css = match shape {
        RuleShape::Direct(d) => format!("{sel}{{{}}}", if important { add_important(d) } else { d }),
        RuleShape::Children(d) => format!("{sel}>:not([hidden])~:not([hidden]){{{}}}", if important { add_important(d) } else { d }),
        RuleShape::Placeholder(d) => format!("{sel}::placeholder{{{}}}", if important { add_important(d) } else { d }),
    };
    Some(CompiledRule { breakpoint, dark, css })
}

fn escape_selector(raw: &str, out: &mut String) {
    for (idx, c) in raw.chars().enumerate() {
        // CSS identifiers cannot begin with an unescaped ASCII digit (e.g. `2xl:flex`).
        if idx == 0 && c.is_ascii_digit() {
            out.push_str(&format!("\\{:x} ", c as u32));
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii() {
            out.push(c);
        } else {
            out.push('\\');
            out.push(c);
        }
    }
}

fn utility_decls(u: &str) -> Option<RuleShape> {
    // Direct keyword utilities
    let direct = match u {
        // Display
        "block" => "display:block",
        "inline-block" => "display:inline-block",
        "inline" => "display:inline",
        "flex" => "display:flex",
        "inline-flex" => "display:inline-flex",
        "grid" => "display:grid",
        "inline-grid" => "display:inline-grid",
        "table" => "display:table",
        "table-row" => "display:table-row",
        "table-cell" => "display:table-cell",
        "contents" => "display:contents",
        "hidden" => "display:none",

        // Position & inset
        "static" => "position:static",
        "fixed" => "position:fixed",
        "absolute" => "position:absolute",
        "relative" => "position:relative",
        "sticky" => "position:sticky",
        "inset-0" => "inset:0px",
        "inset-x-0" => "left:0px;right:0px",
        "inset-y-0" => "top:0px;bottom:0px",
        "inset-auto" => "inset:auto",

        // Visibility & accessibility
        "visible" => "visibility:visible",
        "invisible" => "visibility:hidden",
        "sr-only" => "position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border-width:0",
        "not-sr-only" => "position:static;width:auto;height:auto;padding:0;margin:0;overflow:visible;clip:auto;white-space:normal",

        // Overflow
        "overflow-auto" => "overflow:auto",
        "overflow-hidden" => "overflow:hidden",
        "overflow-visible" => "overflow:visible",
        "overflow-scroll" => "overflow:scroll",
        "overflow-x-auto" => "overflow-x:auto",
        "overflow-x-hidden" => "overflow-x:hidden",
        "overflow-y-auto" => "overflow-y:auto",
        "overflow-y-hidden" => "overflow-y:hidden",

        // Z-index & isolation
        "isolate" => "isolation:isolate",
        "isolation-auto" => "isolation:auto",
        "z-0" => "z-index:0",
        "z-10" => "z-index:10",
        "z-20" => "z-index:20",
        "z-30" => "z-index:30",
        "z-40" => "z-index:40",
        "z-50" => "z-index:50",
        "-z-10" => "z-index:-10",
        "-z-20" => "z-index:-20",
        "-z-30" => "z-index:-30",
        "-z-40" => "z-index:-40",
        "-z-50" => "z-index:-50",
        "z-auto" => "z-index:auto",

        // Flex & Grid
        "basis-0" => "flex-basis:0px",
        "basis-auto" => "flex-basis:auto",
        "basis-full" => "flex-basis:100%",
        "basis-1/2" => "flex-basis:50%",
        "basis-1/3" => "flex-basis:33.333333%",
        "basis-2/3" => "flex-basis:66.666667%",
        "basis-1/4" => "flex-basis:25%",
        "basis-3/4" => "flex-basis:75%",
        "flex-row" => "flex-direction:row",
        "flex-row-reverse" => "flex-direction:row-reverse",
        "flex-col" => "flex-direction:column",
        "flex-col-reverse" => "flex-direction:column-reverse",
        "flex-wrap" => "flex-wrap:wrap",
        "flex-nowrap" => "flex-wrap:nowrap",
        "flex-1" => "flex:1 1 0%",
        "flex-auto" => "flex:1 1 auto",
        "flex-initial" => "flex:0 1 auto",
        "flex-none" => "flex:none",
        "grow" => "flex-grow:1",
        "grow-0" => "flex-grow:0",
        "shrink" => "flex-shrink:1",
        "shrink-0" => "flex-shrink:0",
        "items-start" => "align-items:flex-start",
        "items-end" => "align-items:flex-end",
        "items-center" => "align-items:center",
        "items-baseline" => "align-items:baseline",
        "items-stretch" => "align-items:stretch",
        "justify-normal" => "justify-content:normal",
        "justify-start" => "justify-content:flex-start",
        "justify-end" => "justify-content:flex-end",
        "justify-center" => "justify-content:center",
        "justify-between" => "justify-content:space-between",
        "justify-around" => "justify-content:space-around",
        "justify-evenly" => "justify-content:space-evenly",
        "self-auto" => "align-self:auto",
        "self-start" => "align-self:flex-start",
        "self-end" => "align-self:flex-end",
        "self-center" => "align-self:center",
        "self-stretch" => "align-self:stretch",
        "place-items-center" => "place-items:center",
        "place-content-center" => "place-content:center",
        "grid-cols-none" => "grid-template-columns:none",
        "col-auto" => "grid-column:auto",
        "col-span-full" => "grid-column:1 / -1",
        "row-span-full" => "grid-row:1 / -1",

        // Sizing
        "container" => "width:100%",
        "w-full" => "width:100%",
        "w-auto" => "width:auto",
        "w-screen" => "width:100vw",
        "w-min" => "width:min-content",
        "w-max" => "width:max-content",
        "w-fit" => "width:fit-content",
        "w-1/2" => "width:50%",
        "w-1/3" => "width:33.333333%",
        "w-2/3" => "width:66.666667%",
        "w-1/4" => "width:25%",
        "w-3/4" => "width:75%",
        "min-w-0" => "min-width:0px",
        "min-w-full" => "min-width:100%",
        "min-w-min" => "min-width:min-content",
        "min-w-max" => "min-width:max-content",
        "min-w-fit" => "min-width:fit-content",
        "max-w-none" => "max-width:none",
        "max-w-xs" => "max-width:20rem",
        "max-w-sm" => "max-width:24rem",
        "max-w-md" => "max-width:28rem",
        "max-w-lg" => "max-width:32rem",
        "max-w-xl" => "max-width:36rem",
        "max-w-2xl" => "max-width:42rem",
        "max-w-3xl" => "max-width:48rem",
        "max-w-4xl" => "max-width:56rem",
        "max-w-5xl" => "max-width:64rem",
        "max-w-6xl" => "max-width:72rem",
        "max-w-7xl" => "max-width:80rem",
        "max-w-full" => "max-width:100%",
        "max-w-prose" => "max-width:65ch",
        "h-full" => "height:100%",
        "h-auto" => "height:auto",
        "h-screen" => "height:100vh",
        "h-min" => "height:min-content",
        "h-max" => "height:max-content",
        "h-fit" => "height:fit-content",
        "min-h-0" => "min-height:0px",
        "min-h-full" => "min-height:100%",
        "min-h-screen" => "min-height:100vh",
        "max-h-full" => "max-height:100%",
        "max-h-screen" => "max-height:100vh",

        // Typography
        "text-xs" => "font-size:0.75rem;line-height:1rem",
        "text-sm" => "font-size:0.875rem;line-height:1.25rem",
        "text-base" => "font-size:1rem;line-height:1.5rem",
        "text-lg" => "font-size:1.125rem;line-height:1.75rem",
        "text-xl" => "font-size:1.25rem;line-height:1.75rem",
        "text-2xl" => "font-size:1.5rem;line-height:2rem",
        "text-3xl" => "font-size:1.875rem;line-height:2.25rem",
        "text-4xl" => "font-size:2.25rem;line-height:2.5rem",
        "text-5xl" => "font-size:3rem;line-height:1",
        "font-thin" => "font-weight:100",
        "font-light" => "font-weight:300",
        "font-normal" => "font-weight:400",
        "font-medium" => "font-weight:500",
        "font-semibold" => "font-weight:600",
        "font-bold" => "font-weight:700",
        "font-extrabold" => "font-weight:800",
        "font-sans" => "font-family:var(--font-sans,ui-sans-serif,system-ui,-apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,sans-serif)",
        "font-serif" => "font-family:var(--font-serif,ui-serif,Georgia,Cambria,\"Times New Roman\",Times,serif)",
        "font-mono" => "font-family:var(--font-mono,ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,\"Liberation Mono\",\"Courier New\",monospace)",
        "leading-none" => "line-height:1",
        "leading-tight" => "line-height:1.25",
        "leading-snug" => "line-height:1.375",
        "leading-normal" => "line-height:1.5",
        "leading-relaxed" => "line-height:1.625",
        "leading-loose" => "line-height:2",
        "leading-3" => "line-height:0.75rem",
        "leading-4" => "line-height:1rem",
        "leading-5" => "line-height:1.25rem",
        "leading-6" => "line-height:1.5rem",
        "leading-7" => "line-height:1.75rem",
        "leading-8" => "line-height:2rem",
        "leading-9" => "line-height:2.25rem",
        "leading-10" => "line-height:2.5rem",
        "tracking-tighter" => "letter-spacing:-0.05em",
        "tracking-tight" => "letter-spacing:-0.025em",
        "tracking-normal" => "letter-spacing:0em",
        "tracking-wide" => "letter-spacing:0.025em",
        "tracking-wider" => "letter-spacing:0.05em",
        "tracking-widest" => "letter-spacing:0.1em",
        "text-left" => "text-align:left",
        "text-center" => "text-align:center",
        "text-right" => "text-align:right",
        "text-justify" => "text-align:justify",
        "truncate" => "overflow:hidden;text-overflow:ellipsis;white-space:nowrap",
        "whitespace-normal" => "white-space:normal",
        "whitespace-nowrap" => "white-space:nowrap",
        "whitespace-pre" => "white-space:pre",
        "whitespace-pre-line" => "white-space:pre-line",
        "whitespace-pre-wrap" => "white-space:pre-wrap",
        "break-words" => "overflow-wrap:break-word",
        "break-all" => "word-break:break-all",
        "uppercase" => "text-transform:uppercase",
        "lowercase" => "text-transform:lowercase",
        "capitalize" => "text-transform:capitalize",
        "normal-case" => "text-transform:none",
        "italic" => "font-style:italic",
        "not-italic" => "font-style:normal",
        "underline" => "text-decoration-line:underline",
        "line-through" => "text-decoration-line:line-through",
        "no-underline" => "text-decoration-line:none",
        "antialiased" => "-webkit-font-smoothing:antialiased;-moz-osx-font-smoothing:grayscale",
        "tabular-nums" => "font-variant-numeric:tabular-nums",
        "lining-nums" => "font-variant-numeric:lining-nums",

        // Borders & Radius
        "border" => "border-width:1px",
        "border-0" => "border-width:0px",
        "border-2" => "border-width:2px",
        "border-4" => "border-width:4px",
        "border-8" => "border-width:8px",
        "border-t" => "border-top-width:1px",
        "border-t-0" => "border-top-width:0px",
        "border-t-2" => "border-top-width:2px",
        "border-r" => "border-right-width:1px",
        "border-r-0" => "border-right-width:0px",
        "border-r-2" => "border-right-width:2px",
        "border-b" => "border-bottom-width:1px",
        "border-b-0" => "border-bottom-width:0px",
        "border-b-2" => "border-bottom-width:2px",
        "border-l" => "border-left-width:1px",
        "border-l-0" => "border-left-width:0px",
        "border-l-2" => "border-left-width:2px",
        "border-x" => "border-left-width:1px;border-right-width:1px",
        "border-y" => "border-top-width:1px;border-bottom-width:1px",
        "border-solid" => "border-style:solid",
        "border-dashed" => "border-style:dashed",
        "border-dotted" => "border-style:dotted",
        "border-none" => "border-style:none",
        "rounded-none" => "border-radius:0px",
        "rounded-sm" => "border-radius:0.125rem",
        "rounded" => "border-radius:0.25rem",
        "rounded-md" => "border-radius:0.375rem",
        "rounded-lg" => "border-radius:0.5rem",
        "rounded-xl" => "border-radius:0.75rem",
        "rounded-2xl" => "border-radius:1rem",
        "rounded-3xl" => "border-radius:1.5rem",
        "rounded-full" => "border-radius:9999px",
        "rounded-t-lg" => "border-top-left-radius:0.5rem;border-top-right-radius:0.5rem",
        "rounded-b-lg" => "border-bottom-left-radius:0.5rem;border-bottom-right-radius:0.5rem",
        "rounded-t-xl" => "border-top-left-radius:0.75rem;border-top-right-radius:0.75rem",
        "rounded-b-xl" => "border-bottom-left-radius:0.75rem;border-bottom-right-radius:0.75rem",

        // Elevation & Rings (composed via --tw-ring-shadow and --tw-shadow so `ring-1` and `shadow-*` stack)
        "shadow-none" => "--tw-shadow:0 0 #0000;box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)",
        "shadow-sm" => "--tw-shadow:0 1px 2px 0 rgb(0 0 0 / 0.05);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)",
        "shadow" => "--tw-shadow:0 1px 3px 0 rgb(0 0 0 / 0.1),0 1px 2px -1px rgb(0 0 0 / 0.1);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)",
        "shadow-md" => {
            "--tw-shadow:0 4px 6px -1px rgb(0 0 0 / 0.1),0 2px 4px -2px rgb(0 0 0 / 0.1);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)"
        }
        "shadow-lg" => {
            "--tw-shadow:0 10px 15px -3px rgb(0 0 0 / 0.1),0 4px 6px -4px rgb(0 0 0 / 0.1);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)"
        }
        "shadow-xl" => {
            "--tw-shadow:0 20px 25px -5px rgb(0 0 0 / 0.1),0 8px 10px -6px rgb(0 0 0 / 0.1);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)"
        }
        "shadow-2xl" => "--tw-shadow:0 25px 50px -12px rgb(0 0 0 / 0.25);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)",
        "shadow-inner" => "--tw-shadow:inset 0 2px 4px 0 rgb(0 0 0 / 0.05);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)",
        "ring-inset" => "--tw-ring-inset:inset",
        "ring-0" => {
            "--tw-ring-shadow:var(--tw-ring-inset, ) 0 0 0 0px var(--tw-ring-color,rgb(59 130 246 / 0.5));box-shadow:var(--tw-ring-shadow),var(--tw-shadow,0 0 #0000)"
        }
        "ring-1" => {
            "--tw-ring-shadow:var(--tw-ring-inset, ) 0 0 0 1px var(--tw-ring-color,rgb(59 130 246 / 0.5));box-shadow:var(--tw-ring-shadow),var(--tw-shadow,0 0 #0000)"
        }
        "ring-2" => {
            "--tw-ring-shadow:var(--tw-ring-inset, ) 0 0 0 2px var(--tw-ring-color,rgb(59 130 246 / 0.5));box-shadow:var(--tw-ring-shadow),var(--tw-shadow,0 0 #0000)"
        }
        "ring" => {
            "--tw-ring-shadow:var(--tw-ring-inset, ) 0 0 0 3px var(--tw-ring-color,rgb(59 130 246 / 0.5));box-shadow:var(--tw-ring-shadow),var(--tw-shadow,0 0 #0000)"
        }
        "ring-4" => {
            "--tw-ring-shadow:var(--tw-ring-inset, ) 0 0 0 4px var(--tw-ring-color,rgb(59 130 246 / 0.5));box-shadow:var(--tw-ring-shadow),var(--tw-shadow,0 0 #0000)"
        }
        "outline-none" => "outline:2px solid transparent;outline-offset:2px",
        "outline" => "outline-style:solid",

        // Transitions, Interaction & Effects
        "transition" => {
            "transition-property:color,background-color,border-color,text-decoration-color,fill,stroke,opacity,box-shadow,transform,filter,backdrop-filter;transition-timing-function:cubic-bezier(0.4,0,0.2,1);transition-duration:150ms"
        }
        "transition-all" => "transition-property:all;transition-timing-function:cubic-bezier(0.4,0,0.2,1);transition-duration:150ms",
        "transition-colors" => {
            "transition-property:color,background-color,border-color,text-decoration-color,fill,stroke;transition-timing-function:cubic-bezier(0.4,0,0.2,1);transition-duration:150ms"
        }
        "transition-opacity" => "transition-property:opacity;transition-timing-function:cubic-bezier(0.4,0,0.2,1);transition-duration:150ms",
        "transition-shadow" => "transition-property:box-shadow;transition-timing-function:cubic-bezier(0.4,0,0.2,1);transition-duration:150ms",
        "transition-transform" => "transition-property:transform;transition-timing-function:cubic-bezier(0.4,0,0.2,1);transition-duration:150ms",
        "transition-none" => "transition-property:none",
        "duration-75" => "transition-duration:75ms",
        "duration-100" => "transition-duration:100ms",
        "duration-150" => "transition-duration:150ms",
        "duration-200" => "transition-duration:200ms",
        "duration-300" => "transition-duration:300ms",
        "duration-500" => "transition-duration:500ms",
        "ease-linear" => "transition-timing-function:linear",
        "ease-in" => "transition-timing-function:cubic-bezier(0.4,0,1,1)",
        "ease-out" => "transition-timing-function:cubic-bezier(0,0,0.2,1)",
        "ease-in-out" => "transition-timing-function:cubic-bezier(0.4,0,0.2,1)",
        "cursor-pointer" => "cursor:pointer",
        "cursor-default" => "cursor:default",
        "cursor-not-allowed" => "cursor:not-allowed",
        "cursor-wait" => "cursor:wait",
        "cursor-text" => "cursor:text",
        "pointer-events-none" => "pointer-events:none",
        "pointer-events-auto" => "pointer-events:auto",
        "select-none" => "user-select:none",
        "select-text" => "user-select:text",
        "select-all" => "user-select:all",
        "appearance-none" => "appearance:none",
        "resize-none" => "resize:none",
        "resize-y" => "resize:vertical",
        "backdrop-blur-none" => "backdrop-filter:blur(0)",
        "backdrop-blur" => "backdrop-filter:blur(8px)",
        "backdrop-blur-sm" => "backdrop-filter:blur(4px)",
        "backdrop-blur-md" => "backdrop-filter:blur(12px)",
        "backdrop-blur-lg" => "backdrop-filter:blur(16px)",
        "backdrop-blur-xl" => "backdrop-filter:blur(24px)",
        "backdrop-blur-2xl" => "backdrop-filter:blur(40px)",
        "backdrop-blur-3xl" => "backdrop-filter:blur(64px)",
        "underline-offset-auto" => "text-underline-offset:auto",
        "underline-offset-0" => "text-underline-offset:0px",
        "underline-offset-1" => "text-underline-offset:1px",
        "underline-offset-2" => "text-underline-offset:2px",
        "underline-offset-4" => "text-underline-offset:4px",
        "underline-offset-8" => "text-underline-offset:8px",
        "bg-gradient-to-t" => "background-image:linear-gradient(to top,var(--tw-gradient-stops))",
        "bg-gradient-to-tr" => "background-image:linear-gradient(to top right,var(--tw-gradient-stops))",
        "bg-gradient-to-r" => "background-image:linear-gradient(to right,var(--tw-gradient-stops))",
        "bg-gradient-to-br" => "background-image:linear-gradient(to bottom right,var(--tw-gradient-stops))",
        "bg-gradient-to-b" => "background-image:linear-gradient(to bottom,var(--tw-gradient-stops))",
        "bg-gradient-to-bl" => "background-image:linear-gradient(to bottom left,var(--tw-gradient-stops))",
        "bg-gradient-to-l" => "background-image:linear-gradient(to left,var(--tw-gradient-stops))",
        "bg-gradient-to-tl" => "background-image:linear-gradient(to top left,var(--tw-gradient-stops))",
        "aspect-square" => "aspect-ratio:1 / 1",
        "aspect-video" => "aspect-ratio:16 / 9",
        "object-cover" => "object-fit:cover",
        "object-contain" => "object-fit:contain",
        _ => "",
    };
    if !direct.is_empty() {
        return Some(RuleShape::Direct(direct.to_string()));
    }

    // Dividers (child combinator)
    match u {
        "divide-y" => return Some(RuleShape::Children("border-top-width:1px".into())),
        "divide-y-0" => return Some(RuleShape::Children("border-top-width:0px".into())),
        "divide-y-2" => return Some(RuleShape::Children("border-top-width:2px".into())),
        "divide-x" => return Some(RuleShape::Children("border-left-width:1px".into())),
        "divide-x-0" => return Some(RuleShape::Children("border-left-width:0px".into())),
        "divide-x-2" => return Some(RuleShape::Children("border-left-width:2px".into())),
        _ => {}
    }

    // Grid columns / spans
    if let Some(n) = u.strip_prefix("grid-cols-").and_then(|s| s.parse::<u8>().ok())
        && (1..=12).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-template-columns:repeat({n},minmax(0,1fr))")));
    }
    if let Some(n) = u.strip_prefix("col-span-").and_then(|s| s.parse::<u8>().ok())
        && (1..=12).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-column:span {n} / span {n}")));
    }
    if u == "col-start-auto" {
        return Some(RuleShape::Direct("grid-column-start:auto".into()));
    }
    if let Some(n) = u.strip_prefix("col-start-").and_then(|s| s.parse::<u8>().ok())
        && (1..=13).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-column-start:{n}")));
    }
    if u == "col-end-auto" {
        return Some(RuleShape::Direct("grid-column-end:auto".into()));
    }
    if let Some(n) = u.strip_prefix("col-end-").and_then(|s| s.parse::<u8>().ok())
        && (1..=13).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-column-end:{n}")));
    }
    if let Some(n) = u.strip_prefix("row-span-").and_then(|s| s.parse::<u8>().ok())
        && (1..=6).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-row:span {n} / span {n}")));
    }
    if u == "row-start-auto" {
        return Some(RuleShape::Direct("grid-row-start:auto".into()));
    }
    if let Some(n) = u.strip_prefix("row-start-").and_then(|s| s.parse::<u8>().ok())
        && (1..=7).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-row-start:{n}")));
    }
    if u == "row-end-auto" {
        return Some(RuleShape::Direct("grid-row-end:auto".into()));
    }
    if let Some(n) = u.strip_prefix("row-end-").and_then(|s| s.parse::<u8>().ok())
        && (1..=7).contains(&n)
    {
        return Some(RuleShape::Direct(format!("grid-row-end:{n}")));
    }

    // Opacity
    if let Some(op) = u.strip_prefix("opacity-").and_then(|s| s.parse::<u16>().ok())
        && op <= 100
    {
        let val = if op == 0 {
            "0".to_string()
        } else if op == 100 {
            "1".to_string()
        } else {
            format!("0.{op:02}").trim_end_matches('0').to_string()
        };
        return Some(RuleShape::Direct(format!("opacity:{val}")));
    }

    // Space between children
    if let Some(v) = u.strip_prefix("space-y-").and_then(spacing) {
        return Some(RuleShape::Children(format!("margin-top:{v}")));
    }
    if let Some(v) = u.strip_prefix("space-x-").and_then(spacing) {
        return Some(RuleShape::Children(format!("margin-left:{v}")));
    }

    // Gap
    if let Some(v) = u.strip_prefix("gap-x-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("column-gap:{v}")));
    }
    if let Some(v) = u.strip_prefix("gap-y-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("row-gap:{v}")));
    }
    if let Some(v) = u.strip_prefix("gap-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("gap:{v}")));
    }

    // Padding
    if let Some(v) = u.strip_prefix("p-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding:{v}")));
    }
    if let Some(v) = u.strip_prefix("px-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding-left:{v};padding-right:{v}")));
    }
    if let Some(v) = u.strip_prefix("py-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding-top:{v};padding-bottom:{v}")));
    }
    if let Some(v) = u.strip_prefix("pt-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding-top:{v}")));
    }
    if let Some(v) = u.strip_prefix("pr-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding-right:{v}")));
    }
    if let Some(v) = u.strip_prefix("pb-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding-bottom:{v}")));
    }
    if let Some(v) = u.strip_prefix("pl-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("padding-left:{v}")));
    }

    // Margin (including auto and negative values)
    let (neg, m_u) = match u.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, u),
    };
    let margin_val = |s: &str| -> Option<String> {
        if !neg && s == "auto" {
            return Some("auto".to_string());
        }
        let v = spacing(s)?;
        Some(if neg && v != "0px" { format!("-{v}") } else { v.to_string() })
    };
    if let Some(v) = m_u.strip_prefix("m-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("mx-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin-left:{v};margin-right:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("my-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin-top:{v};margin-bottom:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("mt-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin-top:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("mr-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin-right:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("mb-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin-bottom:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("ml-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("margin-left:{v}")));
    }

    // Position offsets (top-*, right-*, bottom-*, left-*, inset-*, inset-x-*, inset-y-*)
    for (pref, prop) in [("top-", "top"), ("right-", "right"), ("bottom-", "bottom"), ("left-", "left"), ("inset-", "inset")] {
        if let Some(v) = m_u.strip_prefix(pref).and_then(margin_val) {
            return Some(RuleShape::Direct(format!("{prop}:{v}")));
        }
    }
    if let Some(v) = m_u.strip_prefix("inset-x-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("left:{v};right:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("inset-y-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("top:{v};bottom:{v}")));
    }

    // Scroll margin & scroll padding
    if let Some(v) = m_u.strip_prefix("scroll-m-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("scroll-margin:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("scroll-mx-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("scroll-margin-left:{v};scroll-margin-right:{v}")));
    }
    if let Some(v) = m_u.strip_prefix("scroll-my-").and_then(margin_val) {
        return Some(RuleShape::Direct(format!("scroll-margin-top:{v};scroll-margin-bottom:{v}")));
    }
    for (pref, prop) in [
        ("scroll-mt-", "scroll-margin-top"),
        ("scroll-mr-", "scroll-margin-right"),
        ("scroll-mb-", "scroll-margin-bottom"),
        ("scroll-ml-", "scroll-margin-left"),
    ] {
        if let Some(v) = m_u.strip_prefix(pref).and_then(margin_val) {
            return Some(RuleShape::Direct(format!("{prop}:{v}")));
        }
    }
    if let Some(v) = u.strip_prefix("scroll-p-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("scroll-padding:{v}")));
    }
    if let Some(v) = u.strip_prefix("scroll-px-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("scroll-padding-left:{v};scroll-padding-right:{v}")));
    }
    if let Some(v) = u.strip_prefix("scroll-py-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("scroll-padding-top:{v};scroll-padding-bottom:{v}")));
    }
    for (pref, prop) in [
        ("scroll-pt-", "scroll-padding-top"),
        ("scroll-pr-", "scroll-padding-right"),
        ("scroll-pb-", "scroll-padding-bottom"),
        ("scroll-pl-", "scroll-padding-left"),
    ] {
        if let Some(v) = u.strip_prefix(pref).and_then(spacing) {
            return Some(RuleShape::Direct(format!("{prop}:{v}")));
        }
    }

    // Width / Height / Size on spacing scale
    if let Some(v) = u.strip_prefix("w-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("width:{v}")));
    }
    if let Some(v) = u.strip_prefix("h-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("height:{v}")));
    }
    if let Some(v) = u.strip_prefix("max-h-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("max-height:{v}")));
    }
    if let Some(v) = u.strip_prefix("size-").and_then(spacing) {
        return Some(RuleShape::Direct(format!("width:{v};height:{v}")));
    }

    // Colors: bg-*, text-*, border-*, ring-*, divide-*, placeholder-*, fill-*, stroke-*
    if u == "fill-none" {
        return Some(RuleShape::Direct("fill:none".into()));
    }
    if u == "stroke-none" {
        return Some(RuleShape::Direct("stroke:none".into()));
    }
    if let Some(c) = u.strip_prefix("bg-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("background-color:{c}")));
    }
    if let Some(c) = u.strip_prefix("text-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("color:{c}")));
    }
    if let Some(c) = u.strip_prefix("border-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("border-color:{c}")));
    }
    if let Some(c) = u.strip_prefix("fill-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("fill:{c}")));
    }
    if let Some(c) = u.strip_prefix("stroke-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("stroke:{c}")));
    }
    if let Some(c) = u.strip_prefix("ring-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("--tw-ring-color:{c}")));
    }
    if let Some(c) = u.strip_prefix("divide-").and_then(color_val) {
        return Some(RuleShape::Children(format!("border-color:{c}")));
    }
    if let Some(c) = u.strip_prefix("placeholder-").and_then(color_val) {
        return Some(RuleShape::Placeholder(format!("color:{c}")));
    }
    if let Some(c) = u.strip_prefix("from-").and_then(color_val) {
        return Some(RuleShape::Direct(format!(
            "--tw-gradient-from:{c};--tw-gradient-to:transparent;--tw-gradient-stops:var(--tw-gradient-from),var(--tw-gradient-to)"
        )));
    }
    if let Some(c) = u.strip_prefix("via-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("--tw-gradient-to:transparent;--tw-gradient-stops:var(--tw-gradient-from),{c},var(--tw-gradient-to)")));
    }
    if let Some(c) = u.strip_prefix("to-").and_then(color_val) {
        return Some(RuleShape::Direct(format!("--tw-gradient-to:{c}")));
    }

    // Arbitrary values (`grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]`, `text-[0.85rem]`,
    // `bg-[#f6f5ff]`, `h-[28%]`, `-mt-[12px]`, `[text-wrap:balance]`).
    if let Some(shape) = arbitrary_decls(u) {
        return Some(shape);
    }

    None
}

/// Sanitize and decode a Tailwind arbitrary bracket value (`_` -> space outside `var(...)` / `url(...)`).
/// Refuses characters and constructs that could break out of a CSS declaration block, comment out
/// subsequent rules, inject `<style>`/`@import`/`expression()`/`javascript:`, or leave unbalanced
/// quotes, parentheses, or brackets.
fn decode_arbitrary_value(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 256 {
        return None;
    }
    if raw.chars().any(|c| matches!(c, '{' | '}' | ';' | '<' | '>' | '\u{2028}' | '\u{2029}') || c.is_control()) {
        return None;
    }
    if raw.contains("/*") || raw.contains("*/") {
        return None;
    }
    // Convert `_` to space unless escaped `\_` or inside `var(...)` / `url(...)`.
    // Any backslash other than `\_` is refused: a trailing `\` escapes the closing `}` of the
    // declaration block, and CSS hex escapes (`\75 rl`, `\3b`) can smuggle blocked tokens.
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    let mut preserve_depth: usize = 0;
    while i < bytes.len() {
        if preserve_depth == 0 && (raw[i..].starts_with("var(") || raw[i..].starts_with("url(")) {
            out.push_str(&raw[i..i + 4]);
            i += 4;
            preserve_depth = 1;
            continue;
        }
        if bytes[i] == b'\\' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'_' {
                out.push('_');
                i += 2;
                continue;
            }
            return None;
        }
        if preserve_depth > 0 {
            let c = raw[i..].chars().next()?;
            if c == '(' {
                preserve_depth += 1;
            } else if c == ')' {
                preserve_depth -= 1;
            }
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        if bytes[i] == b'_' {
            out.push(' ');
            i += 1;
            continue;
        }
        let c = raw[i..].chars().next()?;
        out.push(c);
        i += c.len_utf8();
    }
    if !has_balanced_delimiters(&out) || has_dangerous_css_value(&out) {
        return None;
    }
    Some(out)
}

fn has_balanced_delimiters(s: &str) -> bool {
    let mut in_quote: Option<char> = None;
    let mut parens = 0usize;
    let mut brackets = 0usize;
    for c in s.chars() {
        if let Some(q) = in_quote {
            if c == q {
                in_quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_quote = Some(c),
            '(' => parens += 1,
            ')' => {
                if parens == 0 {
                    return false;
                }
                parens -= 1;
            }
            '[' => brackets += 1,
            ']' => {
                if brackets == 0 {
                    return false;
                }
                brackets -= 1;
            }
            _ => {}
        }
    }
    in_quote.is_none() && parens == 0 && brackets == 0
}

fn has_dangerous_css_value(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    if lower.contains("@import") || lower.contains("/*") || lower.contains("*/") {
        return true;
    }
    // Strip ASCII whitespace and quotes to catch obfuscations like `expression (` or `url( "javascript:..." )`.
    let compact: String = lower.chars().filter(|c| !c.is_ascii_whitespace() && !matches!(c, '"' | '\'')).collect();
    if compact.contains("expression(") || compact.contains("javascript:") || compact.contains("vbscript:") {
        return true;
    }
    let mut rest = compact.as_str();
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        if rest.starts_with("data:")
            && !(rest.starts_with("data:image/png")
                || rest.starts_with("data:image/jpeg")
                || rest.starts_with("data:image/jpg")
                || rest.starts_with("data:image/gif")
                || rest.starts_with("data:image/webp")
                || rest.starts_with("data:image/avif"))
        {
            return true;
        }
    }
    false
}

fn looks_like_css_length(v: &str) -> bool {
    let t = v.trim();
    if t.starts_with("calc(") || t.starts_with("clamp(") || t.starts_with("min(") || t.starts_with("max(") {
        return true;
    }
    let body = t.strip_prefix('-').unwrap_or(t);
    body.starts_with(|c: char| c.is_ascii_digit() || c == '.')
}

fn looks_like_css_color(v: &str) -> bool {
    let t = v.trim();
    t.starts_with('#')
        || t.starts_with("rgb(")
        || t.starts_with("rgba(")
        || t.starts_with("hsl(")
        || t.starts_with("hsla(")
        || t.starts_with("oklch(")
        || t.starts_with("oklab(")
        || t.starts_with("color(")
        || t.starts_with("color-mix(")
        || t == "transparent"
        || t == "currentColor"
}

fn arbitrary_decls(u: &str) -> Option<RuleShape> {
    // Arbitrary property syntax: `[text-wrap:balance]` or `[--card-pad:1rem]`
    if let Some(inner) = u.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let (prop, val) = inner.split_once(':')?;
        if prop.is_empty()
            || !prop.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || prop.eq_ignore_ascii_case("behavior")
            || prop.eq_ignore_ascii_case("-moz-binding")
            || prop.eq_ignore_ascii_case("binding")
        {
            return None;
        }
        let decoded = decode_arbitrary_value(val)?;
        return Some(RuleShape::Direct(format!("{prop}:{decoded}")));
    }

    let (neg, body) = match u.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, u),
    };
    let (prefix, rest) = body.split_once("-[")?;
    let (raw_val, alpha) = match rest.rsplit_once("]/") {
        Some((inner, a)) => {
            if a.is_empty() || !a.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let pct = a.parse::<u16>().ok().filter(|p| *p <= 100)?;
            (inner, Some(pct))
        }
        None => (rest.strip_suffix(']')?, None),
    };
    let val = decode_arbitrary_value(raw_val)?;
    let val = match alpha {
        None | Some(100) => val,
        Some(pct) => format!("color-mix(in srgb,{val} {pct}%,transparent)"),
    };
    let signed = |v: &str| -> String { if neg { format!("calc(({v}) * -1)") } else { v.to_string() } };

    // Spacing & position (supports leading `-`)
    match prefix {
        "m" => return Some(RuleShape::Direct(format!("margin:{}", signed(&val)))),
        "mx" => {
            let v = signed(&val);
            return Some(RuleShape::Direct(format!("margin-left:{v};margin-right:{v}")));
        }
        "my" => {
            let v = signed(&val);
            return Some(RuleShape::Direct(format!("margin-top:{v};margin-bottom:{v}")));
        }
        "mt" => return Some(RuleShape::Direct(format!("margin-top:{}", signed(&val)))),
        "mr" => return Some(RuleShape::Direct(format!("margin-right:{}", signed(&val)))),
        "mb" => return Some(RuleShape::Direct(format!("margin-bottom:{}", signed(&val)))),
        "ml" => return Some(RuleShape::Direct(format!("margin-left:{}", signed(&val)))),
        "top" => return Some(RuleShape::Direct(format!("top:{}", signed(&val)))),
        "right" => return Some(RuleShape::Direct(format!("right:{}", signed(&val)))),
        "bottom" => return Some(RuleShape::Direct(format!("bottom:{}", signed(&val)))),
        "left" => return Some(RuleShape::Direct(format!("left:{}", signed(&val)))),
        "inset" => return Some(RuleShape::Direct(format!("inset:{}", signed(&val)))),
        "inset-x" => {
            let v = signed(&val);
            return Some(RuleShape::Direct(format!("left:{v};right:{v}")));
        }
        "inset-y" => {
            let v = signed(&val);
            return Some(RuleShape::Direct(format!("top:{v};bottom:{v}")));
        }
        "translate-x" => return Some(RuleShape::Direct(format!("transform:translateX({})", signed(&val)))),
        "translate-y" => return Some(RuleShape::Direct(format!("transform:translateY({})", signed(&val)))),
        "rotate" => return Some(RuleShape::Direct(format!("transform:rotate({})", signed(&val)))),
        "z" => return Some(RuleShape::Direct(format!("z-index:{}", if neg { format!("-{val}") } else { val }))),
        _ if neg => return None,
        _ => {}
    }

    let decl = match prefix {
        // Grid & flex
        "grid-cols" => format!("grid-template-columns:{val}"),
        "grid-rows" => format!("grid-template-rows:{val}"),
        "auto-cols" => format!("grid-auto-columns:{val}"),
        "auto-rows" => format!("grid-auto-rows:{val}"),
        "col" => format!("grid-column:{val}"),
        "row" => format!("grid-row:{val}"),
        "col-span" => format!("grid-column:span {val} / span {val}"),
        "col-start" => format!("grid-column-start:{val}"),
        "col-end" => format!("grid-column-end:{val}"),
        "row-span" => format!("grid-row:span {val} / span {val}"),
        "row-start" => format!("grid-row-start:{val}"),
        "row-end" => format!("grid-row-end:{val}"),
        "basis" => format!("flex-basis:{val}"),
        "flex" => format!("flex:{val}"),
        "order" => format!("order:{val}"),

        // Sizing
        "w" => format!("width:{val}"),
        "h" => format!("height:{val}"),
        "size" => format!("width:{val};height:{val}"),
        "min-w" => format!("min-width:{val}"),
        "max-w" => format!("max-width:{val}"),
        "min-h" => format!("min-height:{val}"),
        "max-h" => format!("max-height:{val}"),
        "aspect" => format!("aspect-ratio:{val}"),

        // Padding & gap
        "p" => format!("padding:{val}"),
        "px" => format!("padding-left:{val};padding-right:{val}"),
        "py" => format!("padding-top:{val};padding-bottom:{val}"),
        "pt" => format!("padding-top:{val}"),
        "pr" => format!("padding-right:{val}"),
        "pb" => format!("padding-bottom:{val}"),
        "pl" => format!("padding-left:{val}"),
        "gap" => format!("gap:{val}"),
        "gap-x" => format!("column-gap:{val}"),
        "gap-y" => format!("row-gap:{val}"),
        "space-x" => return Some(RuleShape::Children(format!("margin-left:{val}"))),
        "space-y" => return Some(RuleShape::Children(format!("margin-top:{val}"))),

        // Typography & colors
        "text" => {
            if let Some(v) = val.strip_prefix("length:") {
                format!("font-size:{v}")
            } else if let Some(v) = val.strip_prefix("color:") {
                format!("color:{v}")
            } else if looks_like_css_color(&val) {
                format!("color:{val}")
            } else if looks_like_css_length(&val) {
                format!("font-size:{val}")
            } else {
                format!("color:{val}")
            }
        }
        "bg" => {
            if val.starts_with("url(") || val.starts_with("linear-gradient(") || val.starts_with("radial-gradient(") || val.starts_with("conic-gradient(") {
                format!("background-image:{val}")
            } else {
                format!("background-color:{val}")
            }
        }
        "border" => {
            if let Some(v) = val.strip_prefix("length:") {
                format!("border-width:{v}")
            } else if let Some(v) = val.strip_prefix("color:") {
                format!("border-color:{v}")
            } else if looks_like_css_length(&val) {
                format!("border-width:{val}")
            } else {
                format!("border-color:{val}")
            }
        }
        "border-t" => format!("border-top-width:{val}"),
        "border-r" => format!("border-right-width:{val}"),
        "border-b" => format!("border-bottom-width:{val}"),
        "border-l" => format!("border-left-width:{val}"),
        "rounded" => format!("border-radius:{val}"),
        "rounded-t" => format!("border-top-left-radius:{val};border-top-right-radius:{val}"),
        "rounded-b" => format!("border-bottom-left-radius:{val};border-bottom-right-radius:{val}"),
        "rounded-l" => format!("border-top-left-radius:{val};border-bottom-left-radius:{val}"),
        "rounded-r" => format!("border-top-right-radius:{val};border-bottom-right-radius:{val}"),
        "leading" => format!("line-height:{val}"),
        "tracking" => format!("letter-spacing:{val}"),
        "font" => {
            if val.chars().all(|c| c.is_ascii_digit()) {
                format!("font-weight:{val}")
            } else {
                format!("font-family:{val}")
            }
        }
        "shadow" => format!("--tw-shadow:{val};box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)"),
        "opacity" => format!("opacity:{val}"),
        "duration" => format!("transition-duration:{val}"),
        "delay" => format!("transition-delay:{val}"),
        "scale" => format!("transform:scale({val})"),
        "ring" => format!("--tw-ring-color:{val}"),
        "outline" => format!("outline:{val}"),
        "fill" => format!("fill:{val}"),
        "stroke" => format!("stroke:{val}"),
        "accent" => format!("accent-color:{val}"),
        "caret" => format!("caret-color:{val}"),
        "decoration" => format!("text-decoration-color:{val}"),
        "underline-offset" => format!("text-underline-offset:{val}"),
        "scroll-m" => format!("scroll-margin:{val}"),
        "scroll-mt" => format!("scroll-margin-top:{val}"),
        "scroll-mr" => format!("scroll-margin-right:{val}"),
        "scroll-mb" => format!("scroll-margin-bottom:{val}"),
        "scroll-ml" => format!("scroll-margin-left:{val}"),
        "scroll-p" => format!("scroll-padding:{val}"),
        "scroll-pt" => format!("scroll-padding-top:{val}"),
        "scroll-pr" => format!("scroll-padding-right:{val}"),
        "scroll-pb" => format!("scroll-padding-bottom:{val}"),
        "scroll-pl" => format!("scroll-padding-left:{val}"),
        "from" => format!("--tw-gradient-from:{val};--tw-gradient-to:transparent;--tw-gradient-stops:var(--tw-gradient-from),var(--tw-gradient-to)"),
        "via" => format!("--tw-gradient-to:transparent;--tw-gradient-stops:var(--tw-gradient-from),{val},var(--tw-gradient-to)"),
        "to" => format!("--tw-gradient-to:{val}"),
        "content" => format!("content:{val}"),
        "divide" => return Some(RuleShape::Children(format!("border-color:{val}"))),
        "placeholder" => return Some(RuleShape::Placeholder(format!("color:{val}"))),
        _ => return None,
    };
    Some(RuleShape::Direct(decl))
}

fn spacing(k: &str) -> Option<&'static str> {
    Some(match k {
        "0" => "0px",
        "px" => "1px",
        "0.5" => "0.125rem",
        "1" => "0.25rem",
        "1.5" => "0.375rem",
        "2" => "0.5rem",
        "2.5" => "0.625rem",
        "3" => "0.75rem",
        "3.5" => "0.875rem",
        "4" => "1rem",
        "5" => "1.25rem",
        "6" => "1.5rem",
        "7" => "1.75rem",
        "8" => "2rem",
        "9" => "2.25rem",
        "10" => "2.5rem",
        "11" => "2.75rem",
        "12" => "3rem",
        "14" => "3.5rem",
        "16" => "4rem",
        "20" => "5rem",
        "24" => "6rem",
        "28" => "7rem",
        "32" => "8rem",
        "36" => "9rem",
        "40" => "10rem",
        "44" => "11rem",
        "48" => "12rem",
        "52" => "13rem",
        "56" => "14rem",
        "60" => "15rem",
        "64" => "16rem",
        "72" => "18rem",
        "80" => "20rem",
        "96" => "24rem",
        _ => return None,
    })
}

fn color_val(spec: &str) -> Option<String> {
    let (name, alpha) = match spec.split_once('/') {
        Some((n, a)) => {
            let pct = a.parse::<u16>().ok().filter(|p| *p <= 100)?;
            (n, Some(pct))
        }
        None => (spec, None),
    };
    let hex = match name {
        "transparent" => return Some("transparent".to_string()),
        "current" => {
            return Some(match alpha {
                None | Some(100) => "currentColor".to_string(),
                Some(pct) => format!("color-mix(in srgb,currentColor {pct}%,transparent)"),
            });
        }
        "white" => "#ffffff",
        "black" => "#000000",
        _ => {
            let (family, shade) = name.split_once('-')?;
            palette(family, shade)?
        }
    };
    match alpha {
        None | Some(100) => Some(hex.to_string()),
        Some(pct) => {
            let r = u8::from_str_radix(&hex[1..3], 16).ok()?;
            let g = u8::from_str_radix(&hex[3..5], 16).ok()?;
            let b = u8::from_str_radix(&hex[5..7], 16).ok()?;
            let a = if pct == 0 { "0".to_string() } else { format!("0.{pct:02}").trim_end_matches('0').to_string() };
            Some(format!("rgb({r} {g} {b} / {a})"))
        }
    }
}

fn palette(family: &str, shade: &str) -> Option<&'static str> {
    let idx = match shade {
        "50" => 0,
        "100" => 1,
        "200" => 2,
        "300" => 3,
        "400" => 4,
        "500" => 5,
        "600" => 6,
        "700" => 7,
        "800" => 8,
        "900" => 9,
        "950" => 10,
        _ => return None,
    };
    let row: &[&str; 11] = match family {
        "slate" => &["#f8fafc", "#f1f5f9", "#e2e8f0", "#cbd5e1", "#94a3b8", "#64748b", "#475569", "#334155", "#1e293b", "#0f172a", "#020617"],
        "gray" => &["#f9fafb", "#f3f4f6", "#e5e7eb", "#d1d5db", "#9ca3af", "#6b7280", "#4b5563", "#374151", "#1f2937", "#111827", "#030712"],
        "zinc" => &["#fafafa", "#f4f4f5", "#e4e4e7", "#d4d4d8", "#a1a1aa", "#71717a", "#52525b", "#3f3f46", "#27272a", "#18181b", "#09090b"],
        "neutral" => &["#fafafa", "#f5f5f5", "#e5e5e5", "#d4d4d4", "#a3a3a3", "#737373", "#525252", "#404040", "#262626", "#171717", "#0a0a0a"],
        "red" => &["#fef2f2", "#fee2e2", "#fecaca", "#fca5a5", "#f87171", "#ef4444", "#dc2626", "#b91c1c", "#991b1b", "#7f1d1d", "#450a0a"],
        "amber" => &["#fffbeb", "#fef3c7", "#fde68a", "#fcd34d", "#fbbf24", "#f59e0b", "#d97706", "#b45309", "#92400e", "#78350f", "#451a03"],
        "emerald" => &["#ecfdf5", "#d1fae5", "#a7f3d0", "#6ee7b7", "#34d399", "#10b981", "#059669", "#047857", "#065f46", "#064e3b", "#022c22"],
        "green" => &["#f0fdf4", "#dcfce7", "#bbf7d0", "#86efac", "#4ade80", "#22c55e", "#16a34a", "#15803d", "#166534", "#14532d", "#052e16"],
        "blue" => &["#eff6ff", "#dbeafe", "#bfdbfe", "#93c5fd", "#60a5fa", "#3b82f6", "#2563eb", "#1d4ed8", "#1e40af", "#1e3a8a", "#172554"],
        "indigo" => &["#eef2ff", "#e0e7ff", "#c7d2fe", "#a5b4fc", "#818cf8", "#6366f1", "#4f46e5", "#4338ca", "#3730a3", "#312e81", "#1e1b4b"],
        "violet" => &["#f5f3ff", "#ede9fe", "#ddd6fe", "#c4b5fd", "#a78bfa", "#8b5cf6", "#7c3aed", "#6d28d9", "#5b21b6", "#4c1d95", "#2e1065"],
        _ => return None,
    };
    Some(row[idx])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_compiles_core_utilities_and_variants() {
        let html = r#"<div class="max-w-4xl mx-auto px-4 py-6 flex items-center justify-between bg-slate-900 text-white rounded-xl shadow-md hover:bg-indigo-600 md:grid md:grid-cols-3 dark:bg-zinc-950 {% if active %}border-blue-500{% end %} unknown-custom"></div>"#;
        let mut tokens = BTreeSet::new();
        extract_html_classes(html, &mut tokens);
        assert!(tokens.contains("max-w-4xl") && tokens.contains("border-blue-500") && tokens.contains("hover:bg-indigo-600"));
        let css = compile_tokens(&tokens);
        assert!(css.contains(".max-w-4xl{max-width:56rem}"), "{css}");
        assert!(css.contains(".mx-auto{margin-left:auto;margin-right:auto}"), "{css}");
        assert!(css.contains(".hover\\:bg-indigo-600:hover{background-color:#4f46e5}"), "{css}");
        assert!(css.contains("@media (prefers-color-scheme:dark){.dark\\:bg-zinc-950{background-color:#09090b}}"), "{css}");
        assert!(css.contains("@media (min-width:768px){.md\\:grid{display:grid}.md\\:grid-cols-3{grid-template-columns:repeat(3,minmax(0,1fr))}}"), "{css}");
        assert!(!css.contains("unknown-custom"), "{css}");
    }

    #[test]
    fn handles_multibyte_utf8_danish_and_emoji_without_panicking() {
        let html = r#"<section class="p-4 bg-white text-slate-900"><h1>Velkommen til København — æøå ÆØÅ 🚀</h1><button data-class:active="open" class="px-3 py-2 rounded-md">Århus & Øresund</button></section>"#;
        let mut tokens = BTreeSet::new();
        extract_html_classes(html, &mut tokens);
        assert!(tokens.contains("p-4") && tokens.contains("px-3") && tokens.contains("rounded-md") && tokens.contains("active"), "{tokens:?}");
        let ts = r#"const msg = "København æøå \"Århus\""; el.className = "flex gap-2 bg-indigo-600";"#;
        extract_script_classes(ts, &mut tokens);
        assert!(tokens.contains("flex") && tokens.contains("gap-2") && tokens.contains("bg-indigo-600"), "{tokens:?}");
    }

    #[test]
    fn compiles_arbitrary_values_with_breakpoints_and_rejects_css_injection() {
        let html = r#"<div class="grid grid-cols-1 lg:grid-cols-[minmax(0,0.95fr)_minmax(0,1.1fr)] text-[0.85rem] text-[#111827] h-[28%] bg-[#f6f5ff] hover:bg-[var(--card_bg)] -mt-[12px] [text-wrap:balance] ring-1 ring-[var(--accent)]/40 shadow-md bg-[red;body{display:none}]"></div>"#;
        let mut tokens = BTreeSet::new();
        extract_html_classes(html, &mut tokens);
        let css = compile_tokens(&tokens);
        assert!(
            css.contains("@media (min-width:1024px){.lg\\:grid-cols-\\[minmax\\(0\\,0\\.95fr\\)_minmax\\(0\\,1\\.1fr\\)\\]{grid-template-columns:minmax(0,0.95fr) minmax(0,1.1fr)}}"),
            "{css}"
        );
        assert!(css.contains(".text-\\[0\\.85rem\\]{font-size:0.85rem}"), "{css}");
        assert!(css.contains(".text-\\[\\#111827\\]{color:#111827}"), "{css}");
        assert!(css.contains(".h-\\[28\\%\\]{height:28%}"), "{css}");
        assert!(css.contains(".bg-\\[\\#f6f5ff\\]{background-color:#f6f5ff}"), "{css}");
        assert!(css.contains(".hover\\:bg-\\[var\\(--card_bg\\)\\]:hover{background-color:var(--card_bg)}"), "{css}");
        assert!(css.contains(".-mt-\\[12px\\]{margin-top:calc((12px) * -1)}"), "{css}");
        assert!(css.contains(".\\[text-wrap\\:balance\\]{text-wrap:balance}"), "{css}");
        assert!(css.contains("@property --tw-shadow{syntax:\"*\";inherits:false;initial-value:0 0 #0000}"), "{css}");
        assert!(css.contains(".ring-1{--tw-ring-shadow:var(--tw-ring-inset, ) 0 0 0 1px var(--tw-ring-color,rgb(59 130 246 / 0.5));box-shadow:var(--tw-ring-shadow),var(--tw-shadow,0 0 #0000)}"), "{css}");
        assert!(css.contains(".ring-\\[var\\(--accent\\)\\]\\/40{--tw-ring-color:color-mix(in srgb,var(--accent) 40%,transparent)}"), "{css}");
        assert!(css.contains(".shadow-md{--tw-shadow:0 4px 6px -1px rgb(0 0 0 / 0.1),0 2px 4px -2px rgb(0 0 0 / 0.1);box-shadow:var(--tw-ring-shadow,0 0 #0000),var(--tw-shadow)}"), "{css}");
        assert!(!css.contains("display:none}"), "must reject CSS injection: {css}");
    }

    #[test]
    fn compiles_negative_insets_scroll_blur_underline_important_group_and_gradients() {
        let html = r#"<div class="-inset-2 -inset-x-4 backdrop-blur-2xl scroll-mt-16 scroll-p-4 underline-offset-4 !hidden md:!flex group-hover:text-blue-600 group-focus:ring-indigo-500 bg-gradient-to-r from-indigo-500 via-blue-500 to-emerald-500"></div>"#;
        let mut tokens = BTreeSet::new();
        extract_html_classes(html, &mut tokens);
        let css = compile_tokens(&tokens);
        assert!(css.contains(".-inset-2{inset:-0.5rem}"), "{css}");
        assert!(css.contains(".-inset-x-4{left:-1rem;right:-1rem}"), "{css}");
        assert!(css.contains(".backdrop-blur-2xl{backdrop-filter:blur(40px)}"), "{css}");
        assert!(css.contains(".scroll-mt-16{scroll-margin-top:4rem}"), "{css}");
        assert!(css.contains(".scroll-p-4{scroll-padding:1rem}"), "{css}");
        assert!(css.contains(".underline-offset-4{text-underline-offset:4px}"), "{css}");
        assert!(css.contains(".\\!hidden{display:none!important}"), "{css}");
        assert!(css.contains("@media (min-width:768px){.md\\:\\!flex{display:flex!important}}"), "{css}");
        assert!(css.contains(".group:hover .group-hover\\:text-blue-600{color:#2563eb}"), "{css}");
        assert!(css.contains(".group:focus .group-focus\\:ring-indigo-500{--tw-ring-color:#6366f1}"), "{css}");
        assert!(css.contains(".bg-gradient-to-r{background-image:linear-gradient(to right,var(--tw-gradient-stops))}"), "{css}");
        assert!(css.contains(".from-indigo-500{--tw-gradient-from:#6366f1;"), "{css}");
        assert!(css.contains(".via-blue-500{--tw-gradient-to:transparent;--tw-gradient-stops:var(--tw-gradient-from),#3b82f6,var(--tw-gradient-to)}"), "{css}");
        assert!(css.contains(".to-emerald-500{--tw-gradient-to:#10b981}"), "{css}");
    }

    #[test]
    fn button_preflight_font_vars_col_start_and_current_alpha() {
        let html = r#"<button class="font-mono font-sans col-start-2 md:col-start-3 col-end-13 row-start-2 border-current border-current/25"></button>"#;
        let mut tokens = BTreeSet::new();
        extract_html_classes(html, &mut tokens);
        let css = compile_tokens(&tokens);
        assert!(
            css.contains("button,[type=button],[type=reset],[type=submit]{-webkit-appearance:button;background-color:transparent;background-image:none}"),
            "{css}"
        );
        assert!(css.contains(".font-mono{font-family:var(--font-mono,"), "{css}");
        assert!(css.contains(".font-sans{font-family:var(--font-sans,"), "{css}");
        assert!(css.contains(".col-start-2{grid-column-start:2}"), "{css}");
        assert!(css.contains("@media (min-width:768px){.md\\:col-start-3{grid-column-start:3}}"), "{css}");
        assert!(css.contains(".col-end-13{grid-column-end:13}"), "{css}");
        assert!(css.contains(".row-start-2{grid-row-start:2}"), "{css}");
        assert!(css.contains(".border-current{border-color:currentColor}"), "{css}");
        assert!(css.contains(".border-current\\/25{border-color:color-mix(in srgb,currentColor 25%,transparent)}"), "{css}");
    }

    #[test]
    fn extracts_classes_past_quoted_template_conditions_and_svg_colors() {
        let html = r#"<span class="rounded-full {% if p.status == "live" %}bg-emerald-500{% else %}border border-current fill-current stroke-current/50{% end %}"></span>"#;
        let mut tokens = BTreeSet::new();
        extract_html_classes(html, &mut tokens);
        let css = compile_tokens(&tokens);
        assert!(css.contains(".rounded-full{border-radius:9999px}"), "{css}");
        assert!(css.contains(".bg-emerald-500{background-color:#10b981}"), "{css}");
        assert!(css.contains(".border{border-width:1px}"), "{css}");
        assert!(css.contains(".border-current{border-color:currentColor}"), "{css}");
        assert!(css.contains(".fill-current{fill:currentColor}"), "{css}");
        assert!(css.contains(".stroke-current\\/50{stroke:color-mix(in srgb,currentColor 50%,transparent)}"), "{css}");
    }

    #[test]
    fn detects_app_css_class_selector_collisions() {
        let css = r#"
/* .ignored-comment { color: red; } */
.btn.outline { border: 1px solid currentColor; background: url(icon.svg); opacity: 0.5; }
@media (min-width: 768px) {
    .card.shadow:hover { box-shadow: 0 1px 2px #000; }
}
@property --x { syntax: "*"; initial-value: .not-a-selector; }
"#;
        let selectors = extract_css_class_selectors(css);
        assert!(selectors.contains("btn") && selectors.contains("outline") && selectors.contains("card") && selectors.contains("shadow"), "{selectors:?}");
        assert!(!selectors.contains("ignored-comment") && !selectors.contains("svg") && !selectors.contains("not-a-selector"), "{selectors:?}");
    }

    #[test]
    fn rejects_css_injections_unbalanced_delimiters_and_escapes_selectors() {
        // Every one of these hostile arbitrary classes must be refused (return None).
        for hostile in [
            "bg-[red;body{display:none}]",
            "bg-[red/*]",
            "bg-[red*/]",
            "bg-[red/*comment*/]",
            "bg-[red\\]",
            "bg-[\\75rl(https://evil.example)]",
            "bg-[</style><script>alert(1)</script>]",
            "bg-[</STYLE>]",
            "bg-[<!--x-->]",
            "content-[\"]",
            "content-[']",
            "w-[calc(100%]",
            "w-[100%)]",
            "bg-[a[b]",
            "bg-[a]b]",
            "bg-[url(javascript:alert(1))]",
            "bg-[url(JaVaScRiPt:alert(1))]",
            "bg-[url('javascript:alert(1)')]",
            "bg-[url(vbscript:msgbox(1))]",
            "bg-[url(data:text/html,<script>alert(1)</script>)]",
            "bg-[url(data:image/svg+xml,<svg/>)]",
            "w-[expression(alert(1))]",
            "w-[EXPRESSION_(alert(1))]",
            "bg-[@import_url(https://evil.example)]",
            "[behavior:url(xss.htc)]",
            "[-moz-binding:url(https://evil.example/x.xml)]",
            "bg-[red]/+50",
            "bg-[red\x0c]",
            "bg-[red\u{2028}]",
            "hover:focus:active:disabled:first:last:odd:even:dark:block",
        ] {
            assert!(compile_class(hostile).is_none(), "hostile class must be rejected: {hostile:?}");
        }

        // Valid arbitrary values with safe URLs, quotes, escaped underscores, and `2xl:` leading digit work cleanly.
        let safe_url = compile_class("bg-[url(https://cdn.example.com/hero_1.png)]").expect("safe url");
        assert!(safe_url.css.contains("background-image:url(https://cdn.example.com/hero_1.png)"), "{}", safe_url.css);
        let quoted = compile_class("content-[\"hello\"]").expect("balanced quotes");
        assert!(quoted.css.starts_with(".content-\\[\\\"hello\\\"\\]{content:\"hello\"}"), "{}", quoted.css);
        let escaped_us = compile_class("content-[\"a\\_b\"]").expect("escaped underscore");
        assert!(escaped_us.css.contains("content:\"a_b\"") && escaped_us.css.starts_with(".content-\\[\\\"a\\\\_b\\\"\\]"), "{}", escaped_us.css);
        let two_xl = compile_class("2xl:flex").expect("2xl breakpoint");
        assert_eq!(two_xl.css, ".\\32 xl\\:flex{display:flex}");
    }

    /// Deterministic adversarial fuzzer over `compile_class`, `extract_html_classes`,
    /// `extract_script_classes`, `extract_css_class_selectors`, and `compile_tokens`
    /// plus a 100 KB hostile class-list stress check for quadratic CPU/memory blowups.
    #[test]
    fn fuzz_css_compiler_arbitrary_values_and_quadratic_bounds() {
        use kumi_rt::run::Rng;

        let mut rng = Rng::new(0x00C5_5F02_2026);
        let fragments = [
            "bg-[",
            "text-[",
            "w-[",
            "h-[",
            "grid-cols-[",
            "content-[",
            "[",
            "]",
            "]/50",
            "]/100",
            "hover:",
            "dark:",
            "md:",
            "2xl:",
            "group-hover:",
            "!",
            "-",
            "url(",
            "var(",
            "calc(",
            "rgba(",
            ")",
            "javascript:",
            "expression(",
            "@import",
            "</style>",
            "<!--",
            "-->",
            "/*",
            "*/",
            "\\",
            "\\_",
            "\"",
            "'",
            "{",
            "}",
            ";",
            ":",
            "/",
            ">",
            "~",
            "*",
            "<",
            "\0",
            "\r",
            "\n",
            "\x0c",
            "\u{2028}",
            "æøå",
            "🚀",
            "日本語",
            "red",
            "#fff",
            "100%",
            "minmax(0,1fr)",
            "_",
            " ",
            "\t",
        ];

        let prefixes = ["", "hover:", "dark:", "md:", "2xl:", "group-hover:", "!", "md:hover:"];
        let bases = ["bg-[", "text-[", "w-[", "h-[", "grid-cols-[", "content-[", "ring-[", "[color:", "[--x:"];
        let mut compiled_count = 0usize;
        for i in 0..12_000 {
            let mut tok = String::new();
            if i % 2 == 0 {
                // Unstructured hostile token soup
                let parts = 1 + (rng.next() % 7) as usize;
                for _ in 0..parts {
                    tok.push_str(fragments[(rng.next() as usize) % fragments.len()]);
                }
            } else {
                // Structured near-valid arbitrary value with mixed safe/hostile payloads
                tok.push_str(prefixes[(rng.next() as usize) % prefixes.len()]);
                tok.push_str(bases[(rng.next() as usize) % bases.len()]);
                let parts = 1 + (rng.next() % 4) as usize;
                for _ in 0..parts {
                    tok.push_str(fragments[(rng.next() as usize) % fragments.len()]);
                }
                tok.push_str(if rng.next().is_multiple_of(4) { "]/50" } else { "]" });
            }
            if let Some(rule) = compile_class(&tok) {
                compiled_count += 1;
                let lower = rule.css.to_ascii_lowercase();
                assert!(!lower.contains("</style"), "CSS contained </style: {}", rule.css);
                assert!(!lower.contains("@import"), "CSS contained @import: {}", rule.css);
                assert!(!lower.contains("expression("), "CSS contained expression(): {}", rule.css);
                assert!(!lower.contains("javascript:"), "CSS contained javascript:: {}", rule.css);
                assert!(!lower.contains("/*") && !lower.contains("*/"), "CSS contained comment marker: {}", rule.css);
                assert!(!rule.css.contains('\0') && !rule.css.contains('\n') && !rule.css.contains('\r'), "CSS contained control char: {}", rule.css);
                // Exactly one top-level `{` and `}` pair in every compiled rule.
                assert_eq!(rule.css.matches('{').count(), 1, "unbalanced {{ in {}", rule.css);
                assert_eq!(rule.css.matches('}').count(), 1, "unbalanced }} in {}", rule.css);
            }
        }
        assert!(compiled_count > 50, "fuzzer should reach compiled rules too (got {compiled_count})");

        // Fuzz HTML / script / CSS selector extractors with hostile multi-byte + template fragments.
        let html_bits = [
            "class=\"",
            "class='",
            "className=\"",
            "data-class:",
            "class=   ",
            "\"",
            "'",
            "`",
            "{{",
            "}}",
            "{%",
            "%}",
            "\\",
            "\\\"",
            "/*",
            "*/",
            "{",
            "}",
            ".foo",
            "@media",
            "æøå",
            "🚀",
            "hover:bg-blue-500",
            "bg-[url(https://x.test/a.png)]",
            " ",
            "\n",
        ];
        for _ in 0..2_000 {
            let parts = 1 + (rng.next() % 14) as usize;
            let mut s = String::new();
            for _ in 0..parts {
                s.push_str(html_bits[(rng.next() as usize) % html_bits.len()]);
            }
            let mut out = BTreeSet::new();
            extract_html_classes(&s, &mut out);
            extract_script_classes(&s, &mut out);
            let _ = extract_css_class_selectors(&s);
        }

        // 100 KB hostile class-list stress check: must stay linear in time and bounded in memory.
        let started = std::time::Instant::now();
        let mut hostile_html = String::with_capacity(110_000);
        hostile_html.push_str("<div class=\"");
        // 1) Long repeated variant chain (>32 KB single token)
        for _ in 0..5_000 {
            hostile_html.push_str("hover:");
        }
        hostile_html.push_str("block ");
        // 2) Hundreds of escalating variant chains (`hover:block`, `hover:hover:block`, ...)
        for n in 1..=200 {
            for _ in 0..n {
                hostile_html.push_str("hover:");
            }
            hostile_html.push_str("flex ");
        }
        // 3) Nested brackets, comments, quotes, and unicode padding up to >100 KB
        while hostile_html.len() < 105_000 {
            hostile_html.push_str("bg-[[[[[[(((({{{{/*</style>\"'æøå🚀]]]]]] bg-[url(javascript:alert(1))] ");
        }
        hostile_html.push_str("\"></div><span class=\"p-4\">ok</span>");

        let mut tokens = BTreeSet::new();
        extract_html_classes(&hostile_html, &mut tokens);
        extract_script_classes(&hostile_html, &mut tokens);
        let css = compile_tokens(&tokens);
        assert!(started.elapsed().as_secs() < 5, "100 KB hostile class list took {:?}", started.elapsed());
        assert!(css.len() < 64 * 1024, "compiled CSS blew up to {} bytes", css.len());
        assert!(css.contains(".p-4{padding:1rem}"), "valid class must survive hostile storm");
        assert!(!css.to_ascii_lowercase().contains("</style") && !css.to_ascii_lowercase().contains("javascript:"));
    }
}
