//! `kumi show all`: an overview that an agent's tool does not cut, whatever the size of the
//! app, and what a script answers, as `kumi docs answers` says it.
//!
//!   cargo test -p kumi --test show_all
mod capkit;
mod tmpkit;
use capkit::{kumi, serve};
use std::fmt::Write;
use std::path::PathBuf;

/// Where the shortest of the limits lies, less what a tool puts around an output.
const FITS: usize = 9_500;

/// An app of `shards` times `each` actions and one page, with specs of the usual length.
fn app(name: &str, shards: usize, each: usize) -> PathBuf {
    let mut schema = String::from(
        "CREATE TABLE notes (\n  id INTEGER PRIMARY KEY,\n  owner_id INTEGER NOT NULL,\n  body TEXT NOT NULL\n);\nCREATE INDEX notes_owner ON notes (owner_id);\n",
    );
    for i in 0..shards {
        let _ =
            write!(schema, "CREATE TABLE extra_{i} (\n  id INTEGER PRIMARY KEY,\n  label TEXT NOT NULL, -- shown to everyone\n  amount INTEGER NOT NULL\n);\n");
    }
    let page = "kind = \"page\"\nroute = \"GET /notes\"\nactor = \"user\"\ntitle = \"Notes\"\nlayout = \"main\"\n\n[output]\nnotes = \"rows:notes\"\n\n[effects]\nread = [\"notes\"]\n\n[query.notes]\nsql = \"SELECT id, body FROM notes WHERE owner_id = :owner ORDER BY id\"\nargs = { owner = \"int\" }\nreturns = \"many\"\n\n[[example]]\nname = \"none yet\"\nok = { notes = 0 }\n";
    let mut files = vec![
        ("kumi.toml".to_string(), "# About this app.\nname = \"notes\"\n\n[fixtures]\nmany = \"\"\"\nINSERT INTO notes (id, owner_id, body) VALUES\n  (1, 1, 'one'),\n  (2, 1, 'two = three');\n\"\"\"\n\n[[invariant]]\nname = \"no empty note\"\nsql = \"SELECT COUNT(*) FROM notes WHERE body = ''\"\nis = 0\n".to_string()),
        ("schema.sql".to_string(), schema),
        ("layouts/main.html".to_string(), "<!doctype html>\n<html><head><title>{{ title }}</title></head><body>{{ content }}</body></html>\n".to_string()),
        ("scripts/notes/list/spec.toml".to_string(), page.to_string()),
        ("scripts/notes/list/body.rs".to_string(), "pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { notes: cx.db.notes(cx.actor.id)? })\n}\n".to_string()),
        ("scripts/notes/list/view.html".to_string(), "<ul>{% for n in notes %}<li>{{ n.body }}</li>{% end %}</ul>\n".to_string()),
    ];
    for shard in 0..shards {
        for n in 0..each {
            let id = format!("part_{shard}/change_{n}");
            let mut spec = format!(
                "kind = \"action\"\nroute = \"POST /part/{shard}/change/{n}/:id\"\nactor = \"user\"\ndoc = \"Change a note.\"\nredirect = \"/notes\"\n\n[input]\nid = {{ type = \"int\", min = 1 }}\nbody = {{ type = \"text\", min = 1, max = 200, trim = true }}\n\n[output]\nid = \"int\"\n\n[errors]\nnot_found = 404\n\n[effects]\nwrite = [\"notes\"]\n\n[query.change]\nsql = \"UPDATE notes SET body = :body WHERE id = :id AND owner_id = :owner\"\nargs = {{ body = \"text\", id = \"int\", owner = \"int\" }}\nreturns = \"exec\"\n"
            );
            let seed = "\"\"\"\nINSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'mine'),\n  (2, 2, 'not mine');\n\"\"\"";
            let _ = write!(
                spec,
                "\n[[example]]\nname = \"changes it\"\nseed = {seed}\ninput = {{ id = 1, body = \"new\" }}\nok = {{ id = 1 }}\ndb = [\n  {{ sql = \"SELECT body FROM notes WHERE id = 1\", is = \"new\" }},\n]\n"
            );
            for (name, id, err) in [("another user's note", 2, "not_found"), ("no such note", 9, "not_found")] {
                let _ = write!(spec, "\n[[example]]\nname = \"{name}\"\nseed = {seed}\ninput = {{ id = {id}, body = \"new\" }}\nerr = \"{err}\"\n");
            }
            files.push((format!("scripts/{id}/spec.toml"), spec));
            files.push((
                format!("scripts/{id}/body.rs"),
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    if cx.db.change(&input.body, input.id, cx.actor.id)? == 0 {\n        return Err(Error::NotFound);\n    }\n    Ok(Output { id: input.id })\n}\n".to_string(),
            ));
        }
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    tmpkit::own(capkit::app(&format!("show-{name}"), &files))
}

#[test]
fn the_overview_is_never_too_long_and_says_what_it_left_out() {
    for (name, shards, each) in [("small", 1, 1), ("more", 2, 4), ("medium", 6, 6), ("large", 30, 12)] {
        let dir = app(name, shards, each);
        let (ok, out) = kumi(&dir, &["show", "all"]);
        assert!(ok && out.len() <= FITS, "{name}: {} bytes\n{out}", out.len());
        // The app's settings, every table and every script are there, whatever the size.
        assert!(out.contains("name = \"notes\"") && out.contains("no empty note"), "{name}: {out}");
        assert!((0..shards).all(|i| out.contains(&format!("extra_{i}"))), "{name}: {out}");
        let named = (0..shards).all(|s| {
            (0..each)
                .all(|n| out.contains(&format!("part_{s}/change_{n}")) || (out.contains(&format!("  part_{s}/: ")) && out.contains(&format!("change_{n}"))))
        });
        assert!(named && (out.contains("notes/list") || out.contains("  notes/: list")), "{name}: {out}");
        // One action and one page are shown in full, to write another one like.
        for file in ["change_0/spec.toml ===", "change_0/body.rs ===", "scripts/notes/list/spec.toml ===", "scripts/notes/list/view.html ==="] {
            assert!(out.contains(file), "{name}, {file}: {out}");
        }
        assert!(out.contains("name = \"changes it\"\nseed = \"\"\"\nINSERT INTO notes"), "{name}: {out}");
        // Every file, when that is what is asked for.
        let (ok, full) = kumi(&dir, &["show", "all", "--full"]);
        assert!(ok && full.matches("body.rs ===").count() == shards * each + 1 && full.matches("name = \"no such note\"").count() == shards * each, "{name}");
        assert!(
            full.contains("# About this app.")
                && full.contains("(2, 1, 'two = three');")
                && full.contains("-- shown to everyone")
                && full.contains("=== layouts/main.html ==="),
            "{name}"
        );
        match name {
            // Nothing is left out of an app that fits, and nothing is said about it.
            "small" => assert_eq!(out, full),
            _ => {
                assert!(out.contains("`kumi show all --full` prints everything"), "{out}");
                // With every script there, what is not is said, so that nobody prints everything to find out.
                let said = out.trim_end().lines().last().unwrap_or("");
                assert_eq!(said.contains("every script is above; left out: "), !out.contains("=== scripts ("), "{said}");
            }
        }
        if name == "large" {
            assert!(
                out.contains("=== scripts (361; ") && out.contains("# 2 more examples: another user's note (not_found); no such note (not_found)"),
                "{out}"
            );
            // A shard's name lists its scripts with their contracts.
            let (ok, shard) = kumi(&dir, &["show", "part_7"]);
            assert!(ok && shard.lines().count() == 12, "{shard}");
            assert!(
                shard.contains(
                    "part_7/change_3 | POST /part/7/change/3/:id | actor=user | in: id:int, body:text | out: id | err: not_found | queries: change\n"
                ),
                "{shard}"
            );
            let (ok, none) = kumi(&dir, &["show", "part_99"]);
            assert!(!ok && none.contains("no script `part_99`"), "{none}");
        }
    }
}

/// A script, a seed or a layout that is only named is opened next, and that costs a turn: an app
/// that fits is shown whole, and a larger one shows its small files while there is room.
#[test]
fn an_app_that_fits_is_shown_whole_and_small_files_where_there_is_room() {
    let layout = "<!doctype html>\n<html><head><title>{{ title }}</title></head>";
    for (name, each, whole) in [("whole", 6, true), ("cut", 14, false)] {
        let dir = app(name, 1, each);
        std::fs::write(dir.join("seed.sql"), "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'from the seed');\n").unwrap();
        let toml = dir.join("kumi.toml");
        let text = std::fs::read_to_string(&toml).unwrap();
        std::fs::write(&toml, text.replace("name = \"notes\"\n", "name = \"notes\"\nseed = \"seed.sql\"\n")).unwrap();
        let (ok, out) = kumi(&dir, &["show", "all"]);
        assert!(ok && out.len() <= FITS, "{name}: {} bytes\n{out}", out.len());
        assert_eq!(out.matches("body.rs ===").count() == each + 1, whole, "{name}: {out}");
        assert!(out.contains("from the seed") && out.contains(layout), "{name}: {out}");
        // A longer seed is named, with its size.
        std::fs::write(dir.join("seed.sql"), format!("-- {}\nINSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'from the seed');\n", "x".repeat(3_000)))
            .unwrap();
        let (ok, out) = kumi(&dir, &["show", "all"]);
        assert!(ok && !out.contains("from the seed") && out.contains("seed.sql (3"), "{name}: {out}");
    }
}

/// What `kumi docs answers` says, asked of a running server.
#[test]
fn a_script_answers_what_the_topic_says() {
    let dir = app("answers", 1, 1);
    let spec = dir.join("scripts/part_0/change_0/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(
        &spec,
        text.replace("redirect = \"/notes\"\n", "redirect = \"/notes\"\nstatus = 201\n")
            .replace("[output]\nid = \"int\"\n", "[output]\nid = \"int\"\nnote = \"text?\"\nagain = \"bool\"\n"),
    )
    .unwrap();
    let body = dir.join("scripts/part_0/change_0/body.rs");
    let text = std::fs::read_to_string(&body).unwrap();
    std::fs::write(&body, text.replace("Output { id: input.id }", "Output { id: input.id, note: None, again: false }")).unwrap();
    std::fs::write(dir.join("seed.sql"), "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'one');\n").unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\nseed = \"seed.sql\"\n").unwrap();
    let server = serve(&dir, "show-answers", &[("KUMI_DEV", "1")]);
    let (me, json, form) = (("x-kumi-actor", "1:user"), ("content-type", "application/json"), ("content-type", "application/x-www-form-urlencoded"));
    let browser = ("accept", "text/html,application/xhtml+xml");
    let post = |path: &str, headers: &[(&str, &str)], body: &str| server.request("POST", path, headers, body);

    // JSON for everyone but a browser: with a JSON body, with another `Accept`, with none.
    for headers in [&[me, json][..], &[me, json, browser], &[me, form, ("accept", "*/*")], &[me, form]] {
        let sent = if headers.contains(&json) { "{\"body\":\"x\"}" } else { "body=x" };
        let a = post("/part/0/change/0/1", headers, sent);
        assert_eq!((a.status, a.body.as_str()), (201, "{\"id\":1,\"note\":null,\"again\":false}"), "{headers:?}");
        let a = post("/part/0/change/0/9", headers, sent);
        assert_eq!((a.status, a.body.as_str()), (404, "{\"error\":\"not_found\",\"message\":\"Not found\"}"), "{headers:?}");
    }
    let a = post("/part/0/change/0/1", &[me, form, browser], "body=x");
    assert_eq!((a.status, a.header("location")), (303, Some("/notes")));
    let a = post("/part/0/change/0/9", &[me, form, browser], "body=x");
    assert!(a.status == 404 && a.body.contains("<html"), "{} {}", a.status, a.body);
    // Who calls is asked first, then what is sent, then the body.
    assert_eq!(post("/part/0/change/0/9", &[json], "{\"body\":\"\"}").status, 401);
    let a = post("/part/0/change/0/9", &[me, json], "{\"body\":\"\"}");
    let one = "\"detail\":\"body: must not be empty\"}";
    assert!(a.status == 422 && a.body.starts_with("{\"error\":\"invalid\",\"message\":\"") && a.body.ends_with(one), "{}", a.body);
    let a = post("/part/0/change/0/0", &[me, json], "{\"body\":\"\"}");
    let two = "\"detail\":\"id: must be at least 1\\nbody: must not be empty\",\"fields\":{\"id\":\"must be at least 1\",\"body\":\"must not be empty\"}}";
    assert!(a.status == 422 && a.body.ends_with(two), "{}", a.body);
    // A page.
    let page = |accept: &str| server.request("GET", "/notes", &[me, ("accept", accept)], "");
    assert_eq!(page("application/json").body, "{\"notes\":[{\"id\":1,\"body\":\"x\"}]}");
    assert!(page("text/html").body.contains("<li>x</li>"));
}
