//! The compiled side of `kumi engines`: per shard, a program that makes the calls of every
//! script's test plan through the code `kumi` generates, and prints what each call did in
//! the words the interpreter's harness uses (`harness::record`). The two outputs are then
//! compared script by script.
//!
//! The calls come from the same plan as the generated tests, written out by the same
//! functions (`ExamplePlan::rust_setup`, `PropertyPlan::rust_head`).
use crate::codegen;
use crate::diag::Diags;
use crate::plan;
use crate::spec::*;
use std::fmt::Write;

const HELPERS: &str = r#"
    fn hash(s: &str) -> String {
        ::kumi_rt::sha::hex(&::kumi_rt::sha::sha256(s.as_bytes()))[..16].to_string()
    }

    fn dump(c: &mut dyn Conn) -> String {
        let mut s = String::new();
        let table_sql = if IS_PG {
            "SELECT tablename FROM pg_tables WHERE schemaname = current_schema() ORDER BY tablename"
        } else {
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
        };
        let tables = c.query(table_sql, &[]).unwrap_or_default();
        for t in tables {
            if let Some(Val::Text(n)) = t.first() {
                let mut rows: Vec<String> = c
                    .query(&format!("SELECT * FROM \"{n}\""), &[])
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| format!("{r:?}"))
                    .collect();
                rows.sort();
                let _ = write!(s, "{n}{rows:?}");
            }
        }
        hash(&s)
    }

    /// What one call did: `$out` makes it. `$render` is `Some(render)` for a page, whose
    /// output is also rendered.
    macro_rules! record {
        ($w:expr, $t:expr, $out:expr, $render:expr) => {{
            let out = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| $out));
            match out {
                Err(_) => {
                    let _ = $t.conn.rollback();
                    let _ = writeln!($w, "panic");
                }
                Ok(out) => {
                    let _ = writeln!($w, "result {:?}", out.result);
                    let _ = writeln!($w, "mails {:?}", out.effects.mails);
                    let _ = writeln!($w, "jobs {:?}", out.effects.jobs);
                    let _ = writeln!($w, "session {:?}", out.effects.session);
                    for r in &out.effects.http {
                        let _ = writeln!($w, "request {} {:?}", r.later, r.shown());
                    }
                    if !out.effects.sessions_ended.is_empty() {
                        let _ = writeln!($w, "sessions ended {:?}", out.effects.sessions_ended);
                    }
                    if let Ok(o) = &out.result {
                        let render: Option<fn(&_) -> String> = $render;
                        if let Some(render) = render {
                            let _ = writeln!($w, "html {}", hash(&render(o)));
                        }
                    }
                }
            }
            let _ = writeln!($w, "db {}", dump(&mut *$t.conn));
        }};
    }
"#;

fn script_trace(app: &App, s: &Spec, w: &mut String) {
    // Problems in the plan were reported when the shard itself was generated.
    let plan = plan::of(app, s, &mut Diags::default());
    let m = &s.name;
    let render = if s.kind == Kind::Page && s.file_out.is_none() && s.redirect.is_none() && !s.json_page {
        format!("Some(crate::{m}::render)")
    } else {
        "None".to_string()
    };
    // The declared types too: a drawn input names them.
    let types: String = s.types.iter().map(|t| format!(", {}", t.name)).collect();
    let hook = if s.webhook.is_some() { ", WEBHOOK" } else { "" };
    let _ = writeln!(
        w,
        "    pub mod s_{m} {{\n        use super::*;\n        #[allow(unused_imports)]\n        use crate::{m}::{{Error, Input, call, parse{types}{hook}}};\n"
    );
    codegen::test_consts(app, s, &plan, w, "        ");
    let _ = writeln!(w, "        pub fn run(w: &mut String) {{");
    // A test that stops before its call (rows that do not load, a seed that breaks an
    // invariant) stops alone, as it does in the interpreter.
    let open = "            let _ = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| {";
    for (i, ex) in plan.examples.iter().enumerate() {
        let _ = writeln!(w, "{open}\n            let _ = writeln!(w, \"## {} example {}\");", s.id, i + 1);
        let _ = writeln!(w, "            let at = {};", plan::lit(&ex.at));
        ex.rust_setup(w);
        if let Some(st) = &ex.step {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_step(Some({}));", plan::lit(st));
        }
        if let Some(att) = ex.attempt {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_attempt(Some({att}));");
        }
        let _ = writeln!(w, "            let _ = at;\n            record!(w, t, {}, {render});", ex.rust_out());
        let _ = writeln!(w, "            }}));");
        if ex.attempt.is_some() {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_attempt(None);");
        }
        if ex.step.is_some() {
            let _ = writeln!(w, "            ::kumi_rt::run::set_test_job_step(None);");
        }
        if ex.has_secrets {
            let _ = writeln!(w, "            ::kumi_rt::run::clear_test_secrets();");
        }
        if ex.has_env {
            let _ = writeln!(w, "            ::kumi_rt::run::clear_test_env();");
        }
    }
    let _ = writeln!(w, "{open}\n            let _ = writeln!(w, \"## {} property\");", s.id);
    plan.property.rust_head(w);
    let _ = writeln!(w, "                    let _ = &mut trace;\n                    let _ = writeln!(w, \"input {{input:?}} as {{actor:?}}\");");
    let _ = writeln!(
        w,
        "                    record!(w, t, call(&mut t.env(), actor, input), {render});\n                }}\n            }}\n            }}));\n        }}\n    }}\n"
    );
}

/// The source of the trace program for one shard: the shard exactly as `kumi` generates
/// it, then the calls.
pub fn shard_program(app: &App, shard: &str, d: &mut Diags) -> String {
    let mut o = codegen::shard_root(app, shard, d);
    let _ = writeln!(
        o,
        "\nmod trace_calls {{\n    use ::kumi_rt::prelude::*;\n    use ::kumi_rt::test::*;\n    use ::std::fmt::Write;\n    const IS_PG: bool = {};",
        app.database == Database::Postgres
    );
    o.push_str(HELPERS);
    let scripts: Vec<&Spec> = app.specs.iter().filter(|s| s.shard == shard).collect();
    for s in &scripts {
        script_trace(app, s, &mut o);
    }
    o.push_str("}\n\nfn main() {\n    ::std::panic::set_hook(::std::boxed::Box::new(|_| {}));\n    let mut w = ::std::string::String::new();\n");
    for s in &scripts {
        let _ = writeln!(o, "    trace_calls::s_{}::run(&mut w);", s.name);
    }
    o.push_str("    ::std::print!(\"{w}\");\n}\n");
    o
}
