//! The built-in dashboard under `/_kumi/`: the app's data, scripts, jobs, schedules, mail,
//! log lines and migrations, served by the app itself. `docs/dashboard.md` is the long version.
//!
//! - **Off unless asked for.** `KUMI_DASHBOARD=role:<name>` lets signed-in actors with that
//!   role in. Under `KUMI_DEV=1` on a loopback address it is open without a setting.
//!   Everyone else gets the same 404 as for any unknown path, and none of the code below the
//!   access test runs.
//! - **Nothing changes on a GET.** Every change is a POST that carries a token bound to the
//!   caller's session (see `token`), on top of the server's own refusal of cross-site posts.
//! - **Identifiers never come from the request.** A table or column named in a request is
//!   looked up in the database's catalog and the catalog's own spelling is quoted into the SQL;
//!   values are bound as parameters.
use crate::db::{Conn, DbError};
use crate::http::{self, Req, Resp};
use crate::run::Actor;
use crate::server::Shared;
use std::sync::OnceLock;

mod data;
mod ops;
mod queue;
mod replays;
mod sessions;
mod ui;

/// Who may use the dashboard.
#[derive(Debug, Clone, PartialEq)]
pub enum Access {
    Off,
    /// Everyone who reaches the server under a loopback host name. Development only.
    Open,
    /// Signed-in actors with one of these roles.
    Roles(Vec<String>),
}

/// True for `localhost`, `127.0.0.1` (the whole 127/8 block) and `[::1]`, with or without a port.
pub(crate) fn loopback(hostport: &str) -> bool {
    crate::http::loopback(hostport)
}

/// Read `KUMI_DASHBOARD`. `dev` is `KUMI_DEV=1` and `addr` the address the server listens on.
pub fn decide(setting: Option<&str>, dev: bool, addr: &str) -> Result<Access, String> {
    let setting = setting.map(str::trim).unwrap_or("");
    match setting {
        // Development mode already lets a request name its own actor, so there is nothing left
        // to protect from someone who can reach the server; a loopback address keeps that to
        // this machine.
        "" => Ok(if dev && loopback(addr) { Access::Open } else { Access::Off }),
        "off" | "0" | "false" => Ok(Access::Off),
        _ => {
            let roles: Vec<String> = setting.strip_prefix("role:").unwrap_or("").split(',').map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
            if roles.is_empty() {
                return Err(format!(
                    "KUMI_DASHBOARD={setting} is not understood, so the dashboard stays off. Write role:<name> (for example role:admin) to let that role in, or off."
                ));
            }
            Ok(Access::Roles(roles))
        }
    }
}

static ACCESS: OnceLock<Access> = OnceLock::new();

/// The process's setting. The environment is read once.
fn access(s: &Shared) -> &'static Access {
    ACCESS.get_or_init(|| {
        decide(std::env::var("KUMI_DASHBOARD").ok().as_deref(), s.cfg.dev, &s.cfg.addr).unwrap_or_else(|e| {
            crate::log::error("dashboard", &e);
            Access::Off
        })
    })
}

/// Exactly what the server answers for a path no script has.
fn not_found(s: &Shared, req: &Req) -> Resp {
    Resp::fail_page(404, "not_found", "Not found", None, req.wants_html(), req.header("referer"), s.app.error_page)
}

/// Why a dashboard request could not be carried out.
pub(crate) enum Fail {
    /// The table, row or queue entry is not there.
    Missing(String),
    /// The request asks for something the dashboard does not do.
    Refused(String),
    /// The request asks for something the dashboard never does, such as changing a runtime table.
    Forbidden(String),
    /// A button was pressed for something that is not, or no longer, in the state the button is
    /// for: a job that is not failed, a schedule whose run still waits. Nothing was changed.
    Unchanged(String),
    /// The database said no; the text is its own.
    Db(DbError),
}

impl From<DbError> for Fail {
    fn from(e: DbError) -> Fail {
        Fail::Db(e)
    }
}

impl Fail {
    pub fn status(&self) -> u16 {
        match self {
            Fail::Missing(_) => 404,
            Fail::Refused(_) => 400,
            Fail::Forbidden(_) => 403,
            Fail::Unchanged(_) => 409,
            Fail::Db(_) => 422,
        }
    }
    pub fn text(&self) -> &str {
        match self {
            Fail::Missing(m) | Fail::Refused(m) | Fail::Forbidden(m) | Fail::Unchanged(m) => m,
            Fail::Db(e) => &e.0,
        }
    }
}

/// The fields of a query string or a posted form.
pub(crate) struct Fields(pub Vec<(String, String)>);

impl Fields {
    /// The value of a field. `None` when it is absent or empty.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.raw(name).filter(|v| !v.is_empty())
    }
    pub fn raw(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    pub fn int(&self, name: &str) -> Option<i64> {
        self.get(name)?.trim().parse().ok()
    }
}

/// One dashboard request by someone who is allowed in.
pub(crate) struct Cx<'a> {
    pub s: &'a Shared,
    pub req: &'a Req,
    pub actor: Option<Actor>,
    pub query: Fields,
    pub now_ms: i64,
}

impl Cx<'_> {
    /// The token every form carries: an HMAC, keyed with the server's secret, over the
    /// caller's session cookie. A page on another site cannot read it out of our pages and
    /// cannot compute it, so it cannot build a form the server accepts, whatever the browser
    /// does about cookies and the `Origin` header. In development mode there may be no cookie
    /// and the secret may be the published default, so a value made up when the process
    /// started is mixed in.
    pub fn token(&self) -> String {
        static STARTED: OnceLock<String> = OnceLock::new();
        let mut msg = format!("kumi-dashboard\n{}", http::session_cookie(self.req, self.s.cfg.dev).unwrap_or(""));
        if self.s.cfg.dev {
            msg.push('\n');
            msg.push_str(STARTED.get_or_init(|| format!("{:016x}{:016x}", crate::run::fresh_seed(), crate::run::fresh_seed())));
        }
        crate::sha::hex(&crate::sha::hmac(self.s.cfg.secret.as_bytes(), msg.as_bytes()))[..32].to_string()
    }

    #[inline(never)]
    fn read_dyn(&self, f: &mut dyn FnMut(&mut dyn Conn) -> Result<(), Fail>) -> Result<(), Fail> {
        let mut conn = self.s.take().map_err(|e| Fail::Db(DbError(e)))?;
        let out = f(&mut *conn);
        self.s.put(conn);
        out
    }

    /// Run reads on a pooled connection.
    pub fn read<T>(&self, f: impl FnOnce(&mut dyn Conn) -> Result<T, Fail>) -> Result<T, Fail> {
        let mut f = Some(f);
        let mut slot = None;
        self.read_dyn(&mut |c| {
            slot = Some(f.take().expect("dash read called once")(c)?);
            Ok(())
        })?;
        Ok(slot.expect("dash read produced value"))
    }

    #[inline(never)]
    fn write_dyn(&self, f: &mut dyn FnMut(&mut dyn Conn) -> Result<(), Fail>) -> Result<(), Fail> {
        let mut conn = self.s.take().map_err(|e| Fail::Db(DbError(e)))?;
        let mut tries = 0;
        let out = loop {
            tries += 1;
            let done = conn.begin(true).map_err(Fail::Db).and_then(|()| f(&mut *conn)).and_then(|()| conn.commit().map_err(Fail::Db));
            if done.is_err() {
                let _ = conn.rollback();
            }
            match done {
                Err(Fail::Db(e)) if tries < 3 && crate::postgres::retryable(&e) => continue,
                other => break other,
            }
        };
        let topics = conn.take_topics();
        self.s.put(conn);
        self.s.changed(&topics);
        out
    }

    /// Run `f` in one write transaction and, once it is committed, wake the live pages that
    /// watch what it changed, the way a script's writes do. A transaction the database stopped
    /// because it collided with another is run again.
    pub fn write<T>(&self, f: impl Fn(&mut dyn Conn) -> Result<T, Fail>) -> Result<T, Fail> {
        let mut slot = None;
        self.write_dyn(&mut |c| {
            slot = Some(f(c)?);
            Ok(())
        })?;
        Ok(slot.expect("dash write produced value"))
    }
}

/// Every request under `/_kumi/` except `/_kumi/live.js` comes here.
#[cold]
#[inline(never)]
pub fn handle(s: &Shared, req: &Req, actor: Option<Actor>) -> Resp {
    let allowed = match access(s) {
        Access::Off => false,
        // The host name must be a loopback one too: a page on another site that points its own
        // name at 127.0.0.1 reaches this server, but under that name.
        Access::Open => req.header("host").is_some_and(loopback),
        Access::Roles(roles) => actor.as_ref().is_some_and(|a| roles.contains(&a.role)),
    };
    if !allowed {
        return not_found(s, req);
    }
    // A query string with bytes that are not UTF-8 is refused, as the app's own requests are.
    let Ok(query) = http::pairs(&req.query) else {
        return crate::server::unreadable(req, "the query string cannot be read", req.wants_html(), s.app.error_page).resp;
    };
    let cx = Cx { s, req, actor, query: Fields(query), now_ms: crate::run::now_ms() };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| route(&cx))) {
        Ok(resp) => resp,
        Err(_) => {
            crate::log::error("dashboard", &format!("{} {} panicked", req.method, req.path));
            ui::problem(&cx, 500, "The dashboard failed on this page. The log has a line about it.")
        }
    }
}

/// A file the pages link to. Its address carries a checksum of its content, so it may be kept.
fn asset(ctype: &'static str, body: &str) -> Resp {
    Resp { status: 200, ctype, body: body.as_bytes().to_vec(), headers: vec![("cache-control".into(), "private, max-age=604800, immutable".into())] }
}

fn route(cx: &Cx) -> Resp {
    let path = cx.req.path.strip_prefix("/_kumi").unwrap_or("");
    let path = if path.len() > 1 { path.trim_end_matches('/') } else { "" };
    let get = cx.req.method == "GET";
    match path {
        "/dash.css" if get => asset("text/css; charset=utf-8", ui::CSS),
        "/dash.js" if get => asset("text/javascript", ui::JS),
        "" if get => ops::overview(cx),
        "/data" if get => data::tables(cx),
        "/data/rows" if get => data::rows(cx),
        "/data/row" if get => data::row(cx),
        "/data/new" if get => data::new_row(cx),
        "/audit" if get => data::audit(cx),
        "/scripts" if get => ops::scripts(cx),
        "/scripts/view" if get => ops::script(cx),
        "/jobs" if get => queue::jobs(cx),
        "/mail" if get => queue::mail(cx),
        "/mail/view" if get => queue::message(cx),
        "/logs" if get => ops::logs(cx),
        "/migrations" if get => ops::migrations(cx),
        "/sessions" if get => sessions::page(cx),
        "/sessions/end" => post(cx, sessions::end),
        "/calls/view" if get => replays::view(cx),
        "/calls/replay" => post(cx, replays::run),
        "/data/insert" => post(cx, data::insert),
        "/data/update" => post(cx, data::update),
        "/data/cell" => post(cx, data::cell),
        "/data/delete" => post(cx, data::delete),
        "/jobs/retry" => post(cx, queue::job_retry),
        "/jobs/delete" => post(cx, queue::job_delete),
        "/schedules/run" => post(cx, queue::schedule_run),
        "/schedules/pause" => post(cx, queue::schedule_pause),
        "/schedules/resume" => post(cx, queue::schedule_resume),
        "/mail/retry" => post(cx, queue::mail_retry),
        "" | "/data" | "/data/rows" | "/data/row" | "/data/new" | "/audit" | "/scripts" | "/scripts/view" | "/jobs" | "/mail" | "/mail/view" | "/logs"
        | "/migrations" | "/sessions" | "/calls/view" | "/dash.css" | "/dash.js" => ui::problem(cx, 405, "This page answers GET only."),
        _ => ui::problem(cx, 404, "The dashboard has no such page."),
    }
}

/// A change. Only a POST with the caller's form token gets as far as `f`.
fn post(cx: &Cx, f: fn(&Cx, &Fields) -> Resp) -> Resp {
    if cx.req.method != "POST" {
        return ui::problem(cx, 405, "This address changes data, so it answers POST only. Use the form on the page you came from.");
    }
    let Ok(body) = std::str::from_utf8(&cx.req.body) else { return ui::problem(cx, 400, "The form is not UTF-8.") };
    if cx.req.is_json() {
        return ui::problem(cx, 400, "The dashboard takes form posts, not JSON.");
    }
    let Ok(form) = http::pairs(body) else { return ui::problem(cx, 400, "The form cannot be read: a name or a value in it is not UTF-8.") };
    let form = Fields(form);
    if !crate::sha::same(form.raw("csrf").unwrap_or("").as_bytes(), cx.token().as_bytes()) {
        return ui::problem(
            cx,
            403,
            "This form is no longer valid: it was made for another session or before the server restarted. Go back, reload the page and try again.",
        );
    }
    f(cx, &form)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_decides_who_gets_in() {
        let roles = |r: &[&str]| Ok(Access::Roles(r.iter().map(|x| x.to_string()).collect()));
        // Unset: off, except in development mode on a loopback address.
        assert_eq!(decide(None, false, "127.0.0.1:8080"), Ok(Access::Off));
        assert_eq!(decide(Some(""), false, "0.0.0.0:8080"), Ok(Access::Off));
        assert_eq!(decide(None, true, "127.0.0.1:8080"), Ok(Access::Open));
        assert_eq!(decide(None, true, "localhost:0"), Ok(Access::Open));
        assert_eq!(decide(None, true, "[::1]:8080"), Ok(Access::Open));
        assert_eq!(decide(None, true, "0.0.0.0:8080"), Ok(Access::Off));
        assert_eq!(decide(None, true, "192.168.1.5:8080"), Ok(Access::Off));
        // A role, in either mode; `off` wins over development mode.
        assert_eq!(decide(Some("role:admin"), false, "0.0.0.0:80"), roles(&["admin"]));
        assert_eq!(decide(Some(" role:admin, ops "), true, "127.0.0.1:1"), roles(&["admin", "ops"]));
        assert_eq!(decide(Some("off"), true, "127.0.0.1:8080"), Ok(Access::Off));
        // Anything else is refused with what to write instead, never guessed at.
        for bad in ["1", "on", "admin", "role:", "role: ,", "open"] {
            let err = decide(Some(bad), true, "127.0.0.1:8080").unwrap_err();
            assert!(err.contains("role:<name>") && err.contains("stays off"), "{err}");
        }
    }

    #[test]
    fn loopback_names() {
        for yes in ["localhost", "LOCALHOST:8080", "127.0.0.1", "127.0.0.1:8080", "127.8.9.1:1", "[::1]", "[::1]:8080"] {
            assert!(loopback(yes), "{yes}");
        }
        for no in ["", "example.com", "example.com:8080", "localhost.example.com", "10.0.0.1:80", "[::2]:80", "0.0.0.0:80", "127.0.0.1.example.com:80"] {
            assert!(!loopback(no), "{no}");
        }
    }
}
