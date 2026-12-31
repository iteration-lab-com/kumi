//! A page's `title` may depend on the page's output: `title = "Note {{ note.id }}"`. It is the
//! template language of `view.html`, escaped the same way, and checked by `kumi check`.
//! The examples of a throwaway app render the page, so what is compared is the real HTML.
use crate::tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const SPEC: &str = "scripts/notes/show/spec.toml";

/// An app with one page behind a layout that shows the title in three places.
fn app(name: &str, title: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-title-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/notes/show");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(dir.join("layouts")).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL, tag TEXT);\n").unwrap();
    std::fs::write(
        dir.join("layouts/main.html"),
        "<!doctype html>\n<title>{{ title }} · Notes</title>\n<body><h1>{{ title }}</h1>\n{{ content }}\n<footer>{{ title }}</footer></body>\n",
    )
    .unwrap();
    std::fs::write(
        s.join("spec.toml"),
        format!(
            r#"kind = "page"
route = "GET /notes/:id"
actor = "user"
title = '{title}'
layout = "main"

[input]
id = {{ type = "int", min = 1 }}

[output]
note = "row:note"
words = "int"
shared = "bool"

[errors]
not_found = 404

[effects]
read = ["notes"]

[query.note]
sql = "SELECT id, body, tag FROM notes WHERE id = :id AND owner_id = :owner_id"
args = {{ id = "int", owner_id = "int" }}
returns = "one?"

[[example]]
name = "a note without a tag"
seed = "INSERT INTO notes (id, owner_id, body) VALUES (7, 1, 'Tom & <Jerry>')"
input = {{ id = 7 }}
ok = {{ words = 3 }}
html_contains = [EXPECT_PLAIN]

[[example]]
name = "a note with a tag"
seed = "INSERT INTO notes (id, owner_id, body, tag) VALUES (8, 1, 'Plain', 'a\"b')"
input = {{ id = 8 }}
ok = {{ words = 1 }}
html_contains = [EXPECT_TAGGED]

[[example]]
name = "someone else's note"
seed = "INSERT INTO notes (id, owner_id, body) VALUES (7, 2, 'Theirs')"
input = {{ id = 7 }}
err = "not_found"
"#
        ),
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let Some(note) = cx.db.note(input.id, cx.actor.id)? else { return Err(Error::NotFound) };\n    let words = note.body.split_whitespace().count() as i64;\n    Ok(Output { note, words, shared: false })\n}\n",
    )
    .unwrap();
    std::fs::write(s.join("view.html"), "<p>{{ note.body }}</p>\n").unwrap();
    dir
}

/// Put what each example's HTML must contain into the spec: TOML literal strings, one per needle.
fn expecting(dir: &Path, plain: &[&str], tagged: &[&str]) {
    let list = |needles: &[&str]| needles.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    let p = dir.join(SPEC);
    let text = std::fs::read_to_string(&p).unwrap();
    std::fs::write(p, text.replace("EXPECT_PLAIN", &list(plain)).replace("EXPECT_TAGGED", &list(tagged))).unwrap();
}

#[test]
fn a_title_is_rendered_from_the_output_and_escaped_like_the_view() {
    // Fixed text with characters HTML reserves, a row's columns, a plain value with a filter,
    // an optional column inside {% if %}, and a bool.
    let dir = app(
        "renders",
        r#"R&D <note {{ note.id }}>: {{ note.body }}{% if note.tag %} [{{ note.tag }}]{% end %}, {{ words }} word(s){% if not shared %}, private{% end %}"#,
    );
    expecting(
        &dir,
        // What the title's own text holds is escaped, and so is what the tags print. An absent tag prints nothing.
        &[
            "<title>R&amp;D &lt;note 7&gt;: Tom &amp; &lt;Jerry&gt;, 3 word(s), private · Notes</title>",
            "<h1>R&amp;D &lt;note 7&gt;: Tom &amp; &lt;Jerry&gt;, 3 word(s), private</h1>",
            "<footer>R&amp;D &lt;note 7&gt;: Tom &amp; &lt;Jerry&gt;, 3 word(s), private</footer>",
            "<p>Tom &amp; &lt;Jerry&gt;</p>",
        ],
        &["<title>R&amp;D &lt;note 8&gt;: Plain [a&quot;b], 1 word(s), private · Notes</title>"],
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("4 tests passed"), "{out}");

    // The same page with a fixed title is what it always was: the text, escaped, in every place.
    let p = dir.join(SPEC);
    let text = std::fs::read_to_string(&p).unwrap();
    let from = text.find("title = '").unwrap();
    let to = from + text[from..].find('\n').unwrap();
    let fixed = format!("{}title = 'Notes & <more>'{}", &text[..from], &text[to..])
        .replace("R&amp;D &lt;note 7&gt;: Tom &amp; &lt;Jerry&gt;, 3 word(s), private", "Notes &amp; &lt;more&gt;")
        .replace("R&amp;D &lt;note 8&gt;: Plain [a&quot;b], 1 word(s), private", "Notes &amp; &lt;more&gt;");
    std::fs::write(&p, fixed).unwrap();
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("4 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_title_that_names_what_the_output_lacks_is_reported_with_what_it_can_use() {
    for (name, title, says) in [
        ("field", "Note {{ number }}", "title: `number` is not a field here; available: note, words, shared"),
        ("column", "Note {{ note.subject }}", "title: `note` has no column `subject`; columns: id, body, tag"),
        ("filter", "Note {{ note.body | money }}", "title: filter `money` does not apply to text `note.body`"),
        ("open", "Note {{ note.id", "title: tag is never closed with }}"),
        ("block", "{% if words %}Note", "title: this block is never closed with {% end %}"),
    ] {
        let dir = app(name, title);
        expecting(&dir, &["Tom"], &["Plain"]);
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok, "{name}: expected a failure, got:\n{out}");
        assert!(out.contains(&format!("error[E020] {SPEC}: {says}")), "{name}:\n{out}");
        let fix = "fix: a title is text with the tags of view.html; here it can print {{ note.id }}, {{ note.body }}, {{ note.tag }}, {{ words }}, {{ shared }}. \
                   Compute anything else in body.rs and add it to [output]";
        assert!(out.contains(fix), "{name}:\n{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // It is checked on a page without a layout too, where nothing shows it yet.
    let dir = app("bare", "Note {{ nope }}");
    expecting(&dir, &["Tom"], &["Plain"]);
    let p = dir.join(SPEC);
    std::fs::write(&p, std::fs::read_to_string(&p).unwrap().replace("layout = \"main\"\n", "")).unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E020") && out.contains("title: `nope` is not a field here"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
