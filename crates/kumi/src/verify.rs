//! Bounded stateful testing. Draw calls once. Shrinking replays the concrete inputs,
//! callers and per-call random seeds on a fresh database, never redraws a suffix.
use crate::interp::harness::{self, Ended, Script};
use crate::interp::value::{V, debug_string};
use crate::spec::{ActorRule, App, Database, Field, Kind, Seg, Spec, Ty};
use crate::{Args, find_root, interp, load};
use kumi_rt::db::Val;
use kumi_rt::json::Json;
use kumi_rt::run::{Actor, ApiKey, Rng};
use kumi_rt::test::{Gen, TestDb};
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Clone)]
pub struct Options {
    runs: usize,
    steps: usize,
    seed: i64,
}

impl Default for Options {
    fn default() -> Self {
        Self { runs: 32, steps: 12, seed: 1 }
    }
}

impl Options {
    pub fn set(&mut self, flag: &str, value: &str) -> Result<(), i32> {
        match (flag, value.parse::<i64>()) {
            ("--runs", Ok(n @ 1..=1_000_000)) => self.runs = n as usize,
            ("--steps", Ok(n @ 1..=1000)) => self.steps = n as usize,
            ("--seed", Ok(n @ 0..)) => self.seed = n,
            _ => {
                eprintln!("kumi: invalid {flag} value `{value}`\n  fix: use --runs 1..1000000, --steps 1..1000 and a nonnegative 63-bit --seed");
                return Err(2);
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Step {
    script: usize,
    actor: Option<Actor>,
    input: V,
    seed: u64,
    status: u16,
}

// Entity-specific keys stop (say) a line id from displacing the invoice id.
// Also remember bare names for scripts in unrelated shards sharing an output.
#[derive(Default)]
struct Pool {
    values: BTreeMap<String, Vec<V>>,
    users: Vec<Actor>,
}

fn entity(table: &str) -> String {
    format!("{}_id", table.strip_suffix('s').unwrap_or(table))
}

fn id_key(s: &Spec) -> String {
    if let [Seg::Lit(table), ..] = s.path.as_slice() {
        return entity(table);
    }
    entity(s.writes.first().map_or(&s.shard, String::as_str))
}

// Normalize the common bulk spelling without conflating arbitrary plural fields.
fn item_key(name: &str) -> &str {
    if name == "ids" || name.ends_with("_ids") { &name[..name.len() - 1] } else { name }
}

impl Pool {
    // Every run has the same schema. Discover the id queries once, but read
    // their values from each run's own seed, never a previous run's outputs.
    fn seed_queries(db: &mut TestDb, database: Database) -> Result<Vec<(String, String)>, String> {
        let mut queries = Vec::new();
        // Only inspect ordinary tables in this run's private schema. Fetch all
        // PostgreSQL column names in one round trip, even on a large app.
        let postgres = database == Database::Postgres;
        let catalog = if postgres {
            "SELECT c.relname::text, bool_or(a.attname='role')::int FROM pg_catalog.pg_class c
             JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
             JOIN pg_catalog.pg_attribute a ON a.attrelid=c.oid
             WHERE n.nspname=current_schema() AND c.relkind IN ('r','p') AND NOT a.attisdropped
             GROUP BY c.relname HAVING bool_or(a.attname='id') ORDER BY c.relname"
        } else {
            "SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name"
        };
        let tables = db.conn.query(catalog, &[]).map_err(|e| e.to_string())?;
        for row in tables {
            let Some(Val::Text(table)) = row.first() else { continue };
            if table.starts_with("kumi_") || table.starts_with("sqlite_") {
                continue;
            }
            let quoted = table.replace('"', "\"\"");
            let has_role = if postgres {
                matches!(row.get(1), Some(Val::Int(1)))
            } else {
                let columns = db.conn.query(&format!("PRAGMA table_info(\"{quoted}\")"), &[]).map_err(|e| e.to_string())?;
                let has = |name: &str| columns.iter().any(|r| matches!(r.get(1), Some(Val::Text(n)) if n == name));
                if !has("id") {
                    continue;
                }
                has("role")
            };
            let role = if table == "users" && has_role { ",role" } else { "" };
            let sql = format!("SELECT id{role} FROM \"{quoted}\" ORDER BY id LIMIT {}", crate::seed::IDS_PER_TABLE);
            queries.push((table.clone(), sql));
        }
        Ok(queries)
    }

    fn seeded(db: &mut TestDb, queries: &[(String, String)]) -> Result<Self, String> {
        let mut pool = Self::default();
        for (table, sql) in queries {
            for row in db.conn.query(sql, &[]).map_err(|e| e.to_string())? {
                let v = match row.first() {
                    Some(Val::Int(id)) => {
                        if table == "users" {
                            let role = match row.get(1) {
                                Some(Val::Text(r)) => r,
                                _ => "user",
                            };
                            pool.users.push(Actor::new(*id, role));
                        }
                        V::int(*id)
                    }
                    Some(Val::Text(t)) => V::str(t),
                    _ => continue,
                };
                pool.values.entry(entity(table)).or_default().push(v.clone());
                pool.values.entry("id".into()).or_default().push(v);
            }
        }
        Ok(pool)
    }

    fn harvest(&mut self, s: &Spec, name: &str, v: &V) {
        match v {
            V::Struct(_, fields) => {
                for (field, value) in fields {
                    self.harvest(s, field, value);
                }
            }
            V::Opt(Some(inner)) => self.harvest(s, name, inner),
            V::Vec(items) => {
                for item in items.iter().take(16) {
                    self.harvest(s, item_key(name), item);
                }
            }
            V::Int(..) | V::Str(_) | V::Bool(_) | V::Float(_) => {
                self.values.entry(name.to_owned()).or_default().push(v.clone());
                if name == "id" {
                    self.values.entry(id_key(s)).or_default().push(v.clone());
                }
            }
            _ => {}
        }
    }

    fn value(&self, s: &Spec, f: &Field, g: &mut Gen) -> Option<V> {
        if f.secret || g.range(0, 7) == 0 {
            return None;
        }
        let name = if f.list { item_key(&f.name) } else { &f.name };
        let pool = if name == "id" { self.values.get(&id_key(s)) } else { None }
            .or_else(|| self.values.get(name))
            .or_else(|| name.ends_with("_id").then(|| self.values.get("id")).flatten())?;
        let typed = |v: &V| match (f.ty, v) {
            (Ty::Int, V::Int(..)) | (Ty::Text, V::Str(_)) | (Ty::Bool, V::Bool(_)) | (Ty::Float, V::Float(_)) => Some(v.clone()),
            (Ty::Uuid, V::Str(text)) => kumi_rt::fmt::parse_uuid(text).map(V::Str),
            _ => None,
        };
        // Bias towards recently returned values, but sometimes sample older rows.
        // For a list, draw the shortest nonempty batch allowed by its bounds.
        let mut v = if f.list {
            let count = f.min_items.unwrap_or(0).max(1) as usize;
            if count > pool.len() || f.max_items == Some(0) {
                return None;
            }
            let start = if g.range(0, 2) == 0 { g.range(0, (pool.len() - count) as i64) as usize } else { pool.len() - count };
            V::list(pool[start..start + count].iter().map(typed).collect::<Option<_>>()?)
        } else {
            let i = if g.range(0, 2) == 0 { g.range(0, pool.len() as i64 - 1) as usize } else { pool.len() - 1 };
            typed(&pool[i])?
        };
        if f.nullable {
            v = V::some(v);
        }
        if f.optional {
            v = V::some(v);
        }
        Some(v)
    }

    fn draw(&self, sc: &Script, script: usize, rng: &mut Rng, user: &Actor) -> Result<Step, String> {
        let s = sc.spec;
        let p = &sc.plan.property;
        let mut g = Gen::new(rng.next(), 0, sc.seed_ids);
        g.call(1);
        let mut actor = harness::draw_caller(&p.caller, &mut g);
        if let Some(a) = actor.as_mut() {
            let allowed = |u: &&Actor| !matches!(s.actor, ActorRule::Roles(_)) || a.role == u.role;
            if let Some(u) = Some(user).filter(allowed).or_else(|| self.users.iter().find(allowed)) {
                // Keep the authentication mode and key drawn by CallerDraw::Key.
                a.id = u.id;
                a.role.clone_from(&u.role);
            } else if self.users.is_empty() {
                a.id = user.id;
            }
        }
        for attempt in 0..64 {
            let fields = s
                .input
                .iter()
                .zip(&p.fields)
                .map(|(f, draw)| {
                    let v = if attempt < 8 { self.value(s, f, &mut g) } else { None };
                    (Rc::from(f.name.as_str()), v.unwrap_or_else(|| harness::draw_field(s, draw, &mut g)))
                })
                .collect();
            let input = V::object(Rc::from("Input"), fields);
            if harness::valid_input(s, &mut input.clone()).is_none() {
                return Ok(Step { script, actor, input, seed: rng.next(), status: 0 });
            }
        }
        Err(format!("{}: could not draw a valid input in 64 attempts. Check [input] bounds.", s.file))
    }
}

#[derive(PartialEq)]
enum Cause {
    Invariant(usize),
    Panic(usize),
    Server(usize, String),
}

struct Failure {
    cause: Cause,
    detail: String,
}

impl Failure {
    fn reproduces(&self, original: &Self) -> bool {
        // Rows and counts can change as a sequence shrinks. For panics and
        // server errors, the same script can fail for several different reasons.
        self.cause == original.cause && (matches!(self.cause, Cause::Invariant(_)) || self.detail == original.detail)
    }
}

// Keep this slice stable for TestDb's change-aware invariant cache. The runtime
// checks volatile expressions even when a call left every row untouched.
type Invariants<'a> = [(&'a str, &'a str, i64)];

fn invariant(checks: &Invariants, db: &mut TestDb) -> Option<Failure> {
    let detail = db.broken(checks)?;
    let index = checks
        .iter()
        .position(|(name, sql, expected)| detail.starts_with(&format!("{name}\n  {sql}\n  expected {expected}, got ")))
        .expect("TestDb names the broken invariant and its SQL");
    Some(Failure { cause: Cause::Invariant(index), detail })
}

fn execute(sc: &Script, checks: &Invariants, db: &mut TestDb, step: &mut Step, pool: Option<&mut Pool>) -> Result<Option<Failure>, String> {
    let s = sc.spec;
    let mut env = db.env();
    env.seed = step.seed;
    env.api_key = step.actor.as_ref().and_then(|a| a.key_id.as_deref()).map(|id| ApiKey::new(id.parse().unwrap_or(0), ""));
    if sc.plan.property.http {
        kumi_rt::outbound::test_mode(step.seed);
    }
    let mut failed = None;
    step.status = match harness::call(sc, &mut env, step.actor.clone(), step.input.clone()) {
        Ended::Unsupported(why) => return Err(format!("{}: interpreter stopped: {why}. Run kumi test.", s.id)),
        Ended::Panicked(detail) => {
            failed = Some(Failure { cause: Cause::Panic(step.script), detail });
            500
        }
        Ended::Returned(Err(e), _) => {
            let code = harness::error_code(s, &e);
            let status = harness::error_status(s, &code);
            if status >= 500 {
                failed = Some(Failure { cause: Cause::Server(step.script, code), detail: debug_string(&e) });
            }
            status
        }
        Ended::Returned(Ok(o), fx) => {
            if let Some(pool) = pool {
                pool.harvest(s, "output", &o);
            }
            if sc.plan.property.page {
                harness::render(sc, &o, step.actor.as_ref(), kumi_rt::http::FormState::none())?;
            }
            if let Some(detail) = harness::file_refused(sc, &o)? {
                failed = Some(Failure { cause: Cause::Server(step.script, "file".into()), detail });
                500
            } else if s.kind == Kind::Action {
                fx.status.unwrap_or(s.success_status)
            } else {
                200
            }
        }
    };
    if step.status >= 500 && failed.is_none() {
        failed = Some(Failure { cause: Cause::Server(step.script, step.status.to_string()), detail: format!("unexpected status {}", step.status) });
    }
    Ok(failed.or_else(|| invariant(checks, db)))
}

fn fresh(app: &App, plain: bool) -> TestDb {
    let mut db = TestDb::open(app.database.name(), &app.schema);
    if plain {
        db.keep_plain();
    }
    if let Some(seed) = &app.seed {
        db.seed_from(crate::plan::seed_file(app), seed);
    }
    db
}

// Delete chunks first, then single calls to a fixed point. Each accepted replay
// supplies the *new* statuses and offending rows. An unrelated error never counts.
fn shrink(scripts: &[Script], checks: &Invariants, plain: bool, steps: &mut Vec<Step>, failure: &mut Failure) {
    let mut chunk = steps.len() / 2;
    while chunk > 0 {
        let mut start = 0;
        while start < steps.len() {
            let end = (start + chunk).min(steps.len());
            let mut trial = Vec::with_capacity(steps.len() - (end - start));
            let mut db = fresh(scripts[0].app, plain);
            let mut found = None;
            for original in steps[..start].iter().chain(&steps[end..]) {
                let mut step = original.clone();
                let result = execute(&scripts[step.script], checks, &mut db, &mut step, None);
                trial.push(step);
                match result {
                    Ok(None) => continue,
                    Ok(Some(f)) if f.reproduces(failure) => found = Some(f),
                    _ => {}
                }
                break;
            }
            if let Some(f) = found {
                *steps = trial;
                *failure = f;
                start = 0;
            } else {
                start += chunk;
            }
        }
        chunk /= 2;
    }
}

fn step_json(sc: &Script, step: &Step) -> Json {
    let actor = step.actor.as_ref().map_or(Json::Null, |a| {
        let mut fields = vec![("id", Json::Int(a.id)), ("role", Json::str(&a.role))];
        if let Some(key) = &a.key_id {
            fields.push(("key_id", Json::str(key)));
        }
        Json::object(&fields)
    });
    let V::Struct(_, fields) = &step.input else { unreachable!() };
    let input = sc
        .spec
        .input
        .iter()
        .zip(fields)
        .filter_map(|(f, (_, v))| {
            if matches!(v, V::Opt(None)) {
                return None;
            }
            let mut raw = String::new();
            harness::value_json(sc.spec, v, &mut raw);
            let mut value = Json::parse(&raw).expect("generated input");
            if f.ty == Ty::Json {
                let decode = |v: &mut Json| {
                    if let Json::Str(text) = v {
                        *v = Json::parse(text).expect("generated JSON");
                    }
                };
                match &mut value {
                    Json::Arr(items) if f.list => items.iter_mut().for_each(decode),
                    other => decode(other),
                }
            }
            Some((f.wire_name().to_owned(), value))
        })
        .collect();
    Json::object(&[
        ("script", Json::str(&sc.spec.id)),
        ("actor", actor),
        ("input", Json::Obj(input)),
        ("status", Json::Int(step.status.into())),
        ("call_seed", Json::Str(step.seed.to_string())),
    ])
}

fn check(app: &App, opts: &Options) -> Result<Json, String> {
    if app.database == Database::Postgres {
        let url = crate::pg::test_env()?.into_iter().find(|(k, _)| k == "KUMI_TEST_PG").ok_or("missing PostgreSQL test URL")?.1;
        kumi_rt::test::set_pg_url(Some(url));
    }
    if let Some(why) = interp::known::stranger_in_app(app) {
        return Err(why);
    }
    let helpers = interp::parse_helpers(app);
    let ids: &'static [i64] = Box::leak(app.seed_ids.clone().into_boxed_slice());
    let mut skipped = Vec::new();
    let mut scripts = Vec::new();
    for s in &app.specs {
        if let Some(why) = interp::known::stranger_in_spec(s) {
            skipped.push(Json::Str(format!("{}: {why}", s.id)));
            continue;
        }
        match interp::prepare(app, s, helpers, ids, "") {
            Ok(sc) => scripts.push(sc),
            Err(why) => skipped.push(Json::Str(format!("{}: {why}", s.id))),
        }
    }
    if scripts.is_empty() {
        return Err(format!("no interpretable scripts. Run kumi test. {}", Json::Arr(skipped).to_text()));
    }
    let mut rng = Rng::new(opts.seed as u64);
    let mut calls = 0;
    let mut successes = 0;
    let mut result = vec![
        ("seed", Json::Int(opts.seed)),
        ("runs", Json::Int(opts.runs as i64)),
        ("steps", Json::Int(opts.steps as i64)),
        ("invariants", Json::Int(app.invariants.len() as i64)),
        ("skipped", Json::Arr(skipped)),
    ];
    let checks: Vec<_> = app.invariants.iter().map(|inv| (inv.name.as_str(), inv.sql.as_str(), inv.is)).collect();
    // A single INSERT OR ROLLBACK anywhere in the sequence rules out seed marks.
    let plain = scripts.iter().any(|sc| sc.plan.property.plain_db);
    let mut ok = true;
    let mut db = fresh(app, plain);
    let queries = Pool::seed_queries(&mut db, app.database)?;
    for run in 1..=opts.runs {
        if run > 1 {
            // Keep the prepared statements, returning the rows and call
            // environment to the same starting point as the property tests.
            db.restart(app.database.name(), &app.schema);
            if let Some(seed) = &app.seed {
                db.seed_from(crate::plan::seed_file(app), seed);
            }
        }
        let mut steps = Vec::new();
        let mut failure = invariant(&checks, &mut db);
        let mut pool = Pool::seeded(&mut db, &queries)?;
        // Keep one identity through most calls so a newly-created row is still owned.
        let user = pool.users.get(rng.range(0, pool.users.len() as i64 - 1) as usize).cloned().unwrap_or_else(|| Actor::new(rng.range(1, 4), "user"));
        while failure.is_none() && steps.len() < opts.steps {
            let index = rng.range(0, scripts.len() as i64 - 1) as usize;
            let sc = &scripts[index];
            let mut step = pool.draw(sc, index, &mut rng, &user)?;
            failure = execute(sc, &checks, &mut db, &mut step, Some(&mut pool))?;
            calls += 1;
            successes += i64::from(step.status < 400);
            steps.push(step);
        }
        if let Some(mut f) = failure {
            ok = false;
            result.push(("run", Json::Int(run as i64)));
            result.push(("original_steps", Json::Int(steps.len() as i64)));
            // Return the schema to the test pool before replay, even with one slot.
            drop(db);
            shrink(&scripts, &checks, plain, &mut steps, &mut f);
            let kind = match f.cause {
                Cause::Invariant(i) => {
                    let inv = &app.invariants[i];
                    result.extend([("invariant", Json::str(&inv.name)), ("sql", Json::str(&inv.sql)), ("expected", Json::Int(inv.is))]);
                    "invariant"
                }
                Cause::Panic(_) => "panic",
                Cause::Server(..) => "server error",
            };
            result.extend([
                ("failure", Json::str(kind)),
                ("detail", Json::Str(f.detail)),
                ("sequence", Json::Arr(steps.iter().map(|st| step_json(&scripts[st.script], st)).collect())),
            ]);
            break;
        }
    }
    result.extend([("ok", Json::Bool(ok)), ("calls", Json::Int(calls)), ("successes", Json::Int(successes))]);
    Ok(Json::object(&result))
}

fn show(r: &Json, opts: &Options) {
    println!(
        "verify: seed {} · {} runs × {} steps · {} calls ({} successful) · {} app invariants",
        opts.seed,
        opts.runs,
        opts.steps,
        r.int("calls").unwrap(),
        r.int("successes").unwrap(),
        r.int("invariants").unwrap()
    );
    for skip in r.path_items("skipped") {
        println!("  skipped {}", skip.as_str().unwrap());
    }
    if let Some(kind) = r.text("failure") {
        let sequence = r.path_items("sequence");
        println!("FAILED: {kind} in run {} ({} steps shrunk to {})", r.int("run").unwrap(), r.int("original_steps").unwrap(), sequence.len());
        for (i, step) in sequence.iter().enumerate() {
            println!(
                "  {}. {} actor={} input={} → {}",
                i + 1,
                step.text("script").unwrap(),
                step.get("actor").unwrap().to_text(),
                step.get("input").unwrap().to_text(),
                step.int("status").unwrap()
            );
        }
        println!("{}\nReplay: kumi verify --seed {} --runs {} --steps {}", r.text("detail").unwrap(), opts.seed, r.int("run").unwrap(), opts.steps);
    } else {
        println!("ok: no failure found");
    }
}

pub fn run(a: &Args) -> i32 {
    if !a.rest.is_empty() {
        eprintln!("kumi: verify takes no positional arguments. Use --runs, --steps and --seed.");
        return 2;
    }
    let root = match find_root(a.dir.clone()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let (app, _) = match load(&root, a.json).and_then(|l| l.whole_app(a.json)) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let _pg_test_lock = if app.database == Database::Postgres { crate::pg::lock_test_run() } else { None };
    let report = harness::guarded(|| check(&app, &a.verify)).and_then(|r| r);
    crate::pg::sweep_tests();
    match report {
        Ok(r) => {
            if a.json {
                println!("{}", r.to_text());
            } else {
                show(&r, &a.verify);
            }
            i32::from(r.flag("ok") != Some(true))
        }
        Err(e) => {
            if a.json {
                println!("{}", Json::object(&[("ok", Json::Bool(false)), ("error", Json::Str(e))]).to_text());
            } else {
                eprintln!("kumi verify: {e}");
            }
            1
        }
    }
}
