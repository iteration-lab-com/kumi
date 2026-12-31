//! A list inside a list: `{% for tag in tags where tag.article_id = card.id %}` keeps the rows
//! of a second list that belong to the row of the loop around it. A script's output stays flat
//! (two lists); the view puts them together. The examples of a throwaway app render the page,
//! so what is compared is the real HTML.
use crate::tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const VIEW: &str = "scripts/articles/list/view.html";

/// An app with one page: articles, and under each article its own tags.
fn app(name: &str, view: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-nested-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let s = dir.join("scripts/articles/list");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"nested\"\n").unwrap();
    std::fs::write(
        dir.join("schema.sql"),
        "CREATE TABLE articles (id INTEGER PRIMARY KEY, title TEXT NOT NULL, editor TEXT);\n\
         CREATE TABLE tags (id INTEGER PRIMARY KEY, article_id INTEGER NOT NULL REFERENCES articles (id), name TEXT NOT NULL, editor TEXT);\n\
         CREATE INDEX tags_article ON tags (article_id, id);\n",
    )
    .unwrap();
    std::fs::write(
        s.join("spec.toml"),
        r#"kind = "page"
route = "GET /articles"
actor = "public"
title = "Articles"

[input]
first = { type = "int", min = 1, max = 1000 }

[output]
cards = "rows:cards"
tags = "rows:tags"
first = "int"

[effects]
read = ["articles", "tags"]

[query.cards]
sql = "SELECT id, title, editor FROM articles WHERE id >= :first ORDER BY id"
args = { first = "int" }
returns = "many"

[query.tags]
sql = "SELECT article_id, name, editor FROM tags WHERE article_id >= :first ORDER BY article_id, id"
args = { first = "int" }
returns = "many"

[[example]]
name = "each article shows its own tags"
seed = """
INSERT INTO articles (id, title, editor) VALUES (1, 'One', 'ada'), (2, 'Two', NULL), (3, 'Three', 'ben');
INSERT INTO tags (id, article_id, name, editor) VALUES (1, 1, 'a<b', 'ada'), (2, 3, 'c', NULL), (3, 1, 'd', 'ben'), (4, 3, 'e', 'ben');
"""
input = { first = 1 }
ok = { cards = 3, tags = 4 }
html_contains = [EXPECT]
"#,
    )
    .unwrap();
    std::fs::write(
        s.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { cards: cx.db.cards(input.first)?, tags: cx.db.tags(input.first)?, first: input.first })\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join(VIEW), view).unwrap();
    dir
}

fn expecting(dir: &Path, needles: &[&str]) {
    let p = dir.join("scripts/articles/list/spec.toml");
    let list = needles.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    std::fs::write(&p, std::fs::read_to_string(&p).unwrap().replace("EXPECT", &list)).unwrap();
}

#[test]
fn a_loop_with_where_renders_the_rows_that_belong_to_the_outer_row() {
    let dir = app(
        "renders",
        "{% for card in cards %}<h2>{{ card.title }}</h2><ul>{% for tag in tags where tag.article_id = card.id %}<li>{{ tag.name }} of {{ card.title }}</li>{% end %}</ul>\n{% end %}\
         <p>first:{% for tag in tags where tag.article_id = first %} {{ tag.name }}{% end %}</p>\n\
         {% for card in cards %}<p>by {{ card.title }} editor:{% for tag in tags where card.editor = tag.editor %} {{ tag.name }}{% end %}</p>\n{% end %}",
    );
    expecting(
        &dir,
        &[
            // The tags of each article, in the order of the query, escaped; an article without tags has an empty list.
            "<h2>One</h2><ul><li>a&lt;b of One</li><li>d of One</li></ul>",
            "<h2>Two</h2><ul></ul>",
            "<h2>Three</h2><ul><li>c of Three</li><li>e of Three</li></ul>",
            // The other side may be any field outside the loop, an output value too.
            "<p>first: a&lt;b d</p>",
            // Optional values: an absent one equals nothing, not even another absent one.
            "<p>by One editor: a&lt;b</p>",
            "<p>by Two editor:</p>",
            "<p>by Three editor: d e</p>",
        ],
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_where_that_cannot_be_right_is_reported_against_the_view() {
    for (name, tag, says) in [
        ("operator", "{% for tag in tags where tag.article_id == card.id %}", "a `where` compares two fields with `=`, with spaces around it"),
        ("types", "{% for tag in tags where tag.name = card.id %}", "a `where` compares values of one type, and `tag.name` is text while `card.id` is int"),
        ("inside", "{% for tag in tags where tag.article_id = tag.article_id %}", "a `where` compares a column of `tag` with a field outside the loop"),
        ("column", "{% for tag in tags where tag.article = card.id %}", "`tag` has no column `article`; columns: article_id, name, editor"),
        ("list", "{% for tag in tags where tag.article_id = cards %}", "`cards` is not a plain value, so a `where` cannot compare it"),
    ] {
        let dir = app(name, &format!("{{% for card in cards %}}\n{tag}{{{{ tag.name }}}}{{% end %}}{{% end %}}\n"));
        expecting(&dir, &["x"]);
        let (ok, out) = kumi(&dir, &["check"]);
        assert!(!ok, "{name}: expected a failure, got:\n{out}");
        assert!(out.contains(&format!("error[E020] {VIEW}: line 2: ")) && out.contains(says), "{name}:\n{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
