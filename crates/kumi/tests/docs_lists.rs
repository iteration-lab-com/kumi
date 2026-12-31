//! The docs against the code, both ways, as lists built from the sources: diagnostic codes,
//! environment variables, commands and flags, the keys of `spec.toml` and `kumi.toml`, the
//! guide's topics, and the links between the documents. A new code, flag, variable or key
//! with no line in the docs fails here, and so does a line in the docs about something the
//! code no longer has.
mod tmpkit;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Every file under `dir` (relative to the repository) whose name ends in one of `ends`.
fn files(dir: &str, ends: &[&str]) -> Vec<String> {
    fn walk(at: &Path, ends: &[&str], out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(at) else { return };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    walk(&p, ends, out);
                }
            } else if ends.iter().any(|x| name.ends_with(x)) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&repo().join(dir), ends, &mut out);
    out.sort();
    out.into_iter().map(|p| p.strip_prefix(repo()).unwrap().to_string_lossy().replace('\\', "/")).collect()
}

/// The sources of the CLI and of the runtime: what ships.
fn sources() -> Vec<String> {
    let mut all = files("crates/kumi/src", &[".rs"]);
    all.extend(files("crates/kumi-rt/src", &[".rs"]));
    all
}

/// The documents a reader is sent to. The changelog is apart: it also speaks of what is gone.
fn documents() -> Vec<String> {
    let mut all: Vec<String> = ["README.md", "AGENTS.md", "SECURITY.md", "CONTRIBUTING.md"].iter().map(|s| s.to_string()).collect();
    all.extend(files("docs", &[".md"]));
    all
}

/// Words made of `first` and then letters, digits and underscores, that start with `prefix`
/// and stand on their own.
fn words(text: &str, prefix: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = text.as_bytes();
    let part = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while let Some(at) = text[i..].find(prefix).map(|x| x + i) {
        let mut end = at + prefix.len();
        while end < b.len() && part(b[end]) {
            end += 1;
        }
        if at == 0 || !part(b[at - 1]) {
            out.insert(text[at..end].to_string());
        }
        i = end.max(at + 1);
    }
    out
}

/// Diagnostic codes as text holds them: `E` and three digits, on their own.
fn codes(text: &str) -> BTreeSet<String> {
    words(text, "E").into_iter().filter(|w| w.len() == 4 && w[1..].chars().all(|c| c.is_ascii_digit())).collect()
}

/// Codes a source file can print: the same, inside a string of their own.
fn printed_codes(text: &str) -> BTreeSet<String> {
    codes(text).into_iter().filter(|c| text.contains(&format!("\"{c}\""))).collect()
}

/// The ranges a document states (`E101–E111`, also written `` `E101`–`E111` ``): (from, to).
fn ranges(text: &str) -> Vec<(u32, u32)> {
    let plain = text.replace('`', "");
    let mut out = Vec::new();
    for (at, _) in plain.match_indices('–') {
        let before = &plain[..at];
        let after = &plain[at + '–'.len_utf8()..];
        // Four bytes on each side, when they are four characters: a dash between other dashes
        // (an empty cell of a table) is no range.
        if let (Some(a), Some(b)) = (before.len().checked_sub(4).and_then(|from| before.get(from..)), after.get(..4)) {
            let n = |c: &str| c.strip_prefix('E').filter(|d| d.len() == 3).and_then(|d| d.parse::<u32>().ok());
            if let (Some(a), Some(b)) = (n(a), n(b)) {
                out.push((a, b));
            }
        }
    }
    out
}

fn kumi(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().expect("run kumi");
    assert!(out.status.success(), "kumi {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn every_diagnostic_code_has_a_line_in_both_guides_and_the_guides_name_no_other() {
    let mut printed: BTreeMap<String, String> = BTreeMap::new();
    for f in sources() {
        for c in printed_codes(&read(&f)) {
            printed.entry(c).or_insert(f.clone());
        }
    }
    assert!(printed.len() >= 60, "only {} codes were found in the sources: the search is broken", printed.len());
    // No document speaks of a code the checker does not have (the end of a stated range aside).
    for doc in documents().into_iter().chain(["CHANGELOG.md".to_string(), "llms.txt".to_string()]) {
        let text = read(&doc);
        let ends: BTreeSet<u32> = ranges(&text).into_iter().flat_map(|(a, b)| [a, b]).collect();
        let gone: Vec<String> = codes(&text).into_iter().filter(|c| !printed.contains_key(c) && !ends.contains(&c[1..].parse::<u32>().unwrap())).collect();
        assert!(gone.is_empty(), "{doc} names codes the checker does not have: {gone:?}");
    }
    for guide in ["AGENTS.md", "docs/agents-short.md"] {
        let text = read(guide);
        let (named, stated) = (codes(&text), ranges(&text));
        let number = |c: &str| c[1..].parse::<u32>().unwrap();
        let covered = |c: &str| named.contains(c) || stated.iter().any(|(a, b)| (*a..=*b).contains(&number(c)));
        let missing: Vec<String> = printed.iter().filter(|(c, _)| !covered(c)).map(|(c, f)| format!("{c} ({f})")).collect();
        assert!(missing.is_empty(), "{guide} (\"Reading diagnostics\") has no line for: {}", missing.join(", "));
        // A code the guide names exists, unless it is the end of a range (a block's last number).
        let ends: BTreeSet<u32> = stated.iter().flat_map(|(a, b)| [*a, *b]).collect();
        let gone: Vec<&String> = named.iter().filter(|c| !printed.contains_key(*c) && !ends.contains(&number(c))).collect();
        assert!(gone.is_empty(), "{guide} names codes the checker no longer has: {gone:?}");
        // The two kinds of output that carry no code keep their lines.
        let lower = text.to_lowercase();
        assert!(lower.contains("rustc output") && lower.contains("test output"), "{guide} no longer says what rustc output and test output are");
    }
}

#[test]
fn every_environment_variable_is_documented_and_every_documented_one_is_read() {
    // In the sources: every KUMI_ variable, and every other variable read by name.
    let mut read_by: BTreeMap<String, String> = BTreeMap::new();
    for f in sources() {
        let text = read(&f);
        for v in words(&text, "KUMI_") {
            read_by.entry(v).or_insert(f.clone());
        }
        for (at, _) in text.match_indices("env::var") {
            if let Some(name) = text[at..].split_once("(\"").map(|(_, rest)| rest.split('"').next().unwrap_or("")) {
                let plain = !name.is_empty() && name.len() < 40 && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                // What every program reads from its environment needs no line of ours.
                if plain && !["PATH", "HOME"].contains(&name) && text[at..].find("(\"").is_some_and(|d| d < 12) {
                    read_by.entry(name.to_string()).or_insert(f.clone());
                }
            }
        }
    }
    assert!(read_by.len() >= 40, "only {} variables were found in the sources: the search is broken", read_by.len());
    let deploy = read("docs/deploy.md");
    let anywhere: String = documents().iter().map(|d| read(d)).collect();
    let mut missing = Vec::new();
    for (v, f) in &read_by {
        // What a built server reads is in the deploy guide's table, unless only the runtime's
        // test support reads it. What only the `kumi` command reads is in a guide somewhere.
        let server = f.starts_with("crates/kumi-rt/") && !sources().iter().filter(|s| read(s).contains(v.as_str())).all(|s| s.ends_with("/test.rs"));
        let home = if server && v != "KUMI_TEST_PG" { &deploy } else { &anywhere };
        if words(home, v).is_empty() {
            missing.push(format!("{v} (read in {f}; expected in {})", if server && v != "KUMI_TEST_PG" { "docs/deploy.md" } else { "a guide" }));
        }
    }
    assert!(missing.is_empty(), "variables the code reads that the docs do not explain: {}", missing.join(", "));
    // One place names them all: the deploy guide, in its table (what a built app reads) or
    // in the line above it that says where the command's own settings are explained.
    let unnamed: Vec<&String> = read_by.keys().filter(|v| v.starts_with("KUMI_") && words(&deploy, v).is_empty()).collect();
    assert!(unnamed.is_empty(), "settings docs/deploy.md does not name (a line in its table, or in the sentence about the command's own): {unnamed:?}");
    // The other way: a variable the docs name is read by something in the repository.
    let mut everything = String::new();
    for f in
        files("crates", &[".rs", ".kt", ".swift", ".ts"]).into_iter().chain(files("bench", &[".rs", ".py", ".sh", ".toml"])).chain(files("scripts", &[".sh"]))
    {
        everything.push_str(&read(&f));
    }
    everything.push_str(&read("install.sh"));
    let unread: Vec<String> = documents()
        .into_iter()
        .flat_map(|d| words(&read(&d), "KUMI_").into_iter().map(move |v| (v, d.clone())))
        .filter(|(v, _)| words(&everything, v).is_empty())
        .map(|(v, d)| format!("{v} ({d})"))
        .collect();
    assert!(unread.is_empty(), "variables the docs name that nothing reads: {}", unread.join(", "));
}

#[test]
fn every_command_and_flag_is_in_the_help_and_in_a_guide_and_the_guides_name_no_other() {
    let main = read("crates/kumi/src/main.rs");
    // The commands `main` dispatches on.
    let dispatch = &main[main.find("let code = match a.cmd.as_str()").expect("the dispatch in main.rs")..];
    let mut commands = BTreeSet::new();
    for line in dispatch.lines().take_while(|l| !l.starts_with("    };")) {
        if let Some(arm) = line.strip_prefix("        \"").and_then(|l| l.split_once(" =>").map(|(names, _)| names)) {
            for name in format!("\"{arm}").split(" | ") {
                let name = name.trim_matches('"');
                if !name.is_empty() && name != "help" && name.chars().all(|c| c.is_ascii_lowercase()) {
                    commands.insert(name.to_string());
                }
            }
        }
    }
    assert!(commands.len() >= 20 && commands.contains("check") && commands.contains("land"), "the commands found in main.rs: {commands:?}");
    // The flags `parse_args` reads.
    let parse = &main[main.find("fn parse_args").expect("parse_args in main.rs")..];
    let parse = &parse[..parse.find("\nfn ").unwrap_or(parse.len())];
    let flags: BTreeSet<String> = parse
        .split('"')
        .filter(|w| w.starts_with("--") && w.len() > 2 && w[2..].chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .map(str::to_string)
        .collect();
    assert!(flags.len() >= 10 && flags.contains("--json"), "the flags found in parse_args: {flags:?}");

    // `kumi --help` lists exactly those commands, and every flag but the two that print and leave.
    let help = kumi(&["--help"]);
    let listed: BTreeSet<String> = help
        .lines()
        .filter_map(|l| l.strip_prefix("  ").filter(|l| !l.starts_with(' ')))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|w| w.chars().all(|c| c.is_ascii_lowercase()))
        .map(str::to_string)
        .collect();
    assert_eq!(listed, commands, "`kumi --help` and the commands main.rs runs differ");
    let help_flags: BTreeSet<String> =
        help.split(|c: char| c.is_whitespace() || ",:;()[]`".contains(c)).filter(|w| w.starts_with("--") && w.len() > 2).map(str::to_string).collect();
    let unlisted: Vec<&String> = flags.iter().filter(|f| !help_flags.contains(*f) && !["--help", "--version"].contains(&f.as_str())).collect();
    assert!(unlisted.is_empty(), "flags `kumi` reads that `kumi --help` does not list: {unlisted:?}");
    let unread: Vec<&String> = help_flags.iter().filter(|f| !flags.contains(*f)).collect();
    assert!(unread.is_empty(), "flags `kumi --help` lists that parse_args does not read: {unread:?}");

    // The guides: every command and flag somewhere, the commands in the scripts guide or the README.
    let docs: Vec<(String, String)> = documents().into_iter().map(|d| (read(&d), d)).collect();
    let anywhere: String = docs.iter().map(|(t, _)| t.as_str()).collect();
    let front = format!("{}{}", read("AGENTS.md"), read("README.md"));
    let nowhere: Vec<&String> = commands.iter().filter(|c| !front.contains(&format!("kumi {c}"))).collect();
    assert!(nowhere.is_empty(), "commands that neither AGENTS.md nor README.md shows as `kumi <command>`: {nowhere:?}");
    let nowhere: Vec<&String> = flags.iter().filter(|f| !anywhere.contains(f.as_str())).collect();
    assert!(nowhere.is_empty(), "flags no guide mentions: {nowhere:?}");
    // And no guide shows a command `kumi` does not have.
    let mut unknown = Vec::new();
    for (text, doc) in &docs {
        let prefix = "`kumi ";
        for (at, _) in text.match_indices(prefix) {
            let word: String = text[at + prefix.len()..].chars().take_while(|c| c.is_ascii_lowercase()).collect();
            let ended = text[at + prefix.len() + word.len()..].starts_with(['`', ' ', '\n']);
            if !word.is_empty() && ended && !commands.contains(&word) && word != "help" {
                unknown.push(format!("`kumi {word}` ({doc})"));
            }
        }
    }
    assert!(unknown.is_empty(), "the guides show commands `kumi` does not have: {unknown:?}");
}

#[test]
fn every_key_the_spec_reader_accepts_is_in_the_guide() {
    // The key lists of `spec.rs` are the arrays handed to its `known(..)`; `spec/caps.rs`
    // holds the keys of an `http` entry and of an example's answer.
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    let spec = read("crates/kumi/src/spec.rs");
    let mut rest = spec.as_str();
    while let Some(at) = rest.find("known(") {
        rest = &rest[at + 6..];
        let Some(open) = rest.find("&[").filter(|o| *o < 80) else { continue };
        let list = &rest[open + 2..];
        let list = &list[..list.find(']').unwrap_or(0)];
        for key in list.split('"').skip(1).step_by(2) {
            keys.insert(key.to_string(), "crates/kumi/src/spec.rs".into());
        }
    }
    let caps = read("crates/kumi/src/spec/caps.rs");
    for list in caps
        .match_indices("![")
        .filter_map(|(at, _)| caps[at + 2..].split_once(']').map(|(l, _)| l))
        .filter(|l| l.contains("\"host\"") || l.contains("\"status\""))
    {
        for key in list.split('"').skip(1).step_by(2) {
            keys.insert(key.to_string(), "crates/kumi/src/spec/caps.rs".into());
        }
    }
    assert!(keys.len() >= 55 && keys.contains_key("allow_scan") && keys.contains_key("http_contains"), "the keys found: {:?}", keys.keys());
    let guide = read("AGENTS.md");
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let present = |key: &str| guide.match_indices(key).any(|(at, _)| !guide[..at].ends_with(part) && !guide[at + key.len()..].starts_with(part));
    let missing: Vec<String> = keys.iter().filter(|(k, _)| !present(k)).map(|(k, f)| format!("{k} ({f})")).collect();
    assert!(missing.is_empty(), "keys of spec.toml or kumi.toml that AGENTS.md never mentions: {}", missing.join(", "));
    // The http entry's own keys are there too, whichever way `caps.rs` holds them.
    for key in ["host", "secret", "header", "headers", "answer"] {
        assert!(present(key), "AGENTS.md does not mention the http entry key `{key}`");
    }
}

#[test]
fn every_topic_of_the_guide_can_be_asked_for_and_the_index_lists_every_document() {
    let contents = kumi(&["docs", "contents"]);
    let topics: Vec<&str> = contents.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    assert!(topics.len() >= 15 && topics.contains(&"Reading diagnostics"), "{contents}");
    for topic in &topics {
        let section = kumi(&["docs", "guide", topic]);
        let first = section.lines().next().unwrap_or("").trim_start_matches('#').trim().to_string();
        assert_eq!(&first, topic, "`kumi docs guide \"{topic}\"` printed another section");
    }
    // Where the README says how large the two guides are, it is right to the kilobyte.
    let readme = read("README.md");
    let (short, whole) = (read("docs/agents-short.md").len(), read("AGENTS.md").len());
    let said = format!("the short guide is {} KB where the complete one is {} KB", (short + 512) / 1024, (whole + 512) / 1024);
    assert!(readme.contains(&said), "README.md should say: {said}");
    // llms.txt is the index: every document is in it.
    let index = read("llms.txt");
    let unlisted: Vec<String> = documents().into_iter().chain(["CHANGELOG.md".to_string()]).filter(|d| !index.contains(&format!("({d})"))).collect();
    assert!(unlisted.is_empty(), "llms.txt does not list: {unlisted:?}");
}

/// A heading as an address: lower case, letters, digits, hyphens and underscores kept, spaces
/// to hyphens, everything else dropped.
fn slug(heading: &str) -> String {
    heading.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ')).map(|c| if c == ' ' { '-' } else { c }).collect()
}

/// A document without its code blocks.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
        } else if !code {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn every_link_between_the_documents_leads_somewhere() {
    let all: Vec<String> = documents().into_iter().chain(["CHANGELOG.md".to_string(), "llms.txt".to_string()]).collect();
    let headings =
        |doc: &str| -> BTreeSet<String> { prose(&read(doc)).lines().filter(|l| l.starts_with('#')).map(|l| slug(l.trim_start_matches('#'))).collect() };
    let mut broken = Vec::new();
    for doc in &all {
        let text = prose(&read(doc));
        for (at, _) in text.match_indices("](") {
            let link = text[at + 2..].split([')', ' ']).next().unwrap_or("");
            if link.is_empty() || link.starts_with("http://") || link.starts_with("https://") || link.starts_with("mailto:") {
                continue;
            }
            let (path, anchor) = link.split_once('#').unwrap_or((link, ""));
            let target = if path.is_empty() { PathBuf::from(doc) } else { Path::new(doc).parent().unwrap_or(Path::new("")).join(path) };
            let Ok(found) = repo().join(&target).canonicalize() else {
                broken.push(format!("{doc}: ({link}) names a file that is not there"));
                continue;
            };
            if !anchor.is_empty() && found.extension().is_some_and(|e| e == "md") {
                let rel = found.strip_prefix(repo()).unwrap().to_string_lossy().replace('\\', "/");
                if !headings(&rel).contains(anchor) {
                    broken.push(format!("{doc}: ({link}) names a heading {rel} does not have"));
                }
            }
        }
    }
    assert!(broken.is_empty(), "links that lead nowhere:\n{}", broken.join("\n"));
    // The tutorial's numbered sections count up from 1.
    let numbers: Vec<u32> =
        read("docs/guide.md").lines().filter_map(|l| l.strip_prefix("## ")).filter_map(|h| h.split('.').next().and_then(|n| n.parse().ok())).collect();
    assert_eq!(numbers, (1..=numbers.len() as u32).collect::<Vec<_>>(), "docs/guide.md: its sections are not numbered in order");
}

#[test]
fn every_file_of_the_repository_a_document_names_is_there() {
    // A path in backticks that starts with one of the repository's folders (a path inside an
    // app, such as `scripts/invoices`, is another matter) and holds no placeholder.
    let mut missing = Vec::new();
    for doc in documents().into_iter().chain(["llms.txt".to_string()]) {
        let text = read(&doc);
        for piece in text.split('`').skip(1).step_by(2) {
            let rooted = ["crates/", "docs/", "bench/", "examples/", "tools/", "fuzz/"].iter().any(|r| piece.starts_with(r));
            let plain = piece.chars().all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c));
            if rooted && plain && !repo().join(piece.trim_end_matches(['/', '.'])).exists() {
                missing.push(format!("{doc}: `{piece}`"));
            }
        }
    }
    assert!(missing.is_empty(), "documents name files that are not in the repository:\n{}", missing.join("\n"));
}

/// The key lists `spec.rs` hands to `known(..)`, by the name it gives each (`"[effects]"`).
fn accepted_keys() -> Vec<(String, BTreeSet<String>)> {
    let spec = read("crates/kumi/src/spec.rs");
    let mut out = Vec::new();
    let mut rest = spec.as_str();
    while let Some(at) = rest.find("known(") {
        rest = &rest[at + 6..];
        let Some(open) = rest.find("&[").filter(|o| *o < 80) else { continue };
        let Some(close) = rest[open..].find(']').map(|c| c + open) else { continue };
        let keys: BTreeSet<String> = rest[open + 2..close].split('"').skip(1).step_by(2).map(str::to_string).collect();
        let what = rest[close + 1..].trim_start_matches([',', ' ', '\n']).split(',').next().unwrap_or("").trim().to_string();
        out.push((what, keys));
    }
    out
}

#[test]
fn every_key_in_a_toml_example_of_the_documents_is_one_the_spec_reader_accepts() {
    let lists = accepted_keys();
    let named = |what: &str| lists.iter().find(|(w, _)| w == what).map(|(_, k)| k.clone()).unwrap_or_else(|| panic!("spec.rs has no key list named {what}"));
    let holding =
        |key: &str| lists.iter().find(|(_, k)| k.contains(key)).map(|(_, k)| k.clone()).unwrap_or_else(|| panic!("spec.rs has no key list with `{key}`"));
    let top: BTreeSet<String> = named("\"spec.toml\"").union(&named("\"kumi.toml\"")).cloned().collect();
    let (effects, example, invariant) = (named("\"[effects]\""), named("\"[[example]]\""), named("\"[[invariant]]\""));
    let (query, field) = (holding("allow_scan"), holding("one_of"));
    let (mut looked_at, mut unknown) = (0, Vec::new());
    for doc in documents() {
        let text = read(&doc);
        for block in text.split("```toml\n").skip(1).filter_map(|b| b.split("```").next()) {
            // A fragment with a placeholder in it is not TOML, and a release manifest and a
            // component's manifest (`component.toml`) are other files.
            let Ok(table) = block.parse::<toml::Table>() else { continue };
            if table.contains_key("kumi_manifest") || table.contains_key("databases") || table.contains_key("parameters") {
                continue;
            }
            looked_at += 1;
            let mut check = |where_: &str, keys: &mut dyn Iterator<Item = &String>, accepted: &BTreeSet<String>| {
                for k in keys.filter(|k| !accepted.contains(*k)) {
                    unknown.push(format!("{doc}: `{k}` {where_}"));
                }
            };
            check("at the top of a spec.toml or kumi.toml", &mut table.keys(), &top);
            if let Some(toml::Value::Table(t)) = table.get("effects") {
                check("under [effects]", &mut t.keys(), &effects);
            }
            for (name, accepted, what) in [("example", &example, "in an [[example]]"), ("invariant", &invariant, "in an [[invariant]]")] {
                for item in table.get(name).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_table()) {
                    check(what, &mut item.keys(), accepted);
                }
            }
            for q in table.get("query").and_then(|v| v.as_table()).into_iter().flat_map(|t| t.values()).filter_map(|v| v.as_table()) {
                check("in a [query]", &mut q.keys(), &query);
            }
            for f in table.get("input").and_then(|v| v.as_table()).into_iter().flat_map(|t| t.values()).filter_map(|v| v.as_table()) {
                check("on an input field", &mut f.keys(), &field);
            }
        }
    }
    assert!(looked_at >= 15, "only {looked_at} TOML examples were read: the search is broken");
    assert!(unknown.is_empty(), "the documents show keys the spec reader refuses:\n{}", unknown.join("\n"));
}

/// The most a topic may print, and the most an entry for one diagnostic.
const TOPIC_BYTES: usize = 3200;
const CODE_BYTES: usize = 700;

#[test]
fn every_diagnostic_code_has_an_entry_of_its_own_and_every_entry_a_code() {
    let mut printed = BTreeSet::new();
    for f in sources() {
        printed.extend(printed_codes(&read(&f)));
    }
    let entries: BTreeSet<String> = read("docs/codes.md").lines().filter_map(|l| l.strip_prefix("## ")).map(str::to_string).collect();
    let missing: Vec<&String> = printed.difference(&entries).collect();
    assert!(missing.is_empty(), "codes the checker prints that docs/codes.md has no entry for: {missing:?}");
    let gone: Vec<&String> = entries.difference(&printed).collect();
    assert!(gone.is_empty(), "docs/codes.md has entries for codes the checker does not print: {gone:?}");
    for code in &printed {
        let entry = kumi(&["docs", code]);
        let mut lines = entry.lines();
        assert_eq!(lines.next(), Some(format!("## {code}").as_str()), "kumi docs {code}");
        // What it means, then what to do: an entry is a few lines, not a section.
        assert!(lines.next().is_some_and(|l| l.contains(": ")), "kumi docs {code}: no line that says what it means\n{entry}");
        assert!(entry.contains("\nAfter: "), "kumi docs {code}: no `After:` line that says what to write\n{entry}");
        assert!(entry.len() <= CODE_BYTES && entry.len() >= 100, "kumi docs {code} prints {} bytes", entry.len());
        assert!(!entry.contains("\n## "), "kumi docs {code} runs into the next entry\n{entry}");
    }
}

#[test]
fn every_topic_is_small_and_every_docs_command_named_anywhere_prints_something() {
    // The index names every topic, and each prints under the cap.
    let index = kumi(&["docs"]);
    let topics: Vec<&str> = index
        .lines()
        .filter_map(|l| l.strip_prefix("  "))
        .filter(|l| l.starts_with(|c: char| c.is_ascii_lowercase()))
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert!(topics.len() >= 24 && topics.contains(&"query") && topics.contains(&"schema"), "{index}");
    assert!(index.len() <= 2500, "the index prints {} bytes", index.len());
    for topic in &topics {
        let text = kumi(&["docs", topic]);
        assert!(text.starts_with(&format!("## {topic}: ")), "kumi docs {topic} printed something else");
        assert!(text.len() <= TOPIC_BYTES, "kumi docs {topic} prints {} bytes; a topic is at most {TOPIC_BYTES}", text.len());
        // The rule, an example, and where to go next.
        assert!(text.contains("```") && text.contains("\nRelated: "), "kumi docs {topic}: no example, or no related topics");
    }
    // Every `kumi docs ...` a document shows (a topic, a code, a section of the guide) exists.
    let mut dead = Vec::new();
    for doc in documents().into_iter().chain(["llms.txt".to_string()]) {
        let text = read(&doc);
        let prefix = "`kumi docs ";
        for (at, _) in text.match_indices(prefix) {
            let what = text[at + prefix.len()..].split('`').next().unwrap_or("").trim();
            if what.is_empty() || what.contains(['<', '[', '>', '\n']) || what.contains("E###") {
                continue;
            }
            let words: Vec<&str> = std::iter::once("docs").chain(what.trim_matches('"').split(' ')).collect();
            let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(&words).output().expect("run kumi");
            if !out.status.success() || out.stdout.is_empty() {
                dead.push(format!("{doc}: `kumi docs {what}`"));
            }
        }
    }
    assert!(dead.is_empty(), "documents show `kumi docs` commands that print nothing:\n{}", dead.join("\n"));
}

#[test]
fn a_diagnostic_without_a_fix_line_names_its_entry_and_one_with_a_fix_line_does_not() {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-docs-more-{}", std::process::id())));
    let script = dir.join("scripts/notes/sweep");
    std::fs::create_dir_all(&script).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n").unwrap();
    std::fs::write(
        script.join("body.rs"),
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n",
    )
    .unwrap();
    let check = |spec: &str| {
        std::fs::write(script.join("spec.toml"), spec).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("check").arg("--dir").arg(&dir).output().expect("run kumi");
        assert!(!out.status.success(), "the check passed");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // A schema.sql the database refuses: the diagnostic holds the database's own words and has
    // no fix line of its own.
    let job = "kind = \"job\"\n\n[input]\n\n[output]\n\n[effects]\n\n[[example]]\nname = \"runs\"\ninput = {}\nok = {}\n";
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL;\n").unwrap();
    let said = check(job);
    assert!(said.contains("error[E108] schema.sql: does not load") && said.contains("\n  more: kumi docs E108\n"), "{said}");
    assert!(!said.contains("  fix: "), "{said}");
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n").unwrap();
    // And the entry it names is there.
    assert!(kumi(&["docs", "E108"]).starts_with("## E108\n"));
    // No kind at all: this one has a fix line, and nothing is added to it.
    let said = check("route = \"POST /sweep\"\n");
    assert!(said.contains("error[E003]") && said.contains("\n  fix: add kind = ") && !said.contains("more: kumi docs"), "{said}");
}

/// The README's "What is in the box" names the components kumi carries: every one of
/// them, and how many there are. A component added or removed changes that line.
#[test]
fn the_readme_names_every_component_and_says_how_many() {
    let mut names: Vec<String> = std::fs::read_dir(repo().join("components"))
        .expect("components/")
        .flatten()
        .filter(|e| e.path().join("component.toml").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(names.len() >= 10, "the components were not found: {names:?}");
    let readme = read("README.md");
    let line = readme.lines().find(|l| l.contains("ready-made components")).expect("the README's line about the components");
    assert!(
        line.contains(&format!("{} ready-made components", names.len())),
        "the README says another number than the {} components there are:\n{line}",
        names.len()
    );
    let missing: Vec<&String> = names.iter().filter(|n| !line.contains(&format!("`{n}`"))).collect();
    assert!(missing.is_empty(), "the README's line about the components lacks {missing:?}");
    let named = line.split('`').skip(1).step_by(2).filter(|w| w.chars().all(|c| c.is_ascii_lowercase() || c == '-')).count();
    assert_eq!(named, names.len(), "the README's line names {named} components, and there are {}:\n{line}", names.len());
}

#[test]
fn the_body_topic_names_prelude_utilities_and_how_to_avoid_collisions() {
    let body = kumi(&["docs", "body"]);
    for name in [
        "Ordering",
        "Reverse",
        "sha256_hex",
        "hmac_sha256_hex",
        "sha256_base64url",
        "totp",
        "totp_secret",
        "jwt_claims_unverified",
        "verify_jwt",
        "verify_jwt_with_leeway",
        "verify_rs256_jwt",
        "verify_rs256_jwt_with_leeway",
        "file_url",
        "public_file_url",
        "url_encode",
        "url_decode",
        "base64_encode",
        "base64_decode",
        "json_text",
        "pg_vector",
        "money",
        "date",
        "datetime",
        "tz_offset_mins",
    ] {
        assert!(body.contains(&format!("`{name}`")), "missing {name} in kumi docs body");
    }
    assert!(body.contains("use helpers::") && body.contains(" as "));
}

/// The short guide goes into every request an agent makes: what is added has to earn its place.
#[test]
fn the_short_guide_stays_short_and_the_benchmark_apps_say_what_a_new_app_says() {
    let short = read("docs/agents-short.md").len();
    assert!(short <= 7_680, "docs/agents-short.md is {short} bytes, over 7680: shorten it, or put the new part into docs/topics.md");
    // The apps agents are measured on carry the commands `kumi init` writes, nothing else.
    let template = read("crates/kumi/templates/AGENTS.md");
    let commands = template.split_once("## Commands").and_then(|(_, rest)| rest.split_once("Done means:")).expect("a list of commands").0.trim();
    for app in ["invoice", "helpdesk"] {
        let path = format!("bench/agents/apps/{app}/stacks/kumi/AGENTS.md");
        assert!(read(&path).contains(commands), "{path} does not hold the `Commands` of crates/kumi/templates/AGENTS.md: copy them");
    }
}
