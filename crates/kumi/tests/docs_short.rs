//! The short guide (`kumi docs short`): small enough to sit in an agent's prompt on every
//! request, and every section it sends a reader to exists in the complete guide.
use std::process::Command;

fn run(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().expect("run kumi");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// What the short guide says to ask `kumi docs` for: whole commands (placeholders aside), and
/// the topics of its last section, which names the command once and then lists them.
fn named(short: &str) -> Vec<String> {
    let commands = short.split("`kumi docs ").skip(1).filter_map(|rest| rest.split_once('`').map(|(what, _)| what));
    let (_, list) = short.split_once("## More, by topic").expect("the list of topics");
    let (says, topics) = list.split_once("- Core: ").expect("the first line of the list");
    assert!(says.contains("`kumi docs <topic>"), "the list no longer says what to do with a topic: {says}");
    let topics = topics.split('`').skip(1).step_by(2);
    commands.filter(|what| !what.contains('<') && !what.contains('[')).chain(topics).map(str::to_string).collect()
}

#[test]
fn the_short_guide_fits_a_prompt_and_says_where_the_rest_is() {
    let (ok, short, _) = run(&["docs", "short"]);
    assert!(ok && short.starts_with("# Writing Kumi scripts: the short guide\n"), "{short}");
    // Tools put a project's guidance into every request, so every byte is paid for again and
    // again; growing past the budget is a decision.
    assert!(short.len() <= 7_680, "the short guide has {} bytes; its budget is 7680", short.len());
    let (_, whole, _) = run(&["docs", "guide"]);
    assert!(short.len() * 3 < whole.len(), "the short guide ({} bytes) is no longer short beside the complete one ({})", short.len(), whole.len());
    // What a script needs first comes before the pointers to the rest.
    let at = |heading: &str| short.find(heading).unwrap_or_else(|| panic!("the short guide has no `{heading}`"));
    assert!(at("## spec.toml") < at("## body.rs") && at("## body.rs") < at("## Reading diagnostics"));
    assert!(at("## Reading diagnostics") < at("## Changing the schema") && at("## Changing the schema") < at("## More, by topic"));
}

#[test]
fn every_command_the_short_guide_names_prints_something_small() {
    let (_, short, _) = run(&["docs", "short"]);
    let names = named(&short);
    // One exact command per task an agent has, not a pointer to a long section.
    for topic in ["input", "query", "errors", "schema", "roles", "page", "live", "job", "mail", "sessions", "examples", "postgres"] {
        assert!(names.iter().any(|n| n == topic), "the short guide no longer names `kumi docs {topic}`: {names:?}");
    }
    assert!(names.iter().any(|n| n == "E106"), "the short guide no longer shows how to ask for one diagnostic: {names:?}");
    for name in &names {
        let words: Vec<&str> = std::iter::once("docs").chain(name.split(' ')).collect();
        let (ok, text, err) = run(&words);
        assert!(ok && !text.is_empty(), "kumi docs {name}: {err}");
        // Only the complete guide and the short guide itself are long, and both are asked for by name.
        let long = name == "guide" || name == "short";
        assert!(long || text.len() <= 3200, "`kumi docs {name}` prints {} bytes", text.len());
    }
}

#[test]
fn the_short_guide_says_what_agents_got_wrong_most() {
    let (_, short, _) = run(&["docs", "short"]);
    // Built-in errors are not declared, a body returns them itself, and 401 and 403 have one name each.
    assert!(
        short.contains("need no entry under `[errors]`")
            && short.contains("Error::Unauthorized")
            && short.contains("Error::Forbidden")
            && short.contains("Error::Invalid("),
        "{short}"
    );
    // Only an example that expects `invalid` may show a refused input; a seed has to keep the invariants.
    assert!(
        short.contains("gives every required field a value of its type") && short.contains("expects `err = \"invalid\"` may leave a required input out"),
        "{short}"
    );
    assert!(
        short.contains("must itself satisfy every invariant") && short.contains("the example's seed breaks an invariant before the script runs"),
        "{short}"
    );
    // What agents stopped to look up, or tried by hand, before they wrote anything: the exact JSON,
    // how `None` is checked, what one database check compares, what the property test fails on.
    for said in [
        "`message` always there",
        "`None` as `null`",
        "`absent = [\"f\"]`",
        "one number, text or bool",
        "Any `Err` is fine",
        "`max` or `checked_add`",
        "ids and compared ints need none",
        "what `[input]` refuses needs none",
        "Run nothing after it",
        "when stuck, not before",
        "no trial by hand",
    ] {
        assert!(short.contains(said), "the short guide no longer says: {said}");
    }
    // The codes it names are codes the complete guide knows.
    let (_, whole, _) = run(&["docs", "guide"]);
    for code in ["E010", "E013", "E018", "E021", "E025", "E106", "E111", "E208"] {
        assert!(short.contains(code) && whole.contains(code), "{code}");
    }
}

#[test]
fn a_heading_wins_over_the_word_short() {
    // `short` is the short guide only while no heading of the guide is called so.
    let (ok, contents, _) = run(&["docs", "contents"]);
    assert!(ok && !contents.lines().any(|l| l.trim().eq_ignore_ascii_case("short")), "{contents}");
}
