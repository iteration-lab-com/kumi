//! Full-stack UI Layer 1b (zero-Node utility CSS / Tailwind), `ui-kit` copy-in component,
//! and Layer 2 (opt-in per-page typed TypeScript client islands).
use crate::pgkit;
use pgkit::*;
use std::path::PathBuf;
use std::process::Command;

fn build_bin(dir: &std::path::Path, name: &str) -> PathBuf {
    let (ok, out) = kumi(dir, &["build"]);
    assert!(ok, "kumi build failed:\n{out}");
    let bin = dir.join(".kumi/dev").join(name);
    assert!(bin.is_file(), "expected built binary at {}:\n{out}", bin.display());
    bin
}

fn etag_of(headers: &str) -> String {
    headers
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.trim().to_string()))
        .unwrap_or_else(|| panic!("expected ETag header in:\n{headers}"))
}

fn href_matching(html: &str, prefix: &str) -> String {
    let start = html.find(prefix).unwrap_or_else(|| panic!("expected `{prefix}` in:\n{html}"));
    let rest = &html[start..];
    let end = rest.find('"').unwrap_or(rest.len());
    rest[..end].to_string()
}

#[test]
fn builtin_utility_css_compiles_injects_and_serves_with_etag_304() {
    let dir = tmp("islands-css");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"cssapp\"\n\n[ui]\ntailwind = true\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n");
    write(
        &dir,
        "layouts/main.html",
        "<!doctype html><html><head><title>{{ title }}</title></head><body class=\"bg-slate-50 text-slate-900 dark:bg-slate-950\">{{ content }}</body></html>\n",
    );
    script(
        &dir,
        "home/index",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"
layout = "main"

[output]
n = "int"

[[example]]
name = "renders with utility css link"
input = {}
ok = { n = 42 }
html_contains = ["/_kumi/app.", "max-w-4xl"]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 42 })\n}\n",
    );
    write(
        &dir,
        "scripts/home/index/view.html",
        "<main class=\"max-w-4xl mx-auto px-4 py-6 flex items-center justify-between rounded-xl shadow-md hover:bg-indigo-600 md:grid md:grid-cols-3 text-sm font-semibold tabular-nums\">{{ n }}</main>\n",
    );

    // Quick test (interpreter), compiled test, and engines parity all pass.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "test failed:\n{out}");
    let (ok, out) = kumi(&dir, &["engines"]);
    assert!(ok, "engines failed:\n{out}");

    // Build and serve over HTTP.
    let db = tmp("islands-css.db");
    let server = Server::start(&build_bin(&dir, "cssapp"), db.to_str().unwrap(), "css", &[]).unwrap();

    let (status, _, body) = request(&server.addr, "GET", "/", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    let css_href = href_matching(&body, "/_kumi/app.");
    assert!(css_href.ends_with(".css"), "{css_href}");
    assert!(body.contains(&format!("<link rel=\"stylesheet\" href=\"{css_href}\"></head>")), "{body}");

    // CSS asset is served with exact utility rules, strong ETag, and 304 on If-None-Match.
    let (status, head, css) = request(&server.addr, "GET", &css_href, &[], "");
    assert_eq!(status, 200, "{head}");
    assert!(head.to_ascii_lowercase().contains("content-type: text/css"), "{head}");
    for expected in [
        "box-sizing:border-box",
        ".max-w-4xl{max-width:56rem}",
        ".mx-auto{margin-left:auto;margin-right:auto}",
        ".px-4{padding-left:1rem;padding-right:1rem}",
        ".py-6{padding-top:1.5rem;padding-bottom:1.5rem}",
        ".flex{display:flex}",
        ".items-center{align-items:center}",
        ".justify-between{justify-content:space-between}",
        ".rounded-xl{border-radius:0.75rem}",
        ".tabular-nums{font-variant-numeric:tabular-nums}",
        ".hover\\:bg-indigo-600:hover{background-color:#4f46e5}",
        "@media (prefers-color-scheme:dark){.dark\\:bg-slate-950{background-color:#020617}}",
        "@media (min-width:768px){.md\\:grid{display:grid}.md\\:grid-cols-3{grid-template-columns:repeat(3,minmax(0,1fr))}}",
    ] {
        assert!(css.contains(expected), "missing `{expected}` in generated CSS:\n{css}");
    }
    let etag = etag_of(&head);
    let (status, _, _) = request(&server.addr, "GET", &css_href, &[("if-none-match", &etag)], "");
    assert_eq!(status, 304);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn ui_kit_component_installs_cleanly_and_passes_tests() {
    let dir = tmp("islands-ui-kit");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"kitapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    write(&dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n");
    script(
        &dir,
        "notes/index",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"
layout = "main"

[output]
n = "int"

[[example]]
name = "ok"
input = {}
ok = { n = 1 }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n",
    );
    write(&dir, "scripts/notes/index/view.html", "<p>{{ n }}</p>\n");

    let (ok, out) = kumi(&dir, &["add", "ui-kit"]);
    assert!(ok && out.contains("kumi add: ok"), "kumi add ui-kit failed:\n{out}");
    assert!(!out.contains("warning"), "ui-kit compiled with warnings:\n{out}");

    for expected in [
        "static/ui-kit.css",
        "partials/ui_modal.html",
        "partials/ui_drawer.html",
        "partials/ui_tabs.html",
        "partials/ui_dropdown.html",
        "partials/ui_toast.html",
        "partials/ui_table.html",
        "scripts/ui_kit/demo/spec.toml",
    ] {
        assert!(dir.join(expected).is_file(), "missing copied file `{expected}`");
    }

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test after add ui-kit failed:\n{out}");

    let db = tmp("islands-ui-kit.db");
    let server = Server::start(&build_bin(&dir, "kitapp"), db.to_str().unwrap(), "kit", &[]).unwrap();

    // Plain page stays at 0 bytes of ui.js.
    let (status, _, plain) = request(&server.addr, "GET", "/", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    assert!(!plain.contains("/_kumi/ui.js"), "{plain}");

    // Demo page serves all accessible primitives + /_kumi/ui.js, and /static/ui-kit.css serves with ETag.
    let (status, _, demo) = request(&server.addr, "GET", "/ui-kit", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    for needle in ["role=\"dialog\"", "aria-modal=\"true\"", "data-sync-url=\"tab\"", "role=\"menu\"", "role=\"status\"", "Ada Lovelace", "/_kumi/ui.js"] {
        assert!(demo.contains(needle), "missing `{needle}` in /ui-kit:\n{demo}");
    }
    let (status, head, css) = request(&server.addr, "GET", "/static/ui-kit.css", &[], "");
    assert_eq!(status, 200);
    assert!(css.contains("prefers-color-scheme: dark") && css.contains("--uk-accent"), "{css}");
    let etag = etag_of(&head);
    let (status, _, _) = request(&server.addr, "GET", "/static/ui-kit.css", &[("if-none-match", &etag)], "");
    assert_eq!(status, 304);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn typed_client_island_generates_dts_bundles_escapes_xss_and_leaves_plain_pages_zero_bytes() {
    let dir = tmp("islands-ts");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"islandapp\"\n");
    write(&dir, "schema.sql", "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, note TEXT);\n");
    write(&dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n");

    // Plain page without island.ts -> must pay 0 bytes of island HTML.
    script(
        &dir,
        "pages/plain",
        r#"kind = "page"
route = "GET /plain"
actor = "public"
title = "Plain"
layout = "main"

[output]
count = "int"

[[example]]
name = "plain page has no island"
input = {}
ok = { count = 7 }
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { count: 7 })\n}\n",
    );
    write(&dir, "scripts/pages/plain/view.html", "<p>Plain: {{ count }}</p>\n");

    // Interactive island page with scalar, optional, bool, and query rows output + XSS string payload.
    script(
        &dir,
        "pages/board",
        r#"kind = "page"
route = "GET /board"
actor = "public"
title = "Board"
layout = "main"

[output]
count = "int"
headline = "text"
subtitle = "text?"
ready = "bool"
items = "rows:all"

[effects]
read = ["items"]

[query.all]
sql = "SELECT id, name, note FROM items ORDER BY id"
args = {}
returns = "many"
allow_scan = true

[[example]]
name = "renders island props safely escaped"
seed = "INSERT INTO items (id, name, note) VALUES (1, '</script><script>alert(1)</script>', NULL);"
input = {}
ok = { count = 1, ready = true }
html_contains = ["kumi-island-props", "/_kumi/islands/pages_board.", "<\\/script>"]
"#,
        "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    let items = cx.db.all()?;\n    let count = items.len() as i64;\n    Ok(Output { count, headline: \"</script><script>xss()</script>\".to_string(), subtitle: None, ready: true, items })\n}\n",
    );
    write(&dir, "scripts/pages/board/view.html", "<div id=\"board-root\">{{ count }}</div>\n");
    write(
        &dir,
        "scripts/pages/board/island.ts",
        r#"import type { Props } from "../../../.kumi/islands/pages_board.props";

const el = document.getElementById("kumi-island-props");
if (el && el.textContent) {
  const props: Props = JSON.parse(el.textContent);
  const root = document.getElementById("board-root");
  if (root) {
    root.dataset.hydrated = `${props.count}:${props.ready}:${props.items.length}`;
  }
}
"#,
    );

    // 1. Check, quick test, full test, and engines parity.
    let (ok, out) = kumi(&dir, &["test", "--quick"]);
    assert!(ok, "test --quick failed:\n{out}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "test failed:\n{out}");
    let (ok, out) = kumi(&dir, &["engines"]);
    assert!(ok, "engines failed:\n{out}");

    // 2. Verify generated .d.ts has exact mapped TypeScript types.
    let dts = std::fs::read_to_string(dir.join(".kumi/islands/pages_board.props.d.ts")).expect("generated props.d.ts");
    for expected in [
        "export interface AllRow {",
        "  id: number;",
        "  name: string;",
        "  note: string | null;",
        "export interface Props {",
        "  count: number;",
        "  headline: string;",
        "  subtitle: string | null;",
        "  ready: boolean;",
        "  items: AllRow[];",
    ] {
        assert!(dts.contains(expected), "missing `{expected}` in .d.ts:\n{dts}");
    }

    // 3. Build and serve over HTTP.
    let db = tmp("islands-ts.db");
    let server = Server::start(&build_bin(&dir, "islandapp"), db.to_str().unwrap(), "island", &[]).unwrap();

    // Plain page has 0 bytes of island HTML.
    let (status, _, plain_body) = request(&server.addr, "GET", "/plain", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    assert!(!plain_body.contains("kumi-island-props") && !plain_body.contains("/_kumi/islands/"), "{plain_body}");

    // Island page has escaped JSON props + module script tag right before </body>.
    let (status, _, board_body) = request(&server.addr, "GET", "/board", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    let props_start = board_body.find("<script type=\"application/json\" id=\"kumi-island-props\">").expect("props script tag")
        + "<script type=\"application/json\" id=\"kumi-island-props\">".len();
    let props_end = props_start + board_body[props_start..].find("</script>").expect("closing script tag");
    let props_json = &board_body[props_start..props_end];
    assert!(!props_json.contains("</"), "unescaped </ in JSON script tag: {props_json}");
    assert!(props_json.contains(r"<\/script>"), "expected escaped <\\/script> in JSON props: {props_json}");
    assert!(props_json.contains(r#""ready":true"#), "{props_json}");
    assert!(props_json.contains(r#""subtitle":null"#), "{props_json}");

    let island_href = href_matching(&board_body, "/_kumi/islands/pages_board.");
    assert!(island_href.ends_with(".js"), "{island_href}");
    assert!(board_body.contains(&format!("<script type=\"module\" src=\"{island_href}\"></script></body>")), "{board_body}");

    // Island JS bundle is served with ETag and 304 on If-None-Match.
    let (status, head, js_body) = request(&server.addr, "GET", &island_href, &[], "");
    assert_eq!(status, 200, "{head}");
    assert!(head.to_ascii_lowercase().contains("content-type: text/javascript"), "{head}");
    assert!(js_body.contains("kumi-island-props") && js_body.contains("hydrated"), "{js_body}");
    let etag = etag_of(&head);
    let (status, _, _) = request(&server.addr, "GET", &island_href, &[("if-none-match", &etag)], "");
    assert_eq!(status, 304);

    drop(server);

    // 4. Missing bundler (empty PATH) emits E097 clearly.
    let _ = std::fs::remove_dir_all(dir.join(".kumi/islands"));
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(["check", "--dir"]).arg(&dir).env("PATH", "").output().expect("run kumi check");
    let combined = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success() && combined.contains("E097"), "expected E097 when neither bun nor esbuild on PATH:\n{combined}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn island_code_splitting_immutable_cache_inline_text_header_override_and_manifest() {
    let dir = tmp("islands-split-site");
    let _ = std::fs::remove_dir_all(&dir);
    write(&dir, "kumi.toml", "name = \"splitapp\"\ndefault_layout = \"main\"\n");
    write(&dir, "schema.sql", "-- stateless\n");
    write(&dir, "helpers/copy.rs", "pub fn greeting() -> String { \"Hello split\".to_string() }\n");
    write(&dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n");
    write(&dir, "static/fonts/app.woff2", "fakewoff2");
    write(&dir, "static/favicon.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    write(&dir, "static/site.webmanifest", "{\"name\":\"splitapp\"}");

    script(
        &dir,
        "site/home",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"

[headers]
"Cache-Control" = "public, max-age=300"

[output]
msg = "text"

[[example]]
name = "ok"
input = {}
ok = { msg = "Hello split" }
html_contains = ["/_kumi/islands/site_home."]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { msg: helpers::copy::greeting() })\n}\n",
    );
    write(&dir, "scripts/site/home/view.html", "<h1>{{ msg }}</h1>\n");
    write(&dir, "scripts/site/home/lazy.ts", "export const HEAVY_TOKEN = \"LAZY_CHUNK_PAYLOAD_OK\";\nexport function runLazy() { return HEAVY_TOKEN; }\n");
    write(&dir, "scripts/site/home/island.ts", "export async function boot() { const m = await import(\"./lazy\"); return m.runLazy(); }\nvoid boot();\n");
    script(
        &dir,
        "site/llms",
        r#"kind = "page"
route = "GET /llms.txt"
actor = "public"

[headers]
"Cache-Control" = "public, max-age=600"

[output]
file = { types = ["text/plain"], max_bytes = 4096 }

[[example]]
name = "inline llms text"
input = {}
ok = {}
file_type = "text/plain"
file_text_contains = ["splitapp"]
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { file: FileAnswer::inline_text(\"llms.txt\", \"text/plain\", \"# splitapp\\n\".to_string()) })\n}\n",
    );

    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "kumi test failed:\n{out}");

    // Build dev binary and test live HTTP.
    let db = tmp("islands-split-site.db");
    let server = Server::start(&build_bin(&dir, "splitapp"), db.to_str().unwrap(), "split", &[]).unwrap();

    let (status, _, body) = request(&server.addr, "GET", "/", &[("accept", "text/html")], "");
    assert_eq!(status, 200);
    let entry_href = href_matching(&body, "/_kumi/islands/site_home.");
    let (status, head, entry_js) = request(&server.addr, "GET", &entry_href, &[], "");
    assert_eq!(status, 200, "{head}");
    // Content-hashed islands must be served immutable.
    assert!(head.to_ascii_lowercase().contains("cache-control: public, max-age=31536000, immutable"), "expected immutable cache-control:\n{head}");
    // Entry bundle must NOT inline the lazy chunk token; it must reference a sibling chunk served under /_kumi/islands/.
    assert!(!entry_js.contains("LAZY_CHUNK_PAYLOAD_OK"), "dynamic import was inlined instead of code-split:\n{entry_js}");
    let chunk_ref = entry_js
        .split("import(\"./")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .filter(|f| f.ends_with(".js"))
        .unwrap_or_else(|| panic!("expected dynamic chunk import in entry JS:\n{entry_js}"));
    let (cstatus, chead, chunk_js) = request(&server.addr, "GET", &format!("/_kumi/islands/{chunk_ref}"), &[], "");
    assert_eq!(cstatus, 200, "lazy chunk /{chunk_ref} failed:\n{chead}");
    assert!(chead.to_ascii_lowercase().contains("immutable"), "{chead}");
    assert!(chunk_js.contains("LAZY_CHUNK_PAYLOAD_OK"), "{chunk_js}");

    // Inline text FileAnswer + [headers] Cache-Control deduplication (no duplicate Cache-Control!).
    let (status, head, llms) = request(&server.addr, "GET", "/llms.txt", &[], "");
    assert_eq!(status, 200, "{head}");
    assert_eq!(llms, "# splitapp\n");
    let head_low = head.to_ascii_lowercase();
    assert!(head_low.contains("content-disposition: inline;"), "expected inline disposition:\n{head}");
    assert_eq!(head_low.matches("cache-control:").count(), 1, "expected deduplicated Cache-Control header:\n{head}");
    assert!(head_low.contains("cache-control: public, max-age=600"), "{head}");

    // Expanded root static aliases (/favicon.svg, /site.webmanifest).
    let (s1, _, b1) = request(&server.addr, "GET", "/favicon.svg", &[], "");
    assert_eq!(s1, 200);
    assert!(b1.contains("<svg"));
    let (s2, h2, b2) = request(&server.addr, "GET", "/site.webmanifest", &[], "");
    assert_eq!(s2, 200);
    assert!(h2.to_ascii_lowercase().contains("application/manifest+json"), "{h2}");
    assert!(b2.contains("splitapp"));

    drop(server);

    // Release manifest must include nested static/fonts, helpers/, and island.ts/lazy.ts.
    let (ok_rel, out_rel) = kumi(&dir, &["build", "--release"]);
    assert!(ok_rel, "release build failed:\n{out_rel}");
    let manifest = std::fs::read_to_string(dir.join(".kumi/release/splitapp.manifest.toml")).expect("release manifest");
    for expected in ["static/fonts/app.woff2", "helpers/copy.rs", "scripts/site/home/island.ts", "scripts/site/home/lazy.ts"] {
        assert!(manifest.contains(expected), "release manifest missing `{expected}`:\n{manifest}");
    }

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&db);
}
