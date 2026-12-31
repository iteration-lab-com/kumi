//! End-to-end tests for Batch 12:
//! - Multi-form disambiguation (`form_action`) + `form_general_error` (empty on field errors, set on form-wide errors)
//! - `form_anchor = "<id>"` injecting `<meta name="kumi-anchor" ...>` + `/_kumi/ui.js` on error re-render only
//! - `kumi init <name> --site` marketing-site starter passing `kumi test` out of the box
use crate::tmpkit;

use std::fs;
use std::path::Path;
use std::process::Command;

fn kumi() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, body).unwrap();
}

#[test]
fn batch12_init_site_starter_passes_tests_out_of_the_box() {
    let parent = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch12-site-{}", std::process::id())));
    fs::create_dir_all(&parent).unwrap();
    let init = Command::new(kumi()).args(["init", "acme", "--site"]).current_dir(&parent).output().unwrap();
    assert!(init.status.success(), "kumi init --site failed:\n{}{}", String::from_utf8_lossy(&init.stdout), String::from_utf8_lossy(&init.stderr));
    let app_dir = parent.join("acme");
    for args in [&["test", "--quick"][..], &["test"][..]] {
        let out = Command::new(kumi()).args(args).current_dir(&app_dir).output().unwrap();
        assert!(
            out.status.success(),
            "kumi {:?} on --site starter failed:\n{}{}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn batch12_multi_form_action_general_error_and_anchor() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-batch12-forms-{}", std::process::id())));
    write(&dir, "kumi.toml", "name = \"multiform\"\nformat = 1\nschema = \"schema.sql\"\ndefault_layout = \"main\"\n");
    write(&dir, "schema.sql", "CREATE TABLE leads (id INTEGER PRIMARY KEY AUTOINCREMENT, contact TEXT NOT NULL);\n");
    write(&dir, "layouts/main.html", "<!doctype html><html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>");

    // Home page hosting TWO forms: `site/signup` and `site/callback`.
    write(
        &dir,
        "scripts/site/home/spec.toml",
        r#"kind = "page"
route = "GET /"
actor = "public"
title = "Home"

[[example]]
name = "ordinary load has no form errors or anchor"
ok = {}
html_lacks = ["SIGNUP-GEN:", "CALLBACK-GEN:", "kumi-anchor"]
"#,
    );
    write(&dir, "scripts/site/home/body.rs", "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output {}) }\n");
    write(
        &dir,
        "scripts/site/home/view.html",
        r#"<section id="signup">
  {% if form_action == "site/signup" %}{% if form_general_error %}<p>SIGNUP-GEN:{{ form_general_error }}</p>{% end %}{% end %}
  {% if form_action == "site/signup" %}{% if invalid.email %}<p>SIGNUP-FIELD:{{ invalid.email }}</p>{% end %}{% end %}
</section>
<section id="callback">
  {% if form_action == "site/callback" %}{% if form_general_error %}<p>CALLBACK-GEN:{{ form_general_error }}</p>{% end %}{% end %}
  {% if form_action == "site/callback" %}{% if invalid.phone %}<p>CALLBACK-FIELD:{{ invalid.phone }}</p>{% end %}{% end %}
</section>
"#,
    );

    // Action 1: signup with form_anchor = "signup"
    write(
        &dir,
        "scripts/site/signup/spec.toml",
        r#"kind = "action"
route = "POST /signup"
actor = "public"
form = "site/home"
form_anchor = "signup"

[input]
email = { type = "text", min = 1, max = 120 }

[output]
ok = "bool"

[errors]
duplicate = { status = 409, message = "Already registered." }

[[example]]
name = "accepts valid email"
input = { email = "ada@example.com" }
ok = { ok = true }

[[example]]
name = "field error suppresses form_general_error and targets signup only"
input = { email = "bad" }
err = "invalid"
html_contains = ["SIGNUP-FIELD:Skriv en gyldig e-mail.", "<meta name=\"kumi-anchor\" content=\"signup\">"]
html_lacks = ["SIGNUP-GEN:", "CALLBACK-GEN:", "CALLBACK-FIELD:"]

[[example]]
name = "general error targets signup only"
input = { email = "dup@example.com" }
err = "duplicate"
html_contains = ["SIGNUP-GEN:Already registered.", "<meta name=\"kumi-anchor\" content=\"signup\">"]
html_lacks = ["CALLBACK-GEN:"]
"#,
    );
    write(
        &dir,
        "scripts/site/signup/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if !input.email.contains('@') {
        return Err(Error::Invalid("email: Skriv en gyldig e-mail.".into()));
    }
    if input.email == "dup@example.com" {
        return Err(Error::Duplicate);
    }
    Ok(Output { ok: true })
}
"#,
    );

    // Action 2: callback with form_anchor = "callback"
    write(
        &dir,
        "scripts/site/callback/spec.toml",
        r#"kind = "action"
route = "POST /callback"
actor = "public"
form = "site/home"
form_anchor = "callback"

[input]
phone = { type = "text", min = 1, max = 40 }

[output]
ok = "bool"

[errors]
closed = { status = 409, message = "Lines are closed." }

[[example]]
name = "accepts valid phone"
input = { phone = "+4512345678" }
ok = { ok = true }

[[example]]
name = "general error targets callback only"
input = { phone = "closed" }
err = "closed"
html_contains = ["CALLBACK-GEN:Lines are closed.", "<meta name=\"kumi-anchor\" content=\"callback\">"]
html_lacks = ["SIGNUP-GEN:"]
"#,
    );
    write(
        &dir,
        "scripts/site/callback/body.rs",
        r#"pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.phone == "closed" {
        return Err(Error::Closed);
    }
    Ok(Output { ok: true })
}
"#,
    );

    for args in [&["test", "--quick"][..], &["test"][..]] {
        let out = Command::new(kumi()).args(args).current_dir(&dir).output().unwrap();
        assert!(out.status.success(), "kumi {:?} failed:\n{}{}", args, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}
