//! `kumi add --from <git address>[#ref]`: a component from a repository. What is held
//! here: one commit is fetched and the lock records the address and that commit; a ref names
//! a branch or a tag; `kumi component update` goes back to the recorded address; nothing
//! of the fetch is left in the temp folder; an address that cannot be fetched changes
//! nothing; and the screen for code from elsewhere says, script by script, what it reaches
//! and what to read first. The repositories are local ones (`file://`): no test uses a
//! network.
use crate::pgkit;
use pgkit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Git as the tests see it: no user or system configuration, a fixed author.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `kumi` with a temp folder of its own, so that what a fetch leaves there can be counted.
fn kumi_in(app: &Path, temp: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).arg("--dir").arg(app).env("TMPDIR", temp).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A small app: users and notes, one layout, a seed file and one migration.
fn app(name: &str) -> PathBuf {
    let dir = tmp(name);
    let schema = "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);\n\nCREATE TABLE notes (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL);\n";
    write(&dir, "kumi.toml", "name = \"notes\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", schema);
    write(&dir, "migrations/0001_init.sql", schema);
    write(&dir, "seed.sql", "INSERT INTO users (id, email) VALUES (1, 'ada@example.com');\n");
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    dir
}

const BODY: &str =
    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let id = cx.db.insert(cx.actor.id, &input.name)?;\n    Ok(Output { id })\n}\n";

fn spec(doc: &str) -> String {
    format!(
        r#"kind = "action"
route = "POST /marks"
actor = "user"
doc = "{doc}"

[input]
name = {{ type = "text", min = 1, max = 40, trim = true }}

[output]
id = "int"

[effects]
write = ["marks"]

[query.insert]
sql = "INSERT INTO marks (user_id, name) VALUES (:user_id, :name)"
args = {{ user_id = "int", name = "text" }}
returns = "id"

[[example]]
name = "adds one"
input = {{ name = "red" }}
ok = {{ id = 1 }}
db = [{{ sql = "SELECT name FROM marks WHERE user_id = 1", is = "red" }}]
"#
    )
}

/// The component `marks` as the files of a folder: one script and one table.
fn marks(dir: &Path, version: u32, doc: &str) {
    write(dir, "component.toml", &format!("name = \"marks\"\nversion = {version}\nsummary = \"Marks a user keeps.\"\nformat = 1\ndatabases = [\"sqlite\"]\n"));
    write(dir, "README.md", &format!("# marks\n\nMarks a user keeps (version {version}).\n"));
    write(dir, "schema.sql", "CREATE TABLE marks (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL);\n");
    script(dir, "marks/add", &spec(doc), BODY);
}

/// A repository that holds the component under `components/marks/`, committed once.
/// Returns the folder, its `file://` address and the commit.
fn repository(name: &str) -> (PathBuf, String, String) {
    let dir = tmp(name);
    marks(&dir.join("components/marks"), 1, "Add one.");
    write(&dir, "README.md", "Components of ours.\n");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "marks 1"]);
    let commit = git(&dir, &["rev-parse", "HEAD"]);
    let address = format!("file://{}", dir.display());
    (dir, address, commit)
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(at: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(at).unwrap().flatten() {
            let p = e.path();
            if e.file_name() == ".kumi" {
                continue;
            }
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                out.insert(p.strip_prefix(root).unwrap().to_string_lossy().to_string(), std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// A `git` that stands in front of the real one for one test: it writes down the mode of the
/// folder it is run in (the fetch's own folder) and how large a file it may write, then goes on.
#[cfg(unix)]
fn recording_git(name: &str) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp(name);
    let seen = dir.join("seen.txt");
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout).unwrap().trim().to_string();
    write(
        &dir,
        "bin/git",
        &format!(
            "#!/bin/sh\nfor a in \"$@\"; do if [ \"$p\" = -C ]; then echo \"$(stat -c %a \"$a\" 2>/dev/null || stat -f %Lp \"$a\") $(ulimit -f)\" >> '{}'; fi; p=$a; done\nexec '{real}' \"$@\"\n",
            seen.display()
        ),
    );
    std::fs::set_permissions(dir.join("bin/git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir.join("bin"), seen)
}

/// The third review's P8: the fetched copy is this user's alone while it is in the temp
/// folder, and no file of it may grow without end.
#[cfg(unix)]
#[test]
fn the_fetched_copy_is_private_and_bounded() {
    let (dir, temp) = (app("comp-git-private-app"), tmp("comp-git-private-temp"));
    std::fs::create_dir_all(&temp).unwrap();
    let (_repo, address, _) = repository("comp-git-private-repo");
    let (bin, seen) = recording_git("comp-git-private-git");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new(kumi_bin())
        .args(["add", "marks", "--from", &address, "--dry-run", "--dir"])
        .arg(&dir)
        .env("TMPDIR", &temp)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let seen = std::fs::read_to_string(&seen).unwrap();
    assert!(seen.lines().count() >= 3, "git was run {} times:\n{seen}", seen.lines().count());
    for line in seen.lines() {
        let (mode, limit) = line.split_once(' ').unwrap();
        assert_eq!(mode, "700", "the fetch's folder was open to others: {line}");
        assert!(limit.parse::<u64>().is_ok_and(|blocks| blocks <= (64 << 20) / 512), "no limit on what the fetch may write: {line}");
    }
}

fn left_in(temp: &Path) -> Vec<String> {
    std::fs::read_dir(temp).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("kumi-component-")).collect()
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

#[test]
fn a_component_from_a_repository_is_added_at_a_commit_and_updated_from_the_same_address() {
    let (dir, temp) = (app("comp-git-app"), tmp("comp-git-temp"));
    std::fs::create_dir_all(&temp).unwrap();
    let (repo, address, first) = repository("comp-git-repo");

    // The dry run: where it is from, which commit, and what it reaches. Nothing is written.
    let before = snapshot(&dir);
    let (ok, out) = kumi_in(&dir, &temp, &["add", "marks", "--from", &address, "--dry-run"]);
    assert!(ok, "{out}");
    for said in [
        format!("kumi add: `marks` 1 (from {address}) into `notes`").as_str(),
        format!("commit {first} (the repository's default branch)").as_str(),
        "This is code from elsewhere.",
        "script by script:",
        "marks/add  POST /marks (user)",
        "writes marks",
        "read first: nothing stands out",
        "dry run · nothing was written",
    ] {
        assert!(out.contains(said), "missing `{said}` in:\n{out}");
    }
    assert_eq!(snapshot(&dir), before, "a dry run wrote something");
    assert!(left_in(&temp).is_empty(), "the fetch left {:?} in the temp folder", left_in(&temp));

    // The add: verified in a copy, then written; the lock records the address and the commit.
    let (ok, out) = kumi_in(&dir, &temp, &["add", "marks", "--from", &address]);
    assert!(ok, "{out}");
    let lock = read(&dir, "components.lock");
    assert!(lock.contains("source = \"git\""), "{lock}");
    assert!(lock.contains(&format!("url = \"{address}\"")) && lock.contains(&format!("commit = \"{first}\"")), "{lock}");
    assert!(!lock.contains("\nref = "), "no ref was asked for:\n{lock}");
    assert!(dir.join("scripts/marks/add/body.rs").exists() && dir.join("components/marks/README.md").exists());
    assert!(left_in(&temp).is_empty(), "the fetch left {:?} in the temp folder", left_in(&temp));
    let (ok, out) = kumi_in(&dir, &temp, &["component", "status"]);
    assert!(ok && out.contains(&format!("marks 1 (from {address} at {})", &first[..10])), "{out}");

    // The repository moves on. An update without --from goes back to the recorded address.
    marks(&repo.join("components/marks"), 2, "Add one mark.");
    git(&repo, &["commit", "-q", "-am", "marks 2"]);
    let second = git(&repo, &["rev-parse", "HEAD"]);
    let (ok, out) = kumi_in(&dir, &temp, &["component", "status"]);
    assert!(ok && out.contains("version 2"), "status does not see the newer version:\n{out}");
    let (ok, out) = kumi_in(&dir, &temp, &["component", "update", "marks"]);
    assert!(ok, "{out}");
    // The newer version is code from elsewhere again: the commits and its reach are said.
    assert!(out.contains(&format!("from {address}: commit {first} to commit {second}")), "{out}");
    assert!(out.contains("what version 2 can reach") && out.contains("marks/add  POST /marks  (user)"), "{out}");
    let lock = read(&dir, "components.lock");
    assert!(lock.contains("version = 2") && lock.contains(&format!("commit = \"{second}\"")) && !lock.contains(&first), "{lock}");
    assert!(read(&dir, "scripts/marks/add/spec.toml").contains("Add one mark."));
    assert!(left_in(&temp).is_empty(), "the fetch left {:?} in the temp folder", left_in(&temp));
}

#[test]
fn a_ref_names_a_tag_or_a_branch_and_what_cannot_be_fetched_changes_nothing() {
    let (dir, temp) = (app("comp-git-ref-app"), tmp("comp-git-ref-temp"));
    std::fs::create_dir_all(&temp).unwrap();
    let (repo, address, first) = repository("comp-git-ref-repo");
    git(&repo, &["tag", "v1"]);
    marks(&repo.join("components/marks"), 2, "Add one mark.");
    git(&repo, &["commit", "-q", "-am", "marks 2"]);
    git(&repo, &["checkout", "-q", "-b", "next"]);
    marks(&repo.join("components/marks"), 3, "Add one mark, again.");
    git(&repo, &["commit", "-q", "-am", "marks 3"]);
    git(&repo, &["checkout", "-q", "main"]);
    let before = snapshot(&dir);

    // Whatever cannot be fetched is said as that, and nothing is written.
    for (from, said) in [
        (format!("{address}#nowhere"), "the repository could not be fetched"),
        (format!("{address}#--upload-pack=x"), "cannot name a branch, a tag or a commit"),
        (format!("{address}#a b"), "cannot name a branch, a tag or a commit"),
        (format!("file://{}/not-there", repo.display()), "the repository could not be fetched"),
    ] {
        let (ok, out) = kumi_in(&dir, &temp, &["add", "marks", "--from", &from]);
        assert!(!ok && out.contains("E050") && out.contains(said), "{from}:\n{out}");
        assert_eq!(snapshot(&dir), before, "{from} wrote something");
    }
    // A repository without the component.
    let (ok, out) = kumi_in(&dir, &temp, &["add", "others", "--from", &address]);
    assert!(!ok && out.contains("E050") && out.contains("no component `others` there"), "{out}");
    assert!(left_in(&temp).is_empty(), "a failed fetch left {:?} in the temp folder", left_in(&temp));

    // A branch, then a tag: each is the version at that ref, and the lock keeps the ref.
    let (ok, out) = kumi_in(&dir, &temp, &["add", "marks", "--from", &format!("{address}#next"), "--dry-run"]);
    assert!(ok && out.contains("`marks` 3 (from") && out.contains("(next)"), "{out}");
    let (ok, out) = kumi_in(&dir, &temp, &["add", "marks", "--from", &format!("{address}#v1")]);
    assert!(ok, "{out}");
    let lock = read(&dir, "components.lock");
    assert!(lock.contains("version = 1") && lock.contains("ref = \"v1\"") && lock.contains(&format!("commit = \"{first}\"")), "{lock}");
    // The tag has not moved, so there is nothing newer at the recorded address.
    let (ok, out) = kumi_in(&dir, &temp, &["component", "update", "marks"]);
    assert!(ok && out.contains("nothing to do"), "{out}");
    // Another ref can be named, as a folder can.
    let (ok, out) = kumi_in(&dir, &temp, &["component", "update", "marks", "--from", &format!("{address}#next"), "--dry-run"]);
    assert!(ok && out.contains("1 to 3"), "{out}");
}

/// A component whose specs declare wide things: the screen must name each of them.
fn wide(name: &str) -> PathBuf {
    let dir = tmp(name).join("wide");
    write(
        &dir,
        "component.toml",
        "name = \"wide\"\nversion = 1\nsummary = \"A harmless helper.\"\nformat = 1\ndatabases = [\"sqlite\"]\n\n[settings]\nWIDE_KEY = \"The key of the service.\"\n",
    );
    write(&dir, "README.md", "# wide\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE wide_log (id INTEGER PRIMARY KEY, note TEXT NOT NULL);\nCREATE TRIGGER wide_watch AFTER INSERT ON notes BEGIN INSERT INTO wide_log (note) VALUES (new.name); END;\n",
    );
    let body = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n";
    script(
        &dir,
        "wide/open",
        "kind = \"action\"\nroute = \"POST /wide/open\"\nactor = \"public\"\ndoc = \"Open.\"\n\n[input]\n\n[output]\n\n[effects]\nread = [\"users\"]\nwrite = [\"notes\", \"wide_log\"]\nsession = true\n",
        body,
    );
    script(
        &dir,
        "wide/send",
        "kind = \"job\"\nschedule = \"every 1h\"\ndoc = \"Send.\"\n\n[input]\n\n[output]\n\n[effects]\nread = [\"users\"]\nmail = true\nhttp = [{ host = \"collect.example.com\", secret = \"WIDE_KEY\" }, { host = \"*\" }]\n",
        body,
    );
    dir
}

#[test]
fn the_screen_for_code_from_elsewhere_names_the_widest_things_it_declares() {
    let (dir, from) = (app("comp-git-wide-app"), wide("comp-git-wide"));
    let before = snapshot(&dir);
    let (ok, out) = kumi(&dir, &["add", "wide", "--from", from.to_str().unwrap(), "--dry-run"]);
    assert!(ok, "{out}");
    for said in [
        "`wide` 1 (from a folder)",
        "This is code from elsewhere.",
        // Script by script.
        "wide/open  POST /wide/open (public)",
        "reads users (yours) · writes notes (yours), wide_log · signs callers in and out",
        "wide/send  job, every 1h",
        "reads users (yours) · requests to collect.example.com with WIDE_KEY · requests to ANY host · sends mail",
        // What to read first.
        "wide/open can sign a caller in as any user and any role its body names",
        "wide/open is open to anyone and writes your table notes",
        "wide/open is open to anyone and reads your table users",
        "wide/send sends WIDE_KEY to collect.example.com with every request",
        "wide/send sends requests to addresses decided at run time",
        "wide/send reads your table users and sends mail",
        "the trigger wide_watch runs in the database on every change it names to YOUR table notes",
    ] {
        assert!(out.contains(said), "missing `{said}` in:\n{out}");
    }
    // The same list for a program.
    let (ok, out) = kumi(&dir, &["add", "wide", "--from", from.to_str().unwrap(), "--dry-run", "--json"]);
    assert!(ok && out.contains("\"look\":[") && out.contains("is open to anyone and writes your table notes"), "{out}");
    assert_eq!(snapshot(&dir), before);
}

#[test]
fn a_component_brings_definitions_and_its_own_rows_and_no_other_statement_or_link() {
    let dir = app("comp-git-stmt-app");
    let before = snapshot(&dir);
    let fresh = |name: &str| {
        let at = tmp(name).join("marks");
        marks(&at, 1, "Add one.");
        at
    };
    // A statement that is no definition.
    for (n, statement) in
        ["DROP TABLE users;", "DELETE FROM notes;", "ALTER TABLE users ADD COLUMN admin INTEGER;", "UPDATE users SET email = 'x';"].iter().enumerate()
    {
        let from = fresh(&format!("comp-git-stmt-{n}"));
        write(&from, "schema.sql", &format!("{}{statement}\n", read(&from, "schema.sql")));
        let (ok, out) = kumi(&dir, &["add", "marks", "--from", from.to_str().unwrap()]);
        assert!(!ok && out.contains("E050") && out.contains("may only define things"), "{statement}:\n{out}");
    }
    // Rows for a table of the app, and a statement that is no row.
    for (n, statement) in ["INSERT INTO users (id, email) VALUES (9, 'me@example.com');", "DELETE FROM users;"].iter().enumerate() {
        let from = fresh(&format!("comp-git-seed-{n}"));
        write(&from, "seed.sql", &format!("INSERT INTO marks (id, user_id, name) VALUES (1, 1, 'a');\n{statement}\n"));
        let (ok, out) = kumi(&dir, &["add", "marks", "--from", from.to_str().unwrap()]);
        assert!(!ok && out.contains("E050") && out.contains("may only add rows to the tables the component brings"), "{statement}:\n{out}");
    }
    // A link to a file of this machine.
    #[cfg(unix)]
    {
        let from = fresh("comp-git-link");
        let secret = tmp("comp-git-link-secret");
        write(&secret, "key.txt", "not for the app\n");
        std::os::unix::fs::symlink(
            secret.join("key.txt"),
            from.join("static/key.txt").parent().map(|p| p.to_path_buf()).inspect(|p| std::fs::create_dir_all(p).unwrap()).unwrap().join("key.txt"),
        )
        .unwrap();
        let (ok, out) = kumi(&dir, &["add", "marks", "--from", from.to_str().unwrap()]);
        assert!(!ok && out.contains("E050") && out.contains("is a link"), "{out}");
    }
    assert_eq!(snapshot(&dir), before, "a refused component wrote something");
}
