//! Recording a call's input, and running the call again.
//!
//! A script's call is decided by what it is given: its input, who calls, the call's seed
//! and time, and the rows it reads. The call log (`calls.rs`) has columns for the seed and
//! the input; this module fills them, when the server is told to (`KUMI_RECORD`), and
//! runs a recorded call again on another database (`run`), in a transaction that is rolled
//! back, saying what it did there and whether it ended as it did the first time.
//!
//! What is never written down: an input the spec marks `secret = true`, the bytes of a
//! file (its size, type and hash are), the session cookie (the caller's id and role are),
//! any header, and the body of a signed webhook unless its script says `record = true`.
//! What was left out is named in the record, and a call that lacks something is not run
//! again: it is refused with the names, never run with a guess.
use crate::db::{Conn, DbError, Val};
use crate::http::{Req, Resp};
use crate::json::Json;
use crate::run::Actor;
use crate::server::Route;
use std::sync::OnceLock;

#[cfg(not(kumi_split_cold))]
pub use crate::replay_run::*;

/// When a call's input is recorded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Off,
    /// Calls that ended in an internal error or a panic.
    Errors,
    All,
}

/// What a recording may cost: `KUMI_RECORD_BYTES` per call, `KUMI_RECORD_DAYS` of age.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub mode: Mode,
    pub max_bytes: usize,
    pub days: i64,
}

/// The default for `KUMI_RECORD_BYTES`.
pub const DEFAULT_BYTES: usize = 64 * 1024;
/// The default for `KUMI_RECORD_DAYS`.
pub const DEFAULT_DAYS: i64 = 7;

/// `KUMI_RECORD`, `KUMI_RECORD_BYTES` and `KUMI_RECORD_DAYS` as they are written.
/// `Err` names the setting that cannot be read: a server does not start guessing whether
/// it records what callers send.
pub fn settings(record: Option<&str>, bytes: Option<&str>, days: Option<&str>) -> Result<Limits, String> {
    let mode = match record.map(str::trim) {
        None | Some("" | "off") => Mode::Off,
        Some("errors") => Mode::Errors,
        Some("all") => Mode::All,
        Some(other) => return Err(format!("KUMI_RECORD must be off, errors or all, and is {other:?}")),
    };
    let number = |name: &str, v: Option<&str>, default: i64, least: i64| match v.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(default),
        Some(v) => v.parse::<i64>().ok().filter(|n| *n >= least).ok_or_else(|| format!("{name} must be a whole number from {least}, and is {v:?}")),
    };
    Ok(Limits {
        mode,
        max_bytes: number("KUMI_RECORD_BYTES", bytes, DEFAULT_BYTES as i64, 1)? as usize,
        days: number("KUMI_RECORD_DAYS", days, DEFAULT_DAYS, 0)?,
    })
}

static LIMITS: OnceLock<Limits> = OnceLock::new();

/// The process's settings, read from the environment once. A setting that cannot be read
/// counts as off here; a server refuses to start over it first (`check_settings`).
pub fn limits() -> Limits {
    *LIMITS.get_or_init(|| {
        let var = |name: &str| std::env::var(name).ok();
        settings(var("KUMI_RECORD").as_deref(), var("KUMI_RECORD_BYTES").as_deref(), var("KUMI_RECORD_DAYS").as_deref()).unwrap_or(Limits {
            mode: Mode::Off,
            max_bytes: DEFAULT_BYTES,
            days: DEFAULT_DAYS,
        })
    })
}

/// Called by a server at start: `Err` for a setting that cannot be read.
pub fn check_settings() -> Result<Limits, String> {
    let var = |name: &str| std::env::var(name).ok();
    settings(var("KUMI_RECORD").as_deref(), var("KUMI_RECORD_BYTES").as_deref(), var("KUMI_RECORD_DAYS").as_deref())
}

/// What a script's spec says about recording: the script, `record` (-1 when the spec does
/// not say, 0 for `false`, 1 for `true`), and its inputs marked `secret = true`.
pub type Declared = (&'static str, i8, &'static [&'static str]);

static DECLARED: OnceLock<&'static [Declared]> = OnceLock::new();

/// Called by a generated `main` before the server starts.
pub fn declare(declared: &'static [Declared]) -> Result<(), String> {
    let _ = DECLARED.set(declared);
    Ok(())
}

fn declared(script: &str) -> (i8, &'static [&'static str]) {
    DECLARED.get().and_then(|d| d.iter().find(|(name, _, _)| *name == script)).map_or((-1, &[]), |(_, record, secret)| (*record, *secret))
}

/// Whether the input of this call of `script` is to be recorded, by the setting, by how the
/// call ended (`error` is its error code) and by what the script's spec says.
pub fn wanted(mode: Mode, script: &str, error: Option<&str>) -> bool {
    let internal = matches!(error, Some("internal" | "panic"));
    match mode {
        Mode::Off => false,
        _ if declared(script).0 == 0 => false,
        Mode::Errors => internal,
        Mode::All => true,
    }
}

/// Whether this run of the job `script` is recorded: under `errors` a run that failed,
/// whatever its error; under `all` every run; never a job whose spec says `record = false`.
pub fn wanted_job(mode: Mode, script: &str, failed: bool) -> bool {
    match mode {
        Mode::Off => false,
        _ if declared(script).0 == 0 => false,
        Mode::Errors => failed,
        Mode::All => true,
    }
}

/// The record of one run of a job: the id of its row in the queue and its payload as it
/// was queued. A job's input holds no secret (a spec cannot mark one, `E080`), no file and
/// no header: nothing is left out. The run is recorded with its payload, so running it
/// again does not need the queue's row, which is gone once the job is done or deleted.
#[cold]
#[inline(never)]
pub fn record_of_job(id: i64, payload: &str, max_bytes: usize) -> String {
    let payload = crate::json::parse(payload).unwrap_or(Json::Null);
    let whole = obj(vec![("v", Json::Int(1)), ("job", Json::Int(id)), ("payload", payload), ("lacks", Json::Arr(Vec::new()))]).to_text();
    if whole.len() > max_bytes {
        return obj(vec![("v", Json::Int(1)), ("truncated", Json::Bool(true)), ("bytes", Json::Int(whole.len() as i64))]).to_text();
    }
    whole
}

fn obj(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn text(s: &str) -> Json {
    Json::Str(s.to_string())
}

fn pairs_json(pairs: &[(String, String)]) -> Json {
    Json::Arr(pairs.iter().map(|(k, v)| Json::Arr(vec![text(k), text(v)])).collect())
}

/// The record of one call: what it was given, with what must not be stored left out and
/// named, and the hash of what it answered. `max_bytes` is the most a record may take; a
/// larger one is replaced by a note of its size, and such a call cannot be run again.
#[cold]
#[inline(never)]
pub fn record_of(route: &Route, req: &Req, actor: Option<&Actor>, answer: &[u8], max_bytes: usize) -> String {
    let (record, secret) = declared(route.script);
    let files: Vec<String> = crate::files::fields_of(route.script).into_iter().map(|(name, _, _)| name).collect();
    // A place inside a field is the field's: `lines[0].sku` belongs to `lines`.
    let field_of = |name: &str| name.split(['.', '[']).next().unwrap_or(name).to_string();
    let is_secret = |name: &str| secret.contains(&field_of(name).as_str());
    let mut lacks: Vec<Json> = Vec::new();
    let mut lack = |field: &str, why: &str, more: Vec<(&str, Json)>| {
        if !lacks.iter().any(|l| l.get("field").and_then(Json::as_str) == Some(field)) {
            let mut fields = vec![("field", text(field)), ("why", text(why))];
            fields.extend(more);
            lacks.push(obj(fields));
        }
    };
    let mut params = Vec::new();
    for (name, value) in &req.params {
        if is_secret(name) { lack(name, "secret", Vec::new()) } else { params.push((name.to_string(), value.clone())) }
    }
    // The fields of the query string and of a form, in the order they came.
    let mut pairs = Vec::new();
    let mut given = crate::http::pairs(&req.query).unwrap_or_default();
    if !req.is_json() {
        given.extend(std::str::from_utf8(&req.body).ok().and_then(|b| crate::http::pairs(b).ok()).unwrap_or_default());
    }
    for (name, value) in given {
        if is_secret(&name) { lack(&field_of(&name), "secret", Vec::new()) } else { pairs.push((name, value)) }
    }
    // A file that came as a part of a form: what it was, never its bytes.
    for upload in &req.uploads {
        lack(
            &upload.field,
            "file",
            vec![("name", text(&crate::files::display_name(&upload.name))), ("size", Json::Int(upload.size as i64)), ("sha256", text(&upload.sha256))],
        );
    }
    let hook = crate::webhook::of(route.script).is_some();
    let (mut json, mut raw) = (Json::Null, Json::Null);
    if hook {
        // A signed webhook's body is its sender's. It is kept only where the script says so,
        // and then as it came: the script reads it by path (`cx.payload`).
        match record {
            1 => raw = text(&String::from_utf8_lossy(&req.body)),
            _ => lack("payload", "webhook", Vec::new()),
        }
    } else if req.is_json()
        && let Some(Json::Obj(fields)) = std::str::from_utf8(&req.body).ok().and_then(|b| crate::json::parse(b).ok())
    {
        let mut kept = Vec::new();
        for (name, value) in fields {
            if is_secret(&name) {
                lack(&name, "secret", Vec::new());
            } else if files.contains(&name) && !matches!(value, Json::Null) {
                // A file inside a JSON body (base64): its place is noted, its bytes are not kept.
                lack(&name, "file", Vec::new());
            } else {
                kept.push((name, value));
            }
        }
        json = Json::Obj(kept);
    }
    let whole = obj(vec![
        ("v", Json::Int(1)),
        ("method", text(&req.method)),
        ("params", pairs_json(&params)),
        ("pairs", pairs_json(&pairs)),
        ("json", json),
        ("raw", raw),
        (
            "actor",
            actor.map_or(Json::Null, |a| {
                let mut fields = vec![("id", Json::Int(a.id)), ("role", text(&a.role))];
                if !a.sub.is_empty() {
                    fields.push(("sub", text(&a.sub)));
                }
                // A call made with an API key is made with one again, and by the same one.
                if a.by_key {
                    fields.push(("key", a.key_id.as_deref().map_or(Json::Bool(true), text)));
                }
                obj(fields)
            }),
        ),
        ("html", Json::Bool(req.wants_html())),
        ("lacks", Json::Arr(lacks)),
        ("answer", text(&crate::sha::hex(&crate::sha::sha256(answer)))),
    ])
    .to_text();
    if whole.len() > max_bytes {
        return obj(vec![("v", Json::Int(1)), ("truncated", Json::Bool(true)), ("bytes", Json::Int(whole.len() as i64))]).to_text();
    }
    whole
}

/// Say in an error answer which call it was and how to run it again (development mode):
/// a header for any caller, a sentence at the end of an error page, two fields in a JSON
/// error. What the call answered is recorded as it was before this.
pub fn name_the_call(resp: &mut Resp, id: i64) {
    let command = format!("kumi replay {id}");
    resp.headers.push(("x-kumi-call".to_string(), id.to_string()));
    if resp.ctype.starts_with("text/html") {
        let hint = format!(
            "<p style=\"font: 14px/1.5 system-ui, sans-serif; margin: 2rem; color: #555\">Development mode: this call was recorded as #{id}. Run it again, with the same input, seed and time, on a copy of the database: <code>{command}</code></p>"
        );
        let page = String::from_utf8_lossy(&resp.body).into_owned();
        resp.body = match page.rfind("</body>") {
            Some(at) => format!("{}{hint}{}", &page[..at], &page[at..]),
            None => format!("{page}{hint}"),
        }
        .into_bytes();
    } else if resp.ctype.starts_with("application/json") && resp.body.last() == Some(&b'}') && resp.body.len() > 2 {
        resp.body.pop();
        resp.body.extend_from_slice(format!(",\"call\":{id},\"replay\":\"{command}\"}}").as_bytes());
    }
}

/// What the server says of recording when it starts, for whoever reads its first lines.
pub fn start_line(limits: Limits) -> String {
    match limits.mode {
        Mode::Off => "recording: off (KUMI_RECORD=errors or all records the input of calls, so that kumi replay can run them again)".to_string(),
        Mode::Errors => format!(
            "recording: errors (the input of calls that end in an internal error, kept {} days; kumi replay <call id> runs one again; KUMI_RECORD=off turns it off)",
            limits.days
        ),
        Mode::All => {
            format!("recording: all (the input of every call, kept {} days; kumi replay <call id> runs one again; KUMI_RECORD=off turns it off)", limits.days)
        }
    }
}

/// Forget the recorded input of calls that began before `before_ms`. The rows of the log
/// stay (they are held to their own number, `KUMI_CALL_LOG_ROWS`). Returns how many.
#[cold]
#[inline(never)]
pub fn sweep(conn: &mut dyn Conn, before_ms: i64) -> Result<u64, DbError> {
    conn.exec("UPDATE kumi_calls SET input = NULL, seed = NULL WHERE input IS NOT NULL AND at_ms < ?1", &[Val::Int(before_ms)])
}

thread_local! {
    /// Set while a call is being run again on this thread.
    static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True while this thread runs a recorded call again: nothing may leave the server then
/// (`outbound` answers a request as its host declares for tests instead of sending it).
pub fn running() -> bool {
    RUNNING.with(|r| r.get())
}

/// Run `f` as a replay runs a call: with nothing leaving this thread.
pub fn sending_nothing<T>(f: impl FnOnce() -> T) -> T {
    RUNNING.with(|r| r.set(true));
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    RUNNING.with(|r| r.set(false));
    out.unwrap_or_else(|p| std::panic::resume_unwind(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_are_read_or_named() {
        assert_eq!(settings(None, None, None), Ok(Limits { mode: Mode::Off, max_bytes: DEFAULT_BYTES, days: DEFAULT_DAYS }));
        assert_eq!(settings(Some("off"), None, None).map(|l| l.mode), Ok(Mode::Off));
        assert_eq!(settings(Some(" errors "), Some("100"), Some("0")), Ok(Limits { mode: Mode::Errors, max_bytes: 100, days: 0 }));
        assert_eq!(settings(Some("all"), None, None).map(|l| l.mode), Ok(Mode::All));
        for (record, bytes, days, named) in
            [(Some("yes"), None, None, "KUMI_RECORD"), (Some("all"), Some("0"), None, "KUMI_RECORD_BYTES"), (None, None, Some("soon"), "KUMI_RECORD_DAYS")]
        {
            assert!(settings(record, bytes, days).is_err_and(|e| e.starts_with(named)), "{named}");
        }
    }

    #[test]
    fn when_a_call_is_recorded() {
        // No script has said anything here: the setting and the call's end decide.
        assert!(!wanted(Mode::Off, "a/b", Some("panic")));
        assert!(wanted(Mode::Errors, "a/b", Some("panic")) && wanted(Mode::Errors, "a/b", Some("internal")));
        assert!(!wanted(Mode::Errors, "a/b", None) && !wanted(Mode::Errors, "a/b", Some("not_found")));
        assert!(wanted(Mode::All, "a/b", None) && wanted(Mode::All, "a/b", Some("not_found")));
    }

    #[test]
    fn a_call_without_what_it_needs_is_refused_with_the_reason() {
        let call = |kind: &str, seed: Option<i64>, input: Option<&str>| Recorded {
            id: 4,
            at_ms: 0,
            kind: kind.into(),
            script: "notes/add".into(),
            actor_id: None,
            status: 500,
            error: Some("internal".into()),
            seed,
            input: input.map(str::to_string),
        };
        let whole = r#"{"v":1,"method":"POST","params":[],"pairs":[],"json":{},"raw":null,"actor":null,"html":false,"lacks":[],"answer":""}"#;
        assert_eq!(refusal(&call("http", Some(1), Some(whole))), None);
        assert_eq!(refusal(&call("job", Some(1), Some(r#"{"v":1,"job":3,"payload":{"id":1},"lacks":[]}"#))), None);
        assert!(refusal(&call("job", None, None)).unwrap().contains("was logged without its payload"));
        assert!(refusal(&call("http", None, None)).unwrap().contains("KUMI_RECORD"));
        assert!(refusal(&call("http", Some(1), Some(r#"{"v":1,"truncated":true,"bytes":70000}"#))).unwrap().contains("70000 bytes"));
        assert!(refusal(&call("http", Some(1), Some(r#"{"v":2}"#))).unwrap().contains("does not know"));
        let lacking = whole.replace(r#""lacks":[]"#, r#""lacks":[{"field":"password","why":"secret"},{"field":"doc","why":"file","size":3}]"#);
        let why = refusal(&call("http", Some(1), Some(&lacking))).unwrap();
        assert!(why.contains("password (marked secret, never stored), doc (a file: its bytes are not stored)") && why.contains("Nothing is guessed"), "{why}");
    }

    /// Recorded input has an age it may not pass: older than that, the input and the seed
    /// go, and the row of the log stays as any row of it.
    #[test]
    fn input_past_its_days_is_forgotten_and_its_row_stays() {
        let mut c = crate::sqlite::Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(crate::db::Dialect::Sqlite)).unwrap();
        let day = 86_400_000;
        for (at, input) in [(day, Some("{\"v\":1}")), (3 * day, Some("{\"v\":1}")), (9 * day, Some("{\"v\":1}")), (2 * day, None)] {
            c.exec(
                "INSERT INTO kumi_calls (at_ms, kind, script, status, micros, seed, input) VALUES (?1, 'http', 'a/b', 200, 5, ?2, ?3)",
                &[Val::Int(at), input.map(|_| 7i64).into(), input.map(str::to_string).into()],
            )
            .unwrap();
        }
        // It is day ten, and input is kept seven days: what began before day three goes.
        assert_eq!(sweep(&mut c, 10 * day - 7 * day), Ok(1));
        let left = c.query("SELECT at_ms, seed, input FROM kumi_calls ORDER BY id", &[]).unwrap();
        assert_eq!(left.len(), 4, "the rows stay");
        assert_eq!(left[0], [Val::Int(day), Val::Null, Val::Null]);
        assert_eq!(left[1][1..], [Val::Int(7), Val::Text("{\"v\":1}".into())]);
        assert_eq!(left[2][1..], [Val::Int(7), Val::Text("{\"v\":1}".into())]);
        // Nothing more to forget; and with no days at all, everything goes.
        assert_eq!(sweep(&mut c, 3 * day), Ok(0));
        assert_eq!(sweep(&mut c, 10 * day), Ok(2));
        assert!(refusal(&load(&mut c, 2).unwrap()).unwrap().contains("was logged without its input"));
    }

    #[test]
    fn fields_are_written_as_a_form_writes_them() {
        assert_eq!(encode(&[("lines[0].sku".into(), "a b&c".into()), ("n".into(), "1".into())]), "lines%5B0%5D.sku=a%20b%26c&n=1");
        assert_eq!(crate::http::pairs(&encode(&[("k".into(), "é=1".into())])).unwrap(), [("k".to_string(), "é=1".to_string())]);
    }
}
