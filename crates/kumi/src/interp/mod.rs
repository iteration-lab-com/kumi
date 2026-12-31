//! kumi's interpreter for script bodies: it runs a script's examples and its property test
//! straight from `spec.toml` and `body.rs`, with no generated code and no compiler.
//!
//! What it is for: an answer to "does this behave as the spec says" in milliseconds
//! (`kumi test --quick`). What it is not: a judge of whether a body is valid. It executes
//! the paths the tests take and checks nothing else, so a body the compiler rejects (a moved
//! value, a missing `mut`, a wrong type in a branch no test reaches) can run here without a
//! complaint. Types and ownership are the compiler's to decide, and the tests that count are
//! the compiled ones (`kumi test`).
//!
//! How it is kept from saying something the compiled code would not:
//! - everything it knows is an allow-list (`eval.rs`): a construct, a method or a type
//!   decision outside it ends the test as "not run", never as a guess;
//! - the tests it runs are the plan the generated tests are written from (`plan.rs`), with the
//!   runtime's own test database, input generator and commit path;
//! - `kumi engines` runs every call of every test in both engines and compares everything
//!   each call did; kumi's own suite does that for its example apps (`tests/engines.rs`),
//!   and `kumi test` compares the two engines' verdicts whenever it has both.
pub mod ast;
pub mod eval;
pub mod harness;
pub mod infer;
pub mod known;
pub mod parse;
pub mod store;
pub mod trace;
pub mod value;

use crate::diag::Diags;
use crate::plan;
use crate::spec::{App, Database, Spec};
pub use harness::Verdict;
use std::cell::Cell;
use std::collections::BTreeMap;
pub use store::Store;

/// What the interpreter made of one script.
pub struct ScriptRun {
    pub id: String,
    pub shard: String,
    /// Each test under the name its compiled twin has (`<script>::tests::<function>`).
    pub tests: Vec<(String, Verdict)>,
    /// The interpreter could not take the script on at all (its body, its view).
    pub refused: Option<String>,
    /// What every call did, when a trace was asked for.
    pub trace: String,
    /// Not interpreted now: found by an earlier run, with nothing the script's tests read
    /// changed since (`store.rs`).
    pub remembered: bool,
}

impl ScriptRun {
    /// Why the script counts as not run: nothing about it is known from here.
    pub fn not_run(&self) -> Option<&str> {
        self.refused.as_deref().or_else(|| {
            self.tests.iter().find_map(|(_, v)| match v {
                Verdict::NotRun(why) => Some(why.as_str()),
                _ => None,
            })
        })
    }
}

/// Whether the interpreter takes this app on at all (both SQLite and PostgreSQL apps).
pub fn runs(_app: &App) -> bool {
    true
}

/// Set when nobody waits for the interpreter any more (`kumi test`, once its compiled
/// tests are in). What it is running then ends as not run, and nothing of it is kept.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn stop() {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn reset_stop() {
    STOP.store(false, std::sync::atomic::Ordering::Relaxed);
}

pub fn stopped() -> bool {
    STOP.load(std::sync::atomic::Ordering::Relaxed)
}

/// How many scripts have been gone through since `kumi` started: whoever waits for the
/// interpreter sees by it whether it is getting anywhere.
static FINISHED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn finished() -> usize {
    FINISHED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Why a script was not run that `stop` came before or into.
pub(crate) const STOPPED: &str = "the compiler was done first, and the interpreter was stopped";

/// How long the interpreter works on one script (checked every 1024 steps and between examples
/// and property sequences), so a heavy helper or a large schema never stalls `kumi test --quick`.
/// Where the system says how long a thread was on a processor, that is what counts: which
/// scripts are run does not depend on what else the machine does.
const SCRIPT_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);
/// And how long it may take by the clock on a busy machine.
const SCRIPT_WAIT: std::time::Duration = std::time::Duration::from_secs(12);

/// Why a script that used up `SCRIPT_BUDGET` was not run.
pub(crate) const TOO_LONG: &str = "took longer than 3s to interpret; left for compiled tests";

/// How many scripts are interpreted at once. The compiler works at the same time on what the
/// user waits for in the end, so the interpreter takes half of the machine's threads. On
/// PostgreSQL one: there a test waits for the server, which has its own processes.
fn workers(app: &App, scripts: usize) -> usize {
    if app.database == Database::Postgres {
        return 1;
    }
    crate::driver::available_cpus().div_ceil(2).min(MAX_WORKERS).min(scripts).max(1)
}

/// More have nothing to do: with the seed's rows kept from one test to the next, the
/// interpreter's whole work for an app of hundreds of scripts is a few seconds of one thread.
const MAX_WORKERS: usize = 8;

thread_local! {
    /// Set on the interpreter's threads: a panic there is caught and becomes a verdict, so the
    /// panic hook has nothing to print.
    static QUIET: Cell<bool> = const { Cell::new(false) };
    /// What is left of the script's budget on this interpreter thread.
    static BUDGET: Cell<Option<Budget>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Budget {
    /// When to look next, and when it is over whatever a look says.
    look: std::time::Instant,
    end: std::time::Instant,
    /// How long the thread had been on a processor when the script began.
    began: Option<std::time::Duration>,
}

impl Budget {
    fn new() -> Budget {
        let now = std::time::Instant::now();
        Budget { look: now + SCRIPT_BUDGET, end: now + SCRIPT_WAIT, began: on_a_processor() }
    }
}

/// How long this thread has been on a processor so far, where the system says (Linux).
fn on_a_processor() -> Option<std::time::Duration> {
    let said = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    said.split(' ').next()?.parse().ok().map(std::time::Duration::from_nanos)
}

pub(crate) fn script_timed_out() -> bool {
    let Some(b) = BUDGET.get() else { return false };
    let now = std::time::Instant::now();
    if now < b.look {
        return false;
    }
    let used = b.began.and_then(|began| Some(on_a_processor()?.saturating_sub(began)));
    match used {
        Some(used) if used < SCRIPT_BUDGET && now < b.end => {
            let rest = (SCRIPT_BUDGET - used).max(std::time::Duration::from_millis(20));
            BUDGET.set(Some(Budget { look: (now + rest).min(b.end), ..b }));
            false
        }
        _ => true,
    }
}

fn quiet_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET.with(|q| q.get()) {
                before(info);
            }
        }));
    });
}

fn own_fault(what: &str, p: Box<dyn std::any::Any + Send>) -> Verdict {
    let msg = match p.downcast::<String>() {
        Ok(s) => *s,
        Err(p) => p.downcast::<&'static str>().map_or_else(|_| "a panic".to_string(), |s| s.to_string()),
    };
    Verdict::NotRun(format!("the interpreter itself failed in {what} ({msg}). This is a fault in kumi, not in the script: please report it"))
}

pub(crate) fn parse_helpers(app: &App) -> &'static [(String, Result<ast::File, String>)] {
    if app.helpers.is_empty() {
        return &[];
    }
    let mut parsed: Vec<(String, Result<ast::File, String>)> =
        app.helpers.iter().map(|(stem, src)| (stem.clone(), parse::parse_file(src).map_err(|e| format!("line {}: {}", e.line, e.msg)))).collect();
    infer::fill_helpers(&mut parsed, &infer::Names::shared(app));
    Box::leak(parsed.into_boxed_slice())
}

/// The body of `s` as the interpreter runs it: read, with the types it leaves out filled in.
pub fn parse_body(app: &App, s: &Spec, helpers: &'static [(String, Result<ast::File, String>)]) -> Result<&'static ast::File, String> {
    let mut file = parse::parse_file(&s.body).map_err(|e| format!("body.rs line {}: {}", e.line, e.msg))?;
    infer::fill(&mut file, helpers, &infer::Names::of(app, s)).map_err(|e| format!("body.rs {e}"))?;
    Ok(Box::leak(Box::new(file)))
}

pub(crate) fn prepare<'a>(
    app: &'a App,
    s: &'a Spec,
    helpers: &'static [(String, Result<ast::File, String>)],
    seed_ids: &'static [i64],
    seed_file: &'static str,
) -> Result<harness::Script<'a>, String> {
    let mut d = Diags::default();
    let plan = plan::of(app, s, &mut d);
    if let Some(x) = d.list.first() {
        return Err(format!("{}: {}", x.code, x.msg));
    }
    let file = parse_body(app, s, helpers)?;
    let view = harness::view_of(app, s).map_err(|e| format!("view.html: {e}"))?;
    Ok(harness::Script {
        app,
        spec: s,
        file,
        helpers,
        view,
        plan,
        hosts: harness::hosts_of(app, s),
        answers: harness::answers_of(s),
        layouts: Default::default(),
        seed_ids,
        file_name: Box::leak(s.file.clone().into_boxed_str()),
        seed_file,
    })
}

fn interpret(
    app: &App,
    s: &Spec,
    helpers: &'static [(String, Result<ast::File, String>)],
    seed_ids: &'static [i64],
    seed_file: &'static str,
    want_trace: bool,
    only: Option<&[String]>,
) -> ScriptRun {
    let mut run = ScriptRun { id: s.id.clone(), shard: s.shard.clone(), tests: Vec::new(), refused: None, trace: String::new(), remembered: false };
    let sc = match prepare(app, s, helpers, seed_ids, seed_file) {
        Ok(sc) => sc,
        Err(why) => {
            run.refused = Some(why);
            return run;
        }
    };
    BUDGET.set((!want_trace).then(Budget::new));
    // Tests are called what their compiled twins are called, and a filter means the same.
    let wanted = |test: &str| only.is_none_or(|parts| parts.iter().any(|o| test.contains(o.as_str())));
    let mut reuse: Option<harness::ReusableDb> = None;
    for (i, ex) in sc.plan.examples.iter().enumerate() {
        let name = format!("{}::tests::{}", s.name, ex.test);
        if !wanted(&name) {
            continue;
        }
        if stopped() {
            run.tests.push((name, Verdict::NotRun(STOPPED.to_string())));
            break;
        }
        if script_timed_out() {
            run.tests.push((name, Verdict::NotRun(TOO_LONG.to_string())));
            break;
        }
        let mut t = String::new();
        let v = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness::run_example(&sc, ex, i, want_trace.then_some(&mut t), &mut reuse)))
            .unwrap_or_else(|p| {
                reuse = None;
                own_fault(&format!("example `{}`", ex.name), p)
            });
        run.trace.push_str(&t);
        let not_run = matches!(v, Verdict::NotRun(_));
        run.tests.push((name, v));
        if not_run {
            break;
        }
    }
    // Drop the reusable example DB before running property tests so it recycles into `TestDb::open`.
    drop(reuse);
    let name = format!("{}::tests::{}", s.name, plan::PROPERTY_TEST);
    if wanted(&name) && run.not_run().is_none() {
        if stopped() {
            run.tests.push((name, Verdict::NotRun(STOPPED.to_string())));
        } else if script_timed_out() {
            run.tests.push((name, Verdict::NotRun(TOO_LONG.to_string())));
        } else {
            let mut t = String::new();
            let v = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness::run_property(&sc, want_trace.then_some(&mut t))))
                .unwrap_or_else(|p| own_fault("the property test", p));
            run.trace.push_str(&t);
            run.tests.push((name, v));
        }
    }
    BUDGET.set(None);
    run
}

/// What one call came to in the interpreter: the status a caller would get, the error
/// code, and the result as the body made it.
pub struct OneCall {
    pub status: u16,
    pub error: Option<String>,
    pub shown: String,
}

/// Run one call of `s` in the interpreter, for `kumi replay --quick`: the request read
/// as the script's parser reads it, then the call, in `env` (its connection, seed and
/// time). `html`: the caller was a browser. `Err` when the interpreter does not run this
/// script, with the reason.
pub fn call_once(
    app: &App,
    s: &Spec,
    env: &mut kumi_rt::run::Env,
    req: &kumi_rt::http::Req,
    actor: Option<kumi_rt::run::Actor>,
    html: bool,
    payload: Option<&str>,
) -> Result<OneCall, String> {
    if let Some(why) = known::stranger_in_app(app).or_else(|| known::stranger_in_spec(s)) {
        return Err(why);
    }
    // In a test other servers' answers are given; what they answered this call is not known here.
    if !s.http.is_empty() {
        return Err("it may send requests to other servers (`http` under [effects]), which the interpreter makes in tests only".to_string());
    }
    let mut d = Diags::default();
    let plan = plan::of(app, s, &mut d);
    if let Some(x) = d.list.first() {
        return Err(format!("{}: {}", x.code, x.msg));
    }
    let helpers = parse_helpers(app);
    let file = parse_body(app, s, helpers)?;
    let view = harness::view_of(app, s).map_err(|e| format!("view.html: {e}"))?;
    let sc = harness::Script {
        app,
        spec: s,
        file,
        helpers,
        view,
        plan,
        hosts: &[],
        answers: harness::answers_of(s),
        layouts: Default::default(),
        seed_ids: &[],
        file_name: Box::leak(s.file.clone().into_boxed_str()),
        seed_file: "",
    };
    // The status a caller gets for an error: a declared one's own, or the built-in's.
    let status_of = |code: &str| {
        s.errors.iter().find(|(name, _)| name == code).map_or(
            match code {
                "invalid" => 422,
                "unauthorized" => 401,
                "forbidden" => 403,
                _ => 500,
            },
            |(_, status)| *status,
        )
    };
    let failed = |e: &value::V| {
        let code = harness::error_code(s, e);
        OneCall { status: status_of(&code), error: Some(code), shown: format!("Err({})", value::debug_string(e)) }
    };
    // Check actor rule before parsing or validating input, matching generated `handle`.
    if payload.is_none() && s.kind != crate::spec::Kind::Job {
        match &s.actor {
            crate::spec::ActorRule::Public => {}
            crate::spec::ActorRule::User => {
                if actor.is_none() {
                    return Ok(OneCall { status: status_of("unauthorized"), error: Some("unauthorized".into()), shown: "Err(Unauthorized)".into() });
                }
            }
            crate::spec::ActorRule::Key => {
                let refused = match &actor {
                    None => Some("unauthorized"),
                    Some(a) if !a.by_key => Some("forbidden"),
                    Some(_) => None,
                };
                if let Some(code) = refused {
                    let shown = if code == "forbidden" { "Err(Forbidden)" } else { "Err(Unauthorized)" };
                    return Ok(OneCall { status: status_of(code), error: Some(code.into()), shown: shown.into() });
                }
            }
            crate::spec::ActorRule::Roles(roles) => {
                let Some(a) = &actor else {
                    return Ok(OneCall { status: status_of("unauthorized"), error: Some("unauthorized".into()), shown: "Err(Unauthorized)".into() });
                };
                if !roles.iter().any(|r| r == &a.role) {
                    return Ok(OneCall { status: status_of("forbidden"), error: Some("forbidden".into()), shown: "Err(Forbidden)".into() });
                }
            }
        }
    }
    // A job's input is its payload; a call's is its request.
    let parsed = match payload {
        Some(p) => kumi_rt::http::Fields::from_json(p),
        None => kumi_rt::http::Fields::from_req(req),
    };
    let fields = match parsed {
        Ok(f) => f,
        Err(why) => return Ok(OneCall { status: 400, error: Some("bad_request".into()), shown: why }),
    };
    let input = match harness::parse(s, &fields) {
        Ok(v) => v,
        Err(e) => return Ok(failed(&e)),
    };
    match harness::call(&sc, env, actor, input) {
        harness::Ended::Returned(Ok(o), fx) => {
            let refused = harness::file_refused(&sc, &o)?;
            let status = match (&s.redirect, s.kind) {
                _ if refused.is_some() => 500,
                _ if s.file_out.is_some() => 200,
                // A browser that posts a form is sent on; everyone else gets the output.
                (Some(r), _) if html => r.status,
                (None, crate::spec::Kind::Action) if html => 303,
                (_, crate::spec::Kind::Action) => fx.status.unwrap_or(s.success_status),
                _ => 200,
            };
            let error = refused.is_some().then(|| "internal".to_string());
            Ok(OneCall { status, error, shown: refused.unwrap_or_else(|| format!("Ok({})", value::debug_string(&o))) })
        }
        harness::Ended::Returned(Err(e), _) => Ok(failed(&e)),
        harness::Ended::Panicked(msg) => Ok(OneCall { status: 500, error: Some("panic".into()), shown: format!("panicked: {msg}") }),
        harness::Ended::Unsupported(why) => Err(why),
    }
}

/// Run the examples and the property test of each of `specs` in the interpreter; with `only`,
/// the tests whose name holds it. `app` has passed the spec checks and the SQL checks. With
/// a `store`, a script nothing of whose inputs changed since an earlier whole run is not
/// interpreted again.
pub fn run(app: &App, specs: &[&Spec], want_trace: bool, only: Option<&str>, store: Option<&Store>) -> Vec<ScriptRun> {
    let one: Option<Vec<String>> = only.map(|o| vec![o.to_string()]);
    let items: Vec<(&Spec, Option<&[String]>)> = specs.iter().map(|s| (*s, one.as_deref())).collect();
    run_many(app, &items, want_trace, store)
}

/// Run a per-script selection (each spec with `None` for all its tests, or `Some(parts)` for
/// tests whose name holds any part) in one pass over the app's parsed helpers.
pub fn run_many(app: &App, items: &[(&Spec, Option<&[String]>)], want_trace: bool, store: Option<&Store>) -> Vec<ScriptRun> {
    reset_stop();
    quiet_panics();
    let stranger = known::stranger_in_app(app);
    let stranger = stranger.as_deref();
    let app_key = store.map(|_| store::Keys::new(crate::driver::BUILD, app));
    let store_pair = store.zip(app_key.as_ref());
    // Resolve refused / remembered scripts up front before parsing helpers or spawning threads:
    // on an edit loop only the edited script(s) need an interpreter thread. For large apps,
    // compute keys and check the store in parallel across cores.
    let check_one = |(i, &(s, only)): (usize, &(&Spec, Option<&[String]>))| -> (usize, Option<ScriptRun>, Option<String>) {
        if let Some(why) = stranger.map(str::to_string).or_else(|| known::stranger_in_spec(s)) {
            FINISHED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return (
                i,
                Some(ScriptRun { id: s.id.clone(), shard: s.shard.clone(), tests: Vec::new(), refused: Some(why), trace: String::new(), remembered: false }),
                None,
            );
        }
        let key = store_pair.filter(|_| !want_trace && only.is_none()).map(|(_, ak)| ak.key(app, s));
        if let (Some((st, _)), Some(k)) = (store_pair, key.as_deref())
            && let Some(run) = st.get(s, k)
        {
            FINISHED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return (i, Some(run), None);
        }
        (i, None, key)
    };
    let checked: Vec<(usize, Option<ScriptRun>, Option<String>)> = if items.len() >= 16 {
        let threads = crate::driver::available_cpus().min(items.len()).max(1);
        let chunk = items.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(threads);
            for (c_idx, slice) in items.chunks(chunk).enumerate() {
                let base = c_idx * chunk;
                handles.push(scope.spawn(move || slice.iter().enumerate().map(|(off, item)| check_one((base + off, item))).collect::<Vec<_>>()));
            }
            let mut out = Vec::with_capacity(items.len());
            for h in handles {
                out.extend(h.join().unwrap());
            }
            out
        })
    } else {
        items.iter().enumerate().map(check_one).collect()
    };
    type TodoItem<'a> = (usize, &'a Spec, Option<&'a [String]>, Option<String>);
    let mut results: Vec<Option<ScriptRun>> = (0..items.len()).map(|_| None).collect();
    let mut todo: Vec<TodoItem<'_>> = Vec::new();
    for (i, cached_run, key) in checked {
        if let Some(run) = cached_run {
            results[i] = Some(run);
        } else {
            let (s, only) = items[i];
            todo.push((i, s, only, key));
        }
    }
    if todo.is_empty() {
        return results.into_iter().map(Option::unwrap).collect();
    }
    let helpers = parse_helpers(app);
    let seed_ids: &'static [i64] = Box::leak(app.seed_ids.clone().into_boxed_slice());
    let seed_file: &'static str = Box::leak(plan::seed_file(app).to_string().into_boxed_str());
    // What an error's JSON looks like is one setting of the process, as it is for a server.
    let envelope = kumi_rt::http::error_envelope_message();
    kumi_rt::http::set_error_envelope_message(app.error_envelope_message);
    // The threads take only the unremembered scripts. Each has room for deeply nested bodies.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: std::sync::Mutex<Vec<Option<ScriptRun>>> = std::sync::Mutex::new(results);
    let work = || {
        QUIET.with(|q| q.set(true));
        while let Some((orig_i, s, only, key)) = Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).and_then(|j| todo.get(j)) {
            let run = if stopped() {
                ScriptRun {
                    id: s.id.clone(),
                    shard: s.shard.clone(),
                    tests: Vec::new(),
                    refused: Some(STOPPED.to_string()),
                    trace: String::new(),
                    remembered: false,
                }
            } else {
                let run = interpret(app, s, helpers, seed_ids, seed_file, want_trace, *only);
                if let (Some((st, _)), Some(k)) = (store_pair, key.as_deref())
                    && !stopped()
                    && run.not_run() != Some(TOO_LONG)
                {
                    st.put(s, k, &run);
                }
                run
            };
            done.lock().unwrap_or_else(|p| p.into_inner())[*orig_i] = Some(run);
            FINISHED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    };
    plan::with_invariant_index(app, || {
        std::thread::scope(|scope| {
            for _ in 0..workers(app, todo.len()) {
                // Room for deeply nested bodies in debug and release builds alike (virtual address space only; pages are faulted on demand).
                let _ = std::thread::Builder::new().name("interpreter".into()).stack_size(256 << 20).spawn_scoped(scope, work);
            }
        })
    });
    kumi_rt::http::set_error_envelope_message(envelope);
    let done = done.into_inner().unwrap_or_else(|p| p.into_inner());
    let missing = |s: &Spec| ScriptRun {
        id: s.id.clone(),
        shard: s.shard.clone(),
        tests: Vec::new(),
        refused: Some("the interpreter could not be started".to_string()),
        trace: String::new(),
        remembered: false,
    };
    done.into_iter().zip(items).map(|(run, (s, _))| run.unwrap_or_else(|| missing(s))).collect()
}

/// A trace cut into scripts: the lines under each script's `## <id> ...` headings.
pub fn by_script(trace: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut at: Option<String> = None;
    for line in trace.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            at = rest.split(' ').next().map(str::to_string);
        }
        if let Some(id) = &at {
            let text = out.entry(id.clone()).or_default();
            text.push_str(line);
            text.push('\n');
        }
    }
    out
}

/// Run a single page script in the interpreter against a seeded database (in-memory SQLite or a
/// temporary PostgreSQL scratch schema) and return its rendered HTML (or serialized JSON for
/// `format = "json"` pages). Used by `kumi render`.
pub fn render_page(app: &App, s: &Spec, actor: Option<kumi_rt::run::Actor>, input_json: &str) -> Result<String, String> {
    if let Some(why) = known::stranger_in_app(app).or_else(|| known::stranger_in_spec(s)) {
        return Err(format!("the interpreter cannot render `{}` yet ({why}); use `kumi serve` to inspect it", s.id));
    }
    if !s.http.is_empty() {
        return Err(format!(
            "the interpreter cannot render `{}`: it may send requests to other servers (`http` under [effects]), which the interpreter makes in tests only; use `kumi serve` to inspect it",
            s.id
        ));
    }
    let mut d = Diags::default();
    let plan = plan::of(app, s, &mut d);
    if let Some(x) = d.list.first() {
        return Err(format!("{}: {}", x.code, x.msg));
    }
    let helpers = parse_helpers(app);
    let file = parse_body(app, s, helpers)?;
    let view = harness::view_of(app, s).map_err(|e| format!("view.html: {e}"))?;
    let seed_ids: &'static [i64] = Box::leak(app.seed_ids.clone().into_boxed_slice());
    let seed_file: &'static str = Box::leak(plan::seed_file(app).to_string().into_boxed_str());
    let sc = harness::Script {
        app,
        spec: s,
        file,
        helpers,
        view,
        plan,
        hosts: harness::hosts_of(app, s),
        answers: harness::answers_of(s),
        layouts: Default::default(),
        seed_ids,
        file_name: Box::leak(s.file.clone().into_boxed_str()),
        seed_file,
    };
    if let Some(loc) = &app.locale {
        kumi_rt::fmt::set_locale(loc.clone());
    }
    let fields = kumi_rt::http::Fields::from_json(input_json).map_err(|e| format!("invalid --input JSON: {e}"))?;
    let input = harness::parse(s, &fields).map_err(|e| format!("invalid input: {}", harness::error_code(s, &e)))?;
    let shown = actor.clone();
    let outcome = match app.database {
        Database::Sqlite => {
            let mut t = kumi_rt::test::TestDb::open("sqlite", &app.schema);
            if let Some(seed) = &app.seed {
                t.seed_from(app.seed_file.as_deref().unwrap_or("seed.sql"), seed);
            }
            harness::call(&sc, &mut t.env(), actor, input)
        }
        Database::Postgres => {
            use kumi_rt::db::Conn;
            let (mut pg_conn, schema_name) = crate::pg::scratch().map_err(|p| format!("{}\n  fix: {}", p.msg, p.fix))?;
            let setup = (|| -> Result<(), String> {
                pg_conn.batch(&app.schema).map_err(|e| format!("schema.sql: {}", e.0))?;
                if let Some(seed) = &app.seed {
                    let expanded = kumi_rt::time::expand_seed_clock(seed, kumi_rt::test::TEST_NOW_MS);
                    pg_conn.batch(&expanded).map_err(|e| format!("{}: {}", app.seed_file.as_deref().unwrap_or("seed.sql"), e.0))?;
                    kumi_rt::postgres::sync_sequences(&mut pg_conn).map_err(|e| e.0)?;
                }
                Ok(())
            })();
            if let Err(e) = setup {
                let _ = pg_conn.batch(&format!("DROP SCHEMA IF EXISTS \"{schema_name}\" CASCADE"));
                return Err(e);
            }
            let meta = kumi_rt::run::RequestMeta::default();
            let mut env = kumi_rt::run::Env {
                conn: &mut pg_conn,
                now_ms: kumi_rt::test::TEST_NOW_MS,
                seed: 1,
                job: None,
                body: &[],
                meta: Some(&meta),
                cookies: &[],
                api_key: None,
                auth_refused: None,
            };
            let res = harness::call(&sc, &mut env, actor, input);
            let _ = pg_conn.rollback();
            let _ = pg_conn.batch(&format!("DROP SCHEMA IF EXISTS \"{schema_name}\" CASCADE"));
            res
        }
    };
    match outcome {
        harness::Ended::Returned(Ok(o), _) => {
            if s.json_page {
                let mut out = String::new();
                harness::value_json(s, &o, &mut out);
                Ok(out)
            } else {
                harness::render(&sc, &o, shown.as_ref(), kumi_rt::http::FormState::none())
            }
        }
        harness::Ended::Returned(Err(e), _) => Err(format!("script returned error `{}`", harness::error_code(s, &e))),
        harness::Ended::Panicked(msg) => Err(format!("script panicked: {msg}")),
        harness::Ended::Unsupported(why) => Err(format!("interpreter could not run `{}`: {why}", s.id)),
    }
}
