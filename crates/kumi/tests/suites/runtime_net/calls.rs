//! The call log and the runtime's log lines, end to end: a small app is built in a temp folder
//! and its binary is run. Reading, statistics and the row cap are also unit-tested with known
//! data in the runtime (`kumi-rt/src/calls.rs`).
use crate::background;
use background::*;
use kumi_rt::calls::{self, CallRow, Filter};
use kumi_rt::json;
use std::process::Stdio;
use std::time::Duration;

/// The same handful of requests for the tests that compare the log on and off.
fn traffic(s: &Server) {
    assert_eq!(request(s, "POST", "/notes", &[ADA, JSON], r#"{"body":"hello"}"#).0, 200);
    assert_eq!(request(s, "POST", "/notes", &[ADA, JSON], r#"{"body":"spam"}"#).0, 409);
    assert_eq!(request(s, "POST", "/notes", &[JSON], r#"{"body":"hello"}"#).0, 401);
    assert_eq!(request(s, "POST", "/notes", &[ADA, JSON], r#"{"body":"far too long for a note of twenty"}"#).0, 422);
    for _ in 0..3 {
        let (status, body) = request(s, "GET", "/notes", &[ADA], "");
        assert!(status == 200 && body.contains("<li>hello</li>"), "{body}");
    }
    assert_eq!(request(s, "POST", "/boom", &[JSON], r#"{"key":"boom"}"#).0, 500);
    assert_eq!(request(s, "POST", "/kick", &[JSON], "").0, 200);
    // Not script calls: nothing to record.
    assert_eq!(request(s, "GET", "/nope", &[], "").0, 404);
    assert_eq!(request(s, "DELETE", "/notes", &[], "").0, 405);
}

#[test]
fn the_call_log_records_http_calls_and_job_runs() {
    let app = app("on", "every 1s");
    let binary = build(&app);
    let started = now_ms();
    let mut s = start(&app, &binary, &[("KUMI_CALL_LOG", "1")], None);
    traffic(&s);
    let mut c = db(&app);
    let of = |c: &mut kumi_rt::sqlite::Sqlite, script: &str| calls::recent(c, &Filter { script: Some(script), ..Filter::default() }).unwrap();
    // Calls reach the table within about a second, without the requests waiting for it.
    eventually("the calls are written", 10, || {
        int(&mut c, "SELECT COUNT(*) FROM kumi_calls WHERE kind = 'http'") == 9 && !of(&mut c, "ticks/fail").is_empty() && !of(&mut c, "ticks/tick").is_empty()
    });
    let finished = now_ms();

    // HTTP calls: status, error code and who called, newest first.
    let add = of(&mut c, "notes/add");
    let seen: Vec<(u16, Option<&str>, Option<i64>)> = add.iter().map(|r| (r.status, r.error.as_deref(), r.actor_id)).collect();
    assert_eq!(seen, [(422, Some("invalid"), Some(7)), (401, Some("unauthorized"), None), (409, Some("banned"), Some(7)), (200, None, Some(7))]);
    assert!(add.iter().all(|r| r.kind == "http" && r.micros > 0 && r.at_ms >= started && r.at_ms <= finished), "{add:?}");
    let list = of(&mut c, "notes/list");
    assert!(list.len() == 3 && list.iter().all(|r| (r.status, r.error.as_deref(), r.actor_id) == (200, None, Some(7))), "{list:?}");
    let boom = of(&mut c, "notes/boom");
    assert!(matches!(boom.as_slice(), [CallRow { status: 500, error: Some(e), actor_id: None, .. }] if e == "panic"), "{boom:?}");
    assert!(matches!(of(&mut c, "ticks/kick").as_slice(), [CallRow { status: 200, error: None, .. }]));
    // Job runs: the scheduled one succeeds, the queued one fails with its declared error.
    let fail = of(&mut c, "ticks/fail");
    assert!(fail.iter().all(|r| (r.kind.as_str(), r.status, r.error.as_deref(), r.actor_id) == ("job", 500, Some("nope"), None)), "{fail:?}");
    let tick = of(&mut c, "ticks/tick");
    assert!(tick.iter().all(|r| (r.kind.as_str(), r.status, r.error.as_deref(), r.actor_id) == ("job", 200, None, None)), "{tick:?}");

    // The filters the dashboard uses.
    let http_errors = calls::recent(&mut c, &Filter { errors_only: true, kind: Some("http"), ..Filter::default() }).unwrap();
    assert_eq!(http_errors.iter().map(|r| r.error.as_deref().unwrap()).collect::<Vec<_>>(), ["panic", "invalid", "unauthorized", "banned"]);
    assert!(calls::recent(&mut c, &Filter { since_ms: Some(finished + 60_000), ..Filter::default() }).unwrap().is_empty());
    assert_eq!(calls::recent(&mut c, &Filter { kind: Some("http"), limit: 4, ..Filter::default() }).unwrap().len(), 4);

    // Statistics per script over the test's window.
    let stats = calls::stats(&mut c, started, finished + 1).unwrap();
    let st = |script: &str| stats.iter().find(|s| s.script == script).unwrap_or_else(|| panic!("{script} in {stats:?}"));
    assert_eq!((st("notes/add").count, st("notes/add").errors, st("notes/add").failures, st("notes/add").kind.as_str()), (4, 3, 0, "http"));
    assert_eq!((st("notes/list").count, st("notes/list").errors, st("notes/list").failures), (3, 0, 0));
    assert_eq!((st("notes/boom").count, st("notes/boom").errors, st("notes/boom").failures), (1, 1, 1));
    assert!(st("ticks/fail").count >= 1 && st("ticks/fail").errors == st("ticks/fail").count && st("ticks/fail").failures == st("ticks/fail").count);
    assert!(st("ticks/tick").count >= 1 && st("ticks/tick").errors == 0 && st("ticks/tick").kind == "job");
    for s in &stats {
        assert!(0 < s.p50_micros && s.p50_micros <= s.p95_micros && s.p95_micros <= s.max_micros && s.last_ms >= started, "{s:?}");
    }
    assert!(calls::stats(&mut c, 0, started).unwrap().is_empty());
    // Room for a later replay: the columns exist and nothing fills them yet.
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_calls WHERE input IS NOT NULL OR seed IS NOT NULL"), 0);

    // What went wrong is on stderr as one JSON object per line, and nothing else is.
    s.stop();
    let log = s.stderr();
    let lines: Vec<json::Json> = log.lines().map(|l| json::parse(l).unwrap_or_else(|e| panic!("not JSON: {l}: {e}"))).collect();
    let has = |source: &str, script: Option<&str>, msg: &str| {
        lines.iter().any(|l| {
            l.get("source").and_then(|v| v.as_str()) == Some(source)
                && l.get("script").and_then(|v| v.as_str()) == script
                && l.get("level").and_then(|v| v.as_str()) == Some("error")
                && l.get("at_ms").and_then(|v| v.as_int()).is_some_and(|t| t >= started)
                && l.get("msg").and_then(|v| v.as_str()).is_some_and(|m| m.contains(msg))
        })
    };
    assert!(has("script", Some("notes/boom"), "panicked"), "{log}");
    assert!(has("panic", None, "index out of bounds") && has("panic", None, "scripts/notes/boom/body.rs"), "{log}");
    assert!(has("job", Some("ticks/fail"), "failed (attempt 1 of 5): nope"), "{log}");
    assert_eq!(lines.len(), log.lines().count());
    assert!(
        lines.iter().all(|l| {
            let src = l.get("source").and_then(|v| v.as_str()).unwrap_or("");
            let lvl = l.get("level").and_then(|v| v.as_str()).unwrap_or("");
            ["start", "server", "script", "panic", "job"].contains(&src) && (lvl != "error" || ["script", "panic", "job"].contains(&src))
        }),
        "{log}"
    );
}

#[test]
fn nothing_is_written_when_the_call_log_is_off() {
    let app = app("off", "every 1s");
    let binary = build(&app);
    let s = start(&app, &binary, &[], None);
    traffic(&s);
    let mut c = db(&app);
    // Long enough for a log that was on to have been written, and for a job to have run.
    eventually("a scheduled run happened", 10, || int(&mut c, "SELECT COUNT(*) FROM ticks") >= 2);
    std::thread::sleep(Duration::from_millis(1300));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_calls"), 0);
    assert!(calls::recent(&mut c, &Filter::default()).unwrap().is_empty());
    assert!(calls::stats(&mut c, 0, i64::MAX).unwrap().is_empty());
}

#[test]
fn the_call_log_is_held_to_its_row_cap() {
    let app = app("cap", "daily 03:17");
    let binary = build(&app);
    let s = start(&app, &binary, &[("KUMI_CALL_LOG", "1"), ("KUMI_CALL_LOG_ROWS", "50")], None);
    let mut c = db(&app);
    // Three rounds, each written on its own, so the cap is applied again and again.
    for round in 1..=3 {
        for _ in 0..70 {
            assert_eq!(request(&s, "GET", "/notes", &[ADA], "").0, 200);
        }
        eventually("the round is written", 10, || int(&mut c, "SELECT COALESCE(MAX(id), 0) FROM kumi_calls") == round * 70);
        assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_calls"), 50);
        assert_eq!(int(&mut c, "SELECT MIN(id) FROM kumi_calls"), round * 70 - 49);
    }
    let newest = calls::recent(&mut c, &Filter { limit: 1000, ..Filter::default() }).unwrap();
    assert_eq!((newest.len(), newest[0].id, newest[49].id), (50, 210, 161));
}

#[test]
fn a_closed_stderr_stops_neither_requests_nor_the_worker() {
    let app = app("closed", "every 1s");
    let binary = build(&app);
    let mut s = start(&app, &binary, &[], Some(Stdio::piped()));
    s.close_stderr();
    let mut c = db(&app);
    // A panic in a request and a failing job both write a log line, which now fails.
    assert_eq!(request(&s, "POST", "/boom", &[JSON], r#"{"key":"boom"}"#).0, 500);
    assert_eq!(request(&s, "POST", "/kick", &[JSON], "").0, 200);
    eventually("the job failed twice", 10, || int(&mut c, "SELECT COALESCE(MAX(attempts), 0) FROM kumi_jobs WHERE script = 'ticks/fail'") >= 2);
    // Requests are still answered and the worker still runs the schedule.
    assert_eq!(request(&s, "POST", "/boom", &[JSON], r#"{"key":"boom"}"#).0, 500);
    assert_eq!(request(&s, "POST", "/notes", &[ADA, JSON], r#"{"body":"hello"}"#).0, 200);
    let ticks = int(&mut c, "SELECT COUNT(*) FROM ticks");
    eventually("the schedule keeps running", 10, || int(&mut c, "SELECT COUNT(*) FROM ticks") >= ticks + 2);
}
