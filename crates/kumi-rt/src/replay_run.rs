//! Cold-path execution of recorded calls (`kumi replay` and the dashboard's Replays tab).
//! Compiled into the size-optimized `kumi_rt_cold` library during release builds.
use crate::db::{Conn, DbError, Val};
use crate::http::Req;
use crate::json::Json;
use crate::run::{Actor, Env};
use crate::server::{App, Config, MakeBackend, Route, Seg};

fn obj(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn text(s: &str) -> Json {
    Json::Str(s.to_string())
}

/// A call as the log has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub id: i64,
    pub at_ms: i64,
    pub kind: String,
    pub script: String,
    pub actor_id: Option<i64>,
    pub status: u16,
    pub error: Option<String>,
    pub seed: Option<i64>,
    pub input: Option<String>,
}

/// The call `id` of the log in `conn`'s database.
#[cold]
#[inline(never)]
pub fn load(conn: &mut dyn Conn, id: i64) -> Result<Recorded, String> {
    let rows = conn
        .query("SELECT at_ms, kind, script, actor_id, status, error, seed, input FROM kumi_calls WHERE id = ?1", &[Val::Int(id)])
        .map_err(|e| format!("the call log cannot be read: {}", e.0))?;
    let Some(r) = rows.first() else { return Err(format!("the call log has no call {id}: it holds a bounded number of rows, and the oldest go first")) };
    let int = |i: usize| if let Some(Val::Int(n)) = r.get(i) { Some(*n) } else { None };
    let txt = |i: usize| if let Some(Val::Text(s)) = r.get(i) { Some(s.clone()) } else { None };
    Ok(Recorded {
        id,
        at_ms: int(0).unwrap_or(0),
        kind: txt(1).unwrap_or_default(),
        script: txt(2).unwrap_or_default(),
        actor_id: int(3),
        status: int(4).unwrap_or(0) as u16,
        error: txt(5),
        seed: int(6),
        input: txt(7),
    })
}

/// What a record lacks, as a person reads it: `password (secret), doc (a file)`.
pub fn lacks_of(record: &Json) -> Vec<String> {
    let Some(Json::Arr(lacks)) = record.get("lacks") else { return Vec::new() };
    lacks
        .iter()
        .map(|l| {
            let field = l.get("field").and_then(Json::as_str).unwrap_or("?");
            match l.get("why").and_then(Json::as_str) {
                Some("secret") => format!("{field} (marked secret, never stored)"),
                Some("file") => format!("{field} (a file: its bytes are not stored)"),
                Some("webhook") => "the request's body (a signed webhook's, stored only when its script says record = true)".to_string(),
                _ => field.to_string(),
            }
        })
        .collect()
}

/// Why `call` cannot be run again, when it cannot: a sentence.
pub fn refusal(call: &Recorded) -> Option<String> {
    let (Some(input), Some(_)) = (&call.input, call.seed) else {
        if call.kind == "job" {
            return Some(format!(
                "run {} of the job `{}` was logged without its payload: the server records a job's failed runs when it is started with KUMI_RECORD=errors (every run with KUMI_RECORD=all), not for a job whose spec says record = false, and for KUMI_RECORD_DAYS days. A job that was given up on is run again from the dashboard's Jobs page",
                call.id, call.script
            ));
        }
        return Some(format!(
            "call {} of `{}` was logged without its input: the server records input only when it is started with KUMI_RECORD=errors or KUMI_RECORD=all, not for a script whose spec says record = false, and for KUMI_RECORD_DAYS days",
            call.id, call.script
        ));
    };
    let Ok(record) = crate::json::parse(input) else { return Some(format!("the recorded input of call {} cannot be read", call.id)) };
    if record.get("truncated") == Some(&Json::Bool(true)) {
        let bytes = record.get("bytes").and_then(Json::as_int).unwrap_or(0);
        return Some(format!("the input of call {} was {bytes} bytes, more than a recording may hold (KUMI_RECORD_BYTES): it was not stored", call.id));
    }
    if record.get("v") != Some(&Json::Int(1)) {
        return Some(format!("the input of call {} was recorded in a form this build does not know", call.id));
    }
    let lacks = lacks_of(&record);
    if !lacks.is_empty() {
        return Some(format!("call {} cannot be run again: its recorded input lacks {}. Nothing is guessed in its place", call.id, lacks.join(", ")));
    }
    None
}

/// A call that was not run again, as `kumi replay --json` prints it: why, and what its
/// record lacks (each with the field and the reason: `secret`, `file`, `webhook`).
#[cold]
#[inline(never)]
pub fn refused_json(id: i64, why: &str, call: Option<&Recorded>) -> String {
    let left_out = call
        .and_then(|c| c.input.as_deref())
        .and_then(|i| crate::json::parse(i).ok())
        .and_then(|record| record.get("lacks").cloned())
        .unwrap_or(Json::Arr(Vec::new()));
    let mut fields = vec![("call", Json::Int(id)), ("replayed", Json::Bool(false)), ("reason", text(why)), ("left_out", left_out)];
    if let Some(c) = call {
        fields.insert(1, ("script", text(&c.script)));
    }
    obj(fields).to_text()
}

/// One thing the call did to the database.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub sql: String,
    pub args: Vec<Val>,
    /// `3 rows`, `1 row changed`, `id 7`, or the database's refusal.
    pub result: String,
}

/// What running a call again came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub call: Recorded,
    pub status: u16,
    pub error: Option<String>,
    /// The beginning of what the call answered.
    pub answer: String,
    /// Whether the answer is, byte for byte, the one recorded. `None`: the engine that ran
    /// the call does not make the answer's bytes (the interpreter), so only the outcome
    /// is compared.
    pub same_answer: Option<bool>,
    pub steps: Vec<Step>,
    /// How many rows the call's statements changed, all together.
    pub changed: u64,
}

impl Report {
    /// The outcome is the recorded one: the same status and the same error.
    pub fn same(&self) -> bool {
        self.status == self.call.status && self.error == self.call.error
    }
    pub fn verdict(&self) -> String {
        let ended = |status: u16, error: &Option<String>| match error {
            Some(e) => format!("{status} `{e}`"),
            None => format!("{status}"),
        };
        match (self.same(), self.same_answer) {
            (true, Some(true)) => format!("the same outcome as recorded ({}), and the same answer byte for byte", ended(self.status, &self.error)),
            (true, Some(false)) => format!("the same outcome as recorded ({}); the answer differs from the recorded one", ended(self.status, &self.error)),
            (true, None) if self.call.kind == "job" => {
                format!("the same outcome as recorded ({}); a job answers nobody, so there is no answer to compare", ended(self.status, &self.error))
            }
            (true, None) => format!(
                "the same outcome as recorded ({}); run in the interpreter, which does not make the answer's bytes to compare",
                ended(self.status, &self.error)
            ),
            (false, _) => format!("ANOTHER outcome: recorded {}, now {}", ended(self.call.status, &self.call.error), ended(self.status, &self.error)),
        }
    }
    /// As `kumi replay --json` prints it: one object on one line.
    pub fn json(&self) -> String {
        let ended = |status: u16, error: &Option<String>| obj(vec![("status", Json::Int(status as i64)), ("error", error.as_deref().map_or(Json::Null, text))]);
        let steps = self
            .steps
            .iter()
            .map(|s| {
                let args = s
                    .args
                    .iter()
                    .map(|v| match v {
                        Val::Null => Json::Null,
                        Val::Int(n) => Json::Int(*n),
                        Val::Float(f) => Json::Float(*f),
                        Val::Text(t) => text(t),
                    })
                    .collect();
                obj(vec![("sql", text(&s.sql.split_whitespace().collect::<Vec<_>>().join(" "))), ("args", Json::Arr(args)), ("result", text(&s.result))])
            })
            .collect();
        obj(vec![
            ("call", Json::Int(self.call.id)),
            ("script", text(&self.call.script)),
            ("replayed", Json::Bool(true)),
            ("recorded", ended(self.call.status, &self.call.error)),
            ("now", ended(self.status, &self.error)),
            ("same_outcome", Json::Bool(self.same())),
            // `null`: run in the interpreter, which does not make the answer's bytes.
            ("same_answer", self.same_answer.map_or(Json::Null, Json::Bool)),
            ("answer", text(&self.answer)),
            ("statements", Json::Arr(steps)),
            ("rows_changed", Json::Int(self.changed as i64)),
            ("left_out", Json::Arr(Vec::new())),
            ("verdict", text(&self.verdict())),
        ])
        .to_text()
    }
    /// As `kumi replay` prints it.
    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        let _ = writeln!(out, "call {} · {} · at {} ms · seed {}", self.call.id, self.call.script, self.call.at_ms, self.call.seed.unwrap_or(0));
        let _ = writeln!(out, "answer: {}{}", self.status, self.error.as_ref().map(|e| format!(" `{e}`")).unwrap_or_default());
        for line in self.answer.lines().take(20) {
            let _ = writeln!(out, "  {line}");
        }
        let _ = writeln!(out, "statements: {}", self.steps.len());
        for s in &self.steps {
            let args: Vec<String> = s.args.iter().map(shown).collect();
            let _ = writeln!(
                out,
                "  {}{} -> {}",
                s.sql.split_whitespace().collect::<Vec<_>>().join(" "),
                if args.is_empty() { String::new() } else { format!("  [{}]", args.join(", ")) },
                s.result
            );
        }
        let _ = writeln!(out, "rows changed: {} (rolled back: the database is as it was)", self.changed);
        let _ = writeln!(out, "replay: {}", self.verdict());
        out
    }
}

/// A value of a statement as a person reads it, cut where it gets long.
pub fn shown(v: &Val) -> String {
    match v {
        Val::Null => "NULL".to_string(),
        Val::Int(n) => n.to_string(),
        Val::Float(f) => f.to_string(),
        Val::Text(s) if s.chars().count() > 80 => format!("'{}…'", s.chars().take(80).collect::<String>()),
        Val::Text(s) => format!("'{s}'"),
    }
}

/// A connection that writes down what is asked of it, and never commits: where the call
/// would commit, its transaction is rolled back.
pub struct Traced<'a> {
    conn: &'a mut dyn Conn,
    pub steps: Vec<Step>,
    pub changed: u64,
}

impl<'a> Traced<'a> {
    pub fn new(conn: &'a mut dyn Conn) -> Traced<'a> {
        Traced { conn, steps: Vec::new(), changed: 0 }
    }
    /// Undo whatever the call left open.
    pub fn undo(&mut self) {
        let _ = self.conn.rollback();
    }
    fn note(&mut self, sql: &str, args: &[Val], result: String) {
        // The first of them say the most; a call that runs thousands is cut short.
        if self.steps.len() < 500 {
            self.steps.push(Step { sql: sql.to_string(), args: args.to_vec(), result });
        }
    }
}

impl Conn for Traced<'_> {
    fn begin(&mut self, write: bool) -> Result<(), DbError> {
        self.conn.begin(write)
    }
    fn begin_read_committed(&mut self, write: bool) -> Result<(), DbError> {
        self.conn.begin_read_committed(write)
    }
    fn commit(&mut self) -> Result<(), DbError> {
        self.conn.rollback()
    }
    fn rollback(&mut self) -> Result<(), DbError> {
        self.conn.rollback()
    }
    fn exec(&mut self, sql: &str, args: &[Val]) -> Result<u64, DbError> {
        let done = self.conn.exec(sql, args);
        let result = match &done {
            Ok(n) => {
                self.changed += n;
                format!("{n} row{} changed", if *n == 1 { "" } else { "s" })
            }
            Err(e) => format!("refused: {}", e.0),
        };
        self.note(sql, args, result);
        done
    }
    fn insert(&mut self, sql: &str, args: &[Val]) -> Result<i64, DbError> {
        let done = self.conn.insert(sql, args);
        let result = match &done {
            Ok(id) => {
                self.changed += 1;
                format!("1 row added, id {id}")
            }
            Err(e) => format!("refused: {}", e.0),
        };
        self.note(sql, args, result);
        done
    }
    fn query(&mut self, sql: &str, args: &[Val]) -> Result<Vec<Vec<Val>>, DbError> {
        let done = self.conn.query(sql, args);
        let result = match &done {
            Ok(rows) => format!("{} row{}", rows.len(), if rows.len() == 1 { "" } else { "s" }),
            Err(e) => format!("refused: {}", e.0),
        };
        self.note(sql, args, result);
        done
    }
    fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        let done = self.conn.batch(sql);
        let result = match &done {
            Ok(()) => "done".to_string(),
            Err(e) => format!("refused: {}", e.0),
        };
        self.note(sql, &[], result);
        done
    }
}

pub(crate) fn encode(pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    let put = |s: &str, out: &mut String| {
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { out.push(b as char) } else { out.push_str(&format!("%{b:02X}")) }
        }
    };
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        put(k, &mut out);
        out.push('=');
        put(v, &mut out);
    }
    out
}

fn pairs_of(j: Option<&Json>) -> Vec<(String, String)> {
    let Some(Json::Arr(items)) = j else { return Vec::new() };
    items
        .iter()
        .filter_map(|p| match p {
            Json::Arr(kv) if kv.len() == 2 => Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string())),
            _ => None,
        })
        .collect()
}

/// The request a record stands for, as the script's handler takes it, and who made it.
fn request(route: &Route, record: &Json) -> (Req, Option<Actor>) {
    request_to(route.method, route.path, record)
}

/// `request` for a script known by its method and path alone (the interpreter's).
pub fn request_to(method: &str, route_path: &[Seg], record: &Json) -> (Req, Option<Actor>) {
    let mut path = String::new();
    for seg in route_path {
        path.push('/');
        path.push_str(match seg {
            Seg::Lit(l) => l,
            Seg::Param(p) => p,
        });
    }
    let given = pairs_of(record.get("params"));
    let params: Vec<(&'static str, String)> = route_path
        .iter()
        .filter_map(|seg| if let Seg::Param(name) = seg { given.iter().find(|(k, _)| k == name).map(|(_, v)| (*name, v.clone())) } else { None })
        .collect();
    let pairs = encode(&pairs_of(record.get("pairs")));
    let mut headers = Vec::new();
    if record.get("html") == Some(&Json::Bool(true)) {
        headers.push(("accept".to_string(), "text/html".to_string()));
    } else {
        headers.push(("accept".to_string(), "application/json".to_string()));
    }
    let (query, body) = match (record.get("raw"), record.get("json")) {
        (Some(Json::Str(raw)), _) => {
            headers.push(("content-type".to_string(), "application/json".to_string()));
            (pairs, raw.clone().into_bytes())
        }
        (_, Some(json @ Json::Obj(_))) => {
            headers.push(("content-type".to_string(), "application/json".to_string()));
            (pairs, json.to_text().into_bytes())
        }
        // A form, or a request with no body: its fields read the same from either place.
        _ if method == "GET" => (pairs, Vec::new()),
        _ => {
            headers.push(("content-type".to_string(), "application/x-www-form-urlencoded".to_string()));
            (String::new(), pairs.into_bytes())
        }
    };
    let actor = record.get("actor").and_then(|a| {
        let actor =
            Actor { sub: a.get("sub").and_then(Json::as_str).unwrap_or("").to_string(), ..Actor::new(a.get("id")?.as_int()?, a.get("role")?.as_str()?) };
        Some(match a.get("key") {
            Some(key) => actor.with_key(key.as_str()),
            None => actor,
        })
    });
    let mut req = Req::test(method, &path, "");
    req.query = query;
    req.headers = headers;
    req.body = body;
    req.params = params;
    (req, actor)
}

/// Run the recorded call `call` again on `conn`, with its input, caller, seed and time, in
/// a transaction that is rolled back whatever the script does. `conn` must not be the
/// database the call first ran on while it serves: a replay takes the locks the call took.
/// `Err` says why the call cannot be run again.
#[cold]
#[inline(never)]
pub fn run(app: &'static App, conn: &mut dyn Conn, call: &Recorded) -> Result<Report, String> {
    if let Some(why) = refusal(call) {
        return Err(why);
    }
    let record = crate::json::parse(call.input.as_deref().unwrap_or("")).map_err(|e| format!("the recorded input of call {} cannot be read: {e}", call.id))?;
    if call.kind == "job" {
        return run_job(app, conn, call, &record);
    }
    let Some(route) = app.routes.iter().find(|r| r.script == call.script) else {
        return Err(format!("call {} was of `{}`, and this build of the app has no such script", call.id, call.script));
    };
    let (req, actor) = request(route, &record);
    let mut traced = Traced::new(conn);
    let handled = {
        let mut env = Env {
            conn: &mut traced,
            now_ms: call.at_ms,
            seed: call.seed.unwrap_or(0) as u64,
            job: None,
            body: &req.body,
            meta: None,
            cookies: &[],
            api_key: None,
            auth_refused: None,
        };
        crate::replay::sending_nothing(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (route.handle)(&mut env, &req, actor))))
    };
    // Whatever the call left open is undone.
    traced.undo();
    let (resp, error) = match handled {
        Ok(h) => (h.resp, h.code.map(str::to_string)),
        // The page the server answers a panic with, made by the server's own function, as
        // the server recorded it: without the link back to the page a browser came from.
        Err(_) => (crate::server::panicked(app, None, req.wants_html()), Some("panic".to_string())),
    };
    let same_answer = Some(record.get("answer").and_then(Json::as_str) == Some(crate::sha::hex(&crate::sha::sha256(&resp.body)).as_str()));
    let answer: String = String::from_utf8_lossy(&resp.body).chars().take(2000).collect();
    Ok(Report { call: call.clone(), status: resp.status, error, answer, same_answer, steps: traced.steps, changed: traced.changed })
}

/// A recorded run of a job, again: its payload, seed and time, with no row of the queue
/// behind it (the run is not marked done, tried or failed anywhere), rolled back.
fn run_job(app: &'static App, conn: &mut dyn Conn, call: &Recorded, record: &Json) -> Result<Report, String> {
    let Some(job) = app.jobs.iter().find(|j| j.script == call.script) else {
        return Err(format!("run {} was of the job `{}`, and this build of the app has no such job", call.id, call.script));
    };
    let payload = record.get("payload").map_or_else(|| "{}".to_string(), Json::to_text);
    let mut traced = Traced::new(conn);
    let ran = {
        let mut env = Env {
            conn: &mut traced,
            now_ms: call.at_ms,
            seed: call.seed.unwrap_or(0) as u64,
            job: None,
            body: &[],
            meta: None,
            cookies: &[],
            api_key: None,
            auth_refused: None,
        };
        crate::replay::sending_nothing(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (job.run)(&mut env, &payload))))
    };
    traced.undo();
    let (status, error, answer) = match ran {
        Ok(Ok(())) => (200, None, "the job ran to its end".to_string()),
        Ok(Err(e)) => (500, Some(crate::worker::code_of(&e)), e),
        Err(_) => (500, Some("panic".to_string()), "panicked".to_string()),
    };
    Ok(Report { call: call.clone(), status, error, answer, same_answer: None, steps: traced.steps, changed: traced.changed })
}

/// Run one recorded call from `KUMI_REPLAY` instead of serving (`kumi replay`).
#[cold]
#[inline(never)]
pub fn cli_run(app: &'static App, cfg: &Config, make_backend: MakeBackend, asked: &str) -> Result<(), String> {
    // `<id>`, or `<id>:json` for one JSON object instead of the text.
    let (id, json) = asked.strip_suffix(":json").map_or((asked, false), |id| (id, true));
    let id: i64 = id.parse().map_err(|_| format!("KUMI_REPLAY must be the id of a call, and is {asked:?}"))?;
    // What is refused is said as an object too, on standard output, beside the sentence.
    let refused = |why: String, call: Option<&Recorded>| {
        if json {
            println!("{}", refused_json(id, &why, call));
        }
        why
    };
    let backend = make_backend(app, cfg)?;
    let mut conn = backend.connect().map_err(|e| format!("the database to replay on cannot be opened: {}", e.0))?;
    let call = load(&mut *conn, id).map_err(|why| refused(why, None))?;
    let report = run(app, &mut *conn, &call).map_err(|why| refused(why, Some(&call)))?;
    if json {
        println!("{}", report.json())
    } else {
        print!("{}", report.text())
    }
    Ok(())
}
