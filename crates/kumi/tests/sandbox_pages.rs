//! `sandbox = true` on a page: HTML nobody vouches for, shown in a frame it cannot get out of.
use crate::capkit;
use crate::tmpkit;
use capkit::*;
use std::path::PathBuf;

const BODY: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { html: cx.db.html(input.id)?.ok_or(Error::NotFound)? })\n}\n";

/// The document as data, written out by the page's own script: `</script>` in it ends nothing.
const VIEW: &str = "<script type=\"application/json\" id=\"doc\">{{ html | json_str }}</script>\n<script>document.write(JSON.parse(document.getElementById('doc').textContent))</script>\n";

fn spec(keys: &str, tables: &str) -> String {
    format!(
        "kind = \"page\"\nroute = \"GET /notes/:id/raw\"\nactor = \"user\"\ntitle = \"Note\"\n{keys}\n[input]\nid = \"int\"\n\n[output]\nhtml = \"text\"\n\n[errors]\nnot_found = 404\n\n[effects]\nread = [\"notes\"]\n\n[query.html]\nsql = \"SELECT body FROM notes WHERE id = :id\"\nargs = {{ id = \"int\" }}\nreturns = \"scalar:text?\"\n{tables}\n[[example]]\nname = \"shows\"\ninput = {{ id = 1 }}\nseed = \"INSERT INTO notes (id, owner_id, body) VALUES (1, 1, '<b>hi</b></script><script>alert(1)</script>')\"\nok = {{ html = \"<b>hi</b></script><script>alert(1)</script>\" }}\n{{EXAMPLE}}\n[[example]]\nname = \"no_such_note\"\ninput = {{ id = 99 }}\nerr = \"not_found\"\n"
    )
}

fn raw(name: &str, keys: &str, tables: &str, example: &str) -> PathBuf {
    tmpkit::own(app(
        name,
        &[
            ("scripts/notes/raw/spec.toml", &spec(keys, tables).replace("{EXAMPLE}", example)),
            ("scripts/notes/raw/body.rs", BODY),
            ("scripts/notes/raw/view.html", VIEW),
            (
                "layouts/app.html",
                "<!doctype html><html><head><title>{{ title }}</title></head><body><nav>THE APP'S OWN LAYOUT</nav>{{ content }}</body></html>\n",
            ),
            ("seed.sql", "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, '<b>hi</b></script><script>alert(1)</script>');\n"),
        ],
    ))
}

const SEALED: &str = "sandbox allow-scripts; default-src 'none'; ";

#[test]
fn a_sandboxed_page_is_sealed_in_a_server_and_in_both_engines() {
    let expects = "headers_contain = [\"sandbox allow-scripts; default-src 'none'\", \"nosniff\", \"no-referrer\"]\nhtml_contains = [\"application/json\"]\nhtml_lacks = [\"/_kumi/ui.js\", \"/_kumi/live.js\", \"THE APP'S OWN LAYOUT\"]\n";
    let dir = raw("sb-ok", "sandbox = true\n", "", expects);
    // An app with everything the framework puts into its own pages.
    std::fs::write(
        dir.join("kumi.toml"),
        "name = \"notes\"\nseed = \"seed.sql\"\n\n[ui]\ntailwind = true\nnav = true\n\n[headers]\nreferrer-policy = \"origin\"\n",
    )
    .unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "{out}");
    assert!(!out.contains("inline <script>"), "a sandboxed page is told about a policy it is not under:\n{out}");
    for how in [&["test"][..], &["test", "--quick"][..], &["engines"][..]] {
        let (ok, out) = kumi(&dir, how);
        assert!(ok, "kumi {how:?}\n{out}");
    }

    let s = serve(&dir, "sb-ok", &[]);
    let a = s.request("GET", "/notes/1/raw", &[ADA], "");
    assert_eq!(a.status, 200, "{a:?}");
    let csp = a.header("content-security-policy").expect("a policy");
    assert!(csp.starts_with(SEALED), "{csp}");
    for part in ["script-src 'unsafe-inline'", "style-src 'unsafe-inline'", "form-action 'none'", "base-uri 'none'", "frame-ancestors 'self'"] {
        assert!(csp.split("; ").any(|d| d == part), "`{part}` is not in {csp}");
    }
    assert!(!csp.contains("allow-same-origin") && !csp.contains("connect-src") && !csp.contains("http"), "{csp}");
    assert_eq!(a.head.to_ascii_lowercase().matches("content-security-policy:").count(), 1, "{}", a.head);
    assert_eq!((a.header("x-content-type-options"), a.header("referrer-policy")), (Some("nosniff"), Some("no-referrer")), "{}", a.head);
    assert_eq!(a.header("x-frame-options"), Some("SAMEORIGIN"), "{}", a.head);
    for own in ["/_kumi/", "THE APP'S OWN LAYOUT", "<link"] {
        assert!(!a.body.contains(own), "`{own}` is in a page nobody vouches for:\n{}", a.body);
    }
    // What the document says cannot close the element that holds it.
    assert!(!a.body.contains("</script><script>alert"), "{}", a.body);
    // The page asks who it is for, like any other.
    assert_ne!(s.request("GET", "/notes/1/raw", &[], "").status, 200);
}

#[test]
fn a_page_may_open_its_sandbox_a_little_and_an_app_cannot_by_accident() {
    // What the whole app allows is for its own pages; what this page allows is for this one.
    let dir = raw("sb-open", "sandbox = true\n", "\n[security]\nimg_src = [\"https:\"]\n", "");
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\nseed = \"seed.sql\"\n\n[security]\nconnect_src = [\"https://api.example.com\"]\n").unwrap();
    let s = serve(&dir, "sb-open", &[]);
    let a = s.request("GET", "/notes/1/raw", &[ADA], "");
    let csp = a.header("content-security-policy").expect("a policy").to_string();
    assert!(csp.starts_with(SEALED) && csp.contains("img-src data: blob: https:;") && !csp.contains("api.example.com"), "{csp}");
    drop(s);

    // A whole policy of its own, still a sandbox.
    let own = "sandbox allow-scripts allow-popups; default-src 'none'; script-src 'unsafe-inline'";
    let dir = raw("sb-own", "sandbox = true\n", &format!("\n[headers]\ncontent-security-policy = \"{own}\"\n"), "");
    let s = serve(&dir, "sb-own", &[]);
    assert_eq!(s.request("GET", "/notes/1/raw", &[ADA], "").header("content-security-policy"), Some(own));
}

#[test]
fn what_would_undo_a_sandbox_is_refused() {
    for (name, keys, tables, says) in [
        ("sb-same", "sandbox = true\n", "\n[headers]\ncontent-security-policy = \"sandbox allow-scripts allow-same-origin\"\n", "allow-same-origin"),
        ("sb-none", "sandbox = true\n", "\n[headers]\ncontent-security-policy = \"default-src 'self'\"\n", "sandbox"),
        ("sb-live", "sandbox = true\nlive = true\n", "", "live"),
    ] {
        let (ok, out) = kumi(&raw(name, keys, tables, ""), &["check"]);
        assert!(!ok && out.contains("error[E047]") && out.contains(says) && out.contains("fix:"), "{name}\n{out}");
    }
}

#[test]
fn a_page_with_a_policy_of_its_own_is_not_told_about_the_default_one() {
    let inline = |out: &str| out.contains("inline <script> tag");
    let plain = raw("sb-note", "", "", "");
    let (_, out) = kumi(&plain, &["check"]);
    assert!(inline(&out), "the note is there for a page under the default policy:\n{out}");
    let own = raw("sb-note-own", "", "\n[headers]\ncontent-security-policy = \"default-src 'self'; script-src 'self' 'unsafe-inline'\"\n", "");
    let (_, out) = kumi(&own, &["check"]);
    assert!(!inline(&out), "{out}");
}
