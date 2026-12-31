//! Synthetic large-scale compiler & client-generation benchmark (detects O(N^2) bottlenecks).
//!
//! Normal regression check (150 tables, 450 scripts across 30 shards):
//!   cargo test -p kumi --test scale_bench -- --nocapture
//!
//! Full 1,000-table / 3,000-script scale benchmark:
//!   cargo test --release -p kumi --test scale_bench -- --ignored --nocapture
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

fn kumi_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn generate_synthetic_app(dir: &Path, tables: usize, shards: usize) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir.join("layouts")).unwrap();
    std::fs::write(dir.join("kumi.toml"), "format = 1\nname = \"erp_scale\"\ndatabase = \"sqlite\"\ndefault_layout = \"main\"\n").unwrap();
    std::fs::write(dir.join("layouts/main.html"), "<!doctype html><html><body>{{ content }}</body></html>\n").unwrap();

    let mut schema = String::with_capacity(tables * 160);
    for t in 0..tables {
        let _ = writeln!(
            schema,
            "CREATE TABLE t_{t:04} (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id INTEGER NOT NULL, code TEXT NOT NULL, amount INTEGER NOT NULL);"
        );
        let _ = writeln!(schema, "CREATE INDEX idx_t_{t:04}_tenant ON t_{t:04} (tenant_id);");
    }
    std::fs::write(dir.join("schema.sql"), schema).unwrap();

    // 3 scripts per table: a list page (with view + data-action), a create action (with form), and a background job.
    for t in 0..tables {
        let shard = format!("s_{:03}", t % shards);
        let list_dir = dir.join(format!("scripts/{shard}/list_{t:04}"));
        let add_dir = dir.join(format!("scripts/{shard}/add_{t:04}"));
        let job_dir = dir.join(format!("scripts/{shard}/sync_{t:04}"));
        std::fs::create_dir_all(&list_dir).unwrap();
        std::fs::create_dir_all(&add_dir).unwrap();
        std::fs::create_dir_all(&job_dir).unwrap();

        std::fs::write(
            list_dir.join("spec.toml"),
            format!(
                r#"kind = "page"
route = "GET /t/{t:04}/:tenant_id"
actor = "public"
doc = "List rows of t_{t:04}."

[input]
tenant_id = {{ type = "int", min = 1 }}

[output]
tenant_id = "int"
rows = "rows:items"

[effects]
read = ["t_{t:04}"]

[query.items]
sql = "SELECT id, code, amount FROM t_{t:04} WHERE tenant_id = :tenant_id ORDER BY id"
args = {{ tenant_id = "int" }}
returns = "many"

[[example]]
name = "empty list"
input = {{ tenant_id = 1 }}
ok = {{ rows = 0 }}
"#
            ),
        )
        .unwrap();
        std::fs::write(
            list_dir.join("body.rs"),
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let rows = cx.db.items(input.tenant_id)?;\n    Ok(Output { tenant_id: input.tenant_id, rows })\n}\n",
        )
        .unwrap();
        std::fs::write(
            list_dir.join("view.html"),
            format!(
                "<form method=\"POST\" action=\"/t/{t:04}/{{{{ tenant_id }}}}\" data-action=\"POST /t/{t:04}/{{{{ tenant_id }}}}\">{{% for r in rows %}}<span>{{{{ r.code }}}}</span>{{% end %}}</form>\n"
            ),
        )
        .unwrap();

        std::fs::write(
            add_dir.join("spec.toml"),
            format!(
                r#"kind = "action"
route = "POST /t/{t:04}/:tenant_id"
actor = "public"
form = "{shard}/list_{t:04}"
redirect = "/t/{t:04}/{{tenant_id}}"
doc = "Insert row into t_{t:04} and queue sync job."

[input]
tenant_id = {{ type = "int", min = 1 }}
code = {{ type = "text", min = 1, max = 64 }}
amount = {{ type = "int", min = 0 }}

[output]
id = "int"

[effects]
write = ["t_{t:04}"]
jobs = ["{shard}/sync_{t:04}"]

[query.insert]
sql = "INSERT INTO t_{t:04} (tenant_id, code, amount) VALUES (:tenant_id, :code, :amount)"
args = {{ tenant_id = "int", code = "text", amount = "int" }}
returns = "id"

[[example]]
name = "inserts row"
input = {{ tenant_id = 1, code = "A1", amount = 100 }}
ok = {{ id = 1 }}
jobs = 1
"#
            ),
        )
        .unwrap();
        std::fs::write(
            add_dir.join("body.rs"),
            format!(
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let id = cx.db.insert(input.tenant_id, &input.code, input.amount)?;\n    cx.jobs.{shard}_sync_{t:04}(0, id);\n    Ok(Output {{ id }})\n}}\n"
            ),
        )
        .unwrap();

        std::fs::write(
            job_dir.join("spec.toml"),
            format!(
                r#"kind = "job"
doc = "Sync row in t_{t:04}."

[input]
id = {{ type = "int", min = 1 }}

[output]
ok = "bool"

[effects]
read = ["t_{t:04}"]

[query.one]
sql = "SELECT id FROM t_{t:04} WHERE id = :id"
args = {{ id = "int" }}
returns = "one?"

[[example]]
name = "runs cleanly"
input = {{ id = 1 }}
ok = {{ ok = true }}
"#
            ),
        )
        .unwrap();
        std::fs::write(
            job_dir.join("body.rs"),
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = cx.db.one(input.id)?;\n    Ok(Output { ok: true })\n}\n",
        )
        .unwrap();
    }
}

fn run_scale(tag: &str, tables: usize, shards: usize) {
    let dir: PathBuf = std::env::temp_dir().join(format!("kumi-scale-{}-{tag}", std::process::id()));
    let t_gen = Instant::now();
    generate_synthetic_app(&dir, tables, shards);
    let gen_ms = t_gen.elapsed().as_millis();

    let t_check = Instant::now();
    let out = Command::new(kumi_bin()).args(["check", "--no-compile"]).current_dir(&dir).output().expect("kumi check");
    let check_ms = t_check.elapsed().as_millis();
    assert!(
        out.status.success(),
        "kumi check --no-compile failed ({tables} tables / {} scripts):\n{}{}",
        tables * 3,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let t_warm = Instant::now();
    let out_warm = Command::new(kumi_bin()).args(["check", "--no-compile"]).current_dir(&dir).output().expect("kumi check warm");
    let warm_ms = t_warm.elapsed().as_millis();
    assert!(out_warm.status.success(), "warm check failed");

    let t_ts = Instant::now();
    let out_ts = Command::new(kumi_bin()).args(["client", "ts", "--out", "clients-ts"]).current_dir(&dir).output().expect("kumi client ts");
    let ts_ms = t_ts.elapsed().as_millis();
    assert!(out_ts.status.success(), "kumi client ts failed:\n{}", String::from_utf8_lossy(&out_ts.stderr));
    let ts_bytes = std::fs::metadata(dir.join("clients-ts/client.ts")).unwrap().len();
    assert!(ts_bytes > (tables as u64) * 200, "generated client.ts unexpectedly small: {ts_bytes} bytes");

    let t_quick = Instant::now();
    let out_quick = Command::new(kumi_bin()).args(["test", "--quick", "--fresh"]).current_dir(&dir).output().expect("kumi test --quick");
    let quick_ms = t_quick.elapsed().as_millis();
    assert!(
        out_quick.status.success(),
        "kumi test --quick failed:\n{}{}",
        String::from_utf8_lossy(&out_quick.stdout),
        String::from_utf8_lossy(&out_quick.stderr)
    );

    println!(
        "scale_bench ({tables} tables, {} scripts, {shards} shards): gen={gen_ms}ms, cold_check={check_ms}ms, warm_check={warm_ms}ms, client_ts={ts_ms}ms ({} KB), quick_test={quick_ms}ms",
        tables * 3,
        ts_bytes / 1024
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scale_regression_150_tables_450_scripts() {
    run_scale("150t", 150, 30);
}

#[test]
#[ignore = "full 1,000-table / 3,000-script benchmark: run with --release --ignored --nocapture"]
fn scale_bench_1000_tables_3000_scripts() {
    run_scale("1000t", 1000, 100);
}
