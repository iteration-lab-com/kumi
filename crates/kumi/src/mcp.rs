//! `kumi mcp`: a Model Context Protocol server on standard input and output, so that an
//! agent in any MCP client can use kumi without a shell.
//!
//! The protocol has two eras, and this server speaks both from one process:
//!
//! - **2026-07-28** (current): no handshake. Every request names its protocol version and the
//!   client's capabilities in `params._meta`, and is answered on its own. `server/discover`
//!   says what the server is.
//! - **2025-11-25 and earlier**: the client opens with `initialize`, and the version agreed
//!   there holds for the rest of the process.
//!
//! Which era a request is in is read from the request itself: per-request `_meta` is the
//! current protocol, `initialize` starts the older one.
//!
//! A tool runs the `kumi` command of the same name as a child process and returns what it
//! printed. Nothing but protocol messages is ever written to standard output, which is why
//! the commands are not called in this process: they print.
use kumi_rt::json::{self, Json};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The guide `kumi docs` prints.
pub const GUIDE: &str = include_str!("../../../AGENTS.md");
/// The short guide: what most changes need, small enough to sit in an agent's prompt, with the rest
/// of the guide named by heading. `kumi docs short`.
pub const SHORT_GUIDE: &str = include_str!("../../../docs/agents-short.md");
/// The topics: one task each, small. `kumi docs <topic>`; `kumi docs` lists them.
pub const TOPICS: &str = include_str!("../../../docs/topics.md");
/// One entry per diagnostic code. `kumi docs E106`.
pub const CODES: &str = include_str!("../../../docs/codes.md");

/// The protocol version served without a handshake.
const MODERN: &str = "2026-07-28";
/// The versions served after `initialize`, newest first.
const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The first version with structured tool results, output schemas and titles.
const FIRST_STRUCTURED: &str = "2025-06-18";
/// The one version in which a client may send several messages as one array.
const BATCHING: &str = "2025-03-26";
/// The longest message read. A longer line is refused and skipped.
const MAX_LINE: u64 = 4 * 1024 * 1024;
/// How long a client may keep the list of tools and the server's description: they are
/// fixed for the life of the process.
const TTL_MS: i64 = 3_600_000;

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const UNSUPPORTED_VERSION: i64 = -32022;

const INSTRUCTIONS: &str = "Kumi is a web framework in which one request is handled by one script: a folder scripts/<shard>/<name>/ with spec.toml (the contract) and body.rs (one function). These tools work on the Kumi app this server was started in. Call `docs` with no section for the list of topics, then with one topic (\"query\") or one diagnostic code (\"E106\") for the small text on it. The loop for a script: `new`, edit spec.toml with your own file tools, `show` to see what body.rs can use, write body.rs, then `test` with the script as filter. Before changing something others use (a table, a column, a helper), ask `impact` what the change reaches. `check` runs the checks without the tests. A result with isError means the command exited non-zero; its diagnostics say what to fix.";

fn obj(kv: Vec<(&str, Json)>) -> Json {
    Json::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn s(x: &str) -> Json {
    Json::Str(x.to_string())
}

fn strs(xs: &[&str]) -> Json {
    Json::Arr(xs.iter().map(|x| s(x)).collect())
}

/// An argument of a tool.
struct Arg {
    name: &'static str,
    ty: &'static str,
    doc: &'static str,
    required: bool,
    one_of: &'static [&'static str],
}

struct Tool {
    name: &'static str,
    title: &'static str,
    doc: &'static str,
    args: &'static [Arg],
    /// Changes nothing, not even a cache.
    read_only: bool,
    /// A second call with the same arguments does what the first did.
    idempotent: bool,
    /// Runs an kumi command, so its result has the command's exit code and diagnostics.
    command: bool,
}

const SCRIPT_ARG: Arg = Arg { name: "script", ty: "string", doc: "The script as <shard>/<name>, for example invoices/send.", required: true, one_of: &[] };

const SHOW_ARG: Arg = Arg { doc: "`all`, a shard's name, or a script as <shard>/<name>, for example invoices/send.", ..SCRIPT_ARG };

const TOOLS: &[Tool] = &[
    Tool {
        name: "docs",
        title: "Kumi guide",
        doc: "How to write an Kumi script, in pieces as small as the question, as `kumi docs` prints them. Without `section`: the index of topics, one task each (add an input, add a query, change the schema, a page, a job, ...). With `section`: one topic by its name (\"query\"), one diagnostic by its code (\"E106\"), \"short\" for the short guide, \"guide\" for the complete one (long) or \"guide <heading>\" for one section of it (\"contents\" lists the headings).",
        args: &[Arg {
            name: "section",
            ty: "string",
            doc: "A topic of the index (for example \"query\" or \"schema\"), a diagnostic code (\"E106\"), \"short\", \"guide\", \"guide <heading>\" or \"contents\".",
            required: false,
            one_of: &[],
        }],
        read_only: true,
        idempotent: true,
        command: false,
    },
    Tool {
        name: "routes",
        title: "List routes and jobs",
        doc: "Every script of the app: method and path (for a scheduled job its schedule), the script's id, who may call it and its one-line description. Runs `kumi routes`.",
        args: &[],
        read_only: true,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "show",
        title: "Show a script's interface",
        doc: "What one script's body.rs can use, generated from its spec.toml: Input, Output, Error, the typed query functions and the rest of Cx. With `all` as the script: an overview of the whole app, the first thing to read in one; with a shard's name: that shard's scripts and their contracts. Runs `kumi show <script>`.",
        args: &[SHOW_ARG],
        read_only: true,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "impact",
        title: "What a change reaches",
        doc: "Ask before changing a table, a column, a helper, a partial, a layout, a type, a role or a script: every script that reads or writes it, every live page that watches it, the invariants over it, the files to look at and the exact `kumi test` command that covers it, in under 2 KB. Read from the specs, the checked SQL and the templates, not guessed from text. Runs `kumi impact <target>`.",
        args: &[Arg {
            name: "target",
            ty: "string",
            doc: "`table:invoices`, `column:invoices.status`, `script:invoices/send`, `helper:money`, `partial:`, `layout:`, `job:`, `type:` or `role:` with a name, or a bare name (`invoices`): one that fits several kinds is answered with the list of them.",
            required: true,
            one_of: &[],
        }],
        read_only: true,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "graph",
        title: "The app's dependency graph",
        doc: "Everything the app is made of and what uses what: tables, scripts, jobs, live pages, invariants, helpers, partials, layouts, types, roles and hosts. Without `json`: a summary (counts, the most used tables and shared files). With `json: true`: every node and edge, which is long in a large app; for one thing ask `impact` instead. Runs `kumi graph`.",
        args: &[Arg { name: "json", ty: "boolean", doc: "The whole graph as one JSON object: `nodes`, `edges`, `stats`.", required: false, one_of: &[] }],
        read_only: true,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "check",
        title: "Check the app",
        doc: "Spec checks, SQL checks against schema.sql and a compile check of every shard, without running tests. Runs `kumi check`. The first run on a machine compiles SQLite and can take a minute.",
        args: &[],
        read_only: false,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "test",
        title: "Check and test",
        doc: "The checks, then every script's examples and its property test, compiled: the verdict. Runs `kumi test [filter]`. A shard whose inputs did not change is not run again. With `quick`, the loop while writing instead (`kumi test --quick`): kumi's interpreter runs the examples and property tests and the compiler type-checks the code, with no test build. That says how the scripts behave and whether the code is valid; it is not a test result.",
        args: &[
            Arg {
                name: "filter",
                ty: "string",
                doc: "A shard (invoices), a script (invoices/send) or part of a test name. Without it every test runs.",
                required: false,
                one_of: &[],
            },
            Arg { name: "fresh", ty: "boolean", doc: "Ignore remembered artifacts and remembered test results.", required: false, one_of: &[] },
            Arg {
                name: "quick",
                ty: "boolean",
                doc: "Interpreter and compiler check instead of compiled tests: fast, and not a test result. Run without it before the work is done.",
                required: false,
                one_of: &[],
            },
            Arg {
                name: "affected",
                ty: "boolean",
                doc: "Only the scripts the changes in git can reach, each named with the change that reaches it. Not together with `filter`.",
                required: false,
                one_of: &[],
            },
            Arg {
                name: "base",
                ty: "string",
                doc: "With `affected`: the commit or branch to compare with (for example \"main\"). Without it: the last commit.",
                required: false,
                one_of: &[],
            },
        ],
        read_only: false,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "verify",
        title: "Verify cross-script invariants",
        doc: "Run mixed sequences of typed calls against fresh seeded SQLite databases. Check app invariants after every call and shrink failures. Returns a JSON report in output.",
        args: &[
            Arg { name: "runs", ty: "integer", doc: "Number of sequences (default 32).", required: false, one_of: &[] },
            Arg { name: "steps", ty: "integer", doc: "Calls per sequence (default 12).", required: false, one_of: &[] },
            Arg { name: "seed", ty: "integer", doc: "Nonnegative seed to replay (default 1).", required: false, one_of: &[] },
        ],
        read_only: false,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "new",
        title: "Create a script",
        doc: "Create scripts/<shard>/<name>/ from a template: spec.toml and body.rs (and view.html for a page) that pass the checks as they are. Never overwrites: a script that exists is an error. Runs `kumi new <script> --kind <kind>`.",
        args: &[
            SCRIPT_ARG,
            Arg { name: "kind", ty: "string", doc: "What kind of script (default: action).", required: false, one_of: &["action", "page", "job"] },
        ],
        read_only: false,
        idempotent: false,
        command: true,
    },
    Tool {
        name: "replay",
        title: "Run a recorded call again",
        doc: "Run one recorded call again with its recorded input, caller, seed and time, on a snapshot of the app's database, in a transaction that is rolled back: nothing is changed, no mail is sent, no request leaves. Answers one JSON object: `replayed`, `recorded` and `now` (status and error), `same_outcome`, `same_answer`, `answer`, `statements` (each with its values and what it did), `rows_changed`, `verdict`; for a call that cannot be run again, `replayed: false` with `reason` and `left_out` (a secret, a file, a webhook's body). The id of a failed call is in its own error in development (`\"call\": 17`), in the server's log (`recorded as call 17`) and on the dashboard. Calls are recorded when the server runs with KUMI_RECORD (`kumi serve` records calls that end in an internal error). Runs `kumi replay <call> --json`.",
        args: &[
            Arg { name: "call", ty: "integer", doc: "The id of the recorded call.", required: true, one_of: &[] },
            Arg {
                name: "quick",
                ty: "boolean",
                doc: "Run it in kumi's interpreter instead of the compiled script: nothing is built, and the answer's bytes are not compared.",
                required: false,
                one_of: &[],
            },
        ],
        read_only: false,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "migrate_status",
        title: "Migration status",
        doc: "The files in migrations/ and whether together they give schema.sql. Runs `kumi migrate status`.",
        args: &[],
        read_only: true,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "components",
        title: "Ready-made modules",
        doc: "The components this kumi carries: modules many apps need (accounts, API keys, an audit log, billing, teams, ...), each with a line on what it gives an app. `add` copies one into the app as ordinary scripts and tables the app then owns. Look here before writing such a thing. Runs `kumi components`.",
        args: &[],
        read_only: true,
        idempotent: true,
        command: true,
    },
    Tool {
        name: "add",
        title: "Add a component",
        doc: "Copy a component into the app. Without `write` this is a dry run: it prints what would be added (scripts with their routes, tables, a migration) and what the component can reach (other servers and the secret each is sent, the app's tables, mail, jobs), and writes nothing. Read that, then call again with `write: true`: the whole app is then checked and tested with the component in a copy, and the files are written only if that passes. Never overwrites: a script, table or route the app already has is refused with both sides named. Nothing is committed. Runs `kumi add <component> [--dry-run]`.",
        args: &[
            Arg {
                name: "component",
                ty: "string",
                doc: "The component's name, as `components` lists it (for example \"audit-log\").",
                required: true,
                one_of: &[],
            },
            Arg {
                name: "write",
                ty: "boolean",
                doc: "Write the component into the app (after it passed in a copy). Default false: a dry run.",
                required: false,
                one_of: &[],
            },
            Arg {
                name: "layout",
                ty: "string",
                doc: "The app's layout the component's pages use, when the app has none called `main`.",
                required: false,
                one_of: &[],
            },
            Arg {
                name: "set",
                ty: "string",
                doc: "What a component must be told, as name=value pairs separated by commas (for example \"table=customers,search=name\" for `admin`). A component that needs none says so when one is given.",
                required: false,
                one_of: &[],
            },
            Arg {
                name: "as",
                ty: "string",
                doc: "The name the copy has in this app, to add one component a second time (for example \"admin-users\").",
                required: false,
                one_of: &[],
            },
        ],
        read_only: false,
        idempotent: false,
        command: true,
    },
    Tool {
        name: "component_status",
        title: "Component status",
        doc: "For each component the app has (or the one named): which of its copied files the app changed or removed since, whether its schema statements still stand, and whether a newer version is there. Changes nothing. Runs `kumi component status [name]`.",
        args: &[Arg { name: "component", ty: "string", doc: "One component; without it, all of them.", required: false, one_of: &[] }],
        read_only: true,
        idempotent: true,
        command: true,
    },
];

/// What a command tool returns as structured content.
fn output_schema() -> Json {
    let string = || obj(vec![("type", s("string"))]);
    obj(vec![
        ("type", s("object")),
        (
            "properties",
            obj(vec![
                ("ok", obj(vec![("type", s("boolean")), ("description", s("The command exited with 0."))])),
                ("exit_code", obj(vec![("type", s("integer"))])),
                (
                    "diagnostics",
                    obj(vec![
                        ("type", s("array")),
                        ("description", s("Spec, SQL and migration problems, each with its code, the file it is about and, where there is one, the fix.")),
                        (
                            "items",
                            obj(vec![
                                ("type", s("object")),
                                ("properties", obj(vec![("code", string()), ("file", string()), ("message", string()), ("fix", string())])),
                                ("required", strs(&["code", "file", "message"])),
                            ]),
                        ),
                    ]),
                ),
                (
                    "output",
                    obj(vec![
                        ("type", s("string")),
                        ("description", s("Everything else the command printed: its result line, compiler output, failed tests.")),
                    ]),
                ),
            ]),
        ),
        ("required", strs(&["ok", "exit_code", "diagnostics", "output"])),
    ])
}

/// A tool as `tools/list` describes it. `structured`: the client's protocol version knows
/// titles and output schemas.
fn tool_json(t: &Tool, structured: bool) -> Json {
    let mut props = Vec::new();
    for a in t.args {
        let mut p = vec![("type", s(a.ty)), ("description", s(a.doc))];
        if !a.one_of.is_empty() {
            p.push(("enum", strs(a.one_of)));
        }
        props.push((a.name, obj(p)));
    }
    let required: Vec<&str> = t.args.iter().filter(|a| a.required).map(|a| a.name).collect();
    let mut schema = vec![("type", s("object")), ("properties", obj(props)), ("additionalProperties", Json::Bool(false))];
    if !required.is_empty() {
        schema.push(("required", strs(&required)));
    }
    let mut out = vec![("name", s(t.name))];
    if structured {
        out.push(("title", s(t.title)));
    }
    out.push(("description", s(t.doc)));
    out.push(("inputSchema", obj(schema)));
    if structured && t.command {
        out.push(("outputSchema", output_schema()));
    }
    out.push((
        "annotations",
        obj(vec![
            ("title", s(t.title)),
            ("readOnlyHint", Json::Bool(t.read_only)),
            ("destructiveHint", Json::Bool(false)),
            ("idempotentHint", Json::Bool(t.idempotent)),
            ("openWorldHint", Json::Bool(false)),
        ]),
    ));
    obj(out)
}

/// A heading of the guide: its level, its text and the line it is on. Lines inside a code
/// block are not headings, whatever they start with.
fn headings(guide: &str) -> Vec<(usize, &str, usize)> {
    let mut out = Vec::new();
    let mut fenced = false;
    for (n, line) in guide.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let level = line.bytes().take_while(|b| *b == b'#').count();
        if !fenced && (1..=6).contains(&level) && line[level..].starts_with(' ') {
            out.push((level, line[level..].trim(), n));
        }
    }
    out
}

/// One topic: the word it is asked for by, the task it is for, other words that find it,
/// and its text.
pub struct Topic {
    pub name: &'static str,
    pub task: &'static str,
    pub also: Vec<&'static str>,
    pub text: String,
}

/// The topics of `docs/topics.md`: every `## name: task` section, with the words of its
/// `<!-- also: ... -->` line, which is not printed.
pub fn topics() -> Vec<Topic> {
    let mut out: Vec<Topic> = Vec::new();
    for line in TOPICS.lines() {
        if let Some((name, task)) = line.strip_prefix("## ").and_then(|h| h.split_once(": ")) {
            out.push(Topic { name, task, also: Vec::new(), text: format!("{line}\n") });
        } else if let Some(t) = out.last_mut() {
            match line.strip_prefix("<!-- also: ").and_then(|l| l.strip_suffix(" -->")) {
                Some(words) => t.also = words.split(", ").collect(),
                None => {
                    t.text.push_str(line);
                    t.text.push('\n');
                }
            }
        }
    }
    for t in &mut out {
        t.text.truncate(t.text.trim_end().len());
        t.text.push('\n');
    }
    out
}

/// The entry of one diagnostic code in `docs/codes.md`, by its `## E106` heading.
pub fn code_entry(code: &str) -> Option<String> {
    let start = CODES.find(&format!("## {code}\n"))?;
    let rest = &CODES[start..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |e| e + 3);
    Some(format!("{}\n", rest[..end].trim_end()))
}

/// Every code that has an entry.
pub fn code_names() -> Vec<&'static str> {
    CODES.lines().filter_map(|l| l.strip_prefix("## ")).filter(|c| is_code(c)).collect()
}

fn is_code(word: &str) -> bool {
    word.len() == 4 && word.starts_with(['E', 'e']) && word[1..].chars().all(|c| c.is_ascii_digit())
}

/// What `kumi docs` prints with nothing after it: where the small things are.
pub fn index() -> String {
    let mut out = String::from(
        "# Kumi docs: ask for the small thing\n\nkumi docs <topic>    one task: the rule, a minimal example, the diagnostics that follow. At most about 3 KB each.\n\n",
    );
    for t in topics() {
        out.push_str(&format!("  {:<13} {}\n", t.name, t.task));
    }
    out.push_str(&format!(
        "\nkumi docs E106       one diagnostic by its code: what it means, the usual cause, the fix\nkumi docs short      the short guide ({} KB): what most changes need\nkumi docs guide      the complete guide ({} KB); `kumi docs guide \"<heading>\"` prints one section of it,\n                       `kumi docs contents` lists its headings\nkumi show <shard>/<name>   what one script's body.rs can use, exactly\n",
        (SHORT_GUIDE.len() + 512) / 1024,
        (GUIDE.len() + 512) / 1024
    ));
    out
}

/// What `kumi docs <words>` and the MCP tool's `section` give: the index for nothing, one
/// topic by its name, one diagnostic by its code, the short guide (`short`), the complete
/// guide (`guide`), one section of it (`guide <heading>`) or its headings (`contents`). A
/// word that is none of these is refused with the index, never answered with a long section.
pub fn guide(section: Option<&str>) -> Result<String, String> {
    let want = section.map(str::trim).unwrap_or("");
    let lower = want.to_lowercase();
    if lower.is_empty() || lower == "topics" || lower == "index" {
        return Ok(index());
    }
    if is_code(want) {
        let code = want.to_uppercase();
        return code_entry(&code).ok_or_else(|| format!("there is no diagnostic `{code}`\n  fix: the codes are {}", code_names().join(", ")));
    }
    match lower.as_str() {
        "short" => return Ok(SHORT_GUIDE.to_string()),
        "guide" => return Ok(GUIDE.to_string()),
        "contents" => return complete(Some("contents")),
        _ => {}
    }
    if let Some(heading) = lower.strip_prefix("guide ") {
        return complete(Some(heading));
    }
    let all = topics();
    let plain = lower.replace('`', "");
    let by_name: Vec<&Topic> = all.iter().filter(|t| t.name == plain || t.also.iter().any(|a| *a == plain)).collect();
    if let [t] = by_name.as_slice() {
        return Ok(t.text.clone());
    }
    let words: Vec<&str> = plain.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-').filter(|w| w.len() >= 2).collect();
    let mut scored: Vec<(usize, &str)> = all
        .iter()
        .filter_map(|t| {
            let mut score = 0usize;
            if t.name.contains(&plain) || plain.contains(t.name) {
                score += 100;
            }
            if t.also.iter().any(|a| a.contains(&plain) || plain.contains(*a)) {
                score += 80;
            }
            let task_l = t.task.to_lowercase();
            let text_l = t.text.to_lowercase();
            if task_l.contains(&plain) {
                score += 50;
            }
            for w in &words {
                if t.name == *w || t.also.iter().any(|a| a == w) {
                    score += 40;
                } else if t.name.contains(w) || t.also.iter().any(|a| a.contains(w)) {
                    score += 20;
                } else if task_l.contains(w) {
                    score += 15;
                } else if text_l.contains(w) {
                    score += 5;
                }
            }
            (score > 0).then_some((score, t.name))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let hint = if scored.is_empty() {
        String::new()
    } else {
        let top: Vec<&str> = scored.iter().take(3).map(|(_, n)| *n).collect();
        format!("\n  closest topics: {}", top.join(", "))
    };
    Err(format!(
        "there is no topic `{want}`{hint}\n  fix: ask for one of the topics below by its first word, or `kumi docs guide \"{want}\"` for a section of the complete guide (long)\n\n{}",
        index()
    ))
}

/// The complete guide: the whole of it, one section by heading, or its list of headings (`contents`).
/// A heading is matched in any case, whole before in part; a part that fits several
/// headings is refused with the headings it fits.
fn complete(section: Option<&str>) -> Result<String, String> {
    let Some(want) = section.map(str::trim).filter(|w| !w.is_empty()) else {
        return Ok(GUIDE.to_string());
    };
    let all = headings(GUIDE);
    let listed = |of: &[&(usize, &str, usize)]| of.iter().map(|(level, text, _)| format!("{}{text}\n", "  ".repeat(level - 1))).collect::<String>();
    let plain = |text: &str| text.replace('`', "").to_lowercase();
    let wanted = plain(want);
    let whole: Vec<&(usize, &str, usize)> = all.iter().filter(|h| plain(h.1) == wanted).collect();
    let found = match whole.len() {
        0 => all.iter().filter(|h| plain(h.1).contains(&wanted)).collect(),
        _ => whole,
    };
    match found.as_slice() {
        [(level, _, line)] => {
            let end = all.iter().find(|(l, _, n)| n > line && l <= level).map_or(usize::MAX, |(_, _, n)| *n);
            let mut out: String = GUIDE.lines().enumerate().filter(|(n, _)| n >= line && *n < end).map(|(_, l)| format!("{l}\n")).collect();
            out.truncate(out.trim_end().len());
            out.push('\n');
            Ok(out)
        }
        [] if wanted == "contents" => Ok(listed(&all.iter().collect::<Vec<_>>())),
        [] => Err(format!("the guide has no section `{want}`\n  fix: name one of its headings, or part of one:\n{}", listed(&all.iter().collect::<Vec<_>>()))),
        several => Err(format!("`{want}` fits {} headings of the guide\n  fix: name one of them in full:\n{}", several.len(), listed(several))),
    }
}

/// The complete guide a sentence to a line. Its paragraphs are single long lines, and whoever
/// searches it (`kumi docs guide | rg ...`) is given whole lines: this way it is the sentences
/// that match, not the pages they stand in. As Markdown it says the same.
fn by_sentence(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 50);
    let mut fence = false;
    for line in text.lines() {
        let body = line.trim_start();
        fence ^= body.starts_with("```");
        if line.len() <= 240 || body.starts_with(['|', '#']) {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        // The next line begins below this one's text: after a list's mark, or in the second
        // column of the list of an app's files.
        let mark = match body.split_once(' ') {
            Some((first, rest)) if fence => first.len() + 1 + (rest.len() - rest.trim_start().len()),
            Some((first, _)) if first == "-" || first.strip_suffix('.').is_some_and(|n| n.parse::<u32>().is_ok()) => first.len() + 1,
            _ => 0,
        };
        let below = format!("\n{}", " ".repeat(line.len() - body.len() + mark));
        let (mut code, mut from) = (false, 0);
        for (i, c) in line.char_indices() {
            code ^= c == '`';
            let ends = match c {
                ',' if fence => line[..i].ends_with(')') && line[i + 1..].starts_with(" ["),
                '.' if !fence && !code => line[i + 1..].starts_with(' ') && i > from + 40 && !line[..i].ends_with("e.g") && !line[..i].ends_with("i.e"),
                _ => false,
            };
            if ends {
                out.push_str(&line[from..=i]);
                out.push_str(&below);
                from = i + 2;
            }
        }
        out.push_str(&line[from..]);
        out.push('\n');
    }
    out
}

/// `kumi docs [heading|topic...]`.
pub fn docs_command(rest: &[String]) -> i32 {
    let section = rest.join(" ");
    match guide(Some(&section)) {
        Ok(text) => {
            let text = if section.trim().eq_ignore_ascii_case("guide") { by_sentence(&text) } else { text };
            print!("{text}");
            0
        }
        Err(first_err) => {
            // Allow multiple topics/codes in one command (`kumi docs input query errors`) so
            // agents do not spend several sequential turns looking up topics one by one.
            // `kumi docs guide roles`, where no heading is called so, is answered with the topic: the
            // word `guide` by itself is the whole guide, which nobody asks for in that way.
            let parts = if rest[0].eq_ignore_ascii_case("guide") { &rest[1..] } else { rest };
            if rest.len() > 1 {
                let mut combined = String::new();
                let mut all_ok = true;
                for (i, part) in parts.iter().enumerate() {
                    match guide(Some(part)) {
                        Ok(t) => {
                            if i > 0 {
                                combined.push_str("\n---\n\n");
                            }
                            combined.push_str(&t);
                        }
                        Err(_) => {
                            all_ok = false;
                            break;
                        }
                    }
                }
                if all_ok {
                    print!("{combined}");
                    return 0;
                }
            }
            eprintln!("kumi: {first_err}");
            1
        }
    }
}

/// What a tool call gives back.
struct Called {
    text: String,
    structured: Option<Json>,
    failed: bool,
}

impl Called {
    /// The arguments cannot be used. The model reads this and tries again.
    fn refused(text: impl Into<String>) -> Called {
        Called { text: text.into(), structured: None, failed: true }
    }
}

/// A protocol error: its code, its message and what goes with it.
struct Fault {
    code: i64,
    message: String,
    data: Option<Json>,
}

fn fault(code: i64, message: impl Into<String>) -> Fault {
    Fault { code, message: message.into(), data: None }
}

fn is_ident(x: &str) -> bool {
    crate::spec::is_ident(x)
}

pub struct Server {
    /// The app folder, when `--dir` named one. Otherwise each command looks for the app
    /// from the folder the server was started in, as it does on the command line.
    dir: Option<PathBuf>,
    /// The `kumi` to run for a tool: this one.
    exe: PathBuf,
    /// The version agreed in `initialize`, once a client has sent one.
    legacy: Option<&'static str>,
}

impl Server {
    pub fn new(dir: Option<PathBuf>, exe: PathBuf) -> Server {
        Server { dir, exe, legacy: None }
    }

    /// Every version this server can be asked for.
    fn supported() -> Json {
        let mut all = vec![MODERN];
        all.extend(LEGACY);
        strs(&all)
    }

    fn server_info(structured: bool) -> Json {
        let mut info = vec![("name", s("kumi"))];
        if structured {
            info.push(("title", s("Kumi")));
        }
        info.push(("version", s(env!("CARGO_PKG_VERSION"))));
        obj(info)
    }

    /// One line from the client, and the line to answer with, if any.
    pub fn line(&mut self, line: &str) -> Option<String> {
        let msg = match json::parse(line) {
            Ok(m) => m,
            Err(e) => return Some(error_text(None, &fault(PARSE_ERROR, format!("Parse error: {e}")))),
        };
        match msg {
            // Several messages as one array: part of one older version only.
            Json::Arr(items) if self.legacy == Some(BATCHING) && !items.is_empty() => {
                let answers: Vec<Json> = items.iter().filter_map(|m| self.message(m)).collect();
                (!answers.is_empty()).then(|| Json::Arr(answers).to_text())
            }
            Json::Arr(_) => {
                Some(error_text(None, &fault(INVALID_REQUEST, "Invalid Request: a message is one JSON object; this protocol version has no batches")))
            }
            other => self.message(&other).map(|j| j.to_text()),
        }
    }

    /// One message, and its answer when it is a request.
    fn message(&mut self, msg: &Json) -> Option<Json> {
        if !matches!(msg, Json::Obj(_)) {
            return Some(error_json(None, &fault(INVALID_REQUEST, "Invalid Request: a message is a JSON object")));
        }
        // The id is echoed when it is one a request may have: a string or a whole number.
        let id = msg.get("id").filter(|i| matches!(i, Json::Str(_) | Json::Int(_)));
        if msg.get("jsonrpc").and_then(Json::as_str) != Some("2.0") {
            return Some(error_json(id, &fault(INVALID_REQUEST, "Invalid Request: `jsonrpc` must be \"2.0\"")));
        }
        let method = match msg.get("method") {
            Some(Json::Str(m)) => m.as_str(),
            // An answer to a request. This server sends none, so there is nothing to match it with.
            None if msg.get("result").is_some() || msg.get("error").is_some() => return None,
            _ => return Some(error_json(id, &fault(INVALID_REQUEST, "Invalid Request: `method` must be a string"))),
        };
        let Some(given_id) = msg.get("id") else {
            // A notification is never answered. None of them changes what this server does:
            // it holds no state besides the version, and it answers each request before it
            // reads the next message, so there is never one in flight to cancel.
            return None;
        };
        let Some(id) = id else {
            let _ = given_id;
            return Some(error_json(None, &fault(INVALID_REQUEST, "Invalid Request: `id` must be a string or an integer")));
        };
        let empty = Json::Obj(Vec::new());
        let params = match msg.get("params") {
            None => &empty,
            Some(p @ Json::Obj(_)) => p,
            Some(_) => return Some(error_json(Some(id), &fault(INVALID_PARAMS, "Invalid params: `params` must be an object"))),
        };
        Some(match self.request(method, params) {
            Ok(result) => obj(vec![("jsonrpc", s("2.0")), ("id", id.clone()), ("result", result)]),
            Err(f) => error_json(Some(id), &f),
        })
    }

    fn request(&mut self, method: &str, params: &Json) -> Result<Json, Fault> {
        if method == "initialize" {
            return self.initialize(params);
        }
        let meta = params.get("_meta");
        match meta.and_then(|m| m.get(META_VERSION)) {
            // The current protocol: the request says what it speaks, and nothing said before counts.
            Some(version) => {
                let Some(version) = version.as_str() else {
                    return Err(fault(INVALID_PARAMS, format!("Invalid params: _meta[\"{META_VERSION}\"] must be a string")));
                };
                if version != MODERN {
                    return Err(Fault {
                        code: UNSUPPORTED_VERSION,
                        message: "Unsupported protocol version".into(),
                        data: Some(obj(vec![("supported", Self::supported()), ("requested", s(version))])),
                    });
                }
                if !matches!(meta.and_then(|m| m.get(META_CAPABILITIES)), Some(Json::Obj(_))) {
                    return Err(fault(INVALID_PARAMS, format!("Invalid params: _meta[\"{META_CAPABILITIES}\"] is required and must be an object")));
                }
                let mut result = match method {
                    "server/discover" => vec![
                        ("supportedVersions", Self::supported()),
                        ("capabilities", obj(vec![("tools", obj(vec![]))])),
                        ("instructions", s(INSTRUCTIONS)),
                        ("ttlMs", Json::Int(TTL_MS)),
                        ("cacheScope", s("public")),
                    ],
                    "tools/list" => {
                        let mut r = self.tools_list(params, true)?;
                        r.extend([("ttlMs", Json::Int(TTL_MS)), ("cacheScope", s("public"))]);
                        r
                    }
                    "tools/call" => self.tools_call(params, true)?,
                    other => return Err(fault(METHOD_NOT_FOUND, format!("Method not found: {other}"))),
                };
                result.insert(0, ("resultType", s("complete")));
                result.push(("_meta", obj(vec![(META_SERVER, Self::server_info(true))])));
                Ok(obj(result))
            }
            None => {
                // Allowed before and after the handshake.
                if method == "ping" {
                    return Ok(obj(vec![]));
                }
                let Some(version) = self.legacy else {
                    return Err(Fault {
                        code: INVALID_PARAMS,
                        message: format!(
                            "Invalid params: the request does not say which protocol version it speaks. Send _meta[\"{META_VERSION}\"] = \"{MODERN}\" and _meta[\"{META_CAPABILITIES}\"] with every request, or open with `initialize` for an earlier version."
                        ),
                        data: Some(obj(vec![("supported", Self::supported())])),
                    });
                };
                let structured = version >= FIRST_STRUCTURED;
                match method {
                    "tools/list" => Ok(obj(self.tools_list(params, structured)?)),
                    "tools/call" => Ok(obj(self.tools_call(params, structured)?)),
                    other => Err(fault(METHOD_NOT_FOUND, format!("Method not found: {other}"))),
                }
            }
        }
    }

    /// The handshake of the earlier versions. The client's version is taken when this server
    /// has it; otherwise the answer names the newest one that has a handshake, and the client
    /// decides whether it can go on.
    fn initialize(&mut self, params: &Json) -> Result<Json, Fault> {
        let Some(asked) = params.get("protocolVersion").and_then(Json::as_str) else {
            return Err(Fault {
                code: INVALID_PARAMS,
                message: "Invalid params: `protocolVersion` is required and must be a string".into(),
                data: Some(obj(vec![("supported", Self::supported())])),
            });
        };
        let version = LEGACY.iter().copied().find(|v| *v == asked).unwrap_or(LEGACY[0]);
        self.legacy = Some(version);
        Ok(obj(vec![
            ("protocolVersion", s(version)),
            ("capabilities", obj(vec![("tools", obj(vec![]))])),
            ("serverInfo", Self::server_info(version >= FIRST_STRUCTURED)),
            ("instructions", s(INSTRUCTIONS)),
        ]))
    }

    fn tools_list(&self, params: &Json, structured: bool) -> Result<Vec<(&'static str, Json)>, Fault> {
        // The list is one page, so no cursor was ever handed out.
        if params.get("cursor").is_some() {
            return Err(fault(INVALID_PARAMS, "Invalid cursor"));
        }
        Ok(vec![("tools", Json::Arr(TOOLS.iter().map(|t| tool_json(t, structured)).collect()))])
    }

    fn tools_call(&self, params: &Json, structured: bool) -> Result<Vec<(&'static str, Json)>, Fault> {
        let Some(name) = params.get("name").and_then(Json::as_str) else {
            return Err(fault(INVALID_PARAMS, "Invalid params for tools/call: 'name' must be a string"));
        };
        let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
            return Err(fault(INVALID_PARAMS, format!("Unknown tool: {name}")));
        };
        let none = Vec::new();
        let args = match params.get("arguments") {
            None => &none,
            Some(Json::Obj(kv)) => kv,
            Some(_) => return Err(fault(INVALID_PARAMS, "Invalid params for tools/call: 'arguments' must be an object")),
        };
        let called = match self.call(tool, args) {
            Ok(c) => c,
            Err(refused) => Ok(Called::refused(refused)),
        }?;
        let mut result = vec![("content", Json::Arr(vec![obj(vec![("type", s("text")), ("text", s(&called.text))])]))];
        if let Some(sc) = called.structured.filter(|_| structured) {
            result.push(("structuredContent", sc));
        }
        result.push(("isError", Json::Bool(called.failed)));
        Ok(result)
    }

    /// Run a tool. The outer error is a wrong argument, which goes back to the model as a
    /// failed call; the inner one is a fault of the server.
    fn call(&self, tool: &Tool, args: &[(String, Json)]) -> Result<Result<Called, Fault>, String> {
        let names = || match tool.args {
            [] => "it takes none".to_string(),
            some => format!("its arguments are: {}", some.iter().map(|a| a.name).collect::<Vec<_>>().join(", ")),
        };
        if let Some((unknown, _)) = args.iter().find(|(k, _)| !tool.args.iter().any(|a| a.name == k)) {
            return Err(format!("`{}` has no argument `{unknown}`\n  fix: {}", tool.name, names()));
        }
        // An argument given as null counts as not given.
        let given = |name: &str| args.iter().find(|(k, v)| k == name && *v != Json::Null).map(|(_, v)| v);
        let text = |name: &str| -> Result<Option<&str>, String> {
            match given(name) {
                None => Ok(None),
                Some(Json::Str(v)) => Ok(Some(v.as_str())),
                Some(_) => Err(format!("`{name}` must be a string")),
            }
        };
        if let Some(missing) = tool.args.iter().find(|a| a.required && given(a.name).is_none()) {
            return Err(format!("`{}` needs `{}`: {}", tool.name, missing.name, missing.doc));
        }
        let script = || -> Result<&str, String> {
            let id = text("script")?.unwrap_or_default();
            match id.split_once('/') {
                Some((shard, name)) if is_ident(shard) && is_ident(name) => Ok(id),
                _ => {
                    Err(format!("`{id}` is not a script\n  fix: write it as <shard>/<name>, both lower-case words with underscores, for example invoices/send"))
                }
            }
        };
        let mut cmd: Vec<String> = match tool.name {
            "docs" => {
                return Ok(Ok(match guide(text("section")?) {
                    Ok(text) => Called { text, structured: None, failed: false },
                    Err(e) => Called::refused(e),
                }));
            }
            "routes" => vec!["routes".into()],
            "show" => match text("script")? {
                Some(all) if is_ident(all) => vec!["show".into(), all.into()],
                _ => vec!["show".into(), script()?.into()],
            },
            // Both print what an agent reads as it is: their text is the answer.
            "impact" => {
                let target = text("target")?.unwrap_or_default();
                // A target is one word, and never an option of the command.
                if target.is_empty() || target.starts_with('-') || target.contains(char::is_whitespace) {
                    return Err(format!(
                        "`{target}` is not a target\n  fix: name one thing, for example table:invoices, column:invoices.status or script:invoices/send"
                    ));
                }
                return Ok(self.run(&["impact".to_string(), target.to_string()]));
            }
            "graph" => {
                let mut c = vec!["graph".to_string()];
                match given("json") {
                    None | Some(Json::Bool(false)) => {}
                    Some(Json::Bool(true)) => c.push("--json".into()),
                    Some(_) => return Err("`json` must be true or false".into()),
                }
                return Ok(self.run(&c));
            }
            "check" => vec!["check".into()],
            "verify" => {
                let mut c = vec!["verify".to_string()];
                for key in ["runs", "steps", "seed"] {
                    if let Some(n) = given(key) {
                        let n = n.as_int().ok_or_else(|| format!("`{key}` must be an integer"))?;
                        c.extend([format!("--{key}"), n.to_string()]);
                    }
                }
                c
            }
            "test" => {
                let mut c = vec!["test".to_string()];
                if let Some(f) = text("filter")? {
                    // A filter is one word, and never an option of the command.
                    if f.is_empty() || f.starts_with('-') || f.contains(char::is_whitespace) {
                        return Err(format!("`{f}` is not a filter\n  fix: a filter is a shard (invoices), a script (invoices/send) or part of a test name"));
                    }
                    c.push(f.into());
                }
                match given("fresh") {
                    None | Some(Json::Bool(false)) => {}
                    Some(Json::Bool(true)) => c.push("--fresh".into()),
                    Some(_) => return Err("`fresh` must be true or false".into()),
                }
                match given("quick") {
                    None | Some(Json::Bool(false)) => {}
                    Some(Json::Bool(true)) => c.push("--quick".into()),
                    Some(_) => return Err("`quick` must be true or false".into()),
                }
                let base = text("base")?;
                match given("affected") {
                    None | Some(Json::Bool(false)) if base.is_some() => {
                        return Err("`base` is what `affected` compares with\n  fix: give `affected: true` with it".into());
                    }
                    None | Some(Json::Bool(false)) => {}
                    Some(Json::Bool(true)) if given("filter").is_some() => {
                        return Err("`affected` chooses the scripts itself\n  fix: give `filter` or `affected`, not both".into());
                    }
                    Some(Json::Bool(true)) => {
                        c.push("--affected".into());
                        if let Some(b) = base {
                            if b.is_empty() || b.starts_with('-') || b.contains(char::is_whitespace) {
                                return Err(format!("`{b}` is not a commit or a branch\n  fix: name one git knows, for example main or HEAD~1"));
                            }
                            c.push(b.into());
                        }
                    }
                    Some(_) => return Err("`affected` must be true or false".into()),
                }
                c
            }
            "new" => {
                let kind = text("kind")?.unwrap_or("action");
                if !["action", "page", "job"].contains(&kind) {
                    return Err(format!("unknown kind `{kind}`\n  fix: use action, page or job"));
                }
                vec!["new".into(), script()?.into(), "--kind".into(), kind.into()]
            }
            "replay" => {
                let id = match given("call") {
                    Some(Json::Int(id)) if *id > 0 => *id,
                    _ => return Err("`call` must be the id of a recorded call: a whole number from 1\n  fix: the id is in a failed call's own error in development (\"call\": 17), in the server's log and on the dashboard".into()),
                };
                let mut c = vec!["replay".to_string(), id.to_string()];
                match given("quick") {
                    None | Some(Json::Bool(false)) => {}
                    Some(Json::Bool(true)) => c.push("--quick".into()),
                    Some(_) => return Err("`quick` must be true or false".into()),
                }
                c
            }
            "migrate_status" => vec!["migrate".into(), "status".into()],
            // The component tools print what a person reads (the plan, the reach, the steps
            // left): they are run without `--json`, and their text is the answer.
            "components" => return Ok(self.run(&["components".to_string()])),
            "add" | "component_status" => {
                // A name is a word: never an option of the command, never a path.
                let word = |name: &str| -> Result<Option<&str>, String> {
                    match text(name)? {
                        Some(v) if crate::component::name_ok(v) || (name == "layout" && is_ident(v)) => Ok(Some(v)),
                        Some(v) => Err(format!("`{v}` is not a name for `{name}`\n  fix: lower-case letters, digits and hyphens, starting with a letter")),
                        None => Ok(None),
                    }
                };
                if tool.name == "component_status" {
                    let mut c = vec!["component".to_string(), "status".to_string()];
                    c.extend(word("component")?.map(str::to_string));
                    return Ok(self.run(&c));
                }
                let mut c = vec!["add".to_string(), word("component")?.unwrap_or_default().to_string()];
                match given("write") {
                    None | Some(Json::Bool(false)) => c.push("--dry-run".into()),
                    Some(Json::Bool(true)) => {}
                    Some(_) => return Err("`write` must be true or false".into()),
                }
                for (flag, name) in [("--layout", "layout"), ("--as", "as")] {
                    if let Some(v) = word(name)? {
                        c.extend([flag.to_string(), v.to_string()]);
                    }
                }
                for pair in text("set")?.unwrap_or_default().split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    let fits =
                        pair.split_once('=').is_some_and(|(k, v)| is_ident(k) && !v.is_empty() && v.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_'));
                    if !fits {
                        return Err(format!("`{pair}` is not a name=value pair\n  fix: write set as \"table=customers,search=name\""));
                    }
                    c.extend(["--set".to_string(), pair.to_string()]);
                }
                return Ok(self.run(&c));
            }
            other => return Ok(Err(fault(INTERNAL_ERROR, format!("Internal error: tool `{other}` is listed and not implemented")))),
        };
        cmd.push("--json".into());
        Ok(self.run(&cmd))
    }

    /// Run `kumi <args>` and read what it printed. With `--json` the diagnostics are JSON
    /// lines on its standard output; everything else is text.
    fn run(&self, args: &[String]) -> Result<Called, Fault> {
        let mut cmd = Command::new(&self.exe);
        cmd.args(args);
        if let Some(d) = &self.dir {
            cmd.arg("--dir").arg(d);
        }
        // The child gets no input: this process's input is the client's messages.
        let out = cmd.stdin(Stdio::null()).output().map_err(|e| fault(INTERNAL_ERROR, format!("Internal error: cannot run {}: {e}", self.exe.display())))?;
        let code = out.status.code().unwrap_or(-1);
        let mut diagnostics = Vec::new();
        let mut output = String::from_utf8_lossy(&out.stderr).into_owned();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            match json::parse(line) {
                Ok(d @ Json::Obj(_)) if line.starts_with("{\"code\":") && d.get("file").is_some() && d.get("message").is_some() => diagnostics.push(d),
                _ => {
                    output.push_str(line);
                    output.push('\n');
                }
            }
        }
        // The text is what the command prints without `--json`: at most 30 problems, then the rest.
        let mut text = String::new();
        if diagnostics.len() > 30 {
            text.push_str(&format!("kumi: showing the first 30 of {} problems\n", diagnostics.len()));
        }
        for d in diagnostics.iter().take(30) {
            let field = |k: &str| d.get(k).and_then(Json::as_str).unwrap_or_default();
            text.push_str(&format!("error[{}] {}: {}\n", field("code"), field("file"), field("message")));
            if let Some(fix) = d.get("fix").and_then(Json::as_str) {
                text.push_str(&format!("  fix: {fix}\n"));
            }
        }
        text.push_str(&output);
        if text.is_empty() {
            text = format!("kumi {} exited with {code} and printed nothing\n", args.first().map_or("", String::as_str));
        }
        let structured =
            obj(vec![("ok", Json::Bool(code == 0)), ("exit_code", Json::Int(code as i64)), ("diagnostics", Json::Arr(diagnostics)), ("output", s(&output))]);
        Ok(Called { text, structured: Some(structured), failed: code != 0 })
    }
}

/// An error response. Without an id when the request's could not be read.
fn error_json(id: Option<&Json>, f: &Fault) -> Json {
    let mut e = vec![("code", Json::Int(f.code)), ("message", s(&f.message))];
    if let Some(d) = &f.data {
        e.push(("data", d.clone()));
    }
    let mut out = vec![("jsonrpc", s("2.0"))];
    if let Some(id) = id {
        out.push(("id", id.clone()));
    }
    out.push(("error", obj(e)));
    obj(out)
}

fn error_text(id: Option<&Json>, f: &Fault) -> String {
    error_json(id, f).to_text()
}

/// `kumi mcp`: answer messages on standard input until it closes.
pub fn serve(dir: Option<PathBuf>) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("kumi: cannot tell where this kumi is installed: {e}");
            return 1;
        }
    };
    let mut server = Server::new(dir, exe);
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout().lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match input.by_ref().take(MAX_LINE + 1).read_until(b'\n', &mut buf) {
            // The client closed the input: that is how a session ends.
            Ok(0) => return 0,
            Ok(_) => {}
            Err(e) => {
                eprintln!("kumi mcp: cannot read standard input: {e}");
                return 1;
            }
        }
        let answer = if buf.len() as u64 > MAX_LINE && buf.last() != Some(&b'\n') {
            // Too long to be read as one message: pass over the rest of the line.
            let mut rest = Vec::new();
            loop {
                rest.clear();
                match input.by_ref().take(MAX_LINE).read_until(b'\n', &mut rest) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if rest.last() == Some(&b'\n') => break,
                    Ok(_) => {}
                }
            }
            Some(error_text(None, &fault(INVALID_REQUEST, format!("Invalid Request: a message is at most {MAX_LINE} bytes"))))
        } else {
            match std::str::from_utf8(&buf) {
                Ok(line) if line.trim().is_empty() => None,
                Ok(line) => server.line(line.trim()),
                Err(_) => Some(error_text(None, &fault(PARSE_ERROR, "Parse error: the message is not UTF-8"))),
            }
        };
        if let Some(a) = answer {
            // One message per line; the JSON writer escapes every line break inside a string.
            if writeln!(out, "{a}").and_then(|()| out.flush()).is_err() {
                return 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server::new(None, PathBuf::from("/nowhere/kumi"))
    }

    fn ask(sv: &mut Server, line: &str) -> Json {
        json::parse(&sv.line(line).expect("an answer")).expect("the answer is JSON")
    }

    const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;

    #[test]
    fn a_section_of_the_guide_is_found_by_its_heading() {
        // With nothing asked for: the index of topics, not the guide.
        assert_eq!(guide(None).unwrap(), index());
        assert_eq!(guide(Some("  ")).unwrap(), index());
        assert!(index().len() < 2500 && index().contains("  query ") && index().contains("kumi docs E106"), "{}", index());
        assert_eq!(guide(Some("guide")).unwrap(), GUIDE);
        let loop_ = guide(Some("guide the loop")).unwrap();
        assert!(loop_.starts_with("## The loop\n") && loop_.contains("kumi new invoices/void"), "{loop_}");
        // A section ends where the next heading of its level begins; a line in a code block is not one.
        assert!(!loop_.contains("## spec.toml") && loop_.contains("# edit spec.toml"), "{loop_}");
        // A heading's own subsections come with it.
        let spec = guide(Some("guide spec.toml")).unwrap();
        assert!(spec.starts_with("## spec.toml\n") && spec.contains("### Queries") && !spec.contains("## body.rs"), "{spec}");
        // Part of a heading is enough when it fits one.
        assert!(guide(Some("guide live")).unwrap().starts_with("### Live pages\n"));
        let contents = guide(Some("contents")).unwrap();
        assert!(contents.contains("  The loop\n") && contents.contains("    Queries\n") && !contents.contains("edit spec.toml"), "{contents}");
        let none = guide(Some("guide no such thing")).unwrap_err();
        assert!(none.contains("has no section `no such thing`") && none.contains("  The loop\n"), "{none}");
        let several = guide(Some("guide s")).unwrap_err();
        assert!(several.contains("headings of the guide") && several.contains("name one of them in full"), "{several}");
    }

    #[test]
    fn a_topic_and_a_code_are_found_by_name_and_nothing_long_comes_back_unasked() {
        let query = guide(Some("query")).unwrap();
        assert!(query.starts_with("## query: add a query\n") && query.contains("returns = \"one?\"") && !query.contains("<!--"), "{query}");
        // Other words for the same task find it, in any case; the old heading does too.
        for word in ["queries", "Query", "add a query", "sql"] {
            assert_eq!(guide(Some(word)).unwrap(), query, "{word}");
        }
        assert!(guide(Some("Live pages")).unwrap().starts_with("## live: "));
        let code = guide(Some("e106")).unwrap();
        assert!(code.starts_with("## E106\n") && code.contains("Before:") && code.contains("After:") && !code.contains("## E107"), "{code}");
        let unknown = format!("E{}", 999);
        assert!(guide(Some(&unknown)).unwrap_err().contains("there is no diagnostic"));
        // A word that is neither is refused with the index, not answered with a section.
        let none = guide(Some("no such thing")).unwrap_err();
        assert!(none.contains("there is no topic `no such thing`") && none.contains("  query ") && none.len() < 3000, "{none}");
        // No topic's name or other word names two topics.
        let all = topics();
        for t in &all {
            for word in std::iter::once(&t.name).chain(&t.also) {
                let owners = all.iter().filter(|o| o.name == *word || o.also.contains(word)).count();
                assert_eq!(owners, 1, "`{word}` finds {owners} topics");
            }
        }
    }

    #[test]
    fn every_tool_has_a_name_a_client_accepts_and_a_schema_that_is_an_object() {
        for t in TOOLS {
            assert!(!t.name.is_empty() && t.name.len() <= 128 && t.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)), "{}", t.name);
            let j = tool_json(t, true);
            assert_eq!(j.get("inputSchema").and_then(|x| x.get("type")).and_then(Json::as_str), Some("object"));
            assert_eq!(j.get("outputSchema").is_some(), t.command);
            // A version without structured results gets neither a title nor an output schema.
            let old = tool_json(t, false);
            assert!(old.get("title").is_none() && old.get("outputSchema").is_none());
        }
        let names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            [
                "docs",
                "routes",
                "show",
                "impact",
                "graph",
                "check",
                "test",
                "verify",
                "new",
                "replay",
                "migrate_status",
                "components",
                "add",
                "component_status"
            ]
        );
    }

    #[test]
    fn a_request_says_its_version_or_follows_a_handshake() {
        let mut sv = server();
        // Neither: refused, with the versions there are.
        let r = ask(&mut sv, r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
        assert_eq!(r.get("error").and_then(|e| e.get("code")).and_then(Json::as_int), Some(INVALID_PARAMS));
        assert!(r.to_text().contains("2026-07-28") && r.to_text().contains("2025-11-25"), "{}", r.to_text());
        // The current protocol, with no handshake.
        let r = ask(&mut sv, &format!(r#"{{"jsonrpc":"2.0","id":"a","method":"server/discover","params":{{{META}}}}}"#));
        let result = r.get("result").expect("a result");
        assert_eq!(r.get("id"), Some(&s("a")));
        assert_eq!(result.get("resultType").and_then(Json::as_str), Some("complete"));
        assert_eq!(result.get("supportedVersions"), Some(&Server::supported()));
        assert_eq!(result.get("capabilities"), Some(&obj(vec![("tools", obj(vec![]))])));
        assert_eq!(result.get("cacheScope").and_then(Json::as_str), Some("public"));
        assert!(result.get("ttlMs").and_then(Json::as_int).is_some_and(|t| t >= 0));
        assert_eq!(result.get("_meta").and_then(|m| m.get(META_SERVER)).and_then(|i| i.get("name")).and_then(Json::as_str), Some("kumi"));
        let r = ask(&mut sv, &format!(r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{{{META}}}}}"#));
        let result = r.get("result").expect("a result");
        assert!(matches!(result.get("tools"), Some(Json::Arr(t)) if t.len() == TOOLS.len()));
        assert!(result.get("resultType").is_some() && result.get("ttlMs").is_some() && result.get("cacheScope").is_some());
        // A version this server does not have, and a request without the client's capabilities.
        let r = ask(
            &mut sv,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1900-01-01","io.modelcontextprotocol/clientCapabilities":{}}}}"#,
        );
        let e = r.get("error").expect("an error");
        assert_eq!(e.get("code").and_then(Json::as_int), Some(UNSUPPORTED_VERSION));
        assert_eq!(e.get("data").and_then(|d| d.get("requested")).and_then(Json::as_str), Some("1900-01-01"));
        assert_eq!(e.get("data").and_then(|d| d.get("supported")), Some(&Server::supported()));
        let r = ask(&mut sv, r#"{"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#);
        assert_eq!(r.get("error").and_then(|e| e.get("code")).and_then(Json::as_int), Some(INVALID_PARAMS));
        // What the handshake versions had and this one dropped is not a method here.
        let r = ask(&mut sv, &format!(r#"{{"jsonrpc":"2.0","id":5,"method":"ping","params":{{{META}}}}}"#));
        assert_eq!(r.get("error").and_then(|e| e.get("code")).and_then(Json::as_int), Some(METHOD_NOT_FOUND));
    }

    #[test]
    fn a_handshake_agrees_on_a_version_the_server_has() {
        for (asked, agreed) in
            [("2025-11-25", "2025-11-25"), ("2025-06-18", "2025-06-18"), ("2024-11-05", "2024-11-05"), ("2026-07-28", "2025-11-25"), ("1.0.0", "2025-11-25")]
        {
            let mut sv = server();
            let r = ask(
                &mut sv,
                &format!(
                    r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"{asked}","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#
                ),
            );
            let result = r.get("result").expect("a result");
            assert_eq!(result.get("protocolVersion").and_then(Json::as_str), Some(agreed), "asked {asked}");
            assert_eq!(result.get("serverInfo").and_then(|i| i.get("name")).and_then(Json::as_str), Some("kumi"));
            assert!(result.get("resultType").is_none());
            assert!(sv.line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
            assert_eq!(ask(&mut sv, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).get("result"), Some(&obj(vec![])));
            let list = ask(&mut sv, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#);
            let result = list.get("result").expect("a result");
            // The handshake versions know no result type and no caching hints.
            assert!(result.get("resultType").is_none() && result.get("ttlMs").is_none() && result.get("_meta").is_none());
            let Some(Json::Arr(tools)) = result.get("tools") else { panic!("no tools") };
            assert_eq!(tools[2].get("outputSchema").is_some(), agreed >= FIRST_STRUCTURED, "agreed {agreed}");
        }
        // Without a version there is nothing to agree on.
        let r = ask(&mut server(), r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        assert_eq!(r.get("error").and_then(|e| e.get("code")).and_then(Json::as_int), Some(INVALID_PARAMS));
    }

    #[test]
    fn what_is_not_a_request_is_refused_by_the_rule_it_breaks() {
        let mut sv = server();
        let code = |r: &Json| r.get("error").and_then(|e| e.get("code")).and_then(Json::as_int);
        // Not JSON: there is no id to answer to.
        let r = ask(&mut sv, "{\"jsonrpc\":\"2.0\",\"id\":1,");
        assert_eq!(code(&r), Some(PARSE_ERROR));
        assert!(r.get("id").is_none());
        for (line, want, id) in [
            ("42", INVALID_REQUEST, None),
            ("[]", INVALID_REQUEST, None),
            (r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, INVALID_REQUEST, None),
            (r#"{"id":7,"method":"ping"}"#, INVALID_REQUEST, Some(Json::Int(7))),
            (r#"{"jsonrpc":"2.0","id":7}"#, INVALID_REQUEST, Some(Json::Int(7))),
            (r#"{"jsonrpc":"2.0","id":7,"method":5}"#, INVALID_REQUEST, Some(Json::Int(7))),
            (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, INVALID_REQUEST, None),
            (r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#, INVALID_REQUEST, None),
            (r#"{"jsonrpc":"2.0","id":7,"method":"ping","params":[1]}"#, INVALID_PARAMS, Some(Json::Int(7))),
        ] {
            let r = ask(&mut sv, line);
            assert_eq!(code(&r), Some(want), "{line}");
            assert_eq!(r.get("id").cloned(), id, "{line}");
        }
        // A notification and an answer get no answer, whatever they say.
        for line in [
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#,
            r#"{"jsonrpc":"2.0","method":"no/such"}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        ] {
            assert!(sv.line(line).is_none(), "{line}");
        }
        // Unknown methods and tools, and arguments that are not an object, are protocol errors.
        let call = |sv: &mut Server, rest: &str| ask(sv, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{{META},{rest}}}}}"#));
        assert_eq!(code(&ask(&mut sv, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"resources/list","params":{{{META}}}}}"#))), Some(METHOD_NOT_FOUND));
        let r = call(&mut sv, r#""name":"deploy""#);
        assert_eq!(code(&r), Some(INVALID_PARAMS));
        assert_eq!(r.get("error").and_then(|e| e.get("message")).and_then(Json::as_str), Some("Unknown tool: deploy"));
        assert_eq!(code(&call(&mut sv, r#""name":"check","arguments":[]"#)), Some(INVALID_PARAMS));
        assert_eq!(code(&call(&mut sv, r#""arguments":{}"#)), Some(INVALID_PARAMS));
        assert_eq!(code(&ask(&mut sv, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{{{META},"cursor":"x"}}}}"#))), Some(INVALID_PARAMS));
        // A wrong argument is a failed call, which the model reads and corrects.
        for (rest, says) in [
            (r#""name":"show""#, "`show` needs `script`"),
            (r#""name":"show","arguments":{"script":"--release"}"#, "is not a script"),
            (r#""name":"show","arguments":{"script":7}"#, "`script` must be a string"),
            (r#""name":"new","arguments":{"script":"a/b","kind":"cron"}"#, "unknown kind `cron`"),
            (r#""name":"test","arguments":{"filter":"--fresh"}"#, "is not a filter"),
            (r#""name":"test","arguments":{"fresh":"yes"}"#, "`fresh` must be true or false"),
            (r#""name":"test","arguments":{"quick":1}"#, "`quick` must be true or false"),
            (r#""name":"check","arguments":{"dir":"/"}"#, "`check` has no argument `dir`"),
            (r#""name":"docs","arguments":{"section":"no such thing"}"#, "there is no topic"),
        ] {
            let r = call(&mut sv, rest);
            let result = r.get("result").unwrap_or_else(|| panic!("{rest}: {}", r.to_text()));
            assert_eq!(result.get("isError"), Some(&Json::Bool(true)), "{rest}");
            assert!(result.to_text().contains(says), "{rest}: {}", result.to_text());
        }
        // A tool that needs no command answers without one.
        let r = call(&mut sv, r#""name":"docs","arguments":{"section":"The loop"}"#);
        let result = r.get("result").expect("a result");
        assert_eq!(result.get("isError"), Some(&Json::Bool(false)));
        assert!(result.to_text().contains("## loop: check and test while you write"));
        // An `kumi` that cannot be run is the server's fault, not the caller's.
        assert_eq!(code(&call(&mut sv, r#""name":"check""#)), Some(INTERNAL_ERROR));
    }

    #[test]
    fn several_messages_in_one_are_read_in_the_one_version_that_has_them() {
        let mut sv = server();
        ask(&mut sv, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{}}}"#);
        let r = ask(
            &mut sv,
            r#"[{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"},{"jsonrpc":"2.0","id":3,"method":"tools/list"}]"#,
        );
        let Json::Arr(answers) = r else { panic!("not a list") };
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].get("id"), Some(&Json::Int(2)));
        assert!(answers[1].get("result").and_then(|x| x.get("tools")).is_some());
        // Only notifications: nothing to answer.
        assert!(sv.line(r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#).is_none());
    }

    #[test]
    fn an_answer_is_one_line() {
        let mut sv = server();
        let line = sv.line(&format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{{META},"name":"docs"}}}}"#)).unwrap();
        assert!(!line.contains('\n') && !line.contains('\r'));
        assert!(json::parse(&line).unwrap().to_text().contains("Kumi docs: ask for the small thing"));
    }
}
