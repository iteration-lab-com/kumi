//! Comparisons in a view's conditions (`{% if a == b %}`, `{% if a != "x" %}`): rendered alike
//! by the compiled code and the interpreter, and checked by `kumi check` where the types
//! cannot be equal. Also what a view is told about a filter that does not exist and about a
//! form's state on a page no action shows again.
//!
//!   cargo test -p kumi --test tmpl_eq
use crate::pgkit;
use pgkit::*;
use std::path::Path;

const VIEW: &str = r#"<ul>{% for t in tasks %}<li>{{ t.title }}{% if t.owner_id == me %} (mine){% end %}{% if t.owner_id != me %} (not mine){% end %}{% if t.state == "in review" %} [review]{% else %} [{{ t.state }}]{% end %}{% if t.note == "x" %} x{% end %}{% if t.note != "x" %} not-x{% end %}{% if 2 == t.owner_id %} two{% end %}</li>{% end %}</ul>
<p>{% if state != "open" %}closed{% else %}open{% end %} {% if urgent == true %}urgent{% end %}{% if urgent != true %}calm{% end %} {% if ratio == 0.5 %}half{% end %}{% if ratio == 1 %}whole{% end %} {% if "open" == state %}lit-left{% end %}{% if note == state %}same{% end %}{% if note != state %}differ{% end %}</p>
"#;

const SPEC: &str = r#"kind = "page"
route = "GET /board/:me"
actor = "public"

[input]
me = { type = "int", min = 1, max = 3 }
state = { type = "text", max = 12 }

[output]
me = "int"
state = "text"
note = "text?"
urgent = "bool"
ratio = "float"
tasks = "rows:tasks"

[effects]
read = ["tasks"]

[query.tasks]
sql = "SELECT id, owner_id, title, state, note FROM tasks ORDER BY id"
returns = "many"
allow_scan = true

[[example]]
name = "mine, others', a written text, an absent value, a bool and a float"
seed = "SEED"
input = { me = 1, state = "open" }
ok = { tasks = 3 }
html_contains = ["<li>A &lt;b&gt; (mine) [review] not-x</li><li>B (not mine) [open] x</li><li>C (not mine) [done] not-x two</li>", "<p>open urgent half lit-leftdiffer</p>"]
html_lacks = ["calm", "whole", "same"]

[[example]]
name = "the other way round"
seed = "SEED"
input = { me = 3, state = "closed" }
ok = { tasks = 3 }
html_contains = ["<li>A &lt;b&gt; (not mine) [review] not-x</li>", "<p>closed calm whole same</p>"]
html_lacks = ["(mine)", "urgent", "half", "lit-left", "differ"]
"#;

const SEED: &str =
    "INSERT INTO tasks (id, owner_id, title, state, note) VALUES (1, 1, 'A <b>', 'in review', NULL), (2, NULL, 'B', 'open', 'x'), (3, 2, 'C', 'done', 'y')";

const BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let tasks = cx.db.tasks()?;
    let note = if input.me == 3 { Some(input.state.clone()) } else { None };
    let ratio = if input.me == 1 { 0.5 } else { 1.0 };
    Ok(Output { me: input.me, urgent: input.me == 1, ratio, note, state: input.state, tasks })
}
";

fn app(dir: &Path) {
    write(dir, "kumi.toml", "name = \"board\"\n");
    write(dir, "schema.sql", "CREATE TABLE tasks (id INTEGER PRIMARY KEY, owner_id INTEGER, title TEXT NOT NULL, state TEXT NOT NULL, note TEXT);\n");
    script(dir, "tasks/board", &SPEC.replace("SEED", SEED), BODY);
    write(dir, "scripts/tasks/board/view.html", VIEW);
}

#[test]
fn both_engines_render_comparisons_alike() {
    let dir = tmp("tmpl-eq");
    app(&dir);
    // The examples hold in both engines, and the property test's calls agree between them.
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && !out.contains("E901") && out.contains("behaved as the spec says in kumi's interpreter"), "{out}");
    let (ok, out) = kumi(&dir, &["engines", "--json"]);
    assert!(ok && out.contains("\"different\":[]") && out.contains("\"not_run\":[]"), "{out}");
}

#[test]
fn a_comparison_that_can_never_hold_and_an_unknown_filter_are_e020_with_the_way_to_write_them() {
    let dir = tmp("tmpl-eq-check");
    app(&dir);
    let view = dir.join("scripts/tasks/board/view.html");
    for (src, said) in [
        ("{% if me == \"1\" %}x{% end %}", "compares int `me` with a text, which is never equal; compare it with an integer (3)"),
        ("{% if state == me %}x{% end %}", "`state` is text and `me` is int"),
        ("{% if ratio + 1 %}x{% end %}", "does no arithmetic"),
        ("{% if state > \"a\" %}x{% end %}", "compare numbers (int or float) only"),
        ("{{ me | cents }}", "there is no filter `cents`; the filters: money (int cents, as 1,234.50)"),
    ] {
        std::fs::write(&view, src).unwrap();
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok && out.contains("E020") && out.contains(said), "{src}:\n{out}");
    }
}

#[test]
fn a_view_naming_a_form_that_no_action_shows_again_is_told_the_key_and_the_action() {
    let dir = tmp("tmpl-eq-form");
    app(&dir);
    write(&dir, "scripts/tasks/board/view.html", "<form method=\"post\" action=\"/tasks\"><input name=\"title\" value=\"{{ form.title }}\"></form>");
    script(
        &dir,
        "tasks/add",
        "kind = \"action\"\nroute = \"POST /tasks\"\nactor = \"public\"\nredirect = \"/board/1\"\n\n[input]\ntitle = { type = \"text\", max = 20 }\n\n[output]\nid = \"int\"\n\n[effects]\nwrite = [\"tasks\"]\n\n[query.add]\nsql = \"INSERT INTO tasks (title, state) VALUES (:title, 'open')\"\nargs = { title = \"text\" }\nreturns = \"id\"\n\n[[example]]\nname = \"adds\"\ninput = { title = \"T\" }\nok = { id = 1 }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.add(&input.title)? })\n}\n",
    );
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(
        !ok && out.contains("E020")
            && out.contains("add form = \"tasks/board\" to the spec.toml of the action this page's form posts to (scripts/tasks/add/spec.toml"),
        "{out}"
    );
}
