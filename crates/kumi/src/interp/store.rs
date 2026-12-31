//! What the interpreter found for a script, kept from one run to the next in the checkout
//! (`.kumi/interp/`), so that a run after an edit interprets the edited scripts only.
//!
//! This is not the cache of test results, and nothing reads it as one: `kumi test` runs or
//! remembers compiled tests exactly as it would without it. A result is kept under a key that
//! holds everything the interpreter reads, and is believed only under that key:
//!
//! - the script as the spec checks loaded it (every field of its spec, `body.rs`, `view.html`);
//! - of the app: the kind of database, `schema.sql`, the seed and the ids read from it, the
//!   invariants, the fixtures, the layouts and the partials, the helpers, and what of
//!   `kumi.toml` changes what a page or an error looks like (`[locale]`, `[ui]`, `[errors]`) or
//!   who a caller can be;
//! - of a page that holds forms: the fields of the actions that name it; of an action with a
//!   form: the page that holds it, whole, since a failed example calls and renders it;
//! - of each job the script queues: the input fields its payload is written from;
//! - the checksum of this CLI's own sources and the runtime's (`driver::BUILD`), which is the
//!   interpreter's version, the test plan's and the input generator's in one.
//!
//! The interpreter takes the app as the structures `spec::load` built and reads no file of
//! its own, so the key is made from those structures: what was hashed is what was run.
use super::{ScriptRun, Verdict};
use crate::spec::{App, Spec};
use kumi_rt::{checksum, sha};
use std::path::PathBuf;

const HEAD: &str = "kumi interpreter result 1";

/// Where results are kept, and whether what is there may be believed (`--fresh`: no).
pub struct Store {
    pub dir: PathBuf,
    pub fresh: bool,
}

impl Store {
    pub fn of(app: &App, fresh: bool) -> Store {
        Store { dir: app.root.join(".kumi").join("interp"), fresh }
    }

    fn file(&self, s: &Spec) -> PathBuf {
        self.dir.join(format!("{}.{}", s.shard, s.name))
    }

    /// The result kept for this script under this key, if there is one.
    pub fn get(&self, s: &Spec, key: &str) -> Option<ScriptRun> {
        if self.fresh {
            return None;
        }
        read(&std::fs::read_to_string(self.file(s)).ok()?, s, key)
    }

    /// Keep a result. Failing to is not an error: the next run interprets the script again.
    pub fn put(&self, s: &Spec, key: &str, run: &ScriptRun) {
        let path = self.file(s);
        let part = self.dir.join(format!(".{}.{}.{}", s.shard, s.name, std::process::id()));
        // Written next to its place and moved there, so that no reader sees half a result.
        let done = std::fs::create_dir_all(&self.dir).and_then(|()| std::fs::write(&part, write(key, run))).and_then(|()| std::fs::rename(&part, &path));
        if done.is_err() {
            let _ = std::fs::remove_file(&part);
        }
    }
}

struct BufHashWriter<'a> {
    h: &'a mut checksum::Sha256,
    buf: [u8; 4096],
    len: usize,
}

impl<'a> BufHashWriter<'a> {
    fn new(h: &'a mut checksum::Sha256) -> Self {
        Self { h, buf: [0; 4096], len: 0 }
    }

    fn flush(&mut self) {
        if self.len > 0 {
            self.h.update(&self.buf[..self.len]);
            self.len = 0;
        }
    }
}

impl std::fmt::Write for BufHashWriter<'_> {
    #[inline]
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() <= self.buf.len() {
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        } else {
            self.flush();
            if bytes.len() >= self.buf.len() {
                self.h.update(bytes);
            } else {
                self.buf[..bytes.len()].copy_from_slice(bytes);
                self.len = bytes.len();
            }
        }
        Ok(())
    }
}

fn feed_debug(h: &mut checksum::Sha256, tag: &[u8], v: &impl std::fmt::Debug) {
    use std::fmt::Write as _;
    h.update(tag);
    h.update(&[0xff]);
    let mut w = BufHashWriter::new(h);
    let _ = write!(w, "{v:?}");
    w.flush();
    h.update(&[0xfe]);
}

/// The part of every key that is the same for all scripts of a run, for a CLI with the
/// fingerprint `build`: everything of the app a test of any script reads. Not the other
/// scripts: a change to one of them leaves a script's result as it was. An app's seed and
/// helpers may be hundreds of kilobytes, so they are read once and not once per script.
pub fn app_key(build: &str, app: &App) -> String {
    let mut h = checksum::Sha256::default();
    let mut part = |p: &str| {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    };
    part(build);
    part(&app.schema);
    part(app.seed.as_deref().unwrap_or(""));
    for (stem, text) in &app.helpers {
        part(stem);
        part(text);
    }
    feed_debug(&mut h, b"a1", &(app.database, app.seed.is_some(), &app.seed_file, &app.seed_ids, app.helpers.len()));
    feed_debug(&mut h, b"a2", &(&app.invariants, &app.fixtures, &app.layouts, &app.partials));
    feed_debug(&mut h, b"a3", &(&app.locale, app.error_envelope_message, app.ui_nav, &app.ui_css_href, &app.api_keys, &app.jwt));
    sha::hex(&h.finish())
}

fn text(h: &mut checksum::Sha256, s: &str) {
    h.update(&(s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

// Preserve key order, type and boundaries without escaping the entire original spec
// (including its queries and every example) a second time as Debug text.
fn table(h: &mut checksum::Sha256, t: &toml::Table) {
    fn value(h: &mut checksum::Sha256, v: &toml::Value) {
        use toml::Value;
        match v {
            Value::String(s) => {
                h.update(b"s");
                text(h, s);
            }
            Value::Integer(n) => {
                h.update(b"i");
                h.update(&n.to_le_bytes());
            }
            Value::Float(n) => {
                h.update(b"f");
                h.update(&n.to_le_bytes());
            }
            Value::Boolean(b) => h.update(&[b'b', u8::from(*b)]),
            Value::Datetime(d) => feed_debug(h, b"d", d),
            Value::Array(a) => {
                h.update(b"a");
                h.update(&(a.len() as u64).to_le_bytes());
                for item in a {
                    value(h, item);
                }
            }
            Value::Table(t) => table(h, t),
        }
    }
    h.update(b"t");
    h.update(&(t.len() as u64).to_le_bytes());
    for (name, v) in t {
        text(h, name);
        value(h, v);
    }
}

// Exhaustive patterns make a new loaded field a compile error until it is in the key.
// Large source strings go straight to SHA. Keep Debug for the resolved structures,
// without formatting field names and all the unused optional features of every example.
fn feed_spec(h: &mut checksum::Sha256, s: &Spec) {
    use crate::spec::Example;
    macro_rules! fields {
        ($ty:ident, $obj:expr, raw [$($raw:ident),*], flags [$($flag:ident),*],
         optional [$($opt:ident),*], collections [$($list:ident),*], other [$($field:ident),*], special [$($special:ident),*]) => {
            let $ty { $($raw,)* $($flag,)* $($opt,)* $($list,)* $($field,)* $($special,)* } = $obj;
            $(text(h, $raw);)*
            // Fixed-order presence bits distinguish absent fields from empty values.
            h.update(&[$(u8::from(*$flag),)* $(u8::from($opt.is_some()),)* $(u8::from(!$list.is_empty()),)*]);
            {
                use std::fmt::Write as _;
                let mut w = BufHashWriter::new(h);
                $(if let Some(v) = $opt { let _ = write!(w, "{v:?}\0"); })*
                $(if !$list.is_empty() { let _ = write!(w, "{:?}\0", $list); })*
                $(let _ = write!(w, "{:?}\0", $field);)*
                w.flush();
            }
        };
    }
    fields!(Spec, s,
        raw [id, shard, name, file, method, doc, title, body],
        flags [mail, session, files, password, http_later, request_meta, request_meta_ip, crypto, sandbox, json_page, sse_action, omit_none,
            read_committed, jwt_skip_query, live],
        optional [file_out, limit, limit_bucket, record, webhook, flags, frame_ancestors, cors_origins_env, schedule, job_retry,
            job_timeout_secs, job_concurrency, redirect, form, form_anchor, layout, cache, island, island_href],
        collections [path, input, output, types, errors, error_msgs, error_payloads, error_retry_after, error_keep_jobs, reads, writes, http,
            limit_unless_role, headers, cookies, secrets, env_vars, vendors, words, cors, cors_headers, jobs, steps, queries, invariants, watch,
            island_assets],
        other [dir, kind, actor, security_dirs, cors_max_age, success_status],
        special [written, examples, view, head]);
    for source in [view, head] {
        h.update(&[u8::from(source.is_some())]);
        if let Some(source) = source {
            text(h, source);
        }
    }
    table(h, written);
    h.update(&(examples.len() as u64).to_le_bytes());
    for ex in examples {
        fields!(Example, ex,
            raw [name],
            flags [anonymous, signed],
            optional [seed, actor, now, err, err_detail, mails, jobs, cache_hit, session, http_sent, payload, meta, api_key, auth_refused,
                signed_at, status, step, next_step, attempt],
            collections [nulls, db, db_rows, db_opens, html_contains, html_lacks, absent, mail_contains, mail_lacks, mail, fixtures, http,
                http_contains, http_lacks, pushes, secrets, env_vars, headers_contain, json_contains, json_lacks, jobs_queued, cookies, cookies_set,
                cookies_cleared],
            other [file],
            special [input, ok]);
        table(h, input);
        h.update(&[u8::from(ok.is_some())]);
        if let Some(ok) = ok {
            table(h, ok);
        }
    }
}

/// Index dependencies once per run. A page referenced by several forms is fingerprinted
/// once, by the first worker that needs it.
pub struct Keys<'a> {
    common: String,
    specs: std::collections::HashMap<&'a str, (&'a Spec, std::sync::OnceLock<[u8; 32]>)>,
}

impl<'a> Keys<'a> {
    pub fn new(build: &str, app: &'a App) -> Self {
        Self { common: app_key(build, app), specs: app.specs.iter().map(|s| (s.id.as_str(), (s, Default::default()))).collect() }
    }

    fn digest(&self, app: &App, s: &Spec) -> [u8; 32] {
        let hash = || {
            let mut h = checksum::Sha256::default();
            feed_spec(&mut h, s);
            // The page and all actions rendering it share one form field list.
            if s.kind == crate::spec::Kind::Page {
                feed_debug(&mut h, b"forms", &crate::codegen::form_fields(app, s));
            }
            h.finish()
        };
        match self.specs.get(s.id.as_str()) {
            Some((original, key)) if std::ptr::eq(*original, s) => *key.get_or_init(hash),
            _ => hash(),
        }
    }

    pub fn key(&self, app: &App, s: &Spec) -> String {
        let mut h = checksum::Sha256::default();
        text(&mut h, &self.common);
        h.update(&self.digest(app, s));
        // An action with a form: a failed example calls and renders the form's page.
        if let Some(page) = crate::codegen::form_page(app, s) {
            h.update(&self.digest(app, page));
            for job in &page.jobs {
                h.update(job.as_bytes());
                feed_debug(&mut h, b"pjob", &self.specs.get(job.as_str()).map(|(x, _)| &x.input));
            }
        }
        for job in &s.jobs {
            h.update(job.as_bytes());
            match self.specs.get(job.as_str()) {
                Some((target, _)) => feed_debug(&mut h, b"job", &target.input),
                None => h.update(b"job_missing"),
            }
        }
        sha::hex(&h.finish())
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn write(key: &str, run: &ScriptRun) -> String {
    let mut out = format!("{HEAD}\n{key}\n");
    if let Some(why) = &run.refused {
        out.push_str(&format!("refused\t{}\n", escape(why)));
    }
    for (test, v) in &run.tests {
        let (kind, text) = match v {
            Verdict::Behaved => ("behaved", ""),
            Verdict::Failed(msg) => ("failed", msg.as_str()),
            Verdict::NotRun(why) => ("not run", why.as_str()),
        };
        out.push_str(&format!("{kind}\t{}\t{}\n", escape(test), escape(text)));
    }
    out.push_str("end\n");
    out
}

/// A kept result, when it is whole and was kept under `key`.
fn read(text: &str, s: &Spec, key: &str) -> Option<ScriptRun> {
    let mut lines = text.lines();
    if lines.next()? != HEAD || lines.next()? != key {
        return None;
    }
    let mut run = ScriptRun { id: s.id.clone(), shard: s.shard.clone(), tests: Vec::new(), refused: None, trace: String::new(), remembered: true };
    let mut whole = false;
    for line in lines {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["end"] => whole = true,
            ["refused", why] => run.refused = Some(unescape(why)),
            ["behaved", test, _] => run.tests.push((unescape(test), Verdict::Behaved)),
            ["failed", test, msg] => run.tests.push((unescape(test), Verdict::Failed(unescape(msg)))),
            ["not run", test, why] => run.tests.push((unescape(test), Verdict::NotRun(unescape(why)))),
            _ => return None,
        }
    }
    whole.then_some(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_result_comes_back_as_it_was_and_only_under_its_key() {
        let mut d = crate::diag::Diags::default();
        let dir = std::env::temp_dir().join(format!("kumi-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let script = dir.join("scripts/notes/add");
        std::fs::create_dir_all(&script).unwrap();
        std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
        std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n").unwrap();
        std::fs::write(
            script.join("spec.toml"),
            "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"public\"\n\n[input]\n\n[output]\nn = \"int\"\n\n[effects]\n\n[[example]]\nname = \"works\"\ninput = {}\nok = { n = 1 }\n",
        )
        .unwrap();
        std::fs::write(script.join("body.rs"), "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {\n    Ok(Output { n: 1 })\n}\n").unwrap();
        let app = crate::spec::load(&dir, &mut d).expect("the app loads");
        assert!(d.ok());
        let s = &app.specs[0];
        let run = ScriptRun {
            id: s.id.clone(),
            shard: s.shard.clone(),
            tests: vec![
                ("add::tests::example_1_works".into(), Verdict::Behaved),
                ("add::tests::example_2_x".into(), Verdict::Failed("a report\n  over two lines\twith a tab and a \\ in it".into())),
                ("add::tests::property_random_inputs".into(), Verdict::NotRun("iterating a HashMap".into())),
            ],
            refused: None,
            trace: String::new(),
            remembered: false,
        };
        let store = Store::of(&app, false);
        let key_of = |build: &str, app: &App, s: &Spec| Keys::new(build, app).key(app, s);
        let key = key_of(crate::driver::BUILD, &app, s);
        store.put(s, &key, &run);
        let back = store.get(s, &key).expect("the kept result");
        assert_eq!((back.tests, back.refused, back.remembered), (run.tests.clone(), None, true));
        // Under any other key there is nothing, and `--fresh` believes nothing.
        assert!(store.get(s, &key_of("another build of the CLI", &app, s)).is_none());
        assert!(Store::of(&app, true).get(s, &key).is_none());
        // A file that was cut off is not a result.
        let file = store.file(s);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, &text[..text.len() - 4]).unwrap();
        assert!(store.get(s, &key).is_none());

        // The key: the same for the same app, another for anything the interpreter reads.
        assert_eq!(key, key_of(crate::driver::BUILD, &app, s));
        let mut keys = vec![key.clone(), key_of("another build of the CLI", &app, s)];
        let mut other = |change: &dyn Fn(&mut App)| {
            let mut a = app.clone();
            change(&mut a);
            keys.push(key_of(crate::driver::BUILD, &a, &a.specs[0]));
        };
        other(&|a| a.schema.push_str("CREATE TABLE more (id INTEGER PRIMARY KEY);\n"));
        other(&|a| a.seed = Some("INSERT INTO notes (id, body) VALUES (1, 'x');".into()));
        other(&|a| a.seed_ids = vec![1]);
        other(&|a| a.database = crate::spec::Database::Postgres);
        other(&|a| a.invariants.push(crate::spec::Invariant { name: "n".into(), sql: "SELECT 0".into(), is: 0 }));
        other(&|a| drop(a.fixtures.insert("ada".into(), "INSERT INTO notes (body) VALUES ('a')".into())));
        other(&|a| drop(a.layouts.insert("main".into(), "<html>{{ content }}</html>".into())));
        other(&|a| a.helpers.push(("text".into(), "pub fn f() {}".into())));
        other(&|a| a.locale = Some(kumi_rt::fmt::Locale { decimal: ",".into(), ..Default::default() }));
        other(&|a| a.error_envelope_message = !a.error_envelope_message);
        other(&|a| a.ui_nav = !a.ui_nav);
        other(&|a| a.specs[0].body.push_str("// a comment\n"));
        other(&|a| a.specs[0].view = Some("<p>view</p>".into()));
        other(&|a| a.specs[0].examples[0].name = "renamed".into());
        other(&|a| a.specs[0].examples[0].now = Some(5));
        other(&|a| a.specs[0].actor = crate::spec::ActorRule::User);
        other(&|a| a.specs[0].title = "T".into());
        other(&|a| a.specs[0].view = Some(String::new()));
        other(&|a| a.specs[0].examples[0].err = Some(String::new()));
        other(&|a| a.specs[0].examples[0].err_detail = Some(String::new()));
        other(&|a| drop(a.specs[0].written.insert("x".into(), toml::Value::Integer(1))));
        other(&|a| drop(a.specs[0].written.insert("x".into(), toml::Value::String("1".into()))));
        other(&|a| drop(a.specs[0].examples[0].input.insert("x".into(), toml::Value::Integer(1))));
        // A job the script queues: its input is part of what the script's calls write.
        other(&|a| {
            let mut job = a.specs[0].clone();
            job.id = "notes/later".into();
            a.specs.push(job);
            a.specs[0].jobs = vec!["notes/later".into()];
        });
        other(&|a| {
            let mut job = a.specs[0].clone();
            job.id = "notes/later".into();
            job.input.push(crate::spec::Field {
                name: "id".into(),
                ty: crate::spec::Ty::Int,
                optional: false,
                nullable: false,
                min: None,
                max: None,
                min_f: None,
                max_f: None,
                one_of: Vec::new(),
                trim: false,
                list: false,
                min_items: None,
                max_items: None,
                max_bytes: None,
                accept: Vec::new(),
                obj: None,
                secret: false,
                param: None,
            });
            a.specs.push(job);
            a.specs[0].jobs = vec!["notes/later".into()];
        });
        let distinct: std::collections::BTreeSet<&String> = keys.iter().collect();
        assert_eq!(distinct.len(), keys.len(), "two different inputs of the interpreter have one key");
        // Another script changing is not this script's business.
        let mut a = app.clone();
        let mut second = a.specs[0].clone();
        second.id = "notes/other".into();
        second.body.push_str("// different\n");
        a.specs.push(second);
        assert_eq!(key_of(crate::driver::BUILD, &a, &a.specs[0]), key);
        let _ = std::fs::remove_dir_all(dir);
    }
}
