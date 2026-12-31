//! Entity tags and conditional GETs, against the example app as a built binary: static files
//! always, pages and JSON answers with `KUMI_ETAG=1`.
use crate::capkit;
use capkit::*;

const HTML: (&str, &str) = ("accept", "text/html");
const AS_JSON: (&str, &str) = ("accept", "application/json");

#[test]
fn static_files_are_tagged_and_sent_once() {
    let s = serve_example("etag-static", &[]);
    let css = std::fs::read(repo().join("examples/invoicing/static/app.css")).unwrap();
    let first = s.request("GET", "/static/app.css", &[], "");
    assert!(first.status == 200 && first.bytes == css, "{}", first.head);
    let tag = first.header("etag").expect("an etag on a static file").to_string();
    // A strong tag made from the file's bytes: the same for every start of the same build.
    assert_eq!(tag, kumi_rt::etag::tag_of(&css));
    // Unversioned /static/* always revalidates (`public, no-cache` + ETag -> 304) so edits never go stale.
    assert_eq!(first.header("cache-control"), Some("public, no-cache"));
    // A request that has the file gets no body, the same tag and the same cache rule.
    for given in [tag.clone(), format!("W/{tag}"), format!("\"other\", {tag}"), "*".to_string()] {
        let again = s.request("GET", "/static/app.css", &[("if-none-match", &given)], "");
        assert!(again.status == 304 && again.bytes.is_empty(), "{given}: {}", again.head);
        assert_eq!((again.header("etag"), again.header("cache-control"), again.header("content-length")), (Some(tag.as_str()), Some("public, no-cache"), None));
    }
    // Versioned `?v=<12-hex>` (auto-stamped into HTML layouts/views) is served `immutable`; a stale `?v=` is not.
    let ver = &tag[1..13];
    let versioned = s.request("GET", &format!("/static/app.css?v={ver}"), &[], "");
    assert_eq!(versioned.header("cache-control"), Some("public, max-age=31536000, immutable"));
    let wrong_ver = s.request("GET", "/static/app.css?v=000000000000", &[], "");
    assert_eq!(wrong_ver.header("cache-control"), Some("public, no-cache"));
    // Rendered HTML automatically carries the matching `?v=<12-hex>` on `/static/app.css`.
    let login_page = s.request("GET", "/login", &[HTML], "");
    assert!(login_page.body.contains(&format!("/static/app.css?v={ver}")), "{}", login_page.body);
    // One that has something else gets the file.
    let other = s.request("GET", "/static/app.css", &[("if-none-match", "\"0123\"")], "");
    assert!(other.status == 200 && other.bytes == css, "{}", other.head);
    // HEAD says the same without a body, and the script live pages load is tagged too.
    let head = s.request("HEAD", "/static/app.css", &[], "");
    assert!(head.status == 200 && head.bytes.is_empty() && head.header("etag") == Some(tag.as_str()), "{}", head.head);
    let js = s.request("GET", "/_kumi/live.js", &[], "");
    let js_tag = js.header("etag").expect("an etag on live.js").to_string();
    assert_eq!(s.request("GET", "/_kumi/live.js", &[("if-none-match", &js_tag)], "").status, 304);
    // Pages are not tagged unless the server is asked to: it costs a hash per answer.
    let page = s.request("GET", "/", &[ADA, HTML], "");
    assert!(page.status == 200 && page.header("etag").is_none() && page.header("cache-control").is_none(), "{}", page.head);
    assert_eq!(s.request("GET", "/", &[ADA, HTML, ("if-none-match", "*")], "").status, 200);
}

#[test]
fn with_the_setting_pages_and_json_answers_are_tagged_by_their_bytes() {
    let s = serve_example("etag-pages", &[("KUMI_ETAG", "1")]);
    let page = s.request("GET", "/", &[ADA, HTML], "");
    assert!(page.status == 200 && page.body.contains("Northwind"), "{}", page.head);
    let tag = page.header("etag").expect("an etag on a page").to_string();
    assert_eq!(tag, kumi_rt::etag::tag_of(&page.bytes));
    assert_eq!((page.header("cache-control"), page.header("vary")), (Some("private, no-cache"), Some("accept")));
    // The same page again: nothing is sent.
    let again = s.request("GET", "/", &[ADA, HTML, ("if-none-match", &tag)], "");
    assert!(again.status == 304 && again.bytes.is_empty(), "{}", again.head);
    assert_eq!((again.header("etag"), again.header("cache-control")), (Some(tag.as_str()), Some("private, no-cache")));
    // The same address as JSON is other bytes and another tag: the page's tag does not fit it.
    let json = s.request("GET", "/", &[ADA, AS_JSON], "");
    let json_tag = json.header("etag").expect("an etag on a JSON answer").to_string();
    assert!(json.status == 200 && json_tag != tag && json_tag == kumi_rt::etag::tag_of(&json.bytes), "{}", json.head);
    assert_eq!(s.request("GET", "/", &[ADA, AS_JSON, ("if-none-match", &tag)], "").status, 200);
    assert_eq!(s.request("GET", "/", &[ADA, AS_JSON, ("if-none-match", &json_tag)], "").status, 304);
    // Another caller sees other rows: other bytes, so the first caller's tag does not fit.
    let grace = s.request("GET", "/", &[("x-kumi-actor", "2:user"), HTML, ("if-none-match", &tag)], "");
    assert!(grace.status == 200 && grace.header("etag").is_some_and(|t| t != tag), "{}", grace.head);
    // A write changes the page, and with it the tag.
    let made = s.request("POST", "/invoices", &[ADA, JSON], "{\"customer_id\":1}");
    assert!(made.status == 200 && made.header("etag").is_none(), "{} {}", made.head, made.body);
    let after = s.request("GET", "/", &[ADA, HTML, ("if-none-match", &tag)], "");
    assert!(after.status == 200 && after.header("etag").is_some_and(|t| t != tag), "{}", after.head);
    // Not tagged: an error, a redirect to the sign-in page, an answer that sets a cookie.
    let missing = s.request("GET", "/invoices/999", &[ADA, HTML], "");
    assert!(missing.status == 404 && missing.header("etag").is_none(), "{}", missing.head);
    let signed_out = s.request("GET", "/", &[HTML], "");
    assert!(signed_out.status == 303 && signed_out.header("etag").is_none(), "{}", signed_out.head);
    let login = s.request("POST", "/login", &[JSON], r#"{"email":"ada@example.com","password":"invoicing-demo"}"#);
    assert!(login.status == 200 && login.header("set-cookie").is_some() && login.header("etag").is_none(), "{}", login.head);
    // HEAD carries the tag of what GET would send.
    let head = s.request("HEAD", "/login", &[HTML], "");
    let get = s.request("GET", "/login", &[HTML], "");
    assert!(head.bytes.is_empty() && head.header("etag").is_some() && head.header("etag") == get.header("etag"), "{}", head.head);
}

#[test]
fn preload_and_css_url_share_matching_static_version_hashes() {
    let font_bytes = "wOF2-fake-outfit-font-bytes-v1";
    let svg_bytes = "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
    let dir = app(
        "preload-css-ver",
        &[
            ("static/fonts/outfit.woff2", font_bytes),
            ("static/bg.svg", svg_bytes),
            (
                "static/site.css",
                "/* æøå */ @font-face { font-family: 'Outfit'; src: url(\"/static/fonts/outfit.woff2\") format(\"woff2\"); }\n.hero { background: url(/static/bg.svg); }\n",
            ),
            (
                "layouts/main.html",
                "<!doctype html><html><head><title>{{ title }}</title><link rel=\"preload\" href=\"/static/fonts/outfit.woff2\" as=\"font\" type=\"font/woff2\" crossorigin><link rel=\"stylesheet\" href=\"/static/site.css\"></head><body>{{ content }}</body></html>",
            ),
            (
                "scripts/site/home/spec.toml",
                "kind = \"page\"\nroute = \"GET /\"\nactor = \"public\"\ntitle = \"Home\"\nlayout = \"main\"\n[output]\nmsg = \"text\"\n[[example]]\nname = \"ok\"\nok = { msg = \"hi\" }\n",
            ),
            ("scripts/site/home/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { msg: \"hi\".into() }) }\n"),
            ("scripts/site/home/view.html", "<p>{{ msg }}</p>\n"),
        ],
    );
    let s = serve(&dir, "preload-css-ver", &[]);
    let font_ver = &kumi_rt::etag::tag_of(font_bytes.as_bytes())[1..13];
    let svg_ver = &kumi_rt::etag::tag_of(svg_bytes.as_bytes())[1..13];

    let page = s.request("GET", "/", &[HTML], "");
    assert_eq!(page.status, 200, "{}", page.head);
    let want_preload = format!("href=\"/static/fonts/outfit.woff2?v={font_ver}\"");
    assert!(page.body.contains(&want_preload), "expected preload {want_preload} in:\n{}", page.body);

    // Extract the versioned stylesheet URL from HTML and fetch it.
    let css_href = page
        .body
        .split("href=\"")
        .skip(1)
        .find_map(|rest| rest.split('"').next().filter(|u| u.starts_with("/static/site.css?v=")))
        .expect("versioned /static/site.css?v=... link in HTML");
    let css = s.request("GET", css_href, &[], "");
    assert_eq!(css.status, 200, "{}", css.head);
    // The rewritten CSS hash matches the HTML ?v= so CSS serves `immutable`!
    assert_eq!(css.header("cache-control"), Some("public, max-age=31536000, immutable"), "{}", css.head);
    // Served CSS url(...) matches the HTML <link rel="preload"> byte-for-byte!
    let want_font_css = format!("url(\"/static/fonts/outfit.woff2?v={font_ver}\")");
    let want_svg_css = format!("url(/static/bg.svg?v={svg_ver})");
    assert!(css.body.contains(&want_font_css), "expected {want_font_css} in:\n{}", css.body);
    assert!(css.body.contains(&want_svg_css), "expected {want_svg_css} in:\n{}", css.body);

    // Fetching the preloaded font at that exact versioned URL serves `immutable`!
    let font = s.request("GET", &format!("/static/fonts/outfit.woff2?v={font_ver}"), &[], "");
    assert_eq!(font.status, 200);
    assert_eq!(font.header("cache-control"), Some("public, max-age=31536000, immutable"), "{}", font.head);
}
