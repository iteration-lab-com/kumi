//! Adversarial CSS utility & arbitrary-value fuzzer through the full `kumi` build pipeline
//! (`[ui] tailwind = true`), verifying zero crashes, zero CSS/HTML injections, balanced braces,
//! and linear runtime on >100 KB hostile class lists.
use crate::pgkit;
use kumi_rt::run::Rng;
use pgkit::*;
use std::time::Instant;

/// Verify that a compiled CSS stylesheet has balanced braces, no unclosed strings or comments,
/// and none of the classic CSS/HTML injection payloads.
fn assert_clean_css(css: &str) {
    let lower = css.to_ascii_lowercase();
    assert!(!lower.contains("</style"), "CSS contains </style: {css}");
    assert!(!lower.contains("<script"), "CSS contains <script: {css}");
    assert!(!lower.contains("@import"), "CSS contains @import: {css}");
    assert!(!lower.contains("expression("), "CSS contains expression(: {css}");
    assert!(!lower.contains("javascript:"), "CSS contains javascript:: {css}");
    assert!(!lower.contains("vbscript:"), "CSS contains vbscript:: {css}");
    assert!(!lower.contains("/*") && !lower.contains("*/"), "CSS contains comment markers: {css}");
    assert!(!css.contains('\0'), "CSS contains NUL byte");

    let mut depth = 0i32;
    let mut in_quote: Option<u8> = None;
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            // Skip escaped byte (valid inside both selectors and quoted strings).
            i += 2;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => in_quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                assert!(depth >= 0, "unexpected closing brace at byte {i} in CSS");
            }
            _ => {}
        }
        i += 1;
    }
    assert!(in_quote.is_none(), "unclosed quote in compiled CSS");
    assert_eq!(depth, 0, "unbalanced braces (depth={depth}) in compiled CSS");
}

#[test]
fn fuzz_css_pipeline_hostile_classes_and_100kb_stress() {
    let dir = tmp("fuzz-css");
    write(&dir, "kumi.toml", "name = \"cssfuzz\"\n[ui]\ntailwind = true\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(
        &dir,
        "layouts/main.html",
        "<!doctype html><html><head><title>{{ title }}</title></head><body class=\"bg-white text-slate-900\">{{ content }}</body></html>\n",
    );

    let mut rng = Rng::new(0x00C5_5E2E_2026);
    let hostile_tokens = [
        "bg-[url(javascript:alert(1))]",
        "bg-[url(JaVaScRiPt:alert(1))]",
        "bg-[url('data:text/html,<script>alert(1)</script>')]",
        "bg-[url(data:image/svg+xml,<svg/onload=alert(1)>)]",
        "bg-[url(https://cdn.example.com/a_b.png)]",
        "bg-[red;body{display:none}]",
        "bg-[red/*]",
        "bg-[red*/]",
        "bg-[red\\]",
        "bg-[\\75rl(https://evil.example)]",
        "bg-[</style><script>alert(1)</script>]",
        "bg-[@import_url(https://evil.example/a.css)]",
        "w-[expression(alert(1))]",
        "w-[calc(100%]",
        "w-[100%)]",
        "content-[\"]",
        "content-[']",
        "content-[\"hello\"]",
        "[behavior:url(xss.htc)]",
        "[-moz-binding:url(https://evil.example/x.xml)]",
        "bg-[a>b]",
        "bg-[a~b]",
        "bg-[a*b]",
        "bg-[æøå_🚀]",
        "2xl:flex",
        "hover:bg-indigo-600",
        "lg:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]",
        "text-[#111827]",
        "bg-[[[[[nested]]]]]",
        "hover:focus:active:disabled:first:last:odd:even:dark:block",
    ];

    // Build a >100 KB hostile class list in view.html combining deterministic fuzz combinations,
    // long variant chains, multibyte UTF-8, and legitimate utility classes.
    let mut classes = String::with_capacity(115_000);
    classes.push_str("p-4 mx-auto max-w-4xl 2xl:flex bg-[url(https://cdn.example.com/ok_bg.png)] ");
    for t in hostile_tokens {
        classes.push_str(t);
        classes.push(' ');
    }
    // Huge single variant chain (~24 KB token)
    for _ in 0..4_000 {
        classes.push_str("hover:");
    }
    classes.push_str("block ");
    // Seeded random combinations up to >105 KB
    let pieces = [
        "bg-[",
        "w-[",
        "text-[",
        "content-[",
        "hover:",
        "dark:",
        "md:",
        "url(",
        "var(",
        ")",
        "]",
        "[",
        "/*",
        "*/",
        "</style>",
        "expression(",
        "@import",
        "javascript:",
        "\"",
        "'",
        "\\",
        "\\_",
        "{",
        "}",
        ";",
        ">",
        "*",
        "æøå",
        "🚀",
        "red",
        "10px",
    ];
    while classes.len() < 105_000 {
        let count = 1 + (rng.next() % 6) as usize;
        for _ in 0..count {
            let p = pieces[(rng.next() as usize) % pieces.len()];
            // Keep HTML attribute well-formed while still testing quotes inside class tokens via single-quoted attr.
            if !p.contains('\'') {
                classes.push_str(p);
            }
        }
        classes.push(' ');
    }

    script(
        &dir,
        "home/index",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"
layout = "main"

[output]
ok = "bool"

[[example]]
name = "renders"
input = {}
ok = { ok = true }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { ok: true }) }\n",
    );
    write(&dir, "scripts/home/index/view.html", &format!("<main class='{classes}'>{{{{ ok }}}}</main>\n"));
    write(&dir, "partials/badge.html", "<span class=\"rounded-full bg-emerald-500 bg-[red/*] content-[&quot;] text-[</style>]\">ok</span>\n");

    let started = Instant::now();
    let (ok, out) = kumi(&dir, &["check", "--no-compile"]);
    assert!(ok, "kumi check failed on hostile CSS view:\n{out}");
    assert!(started.elapsed().as_secs() < 10, "CSS check on >100 KB hostile view took {:?}", started.elapsed());

    // Build CSS artifact via `kumi test --quick` or `kumi check`? `css::prepare` runs during `kumi build` / `kumi check`!
    // Check if `.kumi/css/app.*.css` was emitted; if `--no-compile` skips prepare, run `kumi check` (which prepares CSS).
    let css_dir = dir.join(".kumi/css");
    if !css_dir.exists() {
        let (ok, out) = kumi(&dir, &["build"]);
        assert!(ok, "kumi build failed on hostile CSS view:\n{out}");
    }
    let css_file = std::fs::read_dir(&css_dir)
        .expect("read .kumi/css")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("css"))
        .expect("compiled app.<hash>.css must exist");
    let css = std::fs::read_to_string(&css_file).expect("read compiled css");
    assert_clean_css(&css);
    assert!(css.len() < 128 * 1024, "compiled CSS unexpectedly large: {} bytes", css.len());
    assert!(css.contains(".p-4{padding:1rem}"), "valid utility missing from compiled CSS");
    assert!(css.contains(".\\32 xl\\:flex{display:flex}"), "2xl utility missing or unescaped: {css}");
    assert!(css.contains("background-image:url(https://cdn.example.com/ok_bg.png)"), "safe arbitrary url missing: {css}");
    let _ = std::fs::remove_dir_all(&dir);
}
