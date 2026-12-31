//! Scheduled jobs, end to end: a small app is built in a temp folder and its binary is run.
//! The arithmetic of schedules is unit-tested in the runtime (`kumi-rt/src/sched.rs`).
use crate::background;
use background::*;
use kumi_rt::db::{Conn, Val};
use kumi_rt::sched::{self, LastRun, Schedule};
use std::time::Duration;

/// CPU time the process has used so far, in clock ticks (100 a second).
#[cfg(target_os = "linux")]
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    // The fields after the command name, which may itself contain spaces.
    let rest: Vec<&str> = stat.rsplit_once(')').unwrap().1.split_whitespace().collect();
    rest[11].parse::<u64>().unwrap() + rest[12].parse::<u64>().unwrap()
}

/// The same on macOS, which has no `/proc`: `ps` prints user plus system time as
/// `minutes:seconds.hundredths`.
#[cfg(target_os = "macos")]
fn cpu_ticks(pid: u32) -> u64 {
    let out = std::process::Command::new("ps").args(["-o", "time=", "-p", &pid.to_string()]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let seconds = text.trim().split(':').fold(0.0, |total, part| total * 60.0 + part.parse::<f64>().unwrap_or_else(|_| panic!("ps printed {text:?}")));
    (seconds * 100.0).round() as u64
}

#[test]
fn a_job_on_every_1s_runs_once_per_tick() {
    let app = app("every", "every 1s");
    let binary = build(&app);
    let before = now_ms();
    let mut s = start(&app, &binary, &[], None);
    std::thread::sleep(Duration::from_millis(4300));
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let cpu = cpu_ticks(s.pid());
    let mut c = db(&app);
    // Let a run that is in flight finish before the count is taken.
    eventually("no job is waiting", 5, || int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE done_ms IS NULL") == 0);
    s.stop();
    let after = now_ms();
    let runs: Vec<i64> = c.query("SELECT at_ms FROM ticks ORDER BY id", &[]).unwrap().iter().map(|r| if let Val::Int(t) = r[0] { t } else { 0 }).collect();
    // It ran again and again, and never more often than seconds went by. (That each due time
    // queues exactly one run is pinned down with a fixed clock in the runtime's unit tests.)
    let seconds_passed = after.div_euclid(1000) - before.div_euclid(1000);
    assert!(runs.len() >= 2, "{runs:?}");
    assert!(runs.len() as i64 <= seconds_passed, "{} runs in {seconds_passed} s: {runs:?}", runs.len());
    assert!(runs.windows(2).all(|w| w[0] < w[1]) && runs[0] >= before && *runs.last().unwrap() <= after, "{runs:?}");
    // No run started before its second: a run for the tick at second N has a time at or after N.
    let seconds: Vec<i64> = runs.iter().map(|t| t.div_euclid(1000)).collect();
    assert!(seconds.windows(2).all(|w| w[0] <= w[1]), "{runs:?}");
    // The queue holds one finished row for the schedule, not one per run.
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'ticks/tick'"), 1);
    let rows = sched::list(&mut c).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.script.as_str(), row.spec.as_str()), ("ticks/tick", "every 1s"));
    // (Waiting only if the server was stopped in the instant between queueing a run and running it.)
    assert!(matches!(row.last, LastRun::Done(t) if t == *runs.last().unwrap()) || row.last == LastRun::Waiting, "{row:?}");
    assert_eq!(row.next_ms % 1000, 0);
    assert!(row.next_ms > row.last_ms.unwrap() && row.next_ms - row.last_ms.unwrap() <= 1000, "{row:?}");
    // Between runs the worker sleeps: four seconds of this cost next to no CPU time.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(cpu < 100, "the idle server used {cpu} CPU ticks in 4 s");
    assert!(s.stderr().lines().all(|l| l.contains("\"level\":\"info\"")), "nothing went wrong, so only info startup lines may be logged:\n{}", s.stderr());
}

#[test]
fn missed_times_run_once_and_a_restart_repeats_nothing() {
    let app = app("restart", "daily 03:17");
    let binary = build(&app);
    let plan = Schedule::parse("daily 03:17").unwrap();
    let mut c = db(&app);
    // First start: the schedule is planned for its next time, and nothing runs.
    let mut s = start(&app, &binary, &[], None);
    eventually("the schedule is stored", 5, || !sched::list(&mut c).unwrap_or_default().is_empty());
    let row = sched::list(&mut c).unwrap().remove(0);
    assert_eq!((row.last, row.last_ms), (LastRun::Never, None));
    assert!(row.next_ms > now_ms() && row.next_ms == plan.next_after(row.next_ms - 1), "{row:?}");
    s.stop();
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM ticks"), 0);
    // A restart leaves the plan alone.
    let mut s = start(&app, &binary, &[], None);
    std::thread::sleep(Duration::from_millis(400));
    s.stop();
    assert_eq!(sched::list(&mut c).unwrap()[0], row);
    // The server is down while the job comes due three times.
    c.exec("UPDATE kumi_schedules SET next_ms = ?1", &[Val::Int(now_ms() - 3 * 86_400_000)]).unwrap();
    let started = now_ms();
    let mut s = start(&app, &binary, &[], None);
    eventually("the missed run happened", 5, || int(&mut c, "SELECT COUNT(*) FROM ticks") == 1);
    std::thread::sleep(Duration::from_millis(700));
    s.stop();
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM ticks"), 1, "three missed times are one run");
    let after = sched::list(&mut c).unwrap().remove(0);
    assert!(after.last_ms.unwrap() >= started && matches!(after.last, LastRun::Done(t) if t >= started), "{after:?}");
    assert_eq!(after.next_ms, plan.next_after(after.last_ms.unwrap()));
    // Starting again repeats nothing.
    let mut s = start(&app, &binary, &[], None);
    std::thread::sleep(Duration::from_millis(1200));
    s.stop();
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM ticks"), 1);
    assert_eq!(sched::list(&mut c).unwrap()[0], after);
}

#[test]
fn a_schedule_that_cannot_be_read_is_refused_with_the_accepted_forms() {
    let app = app("bad", "every tuesday");
    let (ok, out) = kumi(&app.0, &["check"]);
    assert!(!ok, "{out}");
    assert!(out.contains("error[E022] scripts/ticks/tick/spec.toml: cannot read schedule `every tuesday`"), "{out}");
    assert!(out.contains("fix: write `every <n>s`") && out.contains("`daily HH:MM [TZ]`") && out.contains("five cron fields") && out.contains("UTC"), "{out}");
    for (schedule, why) in [
        ("0 0 31 2 *", "would never run"),
        ("61 * * * *", "minute `61` is outside 0 to 59"),
        ("daily 25:00", "is not a time of day"),
        ("every 0m", "at least 1"),
    ] {
        let app = app_with("bad2", |spec| spec.replace("every tuesday", schedule));
        let (ok, out) = kumi(&app.0, &["check"]);
        assert!(!ok && out.contains("error[E022]") && out.contains(why), "{schedule}: {out}");
    }
}

/// The app with `ticks/tick`'s spec rewritten.
fn app_with(name: &str, edit: impl Fn(&str) -> String) -> AppDir {
    let a = app(name, "every tuesday");
    let spec = a.0.join("scripts/ticks/tick/spec.toml");
    std::fs::write(&spec, edit(&std::fs::read_to_string(&spec).unwrap())).unwrap();
    a
}

#[test]
fn only_a_job_without_required_input_can_have_a_schedule() {
    // A schedule on something that is not a job.
    let a = app("notjob", "every 1h");
    let spec = a.0.join("scripts/notes/add/spec.toml");
    std::fs::write(&spec, format!("schedule = \"every 1h\"\n{}", std::fs::read_to_string(&spec).unwrap())).unwrap();
    let (ok, out) = kumi(&a.0, &["check"]);
    assert!(!ok && out.contains("error[E022] scripts/notes/add/spec.toml: only a job can have a schedule"), "{out}");
    drop(a);
    // A scheduled job is run with no input, so it cannot require any.
    let a = app("input", "every 1h");
    let spec = a.0.join("scripts/ticks/tick/spec.toml");
    let text = std::fs::read_to_string(&spec).unwrap();
    std::fs::write(
        &spec,
        text.replace("[output]", "[input]\nsince = \"int\"\nforce = \"bool\"\nlabel = { type = \"text\", max = 9, optional = true }\n\n[output]"),
    )
    .unwrap();
    let (ok, out) = kumi(&a.0, &["check"]);
    assert!(!ok && out.contains("error[E022] scripts/ticks/tick/spec.toml: a scheduled job runs with no input, but `since` is required"), "{out}");
    assert!(out.contains("fix: make it optional (since = \"int?\")"), "{out}");
    // A bool that is left out reads as false, and optional text may be absent: only `since` is in the way.
    assert_eq!(out.lines().filter(|l| l.contains("E022")).count(), 1, "{out}");
    // Optional input is fine.
    let text = std::fs::read_to_string(&spec)
        .unwrap()
        .replace("since = \"int\"", "since = \"int?\"")
        .replace("ok = { id = 1 }", "input = { force = false }\nok = { id = 1 }");
    std::fs::write(&spec, text).unwrap();
    let (ok, out) = kumi(&a.0, &["check"]);
    assert!(ok, "{out}");
}

#[test]
fn routes_and_show_print_the_schedule() {
    let a = app("routes", "*/5 9-17 * * mon-fri");
    let (ok, out) = kumi(&a.0, &["routes"]);
    assert!(ok, "{out}");
    let line = |id: &str| out.lines().find(|l| l.contains(id)).unwrap_or_else(|| panic!("{id} in {out}")).split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(line("ticks/tick"), "JOB */5 9-17 * * mon-fri ticks/tick");
    assert_eq!(line("ticks/fail"), "JOB ticks/fail");
    assert_eq!(line("notes/add"), "POST /notes notes/add user");
    // The columns still line up.
    let col = |id: &str| out.lines().find(|l| l.contains(id)).unwrap().find(id).unwrap();
    assert_eq!(col("ticks/tick"), col("notes/add"));
    assert_eq!(col("ticks/tick"), col("ticks/fail"));
    let (ok, out) = kumi(&a.0, &["show", "ticks/tick"]);
    assert!(ok && out.starts_with("// ticks/tick · job · schedule: */5 9-17 * * mon-fri\n"), "{out}");
}
