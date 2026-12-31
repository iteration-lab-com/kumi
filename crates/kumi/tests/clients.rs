//! The typed clients (`kumi client ts|swift|kotlin`), each proven against the served example
//! app with the tools of its own language: generate, compile or type-check, then run one
//! scenario (sign in, an action, a page as data, a live update, declared errors as types).
//!
//! A language whose tools are not installed is skipped, and says so on the terminal:
//! `clients: skipped: swiftc not found`. `cargo test --test clients -- --nocapture` prints
//! every step of every scenario.
mod tmpkit;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[path = "clients/form.rs"]
mod form;
use form::balanced;

/// A line that reaches the terminal also when the test passes (the test harness only holds
/// back what the print macros write).
fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "clients: {line}");
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

fn scenario(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clients").join(file)
}

fn kumi(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A new, empty folder for one test.
fn folder(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-clients-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run a tool and return whether it succeeded, with everything it printed. `None` when the
/// tool is not on this machine.
fn run(dir: &Path, program: &str, args: &[&str]) -> Option<(bool, String)> {
    match tmpkit::tool(program).args(args).current_dir(dir).output() {
        Ok(out) => Some((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("cannot run {program}: {e}"),
    }
}

fn has(program: &str, arg: &str) -> bool {
    run(&std::env::temp_dir(), program, &[arg]).is_some_and(|(ok, _)| ok)
}

/// The example app, built and running on a database of its own, loaded from its seed.
struct Server {
    child: Child,
    _out: BufReader<std::process::ChildStdout>,
    url: String,
    db: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm", "-lock"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
    }
}

fn serve(name: &str) -> Server {
    let app = example();
    let (ok, out) = kumi(&["build", "--dir", app.to_str().unwrap()]);
    assert!(ok, "{out}");
    // The line that names the binary, wherever it stands: a machine's first build says more after it.
    let binary = out.lines().rev().find(|l| l.contains(".kumi")).unwrap_or_else(|| panic!("no binary named in:\n{out}")).to_string();
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-clients-{}-{name}.db", std::process::id())));
    let _ = std::fs::remove_file(&db);
    // The example keeps files next to its database, once a scenario sends one.
    tmpkit::own(std::path::PathBuf::from(format!("{}.files", db.display())));
    let mut child = Command::new(binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("KUMI_SEED", app.join("seed.sql"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the app");
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "unexpected first line: {line}");
    let url = format!("http://{}", line.trim().rsplit("http://").next().unwrap());
    Server { child, _out: out, url, db }
}

/// Generate one client into `dir` and return its text.
fn generate(lang: &str, dir: &Path) -> String {
    let (ok, out) = kumi(&["client", lang, "--dir", example().to_str().unwrap(), "--out", dir.to_str().unwrap()]);
    assert!(ok && out.contains("kumi client: wrote"), "{out}");
    let file = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.is_file()).expect("a generated file");
    std::fs::read_to_string(file).unwrap()
}

/// The steps a scenario printed, checked: it must end with its last line and hold no failure.
fn passed(lang: &str, ok: bool, out: &str) -> usize {
    println!("{out}");
    assert!(ok && out.contains(&format!("{lang} client: all steps passed")) && !out.contains("FAILED"), "the {lang} scenario failed:\n{out}");
    out.lines().filter(|l| l.starts_with("ok: ")).count()
}

#[test]
fn the_same_specs_give_the_same_bytes_and_every_route_a_function() {
    for (lang, func, watch, ty) in [
        (
            "ts",
            "invoicesAddLine(input: InvoicesAddLineInput, options?: CallOptions): Promise<Result<InvoicesAddLineOutput, InvoicesAddLineError>>",
            "watchInvoicesShow(",
            "export interface InvoicesShowInvoiceRow {",
        ),
        (
            "swift",
            "public func invoicesAddLine(_ input: InvoicesAddLineInput) async throws(InvoicesAddLineError) -> InvoicesAddLineOutput",
            "public func watchInvoicesShow(",
            "public struct InvoicesShowInvoiceRow: Codable, Hashable, Sendable {",
        ),
        (
            "kotlin",
            "fun invoicesAddLine(input: InvoicesAddLineInput): KumiResult<InvoicesAddLineOutput, InvoicesAddLineError>",
            "fun watchInvoicesShow(",
            "data class InvoicesShowInvoiceRow(",
        ),
    ] {
        let (a, b) = (folder(&format!("same-a-{lang}")), folder(&format!("same-b-{lang}")));
        let first = generate(lang, &a);
        let second = generate(lang, &b);
        assert!(first == second, "{lang}: two runs over the same specs differ");
        assert!(first.contains(func), "{lang}: no typed function for invoices/add_line");
        assert!(first.contains(watch), "{lang}: no subscription for the live page invoices/show");
        assert!(first.contains(ty), "{lang}: no row type for invoices/show");
        // A page that is not live has no subscription, and a job has no function at all.
        assert!(!first.contains("watchAdminOverview") && !first.to_lowercase().contains("deliverinvoice"), "{lang}: a subscription or function too many");
        // Declared errors, the built-in ones and the catch-all, in that order.
        let errors = ["public enum InvoicesAddLineError", "enum class InvoicesAddLineError"].iter().find_map(|m| first.find(m)).map_or("", |i| &first[i..]);
        let at = |code: &str| errors.find(code).unwrap_or_else(|| panic!("{lang}: `{code}` is missing"));
        match lang {
            "ts" => assert!(first.contains(r#"export const InvoicesAddLineErrors = ["not_found", "not_a_draft", "total_too_large", "invalid", "unauthorized", "forbidden", "bad_request", "unexpected"] as const;"#)),
            "swift" => assert!(at("case notADraft(KumiFailure)") < at("case unexpected(KumiFailure)")),
            _ => assert!(at("NOT_A_DRAFT") < at("UNEXPECTED")),
        }
        for dir in [a, b] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    // An unknown language is refused with the ones there are.
    let (ok, out) = kumi(&["client", "cobol", "--dir", example().to_str().unwrap()]);
    assert!(!ok && out.contains("unknown client language `cobol`") && out.contains("kumi client ts"), "{out}");
}

#[test]
fn typescript_client() {
    let dir = folder("ts");
    generate("ts", &dir);
    std::fs::copy(scenario("scenario.ts"), dir.join("scenario.ts")).unwrap();
    std::fs::write(
        dir.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noUnusedLocals": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "lib": ["es2022", "dom"], "noUncheckedIndexedAccess": true, "exactOptionalPropertyTypes": true, "noImplicitReturns": true, "skipLibCheck": true, "types": [] }, "files": ["client.ts", "scenario.ts"] }"#,
    )
    .unwrap();
    let bun = has("bun", "--version");
    // tsc: the one on the PATH, else the `typescript` package through bun.
    let tsc: Option<(&str, Vec<&str>)> = if has("tsc", "--version") {
        Some(("tsc", vec!["-p", "."]))
    } else if bun && run(&dir, "bun", &["x", "--package", "typescript", "tsc", "--version"]).is_some_and(|(ok, _)| ok) {
        Some(("bun", vec!["x", "--package", "typescript", "tsc", "-p", "."]))
    } else {
        None
    };
    let checked = match &tsc {
        Some((program, args)) => {
            let (ok, out) = run(&dir, program, args).unwrap();
            assert!(ok, "tsc does not accept the generated client and its scenario:\n{out}");
            // The scenario holds lines that must be type errors (@ts-expect-error): a client
            // typed too loosely fails the check above. See that the check is really made.
            let loose = std::fs::read_to_string(dir.join("scenario.ts")).unwrap().replace("// @ts-expect-error quantity is a number\n", "");
            std::fs::write(dir.join("scenario.ts"), loose).unwrap();
            let (ok, out) = run(&dir, program, args).unwrap();
            assert!(!ok && out.contains("scenario.ts"), "tsc accepted text where the spec says int:\n{out}");
            std::fs::copy(scenario("scenario.ts"), dir.join("scenario.ts")).unwrap();
            "type-checked with tsc"
        }
        None => {
            say("skipped: tsc not found (the TypeScript client was not type-checked)");
            "not type-checked"
        }
    };
    if !bun {
        say("skipped: bun not found (the TypeScript client was not run)");
        return;
    }
    let s = serve("ts");
    let (ok, out) = run(&dir, "bun", &["scenario.ts", &s.url]).unwrap();
    let steps = passed("typescript", ok, &out);
    say(&format!("typescript: {checked}, {steps} steps passed against the served example"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn swift_client() {
    if !cfg!(target_os = "macos") || !has("swiftc", "--version") {
        say("skipped: Apple swiftc (macOS) not available (the Swift client was not compiled or run)");
        return;
    }
    let dir = folder("swift");
    generate("swift", &dir);
    std::fs::copy(scenario("scenario.swift"), dir.join("scenario.swift")).unwrap();
    let (ok, out) = run(&dir, "swiftc", &["-parse-as-library", "Client.swift", "scenario.swift", "-o", "scenario"]).unwrap();
    assert!(ok, "swiftc does not compile the generated client and its scenario:\n{out}");
    // The client also holds in the Swift 6 language mode, with its data-race checks.
    let (ok, out) = run(&dir, "swiftc", &["-swift-version", "6", "-parse-as-library", "-typecheck", "Client.swift", "scenario.swift"]).unwrap();
    assert!(ok, "the generated client does not pass in the Swift 6 language mode:\n{out}");
    let s = serve("swift");
    let (ok, out) = run(&dir, dir.join("scenario").to_str().unwrap(), &[&s.url]).unwrap();
    let steps = passed("swift", ok, &out);
    say(&format!("swift: compiled with swiftc (Swift 5 and Swift 6 language modes), {steps} steps passed against the served example"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn kotlin_client() {
    let dir = folder("kotlin");
    let client = generate("kotlin", &dir);
    // Checked whether or not there is a compiler.
    if let Err(e) = balanced(&client) {
        panic!("the generated Client.kt is malformed: {e}");
    }
    let text = std::fs::read_to_string(scenario("Scenario.kt")).unwrap();
    if let Err(e) = balanced(&text) {
        panic!("Scenario.kt is malformed: {e}");
    }
    // Every name the scenario imports from the client is generated.
    for name in text.lines().filter_map(|l| l.strip_prefix("import kumi.client.")) {
        let found = ["class ", "enum class ", "object "].iter().any(|kind| client.contains(&format!("{kind}{name}")));
        assert!(found, "Scenario.kt imports `{name}`, which the generated client does not define");
    }
    // And every type of the client the scenario names is imported. A step written on a machine
    // without a compiler would otherwise fail only where there is one.
    let kinds = ["data class ", "enum class ", "sealed class ", "class ", "interface ", "object "];
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let used: std::collections::HashSet<&str> = text.split(|c: char| !word(c)).collect();
    for name in client.lines().filter_map(|l| kinds.iter().find_map(|k| l.strip_prefix(k))).filter_map(|rest| rest.split(|c: char| !word(c)).next()) {
        if used.contains(name) {
            assert!(text.contains(&format!("import kumi.client.{name}\n")), "Scenario.kt names `{name}` and does not import it (`import kumi.client.{name}`)");
        }
    }
    // A type without fields (the output of a script that answers a file) reads nothing from the
    // JSON it is handed, and says so: Kotlin 1.9 warns about a parameter that is not used.
    assert!(
        client.contains("data object InvoicesLinesCsvOutput {\n    internal fun fromJson(@Suppress(\"UNUSED_PARAMETER\") j: Json): InvoicesLinesCsvOutput"),
        "the reader of a type without fields names a parameter it does not use"
    );
    assert!(client.starts_with("// Generated by `kumi client kotlin`") && client.contains("\npackage kumi.client\n"), "{}", &client[..300]);
    // The compiler: the one `KUMI_KOTLINC` names (the path of a `kotlinc`), else the one on the PATH.
    let named = std::env::var("KUMI_KOTLINC").ok().filter(|k| !k.is_empty());
    if let Some(k) = &named {
        assert!(has(k, "-version"), "KUMI_KOTLINC names `{k}`, which does not run as a Kotlin compiler");
    }
    let kotlinc = named.unwrap_or_else(|| "kotlinc".to_string());
    if !has(&kotlinc, "-version") || !has("java", "-version") {
        say(
            "skipped: kotlinc not found (the Kotlin client was generated and checked for balanced brackets and for the names its scenario uses, but NOT compiled or run; KUMI_KOTLINC=<path of a kotlinc> names one that is not on the PATH)",
        );
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    let version = run(&dir, &kotlinc, &["-version"])
        .map(|(_, out)| out.lines().find_map(|l| l.split("kotlinc-jvm ").nth(1).map(|v| v.split(' ').next().unwrap_or("").to_string())).unwrap_or_default())
        .unwrap_or_default();
    std::fs::copy(scenario("Scenario.kt"), dir.join("Scenario.kt")).unwrap();
    // A warning in the generated client fails the test, as an error does.
    let (ok, out) = run(&dir, &kotlinc, &["Client.kt", "Scenario.kt", "-Werror", "-include-runtime", "-d", "scenario.jar"]).unwrap();
    assert!(ok, "kotlinc does not compile the generated client and its scenario without a warning:\n{out}");
    // The oldest Kotlin the client is written for warns where a newer one does not:
    // `KUMI_KOTLINC_OLDEST` names a second compiler (a `kotlinc` 1.9) that must take both files too.
    if let Some(oldest) = std::env::var("KUMI_KOTLINC_OLDEST").ok().filter(|k| !k.is_empty()) {
        assert!(has(&oldest, "-version"), "KUMI_KOTLINC_OLDEST names `{oldest}`, which does not run as a Kotlin compiler");
        let (ok, out) = run(&dir, &oldest, &["Client.kt", "Scenario.kt", "-Werror", "-include-runtime", "-d", "oldest.jar"]).unwrap();
        assert!(ok, "the Kotlin compiler `KUMI_KOTLINC_OLDEST` names does not compile the generated client and its scenario without a warning:\n{out}");
        say("kotlin: compiled with the compiler KUMI_KOTLINC_OLDEST names too (warnings are errors)");
    }
    let s = serve("kotlin");
    let (ok, out) = run(&dir, "java", &["-jar", "scenario.jar", &s.url]).unwrap();
    let steps = passed("kotlin", ok, &out);
    say(&format!("kotlin: compiled with kotlinc {version} (warnings are errors), {steps} steps passed against the served example"));
    let _ = std::fs::remove_dir_all(dir);
}
