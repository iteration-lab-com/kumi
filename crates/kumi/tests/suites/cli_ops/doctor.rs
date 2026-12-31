//! Integration tests for `kumi doctor`.
use std::path::Path;
use std::process::Command;

fn kumi_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kumi")
}

fn repo() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

#[test]
fn doctor_passes_on_dev_machine_human_and_json() {
    let out = Command::new(kumi_bin()).arg("doctor").output().expect("run kumi doctor");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "doctor failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("kumi doctor · "), "{stdout}");
    assert!(stdout.contains("rustc"), "{stdout}");
    assert!(stdout.contains("cargo"), "{stdout}");
    assert!(stdout.contains("kumi doctor: ready"), "{stdout}");

    let out_json = Command::new(kumi_bin()).args(["doctor", "--json"]).output().expect("run kumi doctor --json");
    let jstdout = String::from_utf8_lossy(&out_json.stdout);
    assert!(out_json.status.success(), "{jstdout}");
    let parsed = kumi_rt::json::parse(jstdout.trim()).unwrap_or_else(|e| panic!("invalid JSON from doctor --json: {e}\n{jstdout}"));
    assert_eq!(parsed.get("ok"), Some(&kumi_rt::json::Json::Bool(true)));
}

#[test]
fn doctor_reports_app_context_when_given_dir() {
    let starter = repo().join("examples/starter");
    let out = Command::new(kumi_bin()).args(["doctor", "--dir"]).arg(&starter).arg("--json").output().expect("run kumi doctor --dir");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    let parsed = kumi_rt::json::parse(stdout.trim()).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(parsed.get("ok"), Some(&kumi_rt::json::Json::Bool(true)));
    assert!(stdout.contains("\"app\":{"), "{stdout}");
    assert!(stdout.contains("\"database\":\"sqlite\""), "{stdout}");
}

#[test]
fn doctor_fails_cleanly_when_required_tools_missing_from_path() {
    let out = Command::new(kumi_bin()).args(["doctor", "--json"]).env("PATH", "/nonexistent-kumi-doctor-path").output().expect("run kumi doctor");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "expected exit 1 with empty PATH, got:\n{stdout}");
    let parsed = kumi_rt::json::parse(stdout.trim()).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    assert_eq!(parsed.get("ok"), Some(&kumi_rt::json::Json::Bool(false)));
    assert!(stdout.contains("\"status\":\"missing\""), "{stdout}");
}
