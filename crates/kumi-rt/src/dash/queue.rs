//! The job queue, schedules and the mail outbox: what waits, what failed, what was done, and
//! the few buttons that act on them. Every button is a POST, is recorded in the audit trail,
//! and wakes the worker.
use super::data::record;
use super::ui::{self, e, u};
use super::{Cx, Fail, Fields};
use crate::db::{Conn, Val};
use crate::http::Resp;
use crate::sched::{self, LastRun};
use crate::worker::MAX_ATTEMPTS;

/// Rows shown per list.
const LIST: usize = 100;

fn fail(cx: &Cx, f: &Fail) -> Resp {
    ui::problem(cx, f.status(), f.text())
}

fn int(v: &Val) -> i64 {
    if let Val::Int(n) = v { *n } else { 0 }
}

fn text(v: &Val) -> String {
    if let Val::Text(t) = v { t.clone() } else { String::new() }
}

fn script_link(script: &str) -> String {
    format!("<a href=\"/_kumi/scripts/view?s={}\">{}</a>", u(script), e(script))
}

/// The id a button's form names.
fn id_of(form: &Fields) -> Result<i64, Fail> {
    form.int("id").ok_or_else(|| Fail::Refused("the request names no id.".into()))
}

/// After a button: back to the page it is on, with what happened. A button that changed
/// nothing does not answer like one that did: it gets a page that says why, with its own
/// status, and the worker is left asleep.
fn back(cx: &Cx, page: &str, done: Result<&'static str, Fail>) -> Resp {
    match done {
        Ok(code) => {
            cx.s.wake_worker();
            Resp::redirect(&format!("/_kumi/{page}?done={code}"))
        }
        Err(f) => ui::problem_at(cx, f.status(), f.text(), &format!("/_kumi/{page}"), if page == "mail" { "Back to Mail" } else { "Back to Jobs" }),
    }
}

pub fn jobs(cx: &Cx) -> Resp {
    let read = cx.read(|conn| {
        let failed = conn.query(
            &format!("SELECT id, script, payload, run_at_ms, attempts, error FROM kumi_jobs WHERE done_ms IS NULL AND attempts >= COALESCE(max_attempts, ?1) ORDER BY id DESC LIMIT {LIST}"),
            &[Val::Int(MAX_ATTEMPTS)],
        )?;
        let waiting = conn.query(
            &format!("SELECT id, script, payload, run_at_ms, attempts, error FROM kumi_jobs WHERE done_ms IS NULL AND attempts < COALESCE(max_attempts, ?1) ORDER BY run_at_ms, id LIMIT {LIST}"),
            &[Val::Int(MAX_ATTEMPTS)],
        )?;
        // Newest by id: the queue's own order, which needs no sort over every finished job.
        let done = conn.query("SELECT id, script, payload, done_ms, attempts FROM kumi_jobs WHERE done_ms IS NOT NULL ORDER BY id DESC LIMIT 50", &[])?;
        // A schedule whose last run has no queue row any more: the row was deleted, here (a
        // failed job) or by hand, so how that run went is not known.
        let removed = conn.query(
            "SELECT s.script FROM kumi_schedules s WHERE s.last_job IS NOT NULL AND NOT EXISTS (SELECT 1 FROM kumi_jobs j WHERE j.id = s.last_job)",
            &[],
        )?;
        // The runs of jobs whose input was recorded (`KUMI_RECORD`), newest first: a job's
        // last recorded run is linked from its row, and can be run again from there.
        let recorded = conn.query("SELECT id, input FROM kumi_calls WHERE kind = 'job' AND input IS NOT NULL ORDER BY id DESC LIMIT 500", &[])?;
        Ok((failed, waiting, done, sched::list(conn)?, removed, recorded))
    });
    let (failed, waiting, done, schedules, removed, recorded) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    // The queue row a recorded run was of is in its record (`replay::record_of_job`).
    let runs: Vec<(i64, i64)> = recorded.iter().filter_map(|r| Some((crate::json::parse(&text(&r[1])).ok()?.get("job")?.as_int()?, int(&r[0])))).collect();
    let run_of = |job: i64| match runs.iter().find(|(j, _)| *j == job) {
        Some((_, call)) => format!(" <a href=\"/_kumi/calls/view?id={call}\">recorded run</a>"),
        None => String::new(),
    };
    let payload = |v: &Val| format!("<td class=\"m\">{}</td>", e(&ui::clip(&text(v), 80)));
    let mut h = String::from(
        "<h1>Jobs</h1><p class=\"sub\">The queue the worker runs, and the schedules that feed it. A job that fails is tried again with a growing delay, five times in all.</p>",
    );
    h.push_str(&ui::done(cx));
    h.push_str("<div data-refresh=\"5\">");

    h.push_str(&format!("<h2>Failed <span class=\"dim\">{}</span></h2>", failed.len()));
    if failed.is_empty() {
        h.push_str(&ui::empty("No job has been given up on."));
    } else {
        h.push_str(
            "<div class=\"scroll\"><table><tr><th class=\"n\">Id</th><th>Script</th><th>Payload</th><th class=\"n\">Attempts</th><th>Error</th><th></th></tr>",
        );
        for r in &failed {
            let id = int(&r[0]).to_string();
            h.push_str(&format!(
                "<tr><td class=\"n\">{id}</td><td>{}</td>{}<td class=\"n\">{}</td><td class=\"w bad\">{}{}</td><td>{} {}</td></tr>",
                script_link(&text(&r[1])),
                payload(&r[2]),
                int(&r[4]),
                e(&ui::clip(&text(&r[5]), 400)),
                run_of(int(&r[0])),
                ui::button(cx, "/_kumi/jobs/retry", &[("id", &id)], "Run again", ""),
                ui::button(cx, "/_kumi/jobs/delete", &[("id", &id)], "Delete", "del"),
            ));
        }
        h.push_str("</table></div>");
    }

    h.push_str(&format!("<h2>Waiting <span class=\"dim\">{}{}</span></h2>", waiting.len(), if waiting.len() == LIST { "+" } else { "" }));
    if waiting.is_empty() {
        h.push_str(&ui::empty("Nothing is waiting to run."));
    } else {
        h.push_str("<div class=\"scroll\"><table><tr><th class=\"n\">Id</th><th>Script</th><th>Payload</th><th>Due</th><th class=\"n\">Attempts</th><th>Last error</th></tr>");
        for r in &waiting {
            h.push_str(&format!(
                "<tr><td class=\"n\">{}</td><td>{}</td>{}<td>{}</td><td class=\"n\">{}</td><td class=\"w bad\">{}{}</td></tr>",
                int(&r[0]),
                script_link(&text(&r[1])),
                payload(&r[2]),
                ui::when(cx.now_ms, int(&r[3])),
                int(&r[4]),
                e(&ui::clip(&text(&r[5]), 400)),
                run_of(int(&r[0])),
            ));
        }
        h.push_str("</table></div>");
    }

    h.push_str("<h2>Schedules</h2>");
    if schedules.is_empty() {
        h.push_str(&ui::empty("No job has a schedule. A job script gets one with `schedule = \"every 15m\"` in its spec."));
    } else {
        h.push_str("<div class=\"scroll\"><table><tr><th>Script</th><th>Schedule</th><th>Next run</th><th>Last run</th><th>Last outcome</th><th></th></tr>");
        for sc in &schedules {
            let outcome = match sc.last {
                _ if removed.iter().any(|r| text(&r[0]) == sc.script) => {
                    format!("{} <span class=\"dim\">its queue row was deleted</span>", ui::badge("", "not known"))
                }
                LastRun::Never => ui::badge("", "not run yet"),
                LastRun::Waiting => ui::badge("warn", "waiting"),
                LastRun::Done(at) => format!("{} {}", ui::badge("ok", "done"), ui::when(cx.now_ms, at)),
                LastRun::Failed => ui::badge("bad", "failed"),
            };
            let error = match (&sc.last_error, sc.last) {
                (Some(err), LastRun::Waiting | LastRun::Failed) => format!(" <span class=\"bad\">{}</span>", e(&ui::clip(err, 200))),
                _ => String::new(),
            };
            let next_cell = if sc.paused.is_some() { ui::badge("warn", "paused") } else { ui::when(cx.now_ms, sc.next_ms) };
            let toggle_btn = if sc.paused.is_some() {
                ui::button(cx, "/_kumi/schedules/resume", &[("script", &sc.script)], "Resume", "")
            } else {
                ui::button(cx, "/_kumi/schedules/pause", &[("script", &sc.script)], "Pause", "")
            };
            h.push_str(&format!(
                "<tr><td>{}</td><td class=\"m\">{}</td><td>{next_cell}</td><td>{}</td><td class=\"w\">{outcome}{error}</td><td>{} {toggle_btn}</td></tr>",
                script_link(&sc.script),
                e(&sc.spec),
                sc.last_ms.map_or("<span class=\"dim\">never</span>".to_string(), |at| ui::when(cx.now_ms, at)),
                ui::button(cx, "/_kumi/schedules/run", &[("script", &sc.script)], "Run now", ""),
            ));
        }
        h.push_str("</table></div>");
    }

    h.push_str("<h2>Recently done</h2>");
    if done.is_empty() {
        h.push_str(&ui::empty("No job has finished yet."));
    } else {
        h.push_str(
            "<div class=\"scroll\"><table><tr><th class=\"n\">Id</th><th>Script</th><th>Payload</th><th>Done</th><th class=\"n\">Failed attempts</th></tr>",
        );
        for r in &done {
            h.push_str(&format!(
                "<tr><td class=\"n\">{}</td><td>{}</td>{}<td>{}</td><td class=\"n\">{}</td></tr>",
                int(&r[0]),
                script_link(&text(&r[1])),
                payload(&r[2]),
                ui::when(cx.now_ms, int(&r[3])),
                int(&r[4]),
            ));
        }
        h.push_str("</table></div>");
    }
    h.push_str("</div>");
    ui::page_with(cx, 200, "jobs", "Jobs", true, &h)
}

/// `{"script": ..., "payload": ..., "attempts": ..., "error": ...}` for the audit trail.
fn job_json(r: &[Val]) -> String {
    let mut out = String::from("{\"script\":");
    crate::json::str_into(&mut out, &text(&r[0]));
    out.push_str(",\"payload\":");
    crate::json::str_into(&mut out, &text(&r[1]));
    out.push_str(&format!(",\"attempts\":{},\"error\":", int(&r[2])));
    crate::json::str_into(&mut out, &text(&r[3]));
    out.push('}');
    out
}

/// A job the worker gave up on, by id, as `script, payload, attempts, error`. For any other id
/// the reason why `verb` was not done to it: the buttons act on failed jobs only.
fn failed_job(conn: &mut dyn Conn, id: i64, verb: &str) -> Result<Vec<Val>, Fail> {
    let rows = conn.query(
        "SELECT script, payload, attempts, error, done_ms, COALESCE(max_attempts, ?2) FROM kumi_jobs WHERE id = ?1",
        &[Val::Int(id), Val::Int(MAX_ATTEMPTS)],
    )?;
    let Some(job) = rows.into_iter().next() else {
        return Err(Fail::Missing(format!("The queue has no job {id}. Nothing was changed.")));
    };
    if job[4] != Val::Null {
        return Err(Fail::Unchanged(format!("Job {id} has finished, so it was not {verb}. Nothing was changed.")));
    }
    let limit = int(&job[5]);
    if int(&job[2]) < limit {
        return Err(Fail::Unchanged(format!(
            "Job {id} has not been given up on: it is waiting to run, with {} of its {limit} attempts used. So it was not {verb}. Nothing was changed.",
            int(&job[2])
        )));
    }
    Ok(job)
}

/// The statement of a button changed `changed` rows; anything but one undoes the transaction.
fn one_row(changed: u64, what: &str) -> Result<(), Fail> {
    if changed == 1 {
        Ok(())
    } else {
        Err(Fail::Unchanged(format!("{what} changed while the button was being handled. Nothing was changed; look at the page again.")))
    }
}

/// Give a failed job its five attempts again, starting now. The error of the attempts that
/// are wiped goes with them (the audit trail keeps it), so the queue does not show a waiting
/// job with no attempts and an old error.
pub fn job_retry(cx: &Cx, form: &Fields) -> Resp {
    let done = id_of(form).and_then(|id| {
        cx.write(|conn| {
            let job = failed_job(conn, id, "queued again")?;
            let changed = conn.exec(
                "UPDATE kumi_jobs SET attempts = 0, error = NULL, run_at_ms = ?1 WHERE id = ?2 AND done_ms IS NULL AND attempts >= COALESCE(max_attempts, ?3)",
                &[Val::Int(cx.now_ms), Val::Int(id), Val::Int(MAX_ATTEMPTS)],
            )?;
            one_row(changed, &format!("Job {id}"))?;
            record(conn, cx, "job.retry", "kumi_jobs", &format!("{{\"id\":{id}}}"), Some(&job_json(&job)), None)?;
            Ok("retried")
        })
    });
    back(cx, "jobs", done)
}

pub fn job_delete(cx: &Cx, form: &Fields) -> Resp {
    let done = id_of(form).and_then(|id| {
        cx.write(|conn| {
            let job = failed_job(conn, id, "deleted")?;
            let changed = conn.exec(
                "DELETE FROM kumi_jobs WHERE id = ?1 AND done_ms IS NULL AND attempts >= COALESCE(max_attempts, ?2)",
                &[Val::Int(id), Val::Int(MAX_ATTEMPTS)],
            )?;
            one_row(changed, &format!("Job {id}"))?;
            record(conn, cx, "job.delete", "kumi_jobs", &format!("{{\"id\":{id}}}"), Some(&job_json(&job)), None)?;
            Ok("job_deleted")
        })
    });
    back(cx, "jobs", done)
}

/// Queue a scheduled job now, the way the worker does when it is due, without moving its next
/// due time. Like the worker, it queues nothing while the schedule's last run still waits.
pub fn schedule_run(cx: &Cx, form: &Fields) -> Resp {
    let name = form.get("script").unwrap_or("");
    let Some(job) = cx.s.app.jobs.iter().find(|j| j.script == name && j.schedule.is_some()) else {
        return ui::problem(cx, 404, &format!("The app has no scheduled job named {}.", ui::clip(name, 80)));
    };
    let done = cx.write(|conn| {
        let rows = conn.query("SELECT last_job FROM kumi_schedules WHERE script = ?1", &[job.script.into()])?;
        let Some(row) = rows.first() else {
            return Err(Fail::Missing(format!("{} has no schedule in the database yet. The worker writes it when the server starts.", job.script)));
        };
        let last = if let Val::Int(id) = &row[0] { Some(*id) } else { None };
        if let Some(id) = last {
            let waiting = conn.query(
                "SELECT 1 FROM kumi_jobs WHERE id = ?1 AND done_ms IS NULL AND attempts < COALESCE(max_attempts, ?2)",
                &[Val::Int(id), Val::Int(MAX_ATTEMPTS)],
            )?;
            if !waiting.is_empty() {
                return Err(Fail::Unchanged(format!("{} was not queued: its last run (job {id}) is still waiting to run. Nothing was changed.", job.script)));
            }
        }
        let queued =
            conn.query("INSERT INTO kumi_jobs (script, payload, run_at_ms) VALUES (?1, '{}', ?2) RETURNING id", &[job.script.into(), Val::Int(cx.now_ms)])?;
        let new = queued.first().and_then(|r| r.first()).map_or(0, int);
        conn.exec("UPDATE kumi_schedules SET last_ms = ?1, last_job = ?2 WHERE script = ?3", &[Val::Int(cx.now_ms), Val::Int(new), job.script.into()])?;
        // The queue keeps one finished row per schedule, not one per run.
        if let Some(id) = last {
            conn.exec("DELETE FROM kumi_jobs WHERE id = ?1 AND done_ms IS NOT NULL", &[Val::Int(id)])?;
        }
        let mut key = String::from("{\"script\":");
        crate::json::str_into(&mut key, job.script);
        key.push('}');
        record(conn, cx, "schedule.run", "kumi_schedules", &key, None, Some(&format!("{{\"job\":{new}}}")))?;
        Ok("scheduled")
    });
    back(cx, "jobs", done)
}

/// Pause a scheduled job so the worker skips it until resumed.
pub fn schedule_pause(cx: &Cx, form: &Fields) -> Resp {
    let name = form.get("script").unwrap_or("");
    let Some(job) = cx.s.app.jobs.iter().find(|j| j.script == name && j.schedule.is_some()) else {
        return ui::problem(cx, 404, &format!("The app has no scheduled job named {}.", ui::clip(name, 80)));
    };
    let done = cx.write(|conn| {
        if !sched::pause(conn, job.script, cx.now_ms)? {
            return Err(Fail::Unchanged(format!("{} is already paused or not registered yet. Nothing was changed.", job.script)));
        }
        let mut key = String::from("{\"script\":");
        crate::json::str_into(&mut key, job.script);
        key.push('}');
        record(conn, cx, "schedule.pause", "kumi_schedules", &key, None, Some("{\"paused\":true}"))?;
        Ok("schedule_paused")
    });
    back(cx, "jobs", done)
}

/// Resume a paused scheduled job, moving its next run to the next future slot.
pub fn schedule_resume(cx: &Cx, form: &Fields) -> Resp {
    let name = form.get("script").unwrap_or("");
    let Some(job) = cx.s.app.jobs.iter().find(|j| j.script == name && j.schedule.is_some()) else {
        return ui::problem(cx, 404, &format!("The app has no scheduled job named {}.", ui::clip(name, 80)));
    };
    let spec = job.schedule.unwrap_or_default();
    let done = cx.write(|conn| {
        if !sched::resume(conn, job.script, spec, cx.now_ms)? {
            return Err(Fail::Unchanged(format!("{} is not paused. Nothing was changed.", job.script)));
        }
        let mut key = String::from("{\"script\":");
        crate::json::str_into(&mut key, job.script);
        key.push('}');
        record(conn, cx, "schedule.resume", "kumi_schedules", &key, None, Some("{\"paused\":false}"))?;
        Ok("schedule_resumed")
    });
    back(cx, "jobs", done)
}

pub fn mail(cx: &Cx) -> Resp {
    let read = cx.read(|conn| {
        let cols = "id, to_addr, subject, created_ms, sent_ms, attempts, error";
        let failed = conn.query(
            &format!("SELECT {cols} FROM kumi_outbox WHERE sent_ms IS NULL AND attempts >= ?1 ORDER BY id DESC LIMIT {LIST}"),
            &[Val::Int(MAX_ATTEMPTS)],
        )?;
        let waiting =
            conn.query(&format!("SELECT {cols} FROM kumi_outbox WHERE sent_ms IS NULL AND attempts < ?1 ORDER BY id LIMIT {LIST}"), &[Val::Int(MAX_ATTEMPTS)])?;
        let sent = conn.query(&format!("SELECT {cols} FROM kumi_outbox WHERE sent_ms IS NOT NULL ORDER BY id DESC LIMIT 50"), &[])?;
        Ok((failed, waiting, sent))
    });
    let (failed, waiting, sent) = match read {
        Ok(v) => v,
        Err(f) => return fail(cx, &f),
    };
    let mode = std::env::var("KUMI_MAIL").unwrap_or_else(|_| "log".into());
    let mut h = format!(
        "<h1>Mail</h1><p class=\"sub\">The outbox. A script's mail is stored with its transaction and delivered afterwards{}.</p>",
        if mode == "log" { "; with <code>KUMI_MAIL=log</code>, delivering means printing it to stdout" } else { "" }
    );
    h.push_str(&ui::done(cx));
    h.push_str("<div data-refresh=\"5\">");
    let subject = |r: &[Val]| format!("<a href=\"/_kumi/mail/view?id={}\">{}</a>", int(&r[0]), e(&ui::clip(&text(&r[2]), 80)));
    let to = |r: &[Val]| e(&ui::clip(&text(&r[1]), 60));

    h.push_str(&format!("<h2>Failed <span class=\"dim\">{}</span></h2>", failed.len()));
    if failed.is_empty() {
        h.push_str(&ui::empty("No message has been given up on."));
    } else {
        h.push_str("<div class=\"scroll\"><table><tr><th class=\"n\">Id</th><th>To</th><th>Subject</th><th>Stored</th><th class=\"n\">Attempts</th><th>Error</th><th></th></tr>");
        for r in &failed {
            let id = int(&r[0]).to_string();
            h.push_str(&format!(
                "<tr><td class=\"n\">{id}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"w bad\">{}</td><td>{}</td></tr>",
                to(r),
                subject(r),
                ui::when(cx.now_ms, int(&r[3])),
                int(&r[5]),
                e(&ui::clip(&text(&r[6]), 400)),
                ui::button(cx, "/_kumi/mail/retry", &[("id", &id)], "Send again", ""),
            ));
        }
        h.push_str("</table></div>");
    }

    h.push_str(&format!("<h2>Waiting <span class=\"dim\">{}{}</span></h2>", waiting.len(), if waiting.len() == LIST { "+" } else { "" }));
    if waiting.is_empty() {
        h.push_str(&ui::empty("Nothing is waiting to be sent."));
    } else {
        h.push_str("<div class=\"scroll\"><table><tr><th class=\"n\">Id</th><th>To</th><th>Subject</th><th>Stored</th><th class=\"n\">Attempts</th><th>Last error</th></tr>");
        for r in &waiting {
            h.push_str(&format!(
                "<tr><td class=\"n\">{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"w bad\">{}</td></tr>",
                int(&r[0]),
                to(r),
                subject(r),
                ui::when(cx.now_ms, int(&r[3])),
                int(&r[5]),
                e(&ui::clip(&text(&r[6]), 400)),
            ));
        }
        h.push_str("</table></div>");
    }

    h.push_str("<h2>Recently sent</h2>");
    if sent.is_empty() {
        h.push_str(&ui::empty("No message has been sent yet."));
    } else {
        h.push_str("<div class=\"scroll\"><table><tr><th class=\"n\">Id</th><th>To</th><th>Subject</th><th>Sent</th></tr>");
        for r in &sent {
            h.push_str(&format!(
                "<tr><td class=\"n\">{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                int(&r[0]),
                to(r),
                subject(r),
                ui::when(cx.now_ms, int(&r[4]))
            ));
        }
        h.push_str("</table></div>");
    }
    h.push_str("</div>");
    ui::page_with(cx, 200, "mail", "Mail", true, &h)
}

/// One message in full.
pub fn message(cx: &Cx) -> Resp {
    let Some(id) = cx.query.int("id") else { return ui::problem(cx, 400, "The address names no message (`id`).") };
    let read =
        cx.read(|conn| Ok(conn.query("SELECT to_addr, subject, body, created_ms, sent_ms, attempts, error FROM kumi_outbox WHERE id = ?1", &[Val::Int(id)])?));
    let rows = match read {
        Ok(r) => r,
        Err(f) => return fail(cx, &f),
    };
    let Some(r) = rows.first() else { return ui::problem(cx, 404, &format!("The outbox has no message {id}.")) };
    let failed = r[4] == Val::Null && int(&r[5]) >= MAX_ATTEMPTS;
    let state = match (&r[4], failed) {
        (Val::Int(at), _) => format!("{} {}", ui::badge("ok", "sent"), ui::when(cx.now_ms, *at)),
        (_, true) => ui::badge("bad", "failed"),
        _ => ui::badge("warn", "waiting"),
    };
    let title = format!("Message {id}");
    let mut h = format!("<h1>{}</h1><p class=\"sub\"><a href=\"/_kumi/mail\">Mail</a> › {title}</p>", e(&ui::clip(&text(&r[1]), 120)));
    h.push_str(&format!(
        "<div class=\"scroll\"><table><tr><th>To</th><td class=\"w\">{}</td></tr><tr><th>State</th><td>{state}</td></tr><tr><th>Stored</th><td>{}</td></tr><tr><th>Attempts</th><td>{}</td></tr>",
        e(&text(&r[0])),
        ui::when(cx.now_ms, int(&r[3])),
        int(&r[5]),
    ));
    if let Val::Text(err) = &r[6] {
        h.push_str(&format!("<tr><th>Last error</th><td class=\"w bad\">{}</td></tr>", e(err)));
    }
    h.push_str(&format!("</table></div><pre>{}</pre>", e(&text(&r[2]))));
    if failed {
        h.push_str(&ui::button(cx, "/_kumi/mail/retry", &[("id", &id.to_string())], "Send again", "go"));
    }
    ui::page(cx, "mail", &title, &h)
}

/// Give a failed message its attempts again. Its error and the time of its next try belong
/// to the attempts that are wiped and go with them; the audit trail keeps the error.
pub fn mail_retry(cx: &Cx, form: &Fields) -> Resp {
    let done = id_of(form).and_then(|id| {
        cx.write(|conn| {
            let rows = conn.query("SELECT to_addr, subject, attempts, error, sent_ms FROM kumi_outbox WHERE id = ?1", &[Val::Int(id)])?;
            let Some(r) = rows.first() else {
                return Err(Fail::Missing(format!("The outbox has no message {id}. Nothing was changed.")));
            };
            if r[4] != Val::Null {
                return Err(Fail::Unchanged(format!("Message {id} has been sent, so it was not queued again. Nothing was changed.")));
            }
            if int(&r[2]) < MAX_ATTEMPTS {
                return Err(Fail::Unchanged(format!(
                    "Message {id} has not been given up on: it is waiting to be sent, with {} of its {MAX_ATTEMPTS} attempts used. So it was not queued again. Nothing was changed.",
                    int(&r[2])
                )));
            }
            let changed = conn.exec(
                "UPDATE kumi_outbox SET attempts = 0, error = NULL, retry_ms = NULL WHERE id = ?1 AND sent_ms IS NULL AND attempts >= ?2",
                &[Val::Int(id), Val::Int(MAX_ATTEMPTS)],
            )?;
            one_row(changed, &format!("Message {id}"))?;
            let mut before = String::from("{\"to\":");
            crate::json::str_into(&mut before, &text(&r[0]));
            before.push_str(",\"subject\":");
            crate::json::str_into(&mut before, &text(&r[1]));
            before.push_str(&format!(",\"attempts\":{},\"error\":", int(&r[2])));
            crate::json::str_into(&mut before, &text(&r[3]));
            before.push('}');
            record(conn, cx, "mail.retry", "kumi_outbox", &format!("{{\"id\":{id}}}"), Some(&before), None)?;
            Ok("mail_retried")
        })
    });
    back(cx, "mail", done)
}
