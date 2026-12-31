//! The two engines side by side: `kumi test --quick`, what `kumi test` says of the
//! interpreter before the compiled tests are in, and `kumi engines`.
//!
//! The wording here is held to one rule. The interpreter says how a script *behaved* on the
//! paths its tests take; the compiler says whether the code *is valid*; only compiled tests
//! are called tests that passed. Nothing in this file prints "passed" for something the
//! interpreter ran.
use crate::diag::Diags;
use crate::driver::{self, Detail, Mode, Opts};
use crate::interp::{self, ScriptRun, Verdict};
use crate::spec::{App, Spec};
use crate::{Args, Loaded, find_root, load, ms};
use kumi_rt::json;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

/// The code of "the two engines disagree".
pub const DISAGREE: &str = "E901";

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The scripts a filter of `kumi test` selects, and the part of a test name it asks for.
pub fn selected<'a>(app: &'a App, filter: Option<&str>, skip: &BTreeMap<String, usize>) -> (Vec<&'a Spec>, Option<String>) {
    let mut shards: Vec<&str> = app.specs.iter().map(|s| s.shard.as_str()).filter(|s| !skip.contains_key(*s)).collect();
    shards.dedup();
    let (only_shard, name) = driver::read_filter(filter, &shards);
    let specs = app.specs.iter().filter(|s| shards.contains(&s.shard.as_str()) && only_shard.as_deref().is_none_or(|o| s.shard == o)).collect();
    (specs, name)
}

/// True when `spec` has at least one compiled/interpreted test name containing `needle`.
fn spec_has_test(spec: &Spec, needle: &str) -> bool {
    let prop = format!("{}::tests::{}", spec.name, crate::plan::PROPERTY_TEST);
    if prop.contains(needle) {
        return true;
    }
    for (i, ex) in spec.examples.iter().enumerate() {
        let slug = crate::plan::example_test_name(i, &ex.name);
        if format!("{}::tests::{slug}", spec.name).contains(needle) {
            return true;
        }
    }
    false
}

/// A selected script paired with either `None` (run all its tests) or `Some(patterns)`
/// (run tests matching any pattern).
type SelectedSpec<'a> = (&'a Spec, Option<Vec<String>>);

/// Select the union of scripts and per-script test name patterns for zero, one, or several filters.
/// Returns `Err(filter)` naming the first filter that selects no script or test.
fn selected_many<'a>(app: &'a App, filters: &[String], skip: &BTreeMap<String, usize>) -> Result<Vec<SelectedSpec<'a>>, String> {
    if filters.is_empty() {
        let (specs, _) = selected(app, None, skip);
        return Ok(specs.into_iter().map(|s| (s, None)).collect());
    }
    // Map spec id -> None (all tests of this spec) or Some(union of test-name substrings).
    let mut chosen: BTreeMap<&str, Option<Vec<String>>> = BTreeMap::new();
    let mut seen_filters = BTreeSet::new();
    for raw in filters {
        if !seen_filters.insert(raw.as_str()) {
            continue;
        }
        // A script by its whole name is that script, not every one whose name ends like it.
        if let Some(s) = app.specs.iter().find(|s| s.id == *raw && !skip.contains_key(&s.shard)) {
            chosen.insert(s.id.as_str(), None);
            continue;
        }
        let (specs, name) = selected(app, Some(raw), skip);
        let mut matched_any = false;
        for s in specs {
            if let Some(needle) = &name {
                if !spec_has_test(s, needle) {
                    continue;
                }
                matched_any = true;
                match chosen.get_mut(s.id.as_str()) {
                    Some(None) => {}
                    Some(Some(list)) => {
                        if !list.contains(needle) {
                            list.push(needle.clone());
                        }
                    }
                    None => {
                        chosen.insert(s.id.as_str(), Some(vec![needle.clone()]));
                    }
                }
            } else {
                matched_any = true;
                chosen.insert(s.id.as_str(), None);
            }
        }
        if !matched_any {
            return Err(raw.clone());
        }
    }
    Ok(app.specs.iter().filter_map(|s| chosen.remove(s.id.as_str()).map(|only| (s, only))).collect())
}

/// What the interpreter made of the selected scripts, counted.
pub struct Interpreted {
    pub runs: Vec<ScriptRun>,
    pub ms: u128,
    /// Tests that did what the spec says.
    pub behaved: usize,
    /// Tests that did not, each with its report.
    pub failed: Vec<(String, String)>,
    /// Scripts the interpreter does not run, each with the reason.
    pub not_run: Vec<(String, String)>,
    /// Scripts all of whose selected tests ran.
    pub scripts_run: usize,
    /// Of all the scripts: not interpreted now, because an earlier run found the same and
    /// nothing they read has changed since.
    pub remembered: usize,
}

/// Run the interpreter over `specs`, keeping the tests whose name holds `name`. With
/// `fresh`, every script is interpreted now whatever an earlier run found.
pub fn interpret(app: &App, specs: &[&Spec], name: Option<&str>, fresh: bool) -> Interpreted {
    let one: Option<Vec<String>> = name.map(|n| vec![n.to_string()]);
    let items: Vec<(&Spec, Option<Vec<String>>)> = specs.iter().map(|s| (*s, one.clone())).collect();
    interpret_many(app, &items, fresh)
}

/// Run the interpreter over a per-script selection in one pass.
fn interpret_many(app: &App, items: &[(&Spec, Option<Vec<String>>)], fresh: bool) -> Interpreted {
    let t = Instant::now();
    let borrowed: Vec<(&Spec, Option<&[String]>)> = items.iter().map(|(s, o)| (*s, o.as_deref())).collect();
    let mut runs = interp::run_many(app, &borrowed, false, Some(&interp::Store::of(app, fresh)));
    // A script none of whose tests the filter names was not asked about.
    let filtered = items.iter().any(|(_, o)| o.is_some());
    runs.retain(|r| !filtered || !r.tests.is_empty() || r.refused.is_some());
    let mut out = Interpreted { runs: Vec::new(), ms: 0, behaved: 0, failed: Vec::new(), not_run: Vec::new(), scripts_run: 0, remembered: 0 };
    for r in &runs {
        out.remembered += r.remembered as usize;
        match r.not_run() {
            Some(why) => out.not_run.push((r.id.clone(), why.to_string())),
            None => out.scripts_run += 1,
        }
        for (test, v) in &r.tests {
            match v {
                // What a script that was not run through did before it stopped counts for nothing.
                Verdict::Behaved if r.not_run().is_some() => {}
                Verdict::Behaved => out.behaved += 1,
                Verdict::Failed(msg) => out.failed.push((format!("{}/{test}", r.shard), msg.clone())),
                Verdict::NotRun(_) => {}
            }
        }
    }
    out.runs = runs;
    out.ms = t.elapsed().as_millis();
    out
}

fn json_list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

fn json_str(s: &str) -> String {
    let mut o = String::new();
    json::str_into(&mut o, s);
    o
}

impl Interpreted {
    fn tests(&self) -> usize {
        self.behaved + self.failed.len()
    }
    /// The interpreter's result as one JSON object. `preliminary`: compiled tests follow.
    pub fn json(&self, preliminary: bool) -> String {
        format!(
            "{{\"event\":\"interpreter\",\"engine\":\"interpreter\",\"proves\":\"behaviour\",\"is_verdict\":false,\"preliminary\":{preliminary},\"ok\":{},\"scripts_run\":{},\"scripts_remembered\":{},\"behaved\":{},\"failed\":{},\"not_run\":{},\"ms\":{}}}",
            self.failed.is_empty(),
            self.scripts_run,
            self.remembered,
            self.behaved,
            json_list(self.failed.iter().map(|(t, m)| format!("{{\"test\":{},\"message\":{}}}", json_str(t), json_str(m)))),
            json_list(self.not_run.iter().map(|(s, why)| format!("{{\"script\":{},\"reason\":{}}}", json_str(s), json_str(why)))),
            self.ms
        )
    }
    /// The interpreter's failures, then its one line. `label` starts the line; `after` ends it.
    /// When `cap_not_run` is `Some(n)` and more than `n` scripts were skipped, only the first `n`
    /// reasons are printed individually so the preliminary output never buries the compiled verdict.
    /// There a script that took too long is not named either: the compiled tests, which are being
    /// built, are the answer to that, and when it was the only one there is nothing to say.
    fn print(&self, label: &str, after: &str, cap_not_run: Option<usize>) {
        for (test, msg) in &self.failed {
            eprintln!("{label}: `{test}` did not behave as the spec says, in kumi's interpreter:\n{}", indent(msg));
        }
        let named: Vec<_> = self.not_run.iter().filter(|(_, why)| cap_not_run.is_none() || why != interp::TOO_LONG).collect();
        if cap_not_run.is_some() && named.is_empty() && !self.not_run.is_empty() && self.tests() == 0 {
            return;
        }
        let shown = cap_not_run.map_or(named.len(), |n| named.len().min(n));
        for (script, why) in &named[..shown] {
            eprintln!("{label}: `{script}` was not run by kumi's interpreter: {why}");
        }
        if named.len() > shown {
            let more = named.len() - shown;
            eprintln!(
                "{label}: ... and {more} more {} not run by kumi's interpreter (run `kumi test --quick` to list all)",
                if more == 1 { "script" } else { "scripts" }
            );
        }
        let mut line = format!("{label}: ");
        match (self.failed.len(), self.tests()) {
            (_, 0) => line.push_str("kumi's interpreter ran no example or property test"),
            (0, n) => line.push_str(&format!(
                "{} of {} behaved as the spec says in kumi's interpreter",
                plural(n, "example or property test", "examples and property tests"),
                plural(self.scripts_run, "script", "scripts")
            )),
            (f, n) => line.push_str(&format!(
                "{f} of {} did not behave as the spec says in kumi's interpreter (above)",
                plural(n, "example or property test", "examples and property tests")
            )),
        }
        if !self.not_run.is_empty() {
            line.push_str(&format!(" · {} not run by it", plural(self.not_run.len(), "script", "scripts")));
        }
        if self.remembered > 0 {
            line.push_str(&format!(
                " · {} as found before (nothing {} changed)",
                plural(self.remembered, "script", "scripts"),
                if self.remembered == 1 { "it reads has" } else { "they read has" }
            ));
        }
        line.push_str(&format!(" · {} ms{after}", self.ms));
        eprintln!("{line}");
    }
}

fn indent(msg: &str) -> String {
    msg.lines().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n")
}

/// What the compiled tests said of their failures, without what the interpreter has already
/// printed word for word (`Interpreted::print`). A shard all of whose failures are above keeps
/// its counts and its last lines, which name every failed test and what it said; a failure the
/// interpreter did not report, or not in the same words, stays whole.
pub fn said_once(interpreted: &Interpreted, compiled: &str) -> String {
    let mut out = compiled.to_string();
    for (test, msg) in &interpreted.failed {
        let name = test.split_once('/').map_or(test.as_str(), |(_, n)| n);
        let block = format!("---- {name} stdout ----\n{}\n", msg.trim_end());
        if let Some(at) = out.find(&block) {
            let end = at + block.len();
            let end = end + out[end..].len() - out[end..].trim_start_matches('\n').len();
            out.replace_range(at..end, "");
        }
    }
    // A shard with nothing left between the head of its failures and the list of their names.
    let mut kept = String::new();
    let mut rest = out.as_str();
    while let Some(at) = rest.find("failures:\n") {
        let after = &rest[at + "failures:\n".len()..];
        let list = after.trim_start_matches('\n');
        if let Some(names) = list.strip_prefix("failures:\n")
            && let Some(end) = names.find("test result:")
        {
            kept.push_str(&rest[..at]);
            rest = &names[end..];
        } else {
            kept.push_str(&rest[..rest.len() - after.len()]);
            rest = after;
        }
    }
    kept.push_str(rest);
    kept
}

/// Compare the interpreter's verdicts with the compiled tests', wherever both exist. A
/// difference is a fault in kumi: reported with a code, and the compiled result stands.
pub fn disagreements(interpreted: &Interpreted, detail: &Detail, d: &mut Diags) -> usize {
    let mut n = 0;
    for r in &interpreted.runs {
        let Some(shard) = detail.tests.iter().find(|t| t.shard == r.shard) else { continue };
        for (test, v) in &r.tests {
            let compiled = if shard.failed.iter().any(|t| t == test) {
                Some(false)
            } else if shard.remembered || shard.passed.iter().any(|t| t == test) {
                Some(true)
            } else {
                None
            };
            let (interpreter, what) = match v {
                Verdict::Behaved => (true, "behaved as the spec says".to_string()),
                Verdict::Failed(msg) => (false, format!("failed ({})", msg.lines().next().unwrap_or(""))),
                Verdict::NotRun(_) => continue,
            };
            if compiled.is_some_and(|c| c != interpreter) {
                n += 1;
                d.fix(
                    DISAGREE,
                    &format!("scripts/{}/spec.toml", r.id),
                    format!(
                        "kumi's two engines disagree on `{}/{test}`: the compiled test {}, and in the interpreter it {what}. The compiled result stands",
                        r.shard,
                        if compiled == Some(true) { "passed" } else { "failed" }
                    ),
                    format!(
                        "nothing in the script: this is a fault in kumi's interpreter. Please report it with the script's spec.toml and body.rs; `kumi engines {}` prints the first call where the two differ. Until it is fixed, go by `kumi test`, not `kumi test --quick`, for this script",
                        r.id
                    ),
                );
            }
        }
    }
    n
}

/// Ensure the in-process interpreter has a PostgreSQL connection URL when running a Postgres app.
fn ensure_interp_pg(app: &App) -> Result<(), String> {
    if app.database != crate::spec::Database::Postgres {
        return Ok(());
    }
    let env = crate::pg::test_env()?;
    if let Some((_, url)) = env.into_iter().find(|(k, _)| k == "KUMI_TEST_PG") {
        kumi_rt::test::set_pg_url(Some(url));
    }
    Ok(())
}

/// What `kumi test` does with the interpreter while the compiled tests are being built:
/// run it over the shards whose tests are about to run, and print its result as preliminary.
pub fn preliminary(app: &App, shards: &[String], filter: Option<&str>, skip: &BTreeMap<String, usize>, json: bool, fresh: bool) -> Option<Interpreted> {
    if !interp::runs(app) || shards.is_empty() {
        return None;
    }
    if ensure_interp_pg(app).is_err() {
        return None;
    }
    let (specs, name) = selected(app, filter, skip);
    let specs: Vec<&Spec> = specs.into_iter().filter(|s| shards.contains(&s.shard)).collect();
    let got = interpret(app, &specs, name.as_deref(), fresh);
    // Release any idle Postgres test schemas held by the interpreter so the compiled test
    // binaries can reuse them immediately without creating extra schemas.
    if app.database == crate::spec::Database::Postgres {
        kumi_rt::test::set_pg_url(None);
    }
    // The compiled tests were done first: they have spoken, and nothing was waiting for this.
    if interp::stopped() {
        return None;
    }
    if json {
        println!("{}", got.json(true));
    } else {
        got.print("kumi test: preliminary", " · the compiled tests decide", Some(3));
    }
    Some(got)
}

/// How long the interpreter may go without finishing a script once the compiler's check is
/// done, before the compiled tests take over what is left.
const GRACE: std::time::Duration = std::time::Duration::from_secs(5);
/// And how long it may go on after the check however well it gets on.
const GRACE_IN_ALL: std::time::Duration = std::time::Duration::from_secs(30);

/// Wait for the interpreter (`done`) as long as it gets somewhere: on a machine with much else
/// to do its scripts take longer, and so would the compiled tests that stand in for them.
/// False when it is to be stopped.
fn gets_done(done: &std::sync::mpsc::Receiver<()>, finished: impl Fn() -> usize, grace: std::time::Duration, in_all: std::time::Duration) -> bool {
    let since = Instant::now();
    let mut before = finished();
    while done.recv_timeout(grace).is_err() {
        let now = finished();
        if now == before || since.elapsed() >= in_all {
            return false;
        }
        before = now;
    }
    true
}

/// `--affected`: the arguments with the scripts that what changed reaches as filters, or the
/// exit code when none is left to run.
fn affected(a: &Args, app: &App, bad: &BTreeMap<String, usize>, opts: &mut Opts) -> Result<Args, i32> {
    let run = crate::affected::narrow(app, a.rest.first().map(String::as_str), crate::affected::Asks::Quick, a.json, opts).map_err(|e| {
        eprintln!("kumi: {e}");
        2
    })?;
    let mut one = Args { rest: Vec::new(), ..a.clone() };
    let Some(only) = opts.only.take() else { return Ok(one) };
    if only.iter().any(|o| o.starts_with("helpers/")) {
        eprintln!("kumi test --quick: the unit tests of helpers are not run by the interpreter: `kumi test --affected` runs them");
    }
    // The interpreter runs these scripts; the compiler checks the app, as it does after a
    // filter: what did not change is remembered, and only whole can its routing table be checked.
    let picked = |s: &&Spec| only.contains(&s.shard) || only.contains(&s.id);
    let left = app.specs.iter().filter(picked).filter(|s| !bad.contains_key(&s.shard));
    one.rest = left.map(|s| s.id.clone()).collect();
    if one.rest.is_empty() {
        if run && !bad.is_empty() {
            eprintln!("kumi: nothing was run: what changed is in shards that have problems of their own (listed above).");
        }
        return Err(if bad.is_empty() { 0 } else { 1 });
    }
    Ok(one)
}

/// `kumi test --quick`.
pub fn quick(a: &Args) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    if let Err(e) = driver::check_disk_space(&root) {
        eprintln!("kumi: {e}");
        return 1;
    }
    let total = Instant::now();
    let loaded = match load(&root, a.json) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let _pg_test_lock = if loaded.app.database == crate::spec::Database::Postgres { crate::pg::lock_test_run() } else { None };
    let none_left = !loaded.app.specs.iter().any(|s| !loaded.bad.contains_key(&s.shard));
    let Loaded { app, timing, diags, bad } = match none_left {
        true => match loaded.whole_app(a.json) {
            Ok((app, timing)) => Loaded { app, timing, diags: Diags::default(), bad: BTreeMap::new() },
            Err(code) => return code,
        },
        false => loaded,
    };
    if let Err(why) = ensure_interp_pg(&app) {
        eprintln!("kumi: {why}");
        return 1;
    }
    diags.print(a.json);
    let mut opts = Opts { release: false, fresh: a.fresh, filter: None, skip: bad.keys().cloned().collect(), only: None };
    let narrowed;
    let a = match a.affected {
        false => a,
        true => match affected(a, &app, &bad, &mut opts) {
            Ok(x) => {
                narrowed = x;
                &narrowed
            }
            Err(code) => {
                if code == 0 {
                    println!("kumi test --quick: ok · nothing to run, the app passes the checks · {timing} · total {}", ms(total));
                }
                return code;
            }
        },
    };
    let chosen = match selected_many(&app, &a.rest, &bad) {
        Ok(c) => c,
        Err(missing) => {
            let shard = app.specs.iter().find(|s| !bad.contains_key(&s.shard)).map_or("shard", |s| s.shard.as_str());
            eprintln!(
                "kumi: nothing was run: no test matches `{missing}`.\n  A filter is a shard (`kumi test --quick {shard}`), a script (`kumi test --quick {shard}/<script>`), or part of a test name.\n  Test names look like `<script>::tests::example_1_<example name>` and `<script>::tests::property_random_inputs`."
            );
            return 1;
        }
    };
    if chosen.is_empty() {
        eprintln!("kumi: nothing was run: no shard or script matches `{}`", a.rest.first().map(String::as_str).unwrap_or(""));
        return 1;
    }

    // The two halves at once: behaviour in the interpreter (on a thread of its own), validity
    // by the compiler (`kumi check`: everything it checks short of linking). Both finish before
    // printing compiler errors so stderr is never interleaved and a compiler rejection is never
    // buried above interpreter skip notes.
    let mut d = Diags::default();
    let mut detail = Detail::default();
    let t_check = Instant::now();
    let json_mode = a.json;
    let (interpreted, checked, check_ms, printed_interp) = std::thread::scope(|scope| {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let (app_ref, chosen_ref, fresh) = (&app, &chosen, a.fresh);
        let worker = scope.spawn(move || {
            let res = interpret_many(app_ref, chosen_ref, fresh);
            let mut printed = false;
            // In `--json` mode, stream the interpreter's JSON line immediately upon completion
            // (nothing else writes to stdout until after `thread::scope` joins), so first-answer
            // latency does not wait on `rustc`.
            if json_mode && !res.runs.is_empty() {
                use std::io::Write as _;
                println!("{}", res.json(false));
                let _ = std::io::stdout().flush();
                printed = true;
            }
            let _ = done_tx.send(());
            (res, printed)
        });
        let checked = driver::run_with(&app, Mode::Check, &opts, &mut d, &mut detail, None);
        let check_ms = t_check.elapsed().as_millis();
        if !gets_done(&done_rx, interp::finished, GRACE, GRACE_IN_ALL) {
            interp::stop();
        }
        let (interpreted, printed_interp) = worker.join().expect("the interpreter's thread");
        interp::reset_stop();
        crate::pg::sweep_tests();
        (interpreted, checked, check_ms, printed_interp)
    });
    let mut rejected: Vec<String> = detail.rejected.iter().map(|(s, _)| s.clone()).collect();
    rejected.extend(crate::sort_problems(&d).1.into_keys());
    rejected.sort();
    rejected.dedup();
    let selected_shards: BTreeSet<&str> = chosen.iter().map(|(s, _)| s.shard.as_str()).collect();
    let relevant_bad: BTreeSet<&str> = if a.rest.is_empty() || a.affected {
        bad.keys().map(String::as_str).collect()
    } else {
        bad.keys().map(String::as_str).filter(|s| selected_shards.contains(*s)).collect()
    };
    let shards = checked.as_ref().map_or(0, |r| r.shards);
    let valid = checked.is_ok() && rejected.is_empty() && relevant_bad.is_empty();
    if a.json {
        if !printed_interp {
            println!("{}", interpreted.json(false));
        }
    } else {
        // When the compiler rejected a shard, keep skip notes brief so the real compiler error
        // right below stays in immediate view.
        interpreted.print("kumi test --quick", "", if valid { None } else { Some(5) });
    }
    d.print(a.json);
    if let Err(e) = &checked
        && !e.is_empty()
    {
        eprintln!("{}", e.trim_end());
    }
    if a.json {
        println!(
            "{{\"event\":\"compiler\",\"engine\":\"compiler\",\"proves\":\"validity\",\"is_verdict\":false,\"ok\":{valid},\"shards\":{shards},\"rejected\":{},\"skipped\":{},\"ms\":{check_ms}}}",
            json_list(rejected.iter().map(|s| json_str(s))),
            json_list(bad.keys().map(|s| json_str(s)))
        );
    } else if valid {
        eprintln!(
            "kumi test --quick: the code is valid per the compiler: its check (`kumi check`) accepts {} · {check_ms} ms",
            plural(shards, "shard", "shards")
        );
    } else {
        let mut why = Vec::new();
        if !rejected.is_empty() {
            why.push(format!("the compiler's check rejects {} ({})", plural(rejected.len(), "shard", "shards"), rejected.join(", ")));
        }
        if !bad.is_empty() {
            why.push(format!("the checks before it stopped {} ({})", plural(bad.len(), "shard", "shards"), bad.keys().cloned().collect::<Vec<_>>().join(", ")));
        }
        if why.is_empty() {
            why.push("the compile check did not finish".to_string());
        }
        eprintln!("kumi test --quick: the code is not valid: {} (messages above) · {check_ms} ms", why.join("; "));
    }
    if interpreted.runs.is_empty() {
        let shard = chosen.first().map_or("shard", |(s, _)| s.shard.as_str());
        eprintln!(
            "kumi: nothing was run: no test matches `{}`.\n  A filter is a shard (`kumi test --quick {shard}`), a script (`kumi test --quick {shard}/<script>`), or part of a test name.\n  Test names look like `<script>::tests::example_1_<example name>` and `<script>::tests::property_random_inputs`.",
            a.rest.first().map(String::as_str).unwrap_or("")
        );
        return 1;
    }

    // What the interpreter did not run is tested the slow way: the compiled tests of the
    // shards those scripts are in. A shard the compiler rejects has no tests to run.
    let needs_compiled: BTreeSet<String> = interpreted.runs.iter().filter(|r| r.not_run().is_some()).map(|r| r.shard.clone()).collect();
    let fallback: BTreeSet<String> = needs_compiled.iter().filter(|s| !rejected.contains(s)).cloned().collect();
    let mut compiled_ok = true;
    let mut compiled_passed = 0;
    let mut compiled_built = 0usize;
    let mut disagree = 0;
    if !fallback.is_empty() {
        let t = Instant::now();
        let fallback_filters: Vec<String> = a
            .rest
            .iter()
            .filter(|f| {
                let (specs, name) = selected(&app, Some(f), &bad);
                specs.iter().any(|s| fallback.contains(&s.shard) && name.as_deref().is_none_or(|n| spec_has_test(s, n)))
            })
            .cloned()
            .collect();
        let base_opts = Opts {
            release: false,
            fresh: a.fresh,
            filter: fallback_filters.first().cloned(),
            skip: bad.keys().cloned().collect(),
            only: Some(fallback.clone()),
        };
        let mut d = Diags::default();
        let mut detail = Detail::default();
        let ran = if a.affected && !a.rest.is_empty() {
            let only = interpreted.not_run.iter().map(|(id, _)| id.clone()).collect();
            driver::run_with(&app, Mode::Test, &Opts { filter: None, only: Some(only), ..base_opts }, &mut d, &mut detail, None)
        } else if fallback_filters.len() >= 2 {
            // Run the union of filters that hit fallback shards, scoped strictly to `fallback`.
            let mut passes = crate::union_passes(&fallback_filters, &app, &base_opts);
            for p in &mut passes {
                p.only = Some(match p.only.take() {
                    Some(set) => set.intersection(&fallback).cloned().collect(),
                    None => fallback.clone(),
                });
            }
            passes.retain(|p| p.only.as_ref().is_none_or(|o| !o.is_empty()));
            if passes.is_empty() { Ok(driver::Report::default()) } else { crate::run_passes(&app, Mode::Test, &passes, &mut d, &mut detail) }
        } else {
            driver::run_with(&app, Mode::Test, &base_opts, &mut d, &mut detail, None)
        };
        crate::pg::sweep_tests();
        d.print(a.json);
        let mut differ = Diags::default();
        disagree = disagreements(&interpreted, &detail, &mut differ);
        differ.print(a.json);
        let names = fallback.iter().cloned().collect::<Vec<_>>().join(", ");
        match &ran {
            Ok(r) => {
                compiled_passed = r.tests_passed;
                compiled_built = r.built;
            }
            Err(e) => {
                compiled_ok = false;
                if !e.is_empty() {
                    eprintln!("{}", e.trim_end());
                }
            }
        }
        if a.json {
            println!(
                "{{\"event\":\"compiled_tests\",\"engine\":\"compiled\",\"proves\":\"tests\",\"is_verdict\":true,\"why\":{},\"shards\":{},\"ok\":{compiled_ok},\"passed\":{compiled_passed},\"ms\":{}}}",
                json_str("scripts the interpreter does not run"),
                json_list(fallback.iter().map(|s| json_str(s))),
                t.elapsed().as_millis()
            );
        } else if compiled_ok {
            eprintln!(
                "kumi test --quick: compiled tests instead, for {} ({names}): {compiled_passed} tests passed · {} ms",
                plural(fallback.len(), "shard", "shards"),
                t.elapsed().as_millis()
            );
        } else {
            eprintln!(
                "kumi test --quick: compiled tests instead, for {} ({names}): failed (above) · {} ms",
                plural(fallback.len(), "shard", "shards"),
                t.elapsed().as_millis()
            );
        }
    }
    driver::prune_after(&root, checked.as_ref().map_or(0, |r| r.built) + compiled_built);

    let behaved = interpreted.failed.is_empty();
    let ok = behaved && valid && compiled_ok;
    let in_interpreter = interpreted.scripts_run;
    let in_compiled = interpreted.not_run.len();
    // Scripts in a shard the compiler rejects were run by neither engine's tests.
    let untested = interpreted.runs.iter().filter(|r| r.not_run().is_some() && rejected.contains(&r.shard)).count();
    if a.json {
        println!(
            "{{\"event\":\"summary\",\"command\":\"test --quick\",\"ok\":{ok},\"behaved\":{behaved},\"valid\":{valid},\"compiled_tests\":{},\"is_verdict\":false,\"scripts_in_interpreter\":{in_interpreter},\"scripts_in_compiled_tests\":{},\"scripts_not_tested\":{untested},\"disagreements\":{disagree},\"ms\":{}}}",
            json_str(match (fallback.is_empty(), compiled_ok) {
                (true, _) => "not run",
                (false, true) => "passed",
                (false, false) => "failed",
            }),
            in_compiled - untested,
            total.elapsed().as_millis()
        );
    } else {
        let mut line = format!("kumi test --quick: {} · ", if ok { "ok" } else { "failed" });
        line.push_str(&match (in_interpreter, in_compiled - untested) {
            (i, 0) => format!("behaviour of {} by kumi's interpreter", plural(i, "script", "scripts")),
            (0, c) => format!("{} tested by compiled tests", plural(c, "script", "scripts")),
            (i, c) => format!(
                "behaviour of {} by kumi's interpreter, {} tested by compiled tests instead",
                plural(i, "script", "scripts"),
                plural(c, "script", "scripts")
            ),
        });
        if untested > 0 {
            line.push_str(&format!(", {} not tested (the compiler rejects their shard)", plural(untested, "script", "scripts")));
        }
        line.push_str(" · validity by the compiler");
        if in_interpreter > 0 {
            line.push_str(" · the interpreter's part is not a test result: run `kumi test` for the verdict");
        }
        line.push_str(&format!(" · {timing} · total {}", ms(total)));
        if ok {
            println!("{line}");
        } else {
            eprintln!("{line}");
        }
    }
    if ok { 0 } else { 1 }
}

/// `kumi engines [filter]`: every call of every selected script's tests in both engines,
/// and everything each call did, compared.
pub fn engines(a: &Args) -> i32 {
    let root = match find_root(a.dir.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let (app, _) = match load(&root, a.json).and_then(|l| l.whole_app(a.json)) {
        Ok(x) => x,
        Err(code) => return code,
    };
    if let Err(why) = ensure_interp_pg(&app) {
        eprintln!("kumi engines: {why}");
        return 2;
    }
    let filter = a.rest.first().map(String::as_str);
    let none = BTreeMap::new();
    let specs: Vec<&Spec> = match filter {
        // A script by its id, or everything `kumi test` would select.
        Some(f) if app.specs.iter().any(|s| s.id == f) => app.specs.iter().filter(|s| s.id == f).collect(),
        _ => selected(&app, filter, &none).0,
    };
    if specs.is_empty() {
        eprintln!("kumi engines: no shard or script matches `{}`", filter.unwrap_or(""));
        return 1;
    }
    let mut shards: Vec<String> = specs.iter().map(|s| s.shard.clone()).collect();
    shards.dedup();
    let mut d = Diags::default();
    let programs: Vec<(String, String)> = shards.iter().map(|sh| (sh.clone(), interp::trace::shard_program(&app, sh, &mut d))).collect();
    if !d.ok() {
        d.print(a.json);
        return 1;
    }
    let compiled = match driver::run_programs(&app, &programs, a.fresh) {
        Ok(out) => interp::by_script(&out.concat()),
        Err(e) => {
            eprintln!("{}\nkumi engines: the compiled side could not be built or run", e.trim_end());
            return 1;
        }
    };
    let runs = interp::run(&app, &specs, true, None, None);
    let calls = |t: &str| t.lines().filter(|l| l.starts_with("result ") || *l == "panic").count();
    let (mut same, mut same_calls, mut different, mut refused) = (0, 0, Vec::new(), Vec::new());
    for r in &runs {
        let theirs = compiled.get(&r.id).map(String::as_str).unwrap_or("");
        if let Some(why) = r.not_run() {
            refused.push((r.id.clone(), why.to_string()));
            continue;
        }
        if theirs == r.trace {
            same += 1;
            same_calls += calls(theirs);
            continue;
        }
        // The first line that differs, with the heading and input it belongs to.
        let (mut heading, mut input) = ("", "");
        let mut at = String::from("one engine made more calls than the other");
        let mut ours = r.trace.lines();
        for c in theirs.lines() {
            let i = ours.next().unwrap_or("");
            if c.starts_with("## ") {
                heading = c;
            }
            if c.starts_with("input ") {
                input = c;
            }
            if c != i {
                at = format!("{heading}\n  {input}\n  compiled:    {c}\n  interpreter: {i}");
                break;
            }
        }
        different.push((r.id.clone(), at));
    }
    if a.json {
        println!(
            "{{\"event\":\"engines\",\"ok\":{},\"scripts_identical\":{same},\"calls_identical\":{same_calls},\"different\":{},\"not_run\":{}}}",
            different.is_empty() && refused.is_empty(),
            json_list(different.iter().map(|(s, at)| format!("{{\"script\":{},\"first_difference\":{}}}", json_str(s), json_str(at)))),
            json_list(refused.iter().map(|(s, why)| format!("{{\"script\":{},\"reason\":{}}}", json_str(s), json_str(why))))
        );
    } else {
        for (s, at) in &different {
            eprintln!(
                "kumi engines: `{s}` differs between the engines. This is a fault in kumi's interpreter: please report it with the script's spec.toml and body.rs.\n  {at}"
            );
        }
        for (s, why) in &refused {
            eprintln!("kumi engines: `{s}` is not run by the interpreter: {why}");
        }
        println!(
            "kumi engines: {} · {} compared in both engines, every call's result, mails, jobs, session, page and tables: {} identical ({same_calls} calls), {} different, {} not run by the interpreter",
            if !different.is_empty() {
                "different"
            } else if !refused.is_empty() {
                "incomplete"
            } else {
                "identical"
            },
            plural(runs.len(), "script", "scripts"),
            same,
            different.len(),
            refused.len()
        );
    }
    match (different.is_empty(), refused.is_empty()) {
        (false, _) => 1,
        (true, false) => 3,
        (true, true) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::ShardTests;

    #[test]
    fn a_failure_is_said_once_only_when_both_engines_say_the_same() {
        let failed = |list: &[(&str, &str)]| Interpreted {
            runs: Vec::new(),
            ms: 0,
            behaved: 0,
            failed: list.iter().map(|(t, m)| (t.to_string(), m.to_string())).collect(),
            not_run: Vec::new(),
            scripts_run: 1,
            remembered: 0,
        };
        let block = |n: &str, m: &str| format!("---- {n} stdout ----\n{m}\n\n");
        let end =
            "test result: FAILED. 1 passed; 2 failed; 0 ignored\n\nin short (2 failed; the whole of each is above):\n  a::tests::one: x\n  a::tests::two: y\n";
        let said = |blocks: &str| format!("tests failed in shard `s`:\nfailures:\n\n{blocks}\nfailures:\n    a::tests::one\n    a::tests::two\n\n{end}");
        let both = said(&(block("a::tests::one", "x\nrows: 1") + &block("a::tests::two", "y")));
        // All of it was printed: the counts and the last lines stay.
        assert_eq!(said_once(&failed(&[("s/a::tests::one", "x\nrows: 1"), ("s/a::tests::two", "y")]), &both), format!("tests failed in shard `s`:\n{end}"));
        // One was not, or not in the same words: it stays whole, and so does the list of names.
        for other in [vec![("s/a::tests::one", "x\nrows: 1")], vec![("s/a::tests::one", "x\nrows: 1"), ("s/a::tests::two", "z")]] {
            assert_eq!(said_once(&failed(&other), &both), said(&block("a::tests::two", "y")));
        }
        assert_eq!(said_once(&failed(&[]), &both), both);
        // Two shards, one of them the compiler's own error.
        let two = format!("error[E0308]: mismatched types\n\n{both}");
        assert_eq!(
            said_once(&failed(&[("s/a::tests::one", "x\nrows: 1"), ("s/a::tests::two", "y")]), &two),
            format!("error[E0308]: mismatched types\n\ntests failed in shard `s`:\n{end}")
        );
    }

    #[test]
    fn the_interpreter_is_waited_for_while_it_gets_somewhere() {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        let ms = std::time::Duration::from_millis;
        // `scripts` of them, one every `each`, for a waiter with these limits.
        let waited = |scripts: usize, each: std::time::Duration, grace, in_all| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (n, over) = (AtomicUsize::new(0), std::sync::atomic::AtomicBool::new(false));
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    for _ in 0..scripts {
                        std::thread::sleep(each);
                        if over.load(Relaxed) {
                            return;
                        }
                        n.fetch_add(1, Relaxed);
                    }
                    let _ = tx.send(());
                });
                let done = gets_done(&rx, || n.load(Relaxed), grace, in_all);
                over.store(true, Relaxed);
                done
            })
        };
        assert!(waited(30, ms(20), ms(300), ms(60_000)), "scripts were done all the time");
        assert!(!waited(1, ms(1500), ms(50), ms(60_000)), "nothing was done for thirty times the grace");
        assert!(!waited(1000, ms(10), ms(200), ms(500)), "longer than it may take in all");
    }

    fn interpreted(tests: &[(&str, Verdict)]) -> Interpreted {
        let run = ScriptRun {
            id: "notes/add".into(),
            shard: "notes".into(),
            tests: tests.iter().map(|(n, v)| (n.to_string(), v.clone())).collect(),
            refused: None,
            trace: String::new(),
            remembered: false,
        };
        Interpreted { runs: vec![run], ms: 0, behaved: 0, failed: Vec::new(), not_run: Vec::new(), scripts_run: 1, remembered: 0 }
    }

    fn compiled(remembered: bool, passed: &[&str], failed: &[&str]) -> Detail {
        Detail {
            before_build: None,
            rejected: Vec::new(),
            tests: vec![ShardTests {
                shard: "notes".into(),
                remembered,
                passed: passed.iter().map(|s| s.to_string()).collect(),
                failed: failed.iter().map(|s| s.to_string()).collect(),
            }],
        }
    }

    #[test]
    fn a_difference_between_the_engines_is_an_error_that_says_which_result_stands() {
        let (ex, prop) = ("add::tests::example_1_works", "add::tests::property_random_inputs");
        let both = interpreted(&[(ex, Verdict::Behaved), (prop, Verdict::Failed("scripts/notes/add/spec.toml: invariant broken\n  more".into()))]);
        // The same verdicts from the compiled tests: nothing to say.
        let mut d = Diags::default();
        assert_eq!(disagreements(&both, &compiled(false, &[ex], &[prop]), &mut d), 0);
        assert!(d.ok());
        // The compiled test of the example failed, and the compiled property test passed: two differences.
        assert_eq!(disagreements(&both, &compiled(false, &[prop], &[ex]), &mut d), 2);
        assert_eq!(d.list.len(), 2);
        for x in &d.list {
            assert_eq!((x.code, x.file.as_str()), (DISAGREE, "scripts/notes/add/spec.toml"));
            assert!(x.msg.contains("kumi's two engines disagree on `notes/add::tests::") && x.msg.ends_with("The compiled result stands"), "{}", x.msg);
            let fix = x.fix.as_deref().unwrap_or_default();
            assert!(fix.contains("a fault in kumi's interpreter") && fix.contains("Please report it") && fix.contains("`kumi engines notes/add`"), "{fix}");
        }
        assert!(d.list[0].msg.contains("the compiled test failed, and in the interpreter it behaved as the spec says"), "{}", d.list[0].msg);
        assert!(
            d.list[1].msg.contains("the compiled test passed, and in the interpreter it failed (scripts/notes/add/spec.toml: invariant broken)"),
            "{}",
            d.list[1].msg
        );
        // A shard remembered as passed: every one of its tests passed, so a failure in the interpreter differs.
        let mut d = Diags::default();
        assert_eq!(disagreements(&both, &compiled(true, &[], &[]), &mut d), 1);
        // Where one engine has no verdict there is nothing to compare: a test the interpreter
        // did not run, a test the compiled run did not make (a filter), a shard that was not tested.
        let mut d = Diags::default();
        let unknown = interpreted(&[(ex, Verdict::NotRun("a construct".into())), (prop, Verdict::Behaved)]);
        assert_eq!(disagreements(&unknown, &compiled(false, &[], &[ex]), &mut d), 0);
        assert_eq!(disagreements(&both, &Detail::default(), &mut d), 0);
        assert!(d.ok());
    }
}
