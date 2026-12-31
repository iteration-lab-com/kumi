//! A recorded call: what it was given, and the button that runs it again on a copy of the
//! database. Reading the input is reading what a caller sent, so this page is behind the
//! dashboard's sign-in like every other; the button is a POST with the form's token.
use super::ui::{self, e};
use super::{Cx, Fail, Fields};
use crate::db::Val;
use crate::http::Resp;
use crate::json::Json;
use crate::replay_run::{self as replay, Recorded};

/// What a replay came to, as the page shows it: from this process (SQLite) or from what
/// `kumi replay --json` printed (PostgreSQL in development).
struct Shown {
    same: bool,
    status: i64,
    error: Option<String>,
    verdict: String,
    answer: String,
    /// Statement, values, result.
    steps: Vec<(String, String, String)>,
    changed: i64,
}

impl Shown {
    fn of(report: &replay::Report) -> Shown {
        Shown {
            same: report.same(),
            status: report.status as i64,
            error: report.error.clone(),
            verdict: report.verdict(),
            answer: report.answer.clone(),
            steps: report
                .steps
                .iter()
                .map(|s| {
                    (s.sql.split_whitespace().collect::<Vec<_>>().join(" "), s.args.iter().map(replay::shown).collect::<Vec<_>>().join(", "), s.result.clone())
                })
                .collect(),
            changed: report.changed as i64,
        }
    }
    /// From the object `kumi replay --json` prints; a call it did not run is the reason.
    fn read(printed: &str) -> Result<Shown, String> {
        let j = crate::json::parse(printed.trim()).map_err(|_| "`kumi replay` printed no report".to_string())?;
        if j.get("replayed") != Some(&Json::Bool(true)) {
            return Err(j.get("reason").and_then(Json::as_str).unwrap_or("`kumi replay` did not run the call").to_string());
        }
        let text = |j: &Json, key: &str| j.get(key).and_then(Json::as_str).unwrap_or("").to_string();
        let now = j.get("now").cloned().unwrap_or(Json::Null);
        let steps = match j.get("statements") {
            Some(Json::Arr(steps)) => steps
                .iter()
                .map(|s| {
                    let args = match s.get("args") {
                        Some(Json::Arr(args)) => {
                            args.iter().map(|a| a.as_str().map_or_else(|| a.to_text(), |t| format!("'{t}'"))).collect::<Vec<_>>().join(", ")
                        }
                        _ => String::new(),
                    };
                    (text(s, "sql"), args, text(s, "result"))
                })
                .collect(),
            _ => Vec::new(),
        };
        Ok(Shown {
            same: j.get("same_outcome") == Some(&Json::Bool(true)) && j.get("same_answer") != Some(&Json::Bool(false)),
            status: now.get("status").and_then(Json::as_int).unwrap_or(0),
            error: now.get("error").and_then(Json::as_str).map(str::to_string),
            verdict: text(&j, "verdict"),
            answer: text(&j, "answer"),
            steps,
            changed: j.get("rows_changed").and_then(Json::as_int).unwrap_or(0),
        })
    }
}

/// `kumi serve` names the `kumi` it is, and its environment, in `KUMI_REPLAY_BY`
/// (`<program>` or `<program>` tab `<environment>`): the one way this process can have a
/// PostgreSQL schema copied, since the copy needs rights a serving app is not given. A
/// server that was started any other way (a deployed one) has no such thing.
fn by_kumi(cx: &Cx) -> Option<(String, Option<String>)> {
    let named = std::env::var("KUMI_REPLAY_BY").ok().filter(|v| cx.s.cfg.dev && !v.is_empty())?;
    let mut parts = named.splitn(2, '\t');
    Some((parts.next()?.to_string(), parts.next().filter(|name| !name.is_empty()).map(str::to_string)))
}

/// How long `kumi replay` gets: it copies a schema and may build the app first.
const BY_KUMI: std::time::Duration = std::time::Duration::from_secs(180);

/// Have `kumi replay <id> --json` run the call on a copy it makes and drops: `kumi`
/// signs in with its own rights for the copy, in a process of its own, and this server
/// keeps the role it was given. The command is started as from a shell in the app's folder.
fn replay_by_kumi(program: &str, environment: Option<&str>, id: i64) -> Result<Shown, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(program);
    cmd.arg("replay").arg(id.to_string()).arg("--json");
    if let Some(name) = environment {
        cmd.arg("--env").arg(name);
    }
    // What `kumi serve` set for this server is not for that command.
    for set_for_serving in ["KUMI_DEV", "KUMI_DB", "KUMI_SEED", "KUMI_SERVING", "KUMI_FILES", "KUMI_RECORD", "KUMI_CALL_LOG", "KUMI_REPLAY_BY", "KUMI_ADDR"] {
        cmd.env_remove(set_for_serving);
    }
    let mut child =
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("`{program} replay` could not be started: {e}"))?;
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut said = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut said);
            }
            said
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let started = std::time::Instant::now();
    let in_time = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if started.elapsed() < BY_KUMI => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if !in_time {
        return Err(format!("`kumi replay {id}` was not done after {} s and was stopped; run it from the app's folder to see why", BY_KUMI.as_secs()));
    }
    Shown::read(&out).map_err(|why| match err.lines().rev().find(|l| !l.trim().is_empty()) {
        Some(last) if out.trim().is_empty() => format!("{why}: {}", last.trim()),
        _ => why,
    })
}

fn load(cx: &Cx, id: Option<i64>) -> Result<Recorded, Resp> {
    let Some(id) = id.filter(|id| *id > 0) else { return Err(ui::problem(cx, 400, "This page shows one call: its address names the call's id.")) };
    match cx.read(|conn| Ok(replay::load(conn, id))) {
        Ok(Ok(call)) => Ok(call),
        Ok(Err(why)) => Err(ui::problem_at(cx, 404, &why, "/_kumi/scripts", "Back to Scripts")),
        Err(f) => Err(ui::problem(cx, f.status(), f.text())),
    }
}

fn facts(cx: &Cx, call: &Recorded) -> String {
    format!(
        "<p>Call #{} of <a href=\"/_kumi/scripts/view?s={}\">{}</a>, {}: answered {}{}, called by {}.</p>",
        call.id,
        e(&call.script),
        e(&call.script),
        ui::when(cx.now_ms, call.at_ms),
        call.status,
        call.error.as_ref().map(|c| format!(" <code>{}</code>", e(c))).unwrap_or_default(),
        call.actor_id.map_or("nobody signed in".to_string(), |id| format!("user #{id}")),
    )
}

/// The input as it was recorded, field by field. What was left out is shown as left out.
fn input_table(record: &Json) -> String {
    let mut h = String::from("<div class=\"scroll\"><table><tr><th>Field</th><th>Value</th></tr>");
    let mut row = |name: &str, value: String| h.push_str(&format!("<tr><td class=\"m\">{}</td><td class=\"m\">{value}</td></tr>", e(name)));
    for key in ["params", "pairs"] {
        if let Some(Json::Arr(pairs)) = record.get(key) {
            for p in pairs {
                if let Json::Arr(kv) = p
                    && let (Some(k), Some(v)) = (kv.first().and_then(Json::as_str), kv.get(1).and_then(Json::as_str))
                {
                    row(k, e(v));
                }
            }
        }
    }
    if let Some(Json::Obj(fields)) = record.get("json") {
        for (k, v) in fields {
            row(k, e(&v.to_text()));
        }
    }
    // A job's run: the fields of its payload.
    if let Some(Json::Obj(fields)) = record.get("payload") {
        for (k, v) in fields {
            row(k, e(&v.to_text()));
        }
    }
    if let Some(Json::Str(raw)) = record.get("raw") {
        row("the request's body", e(raw));
    }
    if let Some(Json::Arr(lacks)) = record.get("lacks") {
        for l in lacks {
            let why = match l.get("why").and_then(Json::as_str) {
                Some("secret") => "not stored: marked secret".to_string(),
                Some("file") => match (l.get("size").and_then(Json::as_int), l.get("sha256").and_then(Json::as_str)) {
                    (Some(size), Some(hash)) => format!("not stored: a file of {size} bytes, SHA-256 {}", e(hash)),
                    _ => "not stored: a file".to_string(),
                },
                _ => "not stored: the body of a signed webhook".to_string(),
            };
            row(l.get("field").and_then(Json::as_str).unwrap_or("?"), format!("<span class=\"dim\">{why}</span>"));
        }
    }
    h.push_str("</table></div>");
    h
}

/// `GET /_kumi/calls/view?id=<n>`.
pub fn view(cx: &Cx) -> Resp {
    let call = match load(cx, cx.query.int("id")) {
        Ok(call) => call,
        Err(resp) => return resp,
    };
    let mut h = format!("<h1>Call #{}</h1>{}", call.id, facts(cx, &call));
    match call.input.as_deref().map(crate::json::parse) {
        Some(Ok(record)) if record.get("truncated") != Some(&Json::Bool(true)) => {
            h.push_str("<h2>What it was given</h2>");
            h.push_str(&input_table(&record));
            let caller = match record.get("actor") {
                _ if call.kind == "job" => format!("the queue, as job #{}", record.get("job").and_then(Json::as_int).unwrap_or(0)),
                Some(a @ Json::Obj(_)) => {
                    format!("user #{} with role {}", a.get("id").and_then(Json::as_int).unwrap_or(0), e(a.get("role").and_then(Json::as_str).unwrap_or("")))
                }
                _ => "nobody signed in".to_string(),
            };
            h.push_str(&format!("<p>Called by {caller}, with seed {} at {} ms. No cookie and no header is stored.</p>", call.seed.unwrap_or(0), call.at_ms));
        }
        _ => {}
    }
    h.push_str("<h2>Run it again</h2>");
    match replay::refusal(&call) {
        Some(why) => h.push_str(&format!("<p>{}.</p>", e(&why))),
        None if cx.s.app.database == "postgres" && by_kumi(cx).is_none() => h.push_str(&format!(
            "<p>On PostgreSQL the dashboard makes no copy of the database. Run it from the app's folder, against a database that is a copy: \
             <code>kumi replay {} --db postgres://…</code></p>",
            call.id
        )),
        None if cx.s.app.database == "postgres" => h.push_str(&format!(
            "<p>The call runs again with this input, caller, seed and time on a copy of this environment's schema as it is now: \
             <code>kumi replay {}</code> is run for you, makes the copy and drops it after. Nothing in this schema changes, no mail is sent and \
             no job is queued.</p>\
             <form method=\"post\" action=\"/_kumi/calls/replay\">{}<input type=\"hidden\" name=\"id\" value=\"{}\"><button>Replay on a copy</button></form>",
            call.id,
            ui::csrf(cx),
            call.id
        )),
        None => h.push_str(&format!(
            "<p>The call runs again with this input, caller, seed and time on a copy of the database as it is now, made for this and \
             removed after. Nothing in this database changes, no mail is sent and no job is queued.</p>\
             <form method=\"post\" action=\"/_kumi/calls/replay\">{}<input type=\"hidden\" name=\"id\" value=\"{}\"><button>Replay on a copy</button></form>",
            ui::csrf(cx),
            call.id
        )),
    }
    ui::page(cx, "scripts", &format!("Call #{}", call.id), &h)
}

/// `POST /_kumi/calls/replay`: run the call again on a copy, and show what it came to.
pub fn run(cx: &Cx, form: &Fields) -> Resp {
    let call = match load(cx, form.int("id")) {
        Ok(call) => call,
        Err(resp) => return resp,
    };
    let back = format!("/_kumi/calls/view?id={}", call.id);
    let done = (|| -> Result<Shown, Fail> {
        if let Some(why) = replay::refusal(&call) {
            return Err(Fail::Refused(why));
        }
        if cx.s.app.database == "postgres" {
            // A serving app's role may not make a schema. Under `kumi serve`, `kumi`
            // makes the copy; a server that was given its database (a deployed one) makes none.
            let Some((program, environment)) = by_kumi(cx) else {
                return Err(Fail::Refused("on PostgreSQL the dashboard makes no copy of the database: run `kumi replay` against a copy".into()));
            };
            return replay_by_kumi(&program, environment.as_deref(), call.id).map_err(Fail::Refused);
        }
        // A copy of the database as it is at this moment, in a file of its own.
        let copy = std::env::temp_dir().join(format!("kumi-replay-{}-{:016x}.db", std::process::id(), crate::run::fresh_seed()));
        let shown = copy.to_string_lossy().into_owned();
        let remove = || {
            for ext in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{shown}{ext}"));
            }
        };
        if let Err(f) = cx.read(|conn| Ok(conn.exec("VACUUM INTO ?1", &[Val::Text(shown.clone())])?)) {
            remove();
            return Err(f);
        }
        let report = crate::sqlite::Sqlite::open(&shown).map_err(|e| e.0).and_then(|mut conn| replay::run(cx.s.app, &mut conn, &call));
        remove();
        report.map(|r| Shown::of(&r)).map_err(Fail::Refused)
    })();
    let report = match done {
        Ok(report) => report,
        Err(f) => return ui::problem_at(cx, f.status(), f.text(), &back, "Back to the call"),
    };
    let mut h = format!("<h1>Call #{} again</h1>{}", call.id, facts(cx, &call));
    h.push_str(&format!(
        "<p>{} On the copy it answered {}{}: <strong>{}</strong>.</p>",
        if report.same { ui::badge("ok", "same") } else { ui::badge("bad", "differs") },
        report.status,
        report.error.as_ref().map(|c| format!(" <code>{}</code>", e(c))).unwrap_or_default(),
        e(&report.verdict)
    ));
    h.push_str(&format!("<h2>Answer</h2><pre>{}</pre>", e(&report.answer)));
    h.push_str(&format!(
        "<h2>Statements</h2><p>{} statements changed {} rows on the copy. The copy is removed; this database is as it was.</p>",
        report.steps.len(),
        report.changed
    ));
    if !report.steps.is_empty() {
        h.push_str("<div class=\"scroll\"><table><tr><th>Statement</th><th>With</th><th>Result</th></tr>");
        for (sql, args, result) in &report.steps {
            h.push_str(&format!("<tr><td class=\"m\">{}</td><td class=\"m\">{}</td><td>{}</td></tr>", e(sql), e(args), e(result)));
        }
        h.push_str("</table></div>");
    }
    h.push_str(&format!("<p><a href=\"{back}\">Back to the call</a></p>"));
    ui::page(cx, "scripts", &format!("Call #{} again", call.id), &h)
}
