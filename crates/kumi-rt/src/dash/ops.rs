//! The pages that only read: the overview, scripts and their calls, log lines, migrations.
use super::ui::{self, e, u};
use super::{Cx, Fail};
use crate::calls::{self, CallRow, ScriptStats};
use crate::db::Val;
use crate::http::Resp;
use crate::log::{self, Level};
use crate::server::Seg;
use crate::worker::MAX_ATTEMPTS;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// Calls on one page of a script's history.
const CALLS: usize = 50;

fn fail(cx: &Cx, f: &Fail) -> Resp {
    ui::problem(cx, f.status(), f.text())
}

fn int(v: Option<&Val>) -> i64 {
    if let Some(Val::Int(n)) = v { *n } else { 0 }
}

fn card(href: &str, value: &str, label: &str, class: &str) -> String {
    format!("<a class=\"card\" href=\"{href}\"><b class=\"{class}\">{value}</b><span>{label}</span></a>")
}

fn level_class(l: Level) -> &'static str {
    match l {
        Level::Error => "bad",
        Level::Warn => "warn",
        Level::Info => "",
    }
}

/// Log lines as a table, newest first. The message comes before where it came from, so a
/// narrow screen shows it without scrolling sideways.
fn log_table(cx: &Cx, lines: &[log::Line]) -> String {
    let mut h = String::from("<div class=\"scroll\"><table><tr><th>When</th><th>Level</th><th>Message</th><th>Source</th><th>Script</th></tr>");
    for l in lines.iter().rev() {
        let script = match &l.script {
            Some(s) => format!("<a href=\"/_kumi/scripts/view?s={}\">{}</a>", u(s), e(s)),
            None => String::new(),
        };
        h.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td class=\"w m\">{}</td><td>{}</td><td>{script}</td></tr>",
            ui::when(cx.now_ms, l.at_ms),
            ui::badge(level_class(l.level), l.level.name()),
            e(&l.msg),
            e(l.source)
        ));
    }
    h.push_str("</table></div>");
    h
}

pub fn overview(cx: &Cx) -> Resp {
    let app = cx.s.app;
    let since = cx.now_ms - HOUR;
    let read = cx.read(|conn| {
        let jobs = conn.query(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN attempts >= COALESCE(max_attempts, ?1) THEN 1 ELSE 0 END), 0) FROM kumi_jobs WHERE done_ms IS NULL",
            &[Val::Int(MAX_ATTEMPTS)],
        )?;
        let mail = conn.query(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN attempts >= ?1 THEN 1 ELSE 0 END), 0) FROM kumi_outbox WHERE sent_ms IS NULL",
            &[Val::Int(MAX_ATTEMPTS)],
        )?;
        let calls =
            match calls::enabled() {
                true => Some(conn.query(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN error IS NULL THEN 0 ELSE 1 END), 0) FROM kumi_calls WHERE at_ms >= ?1",
                    &[Val::Int(since)],
                )?),
                false => None,
            };
        let pair = |rows: &Vec<Vec<Val>>| (int(rows.first().and_then(|r| r.first())), int(rows.first().and_then(|r| r.get(1))));
        Ok((pair(&jobs), pair(&mail), calls.as_ref().map(pair)))
    });
    let ((jobs_open, jobs_failed), (mail_open, mail_failed), calls) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    let mut h = format!(
        "<h1>{}</h1><p class=\"sub\">{} database at <span class=\"m\">{}</span></p><div data-refresh=\"10\"><div class=\"cards\">",
        e(app.name),
        if app.database == "postgres" { "PostgreSQL" } else { "SQLite" },
        e(&crate::http::redact_url(&cx.s.cfg.db))
    );
    let bad = |n: i64| if n > 0 { "bad" } else { "" };
    h.push_str(&card("/_kumi/scripts", &ui::num(app.routes.len() as i64), "scripts with a route", ""));
    h.push_str(&card("/_kumi/scripts", &ui::num(app.jobs.len() as i64), "job scripts", ""));
    h.push_str(&card("/_kumi/jobs", &ui::num(app.jobs.iter().filter(|j| j.schedule.is_some()).count() as i64), "schedules", ""));
    match calls {
        Some((count, errors)) => {
            h.push_str(&card("/_kumi/scripts", &ui::num(count), "calls in the last hour", ""));
            h.push_str(&card("/_kumi/scripts", &ui::num(errors), "errors in the last hour", bad(errors)));
        }
        None => h.push_str(&card("/_kumi/scripts", "off", "call log", "dim")),
    }
    h.push_str(&card("/_kumi/jobs", &ui::num(jobs_open - jobs_failed), "jobs waiting", ""));
    h.push_str(&card("/_kumi/jobs", &ui::num(jobs_failed), "jobs failed", bad(jobs_failed)));
    h.push_str(&card("/_kumi/mail", &ui::num(mail_open - mail_failed), "mail waiting", ""));
    h.push_str(&card("/_kumi/mail", &ui::num(mail_failed), "mail failed", bad(mail_failed)));
    h.push_str("</div><h2>Latest warnings and errors</h2>");
    let lines: Vec<log::Line> = log::recent(log::KEEP).into_iter().filter(|l| l.level != Level::Info).collect();
    if lines.is_empty() {
        h.push_str(&ui::empty("Nothing has gone wrong since the server started."));
    } else {
        h.push_str(&log_table(cx, &lines[lines.len().saturating_sub(10)..]));
        h.push_str("<p class=\"pager\"><a href=\"/_kumi/logs?level=warn\">All of them ›</a></p>");
    }
    h.push_str("</div>");
    ui::page_with(cx, 200, "overview", "Overview", true, &h)
}

/// `GET /invoices/:id`
fn route_text(method: &str, path: &[Seg]) -> String {
    let mut out = format!("{method} ");
    if path.is_empty() {
        out.push('/');
    }
    for seg in path {
        out.push('/');
        match seg {
            Seg::Lit(l) => out.push_str(l),
            Seg::Param(p) => {
                out.push(':');
                out.push_str(p);
            }
        }
    }
    out
}

const CALL_LOG_OFF: &str = "<p class=\"msg\">The call log is off, so there are no numbers here. Start the server with <code>KUMI_CALL_LOG=1</code> to record every call and job run: its status, error code, caller and duration.</p>";

/// The four numbers a script has for one stretch of time, as table cells.
fn stat_cells(st: Option<&ScriptStats>) -> String {
    match st {
        Some(st) => format!(
            "<td class=\"n\">{}</td><td class=\"n{}\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>",
            ui::num(st.count),
            if st.errors > 0 { " bad" } else { "" },
            ui::num(st.errors),
            ui::duration(st.p50_micros),
            ui::duration(st.p95_micros)
        ),
        None => "<td class=\"n dim\">0</td><td class=\"n dim\">0</td><td class=\"n dim\">–</td><td class=\"n dim\">–</td>".to_string(),
    }
}

pub fn scripts(cx: &Cx) -> Resp {
    let app = cx.s.app;
    let on = calls::enabled();
    let read = cx.read(|conn| match on {
        true => Ok((calls::stats(conn, cx.now_ms - HOUR, cx.now_ms + 1)?, calls::stats(conn, cx.now_ms - DAY, cx.now_ms + 1)?)),
        false => Ok((Vec::new(), Vec::new())),
    });
    let (hour, day) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    let mut h = format!(
        "<h1>Scripts</h1><p class=\"sub\">{} with a route and {} that run as jobs.</p>",
        ui::num(app.routes.len() as i64),
        ui::num(app.jobs.len() as i64)
    );
    if !on {
        h.push_str(CALL_LOG_OFF);
    }
    if app.routes.is_empty() && app.jobs.is_empty() {
        h.push_str(&ui::empty("The app has no scripts."));
        return ui::page(cx, "scripts", "Scripts", &h);
    }
    h.push_str("<div class=\"scroll\"><table><tr><th>Script</th><th>Runs on</th>");
    if on {
        h.push_str("<th class=\"n\">Calls, 1 h</th><th class=\"n\">Errors</th><th class=\"n\">Median</th><th class=\"n\">95%</th><th class=\"n\">Calls, 24 h</th><th class=\"n\">Errors</th><th class=\"n\">Median</th><th class=\"n\">95%</th>");
    }
    h.push_str("</tr>");
    let mut line = |script: &str, kind: &str, runs_on: String| {
        h.push_str(&format!("<tr><td><a href=\"/_kumi/scripts/view?s={}\">{}</a></td><td>{runs_on}</td>", u(script), e(script)));
        if on {
            let find = |all: &[ScriptStats]| all.iter().find(|st| st.script == script && st.kind == kind).cloned();
            h.push_str(&stat_cells(find(&hour).as_ref()));
            h.push_str(&stat_cells(find(&day).as_ref()));
        }
        h.push_str("</tr>");
    };
    // By name, routes and jobs together: the order a person looks a script up in.
    let mut all: Vec<(&str, &str, String)> = Vec::new();
    for r in app.routes {
        let live = if r.live.is_some() { " <span class=\"b\">live</span>" } else { "" };
        all.push((r.script, "http", format!("<span class=\"m\">{}</span>{live} <span class=\"b\">{}</span>", e(&route_text(r.method, r.path)), e(r.actor))));
    }
    for j in app.jobs {
        let runs_on = match j.schedule {
            Some(s) => format!("job, <span class=\"m\">{}</span>", e(s)),
            None => "job, when queued".to_string(),
        };
        all.push((j.script, "job", runs_on));
    }
    all.sort_by(|a, b| a.0.cmp(b.0));
    for (script, kind, runs_on) in all {
        line(script, kind, runs_on);
    }
    h.push_str("</table></div>");
    ui::page(cx, "scripts", "Scripts", &h)
}

pub fn script(cx: &Cx) -> Resp {
    let app = cx.s.app;
    let name = cx.query.get("s").unwrap_or("");
    let routes: Vec<_> = app.routes.iter().filter(|r| r.script == name).collect();
    let job = app.jobs.iter().find(|j| j.script == name);
    if routes.is_empty() && job.is_none() {
        return ui::problem(cx, 404, &format!("The app has no script named {}.", ui::clip(name, 80)));
    }
    let mut what: Vec<String> = routes
        .iter()
        .map(|r| {
            format!(
                "<span class=\"m\">{}</span>{}, callable by <span class=\"m\">{}</span>",
                e(&route_text(r.method, r.path)),
                if r.live.is_some() { ", a live page" } else { "" },
                e(r.actor)
            )
        })
        .collect();
    if let Some(j) = job {
        what.push(match j.schedule {
            Some(s) => format!("a job on the schedule <span class=\"m\">{}</span>", e(s)),
            None => "a job, run when a script queues it".to_string(),
        });
    }
    let mut h = format!("<h1>{}</h1><p class=\"sub\"><a href=\"/_kumi/scripts\">Scripts</a> › {}</p>", e(name), what.join(" · "));
    let doc = routes.first().map(|r| r.doc).or(job.map(|j| j.doc)).unwrap_or("");
    if !doc.is_empty() {
        h.push_str(&format!("<p>{}</p>", e(doc)));
    }
    if !calls::enabled() {
        h.push_str(CALL_LOG_OFF);
        return ui::page(cx, "scripts", name, &h);
    }
    let errors_only = cx.query.get("errors") == Some("1");
    let before = cx.query.int("before");
    let read = cx.read(|conn| {
        let hour = calls::stats(conn, cx.now_ms - HOUR, cx.now_ms + 1)?.into_iter().filter(|st| st.script == name).collect::<Vec<_>>();
        let day = calls::stats(conn, cx.now_ms - DAY, cx.now_ms + 1)?.into_iter().filter(|st| st.script == name).collect::<Vec<_>>();
        let recent = calls::recent(conn, &calls::Filter { script: Some(name), errors_only, before_id: before, limit: CALLS + 1, ..Default::default() })?;
        Ok((hour, day, recent))
    });
    let (hour, day, recent): (Vec<ScriptStats>, Vec<ScriptStats>, Vec<CallRow>) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    h.push_str("<div class=\"scroll\"><table><tr><th>Over</th><th class=\"n\">Calls</th><th class=\"n\">Errors</th><th class=\"n\">Median</th><th class=\"n\">95%</th><th class=\"n\">Slowest</th><th>Last call</th></tr>");
    for (label, stats) in [("the last hour", &hour), ("the last 24 hours", &day)] {
        // A script that is both a route and a job has a line for each.
        if stats.is_empty() {
            h.push_str(&format!("<tr><td>{label}</td>{}<td class=\"n dim\">–</td><td class=\"dim\">none</td></tr>", stat_cells(None)));
        }
        for st in stats {
            let kind = if routes.is_empty() || job.is_none() { String::new() } else { format!(" ({})", e(&st.kind)) };
            h.push_str(&format!(
                "<tr><td>{label}{kind}</td>{}<td class=\"n\">{}</td><td>{}</td></tr>",
                stat_cells(Some(st)),
                ui::duration(st.max_micros),
                ui::when(cx.now_ms, st.last_ms)
            ));
        }
    }
    h.push_str("</table></div><h2>Recent calls</h2><p class=\"bar\">");
    let base = format!("/_kumi/scripts/view?s={}", u(name));
    h.push_str(&match errors_only {
        true => format!("<span>Showing calls that ended in an error.</span> <a href=\"{base}\">Show all</a>"),
        false => format!("<a href=\"{base}&amp;errors=1\">Only errors</a>"),
    });
    h.push_str("</p>");
    if recent.is_empty() {
        h.push_str(&ui::empty(match (errors_only, before.is_some()) {
            (_, true) => "No older calls.",
            (true, _) => "No recorded call of this script ended in an error.",
            _ => "No call of this script has been recorded yet.",
        }));
        return ui::page(cx, "scripts", name, &h);
    }
    h.push_str("<div class=\"scroll\"><table><tr><th>When</th><th>Kind</th><th class=\"n\">Status</th><th>Error</th><th class=\"n\">Caller</th><th class=\"n\">Took</th><th>Input</th></tr>");
    for c in recent.iter().take(CALLS) {
        let class = match c.status {
            500.. => "bad",
            400.. => "warn",
            _ => "ok",
        };
        h.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"m\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}</td></tr>",
            ui::when(cx.now_ms, c.at_ms),
            e(&c.kind),
            ui::badge(class, &c.status.to_string()),
            e(c.error.as_deref().unwrap_or("")),
            c.actor_id.map_or("<span class=\"dim\">nobody</span>".to_string(), |id| format!("#{id}")),
            ui::duration(c.micros),
            // A call whose input was recorded can be looked at and run again.
            if c.recorded { format!("<a href=\"/_kumi/calls/view?id={}\">recorded</a>", c.id) } else { String::new() }
        ));
    }
    h.push_str("</table></div>");
    if recent.len() > CALLS {
        let errors = if errors_only { "&amp;errors=1" } else { "" };
        h.push_str(&format!("<p class=\"pager\"><a href=\"{base}{errors}&amp;before={}\">Older calls ›</a></p>", recent[CALLS - 1].id));
    }
    ui::page(cx, "scripts", name, &h)
}

pub fn logs(cx: &Cx) -> Resp {
    let level = cx.query.get("level").unwrap_or("info");
    let source = cx.query.get("source");
    let auto = cx.query.get("auto") != Some("0");
    let all = log::recent(log::KEEP);
    let mut sources: Vec<&str> = all.iter().map(|l| l.source).collect();
    sources.sort_unstable();
    sources.dedup();
    let keep = |l: &log::Line| {
        let level_ok = match level {
            "error" => l.level == Level::Error,
            "warn" => l.level != Level::Info,
            _ => true,
        };
        level_ok && source.is_none_or(|s| l.source == s)
    };
    let lines: Vec<log::Line> = all.iter().filter(|l| keep(l)).cloned().collect();
    let mut h = format!(
        "<h1>Logs</h1><p class=\"sub\">The last {} lines the runtime wrote since this process started, newest first. The same lines go to stderr as JSON.</p>",
        log::KEEP
    );
    h.push_str("<form class=\"bar\" method=\"get\" action=\"/_kumi/logs\"><select name=\"level\" aria-label=\"Level\">");
    for (code, label) in [("info", "Every level"), ("warn", "Warnings and errors"), ("error", "Errors only")] {
        h.push_str(&format!("<option value=\"{code}\"{}>{label}</option>", if code == level { " selected" } else { "" }));
    }
    h.push_str("</select><select name=\"source\" aria-label=\"Source\"><option value=\"\">Every source</option>");
    for s in &sources {
        h.push_str(&format!("<option{}>{}</option>", if source == Some(*s) { " selected" } else { "" }, e(s)));
    }
    h.push_str("</select>");
    if !auto {
        h.push_str("<input type=\"hidden\" name=\"auto\" value=\"0\">");
    }
    let here = format!("/_kumi/logs?level={}&amp;source={}", u(level), u(source.unwrap_or("")));
    h.push_str(&format!(
        "<button>Show</button> {}</form>",
        match auto {
            true => format!("<span class=\"dim\">Refreshes every 3 seconds.</span> <a href=\"{here}&amp;auto=0\">Pause</a>"),
            false => format!("<span class=\"dim\">Paused.</span> <a href=\"{here}\">Resume</a>"),
        }
    ));
    h.push_str(if auto { "<div data-refresh=\"3\">" } else { "<div>" });
    if lines.is_empty() {
        h.push_str(&ui::empty(if all.is_empty() { "The runtime has written nothing since it started." } else { "No line matches the filter." }));
    } else {
        h.push_str(&log_table(cx, &lines));
    }
    h.push_str("</div>");
    ui::page_with(cx, 200, "logs", "Logs", auto, &h)
}

pub fn migrations(cx: &Cx) -> Resp {
    let read = cx.read(|conn| {
        let applied = conn.query("SELECT name, checksum, applied_ms, how FROM kumi_migrations ORDER BY name", &[])?;
        let schema = conn.query("SELECT value FROM kumi_meta WHERE key = 'schema'", &[])?;
        Ok((applied, schema))
    });
    let (applied, schema) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    let text = |v: Option<&Val>| if let Some(Val::Text(t)) = v { t.clone() } else { String::new() };
    let mut h = String::from(
        "<h1>Migrations</h1><p class=\"sub\">What this database has had applied, and how. The server applies pending migrations before it listens, so nothing here waits.",
    );
    let checksum = text(schema.first().and_then(|r| r.first()));
    if !checksum.is_empty() {
        h.push_str(&format!(" The database stands at schema.sql <span class=\"m\">{}</span>.", e(&ui::clip(&checksum, 12))));
    }
    h.push_str("</p>");
    // A migration the binary carries and the database has no record of would be a start-up bug.
    let missing: Vec<&str> = cx.s.app.migrations.iter().map(|(n, _)| *n).filter(|n| !applied.iter().any(|r| text(r.first()) == *n)).collect();
    if !missing.is_empty() {
        h.push_str(&format!("<p class=\"msg bad\">This build carries migrations the database has no record of: {}.</p>", e(&missing.join(", "))));
    }
    if applied.is_empty() {
        h.push_str(&ui::empty("This app has no migrations: its database was created from schema.sql. `kumi migrate new init` gives it a history."));
        return ui::page(cx, "migrations", "Migrations", &h);
    }
    h.push_str("<div class=\"scroll\"><table><tr><th>Migration</th><th>How</th><th>When</th><th>Checksum</th></tr>");
    for r in applied.iter().rev() {
        let how = text(r.get(3));
        let meaning = match how.as_str() {
            "run" => "run by a start",
            "created" => "part of the schema the database was created from",
            "baseline" => "taken as already there",
            _ => "",
        };
        h.push_str(&format!(
            "<tr><td class=\"m\">{}</td><td>{} <span class=\"dim\">{meaning}</span></td><td>{}</td><td class=\"m\">{}</td></tr>",
            e(&text(r.first())),
            ui::badge(if how == "run" { "ok" } else { "" }, &how),
            ui::when(cx.now_ms, int(r.get(2))),
            e(&ui::clip(&text(r.get(1)), 12))
        ));
    }
    h.push_str("</table></div>");
    ui::page(cx, "migrations", "Migrations", &h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_reads_as_it_is_written_in_a_spec() {
        assert_eq!(route_text("GET", &[]), "GET /");
        assert_eq!(route_text("POST", &[Seg::Lit("invoices"), Seg::Param("id"), Seg::Lit("send")]), "POST /invoices/:id/send");
    }
}
