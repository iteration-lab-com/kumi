//! End-to-end tests for durable job upgrades: `retry`, `timeout`, `concurrency`, and multi-step `steps`.
//!
//! Covers spec validation, `kumi show`, `kumi test --quick` (interpreter), `kumi test` (compiled),
//! and `kumi engines` parity.
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kumi-durable-jobs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(base: &Path, rel: &str, body: &str) {
    let p = base.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(p, body).unwrap();
}

fn run_kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(kumi_bin()).args(args).current_dir(dir).output().expect("run kumi");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

#[test]
fn durable_jobs_retry_timeout_concurrency_and_multistep_work_in_both_engines() {
    let dir = tmp("app");
    write(&dir, "kumi.toml", "format = 1\nname = \"jobs_demo\"\ndatabase = \"sqlite\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE pipelines (\n    id INTEGER PRIMARY KEY AUTOINCREMENT,\n    team_id INTEGER NOT NULL,\n    stage TEXT NOT NULL DEFAULT 'new'\n);\n",
    );
    write(
        &dir,
        "scripts/pipe/start/spec.toml",
        r#"kind = "action"
route = "POST /pipelines"
actor = "public"
doc = "Create a pipeline and enqueue its multi-step worker."

[input]
team_id = { type = "int", min = 1 }

[output]
id = "int"

[effects]
write = ["pipelines"]
jobs = ["pipe/run"]

[query.insert]
sql = "INSERT INTO pipelines (team_id, stage) VALUES (:team_id, 'queued')"
args = { team_id = "int" }
returns = "id"

[[example]]
name = "creates pipeline and queues multi-step job"
input = { team_id = 7 }
ok = { id = 1 }
jobs = 1
jobs_queued = [{ script = "pipe/run", input = { pipeline_id = 1, team_id = 7 } }]
"#,
    );
    write(
        &dir,
        "scripts/pipe/start/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.db.insert(input.team_id)?;
    cx.jobs.pipe_run(0, id, input.team_id);
    Ok(Output { id })
}
"#,
    );
    write(
        &dir,
        "scripts/pipe/run/spec.toml",
        r#"kind = "job"
doc = "Three-step durable pipeline job with custom retry, timeout, and per-team concurrency."
retry = { max = 8, backoff = "2s", max_backoff = "15m" }
timeout = "5m"
concurrency = { key = "input.team_id", limit = 2 }
steps = ["fetch", "enrich", "finalize"]

[input]
pipeline_id = { type = "int", min = 1 }
team_id = { type = "int", min = 1 }

[output]
stage = "text"
attempt = "int"
last = "bool"

[effects]
write = ["pipelines"]

[query.set_stage]
sql = "UPDATE pipelines SET stage = :stage WHERE id = :id"
args = { stage = "text", id = "int" }
returns = "exec"

[examples]
seed = "INSERT INTO pipelines (id, team_id, stage) VALUES (1, 7, 'queued');"

[[example]]
name = "default first step advances to enrich"
input = { pipeline_id = 1, team_id = 7 }
ok = { stage = "fetched", attempt = 1, last = false }
next_step = "enrich"
db = [{ sql = "SELECT stage FROM pipelines WHERE id = 1", is = "fetched" }]

[[example]]
name = "enrich step jumps directly to finalize"
step = "enrich"
attempt = 3
input = { pipeline_id = 1, team_id = 7 }
ok = { stage = "enriched", attempt = 3, last = false }
next_step = "finalize"
db = [{ sql = "SELECT stage FROM pipelines WHERE id = 1", is = "enriched" }]

[[example]]
name = "final step on last retry reports is_last_attempt"
step = "finalize"
attempt = 8
input = { pipeline_id = 1, team_id = 7 }
ok = { stage = "done", attempt = 8, last = true }
next_step = false
db = [{ sql = "SELECT stage FROM pipelines WHERE id = 1", is = "done" }]
"#,
    );
    write(
        &dir,
        "scripts/pipe/run/body.rs",
        r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let stage = match cx.steps.current() {
        "fetch" => {
            cx.db.set_stage("fetched", input.pipeline_id)?;
            cx.steps.advance(0);
            "fetched"
        }
        "enrich" => {
            cx.db.set_stage("enriched", input.pipeline_id)?;
            cx.steps.goto("finalize", 500);
            "enriched"
        }
        _ => {
            cx.db.set_stage("done", input.pipeline_id)?;
            "done"
        }
    };
    Ok(Output {
        stage: stage.to_string(),
        attempt: cx.job.attempt(),
        last: cx.job.is_last_attempt(),
    })
}
"#,
    );

    // 1. `kumi show` displays retry, timeout, concurrency, cx.job, and steps.
    let (ok, out) = run_kumi(&dir, &["show", "pipe/run"]);
    assert!(ok, "kumi show failed:\n{out}");
    assert!(out.contains("retry: max 8"), "{out}");
    assert!(out.contains("timeout: 300s"), "{out}");
    assert!(out.contains("concurrency: limit 2 per input.team_id"), "{out}");
    assert!(out.contains("steps: fetch -> enrich -> finalize"), "{out}");
    assert!(out.contains("cx.job.attempt()"), "{out}");
    assert!(out.contains("cx.steps.current()"), "{out}");

    // 2. `kumi test --quick` runs both scripts in the interpreter cleanly.
    let (ok, out) = run_kumi(&dir, &["test", "--quick", "--fresh"]);
    assert!(ok, "kumi test --quick failed:\n{out}");
    assert!(out.contains("kumi test --quick: ok"), "{out}");

    // 3. `kumi test` compiles and passes all examples and generated main/JobPolicy wiring.
    let (ok, out) = run_kumi(&dir, &["test", "--fresh"]);
    assert!(ok, "kumi test failed:\n{out}");

    // 4. `kumi engines --json` proves exact interpreter vs compiled parity.
    let (ok, out) = run_kumi(&dir, &["engines", "--json"]);
    assert!(ok, "kumi engines failed:\n{out}");
    assert!(out.contains("\"scripts_identical\":2") && out.contains("\"different\":[]"), "{out}");

    // 5. Spec validation rejects invalid retry / concurrency / steps on non-job or bad keys.
    write(
        &dir,
        "scripts/pipe/start/spec.toml",
        r#"kind = "action"
route = "POST /pipelines"
actor = "public"
retry = 5
steps = ["a"]

[input]
team_id = "int"

[output]
id = "int"

[[example]]
name = "bad"
input = { team_id = 1 }
ok = { id = 1 }
"#,
    );
    let (ok, out) = run_kumi(&dir, &["check", "--no-compile"]);
    assert!(!ok && out.contains("E047") && out.contains("only a job can declare `retry`") && out.contains("only a job can declare `steps`"), "{out}");

    let _ = std::fs::remove_dir_all(&dir);
}
