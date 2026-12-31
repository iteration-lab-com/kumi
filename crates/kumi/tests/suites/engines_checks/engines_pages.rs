//! The two engines on what a page is rendered with beyond its own view: a layout that is a
//! template (it shows who is signed in), partials (`{% include %}`, also one inside another),
//! and the state of a form whose post was refused (`form.<field>`, `invalid.<field>`,
//! `form_error`), with the page shown again.
//!
//! `kumi engines` compares the page every call renders for nobody signed in. What an
//! example renders for its caller, and what a refused post shows again, is compared here byte
//! for byte: an example is made to fail in both engines, and a failed example prints the whole
//! page it looked at.
//!
//!   cargo test -p kumi --test engines_pages -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::path::Path;

const SCHEMA: &str = "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, title TEXT NOT NULL, body TEXT, cents INTEGER NOT NULL);
CREATE INDEX notes_owner ON notes (owner_id);
";

/// A layout that is a template: the title twice, who is signed in (inside an `if`, where the
/// actor is a row, and outside, where it may be absent), partials with and without a value.
const SHELL: &str = r#"<!doctype html><html><head><title>{{ title }} · N</title></head><body>{% if actor %}<nav>{{ actor.id }} {{ actor.role }}{% include "who.html" with actor %}</nav>{% else %}<a href="/login">Sign in</a>{% end %}{% if not actor %}<i>guest</i>{% end %}{% include "maybe.html" with actor %}{% include "foot.html" %}<h1>{{ title }}</h1>{% if title %}<u>t</u>{% end %}{% if not content %}<u>empty</u>{% end %}<main>
{{ content }}
</main></body></html>
"#;

const PARTIALS: [(&str, &str); 5] = [
    ("who.html", "<b>{{ who.role }} {{ who.id }}</b>"),
    ("maybe.html", "{% if maybe %}<em>{{ maybe.role }}</em>{% else %}<em>nobody</em>{% end %}{% if not maybe %}!{% end %}"),
    ("foot.html", "<footer>f &amp; g</footer>\n"),
    // A partial that includes another, and gives it the row it was given.
    (
        "card.html",
        "<li>{{ card.id }} {{ card.title }}{% if card.body %} {{ card.body }}{% end %}{% include \"price.html\" with card %}{% include \"foot.html\" %}</li>",
    ),
    ("price.html", "<s>{{ price.cents | money }}</s>{% if not price.body %}<i>no body</i>{% end %}"),
];

/// A page that holds a form: its rows through a partial (in a loop, and for a row that may be
/// absent), what was typed, why a field was refused, and the sentence for the failed post.
const VIEW: &str = r#"<ul>{% for n in notes %}{% include "card.html" with n %}{% end %}</ul>{% if first %}<ol>{% include "card.html" with first %}</ol>{% end %}{% include "foot.html" %}
<form method="post" action="/notes/{{ owner }}"><input name="title" value="{{ form.title }}">{% if invalid.title %}<small>{{ invalid.title }}</small>{% end %}{% if not invalid.title %}<small>fine</small>{% end %}
<input name="cents" value="{% if form.cents %}{{ form.cents }}{% else %}0{% end %}">{% if invalid.cents %}<small>{{ invalid.cents }}</small>{% end %}
{% if form_error %}<p class="error">{{ form_error }}</p>{% end %}{% if not form_error %}<p>nothing refused</p>{% end %}</form>
"#;

fn page(route: &str, head: &str, actor: &str, examples: &str) -> String {
    format!(
        r#"kind = "page"
route = "GET /{route}/:owner"
actor = {actor}
{head}
[input]
owner = {{ type = "int", min = 1, max = 3 }}

[output]
owner = "int"
notes = "rows:notes"
first = "row?:first"
count = "int"

[effects]
read = ["notes"]

[query.notes]
sql = "SELECT id, title, body, cents FROM notes WHERE owner_id = :owner ORDER BY id"
args = {{ owner = "int" }}
returns = "many"

[query.first]
sql = "SELECT id, title, body, cents FROM notes WHERE owner_id = :owner ORDER BY id LIMIT 1"
args = {{ owner = "int" }}
returns = "one?"
{examples}"#
    )
}

const PAGE_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let notes = cx.db.notes(input.owner)?;
    let first = cx.db.first(input.owner)?;
    Ok(Output { owner: input.owner, count: notes.len() as i64, notes, first })
}
";

const SEED: &str = "INSERT INTO notes (id, owner_id, title, body, cents) VALUES (1, 1, 'A <b> & \\\"c\\\"', NULL, 123456), (2, 1, 'é日', 'x y', 5)";

fn add(route: &str, form: &str, examples: &str) -> String {
    format!(
        r#"kind = "action"
route = "POST /{route}/:owner"
actor = ["role:editor", "role:admin"]
redirect = "/{route}/{{owner}}"
form = "{form}"

[input]
owner = {{ type = "int", min = 1, max = 3 }}
title = {{ type = "text", min = 1, max = 12, trim = true }}
cents = {{ type = "int", min = 0, max = 1000 }}

[output]
owner = "int"
id = "int"

[errors]
taken = {{ status = 409, message = "A note <with> that title exists." }}
too_many = 409

[effects]
write = ["notes"]

[query.count]
sql = "SELECT COUNT(*) FROM notes WHERE owner_id = :owner"
args = {{ owner = "int" }}
returns = "scalar:int"

[query.same]
sql = "SELECT COUNT(*) FROM notes WHERE owner_id = :owner AND title = :title"
args = {{ owner = "int", title = "text" }}
returns = "scalar:int"

[query.insert]
sql = "INSERT INTO notes (owner_id, title, cents) VALUES (:owner, :title, :cents)"
args = {{ owner = "int", title = "text", cents = "int" }}
returns = "id"
{examples}"#
    )
}

const ADD_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.same(input.owner, &input.title)? > 0 {
        return Err(Error::Taken);
    }
    if cx.db.count(input.owner)? >= 3 {
        return Err(Error::TooMany);
    }
    Ok(Output { owner: input.owner, id: cx.db.insert(input.owner, &input.title, input.cents)? })
}
";

/// The examples of an action whose form is shown again: a refused field, a declared error
/// with a sentence of its own and one without, a caller the action does not let in (the page
/// does), and one the page does not let in either.
fn add_examples(seed: &str) -> String {
    format!(
        r#"
[[example]]
name = "adds"
seed = "{seed}"
actor = {{ id = 4, role = "editor" }}
input = {{ owner = 1, title = "  New  ", cents = 7 }}
ok = {{ id = 3 }}

[[example]]
name = "a title of only spaces is shown again"
seed = "{seed}"
actor = {{ id = 4, role = "editor" }}
input = {{ owner = 1, title = "   ", cents = 250 }}
err = "invalid"
html_contains = ['<input name="title" value="   "><small>must not be empty</small>', '<input name="cents" value="250">', '<p class="error">Title: must not be empty</p>', 'A &lt;b&gt; &amp; &quot;c&quot;']
html_lacks = ["nothing refused", "<small>fine</small>"]

[[example]]
name = "too many cents are shown again"
seed = "{seed}"
actor = {{ id = 9, role = "admin" }}
input = {{ owner = 1, title = "<T> & 'q'", cents = 5000 }}
err = "invalid"
html_contains = ['value="&lt;T&gt; &amp; &#39;q&#39;"><small>fine</small>', '<input name="cents" value="5000"><small>must be at most 1000</small>', '<p class="error">Cents: must be at most 1000</p>']

[[example]]
name = "a declared error with a sentence"
seed = "{seed}"
actor = {{ id = 4, role = "editor" }}
input = {{ owner = 1, title = "é日", cents = 0 }}
err = "taken"
html_contains = ['<p class="error">A note &lt;with&gt; that title exists.</p>', '<input name="title" value="é日">', '<input name="cents" value="0">']
html_lacks = ["<small>must"]

[[example]]
name = "a declared error without one"
seed = "{seed}; INSERT INTO notes (id, owner_id, title, cents) VALUES (3, 1, 'three', 1)"
actor = {{ id = 4, role = "editor" }}
input = {{ owner = 1, title = "four", cents = 1 }}
err = "too_many"
html_contains = ['<p class="error">Too many</p>', 'value="four"']

[[example]]
name = "a caller without the role sees the form again"
seed = "{seed}"
actor = {{ id = 5, role = "reader" }}
input = {{ owner = 1, title = "mine", cents = 1 }}
err = "forbidden"
html_contains = ['<p class="error">You do not have access to this.</p>', 'value="mine"']
"#
    )
}

fn kumi_in(dir: &Path, args: &[&str]) -> (bool, String) {
    kumi(dir, args)
}

/// Every page a failed example printed after `said`, up to the end of the document or of the
/// form. A command that prints a failure indented by two spaces gets them taken off again, so
/// that pages printed by different commands can be compared; no line of these pages starts
/// with a space of its own.
fn pages_after(out: &str, said: &str, end: &str) -> Vec<String> {
    out.match_indices(said)
        .filter_map(|(at, _)| {
            // The page stands between this sentence and the next one; the summary at the end of
            // a run repeats the sentence without a page.
            let rest = &out[at + said.len()..];
            let rest = &rest[..rest.find(said).unwrap_or(rest.len())];
            let page = &rest[..rest.find(end)? + end.len()];
            Some(page.lines().map(|line| line.strip_prefix("  ").unwrap_or(line)).collect::<Vec<_>>().join("\n"))
        })
        .collect()
}

fn app(dir: &Path) {
    write(dir, "kumi.toml", "name = \"pages\"\nseed = \"seed.sql\"\n");
    write(dir, "schema.sql", SCHEMA);
    write(dir, "seed.sql", &format!("{};\n", SEED.replace("\\\"", "\"")));
    write(dir, "layouts/shell.html", SHELL);
    write(dir, "layouts/plain.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    for (file, text) in PARTIALS {
        write(dir, &format!("partials/{file}"), text);
    }
    let shown = format!(
        r#"
[[example]]
name = "shows the notes to an editor"
seed = "{SEED}"
actor = {{ id = 4, role = "editor" }}
input = {{ owner = 1 }}
ok = {{ count = 2, notes = 2, first = true }}
html_contains = ["<title>2 notes of 1 · N</title>", "<nav>4 editor<b>editor 4</b></nav>", "<em>editor</em>", "<li>1 A &lt;b&gt; &amp; &quot;c&quot;<s>1,234.56</s><i>no body</i><footer>f &amp; g</footer>", "<li>2 é日 x y<s>0.05</s>", "<ol><li>1 A", "nothing refused", '<input name="title" value=""><small>fine</small>', '<input name="cents" value="0">', "<h1>2 notes of 1</h1><u>t</u><main>"]
html_lacks = ["guest", "nobody", "<u>empty</u>", "Sign in"]

[[example]]
name = "shows an owner without notes"
actor = {{ id = 9, role = "admin" }}
input = {{ owner = 3 }}
ok = {{ count = 0, first = false }}
html_contains = ["<ul></ul><footer>", "<nav>9 admin<b>admin 9</b></nav>"]
html_lacks = ["<ol>"]
"#
    );
    // A template layout that shows the caller, a title made from the output, a form.
    script(dir, "notes/list", &page("notes", "title = \"{{ count }} notes of {{ owner }}\"\nlayout = \"shell\"\n", "\"user\"", &shown), PAGE_BODY);
    write(dir, "scripts/notes/list/view.html", VIEW);
    script(dir, "notes/add", &add("notes", "notes/list", &add_examples(SEED)), ADD_BODY);
    // The same form on a page whose layout is plain (rendered with no caller), fixed title.
    let plain = format!(
        r#"
[[example]]
name = "shows the notes"
seed = "{SEED}"
actor = {{ id = 4, role = "editor" }}
input = {{ owner = 1 }}
ok = {{ count = 2 }}
html_contains = ["<title>Plain &lt;notes&gt;</title><main><ul><li>1 A", "nothing refused"]
html_lacks = ["editor"]
"#
    );
    script(dir, "plain/list", &page("plain", "title = \"Plain <notes>\"\nlayout = \"plain\"\n", "\"user\"", &plain), PAGE_BODY);
    write(dir, "scripts/plain/list/view.html", VIEW);
    script(dir, "plain/add", &add("plain", "plain/list", &add_examples(SEED)), ADD_BODY);
    // A page anyone may open, live, in the template layout, with no form: nobody signed in,
    // and somebody. Its fixed title is escaped once.
    let public = format!(
        r#"
[[example]]
name = "shows the notes to nobody"
seed = "{SEED}"
anonymous = true
input = {{ owner = 1 }}
ok = {{ count = 2 }}
html_contains = ["<title>Open &lt;&amp;&gt; · N</title>", '<a href="/login">Sign in</a><i>guest</i><em>nobody</em>!<footer>', "<main>\n<div data-live><ul><li>1 A", "</div>\n</main><script src=\"/_kumi/live.js\" defer></script></body></html>"]
html_lacks = ["<nav>"]

[[example]]
name = "shows the notes to a reader"
seed = "{SEED}"
actor = {{ id = 5, role = "reader" }}
input = {{ owner = 1 }}
ok = {{ count = 2 }}
html_contains = ["<nav>5 reader<b>reader 5</b></nav><em>reader</em><footer>"]
html_lacks = ["guest", "Sign in"]
"#
    );
    script(dir, "open/list", &page("open", "title = \"Open <&>\"\nlayout = \"shell\"\nlive = true\n", "\"public\"", &public), PAGE_BODY);
    write(dir, "scripts/open/list/view.html", "<ul>{% for n in notes %}{% include \"card.html\" with n %}{% end %}</ul>{% if not first %}none{% end %}\n");
}

#[test]
fn both_engines_render_template_layouts_partials_and_forms_shown_again_alike() {
    let dir = tmp("engines-layouts");
    app(&dir);
    // First that this is an app whose tests pass, in both engines and without a disagreement.
    let (ok, out) = kumi_in(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("22 tests passed") && !out.contains("E901"), "{out}");
    assert!(out.contains("22 examples and property tests of 5 scripts behaved as the spec says in kumi's interpreter"), "{out}");
    let (ok, out) = kumi_in(&dir, &["test", "--quick"]);
    assert!(ok && out.contains("of 5 scripts behaved") && !out.contains("not run"), "{out}");
    // Every call of every test in both engines: the page as nobody signed in gets it.
    let (ok, out) = kumi_in(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]") && out.contains("\"scripts_identical\":5"), "{out}");

    // What an example renders for its caller: the example is made to look for something the
    // page does not hold, and both engines then print the page they looked at.
    let spec = dir.join("scripts/notes/list/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(&spec, text.replace("\"<em>editor</em>\", ", "\"<em>editor</em>\", \"NOT-ON-THE-PAGE\", ")).unwrap();
    let said = "the page does not contain \"NOT-ON-THE-PAGE\":\n";
    let (ok, quick) = kumi_in(&dir, &["test", "--quick"]);
    let interpreted = pages_after(&quick, said, "</html>");
    assert!(!ok && interpreted.len() == 1, "{quick}");
    assert!(
        interpreted[0].contains("<nav>4 editor<b>editor 4</b></nav><em>editor</em><footer>f &amp; g</footer>\n<h1>2 notes of 1</h1>"),
        "{}",
        interpreted[0]
    );
    let (ok, out) = kumi_in(&dir, &["test"]);
    // The compiled test's report is left out only where it is the interpreter's word for word,
    // the page included: one page is both engines' page.
    let both = pages_after(&out, said, "</html>");
    assert!(!ok && !out.contains("E901") && !out.contains(" stdout ----"), "the engines rendered different pages for the caller:\n{out}");
    assert_eq!(both, interpreted, "{out}");
    std::fs::write(&spec, &text).unwrap();

    // What a refused post shows again, on the page with the template layout and on the plain
    // one: every kind of failure, each printed whole by both engines.
    for (shard, shows_caller) in [("notes", true), ("plain", false)] {
        let spec = dir.join(format!("scripts/{shard}/add/spec.toml"));
        let text = std::fs::read_to_string(&spec).unwrap();
        // One needle that no page holds, in every example that looks at the form again.
        std::fs::write(&spec, text.replace("html_contains = [", "html_contains = [\"NOT-ON-THE-PAGE\", ")).unwrap();
        let said = "the form's page, shown again, does not contain \"NOT-ON-THE-PAGE\":\n";
        let (ok, quick) = kumi_in(&dir, &["test", "--quick"]);
        let interpreted = pages_after(&quick, said, "</form>");
        assert!(!ok && interpreted.len() == 5, "{shard}: {quick}");
        let (ok, out) = kumi_in(&dir, &["test"]);
        // Each of the five, once: a page the compiled test rendered otherwise would follow whole.
        let both = pages_after(&out, said, "</form>");
        assert!(!ok && !out.contains("E901") && !out.contains(" stdout ----"), "{shard}: the engines rendered different pages:\n{out}");
        assert_eq!(both, interpreted, "{shard}: {out}");
        // And they are the pages meant: the caller in the layout where it shows one, what was typed, why.
        let all = interpreted.join("\n");
        assert_eq!(all.contains("<nav>4 editor<b>editor 4</b></nav>"), shows_caller, "{all}");
        assert_eq!(all.contains("<nav>5 reader<b>reader 5</b></nav>"), shows_caller, "{all}");
        for piece in [
            "value=\"   \"><small>must not be empty</small>",
            "<p class=\"error\">A note &lt;with&gt; that title exists.</p>",
            "<p class=\"error\">Too many</p>",
            "<p class=\"error\">You do not have access to this.</p>",
            "value=\"5000\"><small>must be at most 1000</small>",
        ] {
            assert!(all.contains(piece), "{shard}: {piece}\n{all}");
        }
        std::fs::write(&spec, &text).unwrap();
    }

    // A change to a partial or to a form's fields is a change to what the interpreter read:
    // nothing it found before is believed.
    let _ = kumi_in(&dir, &["test", "--quick"]);
    let (ok, out) = kumi_in(&dir, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":5,\"scripts_remembered\":5"), "{out}");
    write(&dir, "partials/later.html", "<hr>");
    let (ok, out) = kumi_in(&dir, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":5,\"scripts_remembered\":0"), "{out}");
    // A field added to the action's input is a field of the form its page holds: the page is
    // rendered with it, so the page's result is not believed either.
    let spec = dir.join("scripts/plain/add/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(
        &spec,
        text.replace(
            "cents = { type = \"int\", min = 0, max = 1000 }",
            "cents = { type = \"int\", min = 0, max = 1000 }\nextra = { type = \"text\", max = 9, optional = true }",
        ),
    )
    .unwrap();
    let (ok, out) = kumi_in(&dir, &["test", "--quick", "--json"]);
    assert!(ok && out.contains("\"scripts_run\":5,\"scripts_remembered\":3"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What the interpreter still leaves to the compiled tests in a template is named, never guessed:
/// a partial that does not exist is the checker's to refuse, and both engines then say nothing.
#[test]
fn a_form_whose_page_the_interpreter_cannot_run_is_named_with_the_page() {
    let dir = tmp("engines-form-page");
    app(&dir);
    // The form's page gets a body the interpreter does not run: it walks a HashSet, whose
    // order is the compiled library's to decide.
    write(
        &dir,
        "scripts/notes/list/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let notes = cx.db.notes(input.owner)?;\n    let first = cx.db.first(input.owner)?;\n    let seen: HashSet<usize> = [notes.len()].into_iter().collect();\n    let z = seen.iter().map(|n| *n as i64).sum::<i64>();\n    Ok(Output { owner: input.owner, count: notes.len() as i64 + z * 0, notes, first })\n}\n",
    );
    let (ok, out) = kumi_in(&dir, &["engines", "--json"]);
    assert!(!ok && out.contains("\"different\":[]"), "{out}");
    assert!(out.contains("{\"script\":\"notes/list\",\"reason\":"), "{out}");
    // The action's failed examples need that page: they are not run either, and say why.
    assert!(out.contains("{\"script\":\"notes/add\",\"reason\":"), "{out}");
    let (ok, out) = kumi_in(&dir, &["test"]);
    assert!(ok && out.contains("tests passed") && !out.contains("E901"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}
