//! The format of an app's files, as the `kumi` binary sees it: what `kumi init` writes,
//! what a command says to an app in a format it does not read, and what `kumi upgrade`
//! does to an app that is current. Taking an app from one format to the next is tested with
//! test-only steps in `src/upgrade.rs`: this kumi has no step of its own yet.
use crate::tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

fn kumi(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).env("KUMI_RELEASE_URL", "").current_dir(dir).output().expect("run kumi");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn temp(name: &str) -> PathBuf {
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-upgrade-cli-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The format the binary under test reads, from `kumi version`.
fn reads() -> u32 {
    let (code, out, _) = kumi(&std::env::temp_dir(), &["version"]);
    assert_eq!(code, 0);
    let (version, format) = out.trim().strip_prefix("kumi ").and_then(|r| r.split_once(" (format ")).unwrap_or_else(|| panic!("`kumi version` printed: {out}"));
    assert_eq!(version, env!("CARGO_PKG_VERSION"));
    assert_eq!(kumi(&std::env::temp_dir(), &["--version"]).1, out);
    format.trim_end_matches(')').parse().unwrap_or_else(|_| panic!("`kumi version` printed: {out}"))
}

#[test]
fn init_writes_the_format_and_an_app_without_one_is_the_first() {
    let parent = temp("init");
    assert_eq!(kumi(&parent, &["init", "shop"]).0, 0);
    let app = parent.join("shop");
    let toml = std::fs::read_to_string(app.join("kumi.toml")).unwrap();
    assert!(toml.starts_with(&format!("name = \"shop\"\nformat = {}\nkumi = \">={}\"\n", reads(), env!("CARGO_PKG_VERSION"))), "{toml}");
    assert_eq!(kumi(&app, &["new", "notes/add"]).0, 0);
    let (code, out, err) = kumi(&app, &["check"]);
    assert_eq!(code, 0, "{out}{err}");

    // An app from before the line existed says nothing, and is read as format 1.
    std::fs::write(app.join("kumi.toml"), "name = \"shop\"\n").unwrap();
    let (code, out, err) = kumi(&app, &["check"]);
    assert_eq!(code == 0, reads() == 1, "{out}{err}");

    // The number is a whole number, 1 or more.
    for wrong in ["format = \"1\"", "format = 0", "format = 1.0"] {
        std::fs::write(app.join("kumi.toml"), format!("name = \"shop\"\n{wrong}\n")).unwrap();
        let (code, _, err) = kumi(&app, &["check"]);
        assert_eq!(code, 1, "{wrong}");
        assert!(err.contains("error[E004] kumi.toml: `format` in kumi.toml must be a whole number, 1 or more"), "{wrong}: {err}");
        assert!(err.contains("  fix: write format = "), "{err}");
    }
    let _ = std::fs::remove_dir_all(parent);
}

#[test]
fn an_app_in_a_newer_format_is_refused_by_every_command_with_what_to_install() {
    let parent = temp("newer");
    assert_eq!(kumi(&parent, &["init", "shop"]).0, 0);
    let app = parent.join("shop");
    assert_eq!(kumi(&app, &["new", "notes/add"]).0, 0);
    let newer = reads() + 1;
    let toml = format!("name = \"shop\"\nformat = {newer}\n# a key only the newer format has\nregion = \"eu\"\n");
    std::fs::write(app.join("kumi.toml"), &toml).unwrap();
    let says = format!("error[E023] kumi.toml: this app is written in format {newer}, and this kumi ({}) reads format {}", env!("CARGO_PKG_VERSION"), reads());
    for cmd in [&["check"][..], &["test"], &["build"], &["routes"], &["show", "notes/add"], &["serve"]] {
        let (code, out, err) = kumi(&app, cmd);
        assert_eq!(code, 1, "{cmd:?}: {out}{err}");
        assert!(err.contains(&says), "{cmd:?}: {err}");
        assert!(err.contains(&format!("  fix: install a newer kumi, one that reads format {newer}")), "{cmd:?}: {err}");
        // Nothing else in the file is judged by rules it was not written for.
        assert!(!err.contains("region") && !err.contains("E002"), "{cmd:?}: {err}");
    }
    let (code, out, _) = kumi(&app, &["check", "--json"]);
    assert_eq!(code, 1);
    assert!(out.starts_with("{\"code\":\"E023\",\"file\":\"kumi.toml\",") && out.contains("\"fix\":\"install a newer kumi"), "{out}");

    // `kumi upgrade` cannot take an app back: it says the same and writes nothing.
    for args in [&["upgrade"][..], &["upgrade", "--check"]] {
        let (code, out, err) = kumi(&app, args);
        assert_eq!(code, 1, "{out}{err}");
        assert!(out.is_empty() && err.contains(&format!("this app is written in format {newer}")) && err.contains("install a newer kumi"), "{err}");
    }
    assert_eq!(std::fs::read_to_string(app.join("kumi.toml")).unwrap(), toml);
    let _ = std::fs::remove_dir_all(parent);
}

#[test]
fn upgrading_an_app_that_is_current_changes_nothing() {
    let parent = temp("current");
    assert_eq!(kumi(&parent, &["init", "shop"]).0, 0);
    let app = parent.join("shop");
    assert_eq!(kumi(&app, &["new", "notes/add"]).0, 0);
    assert_eq!(kumi(&app, &["new", "notes/list", "--kind", "page"]).0, 0);
    let files = ["kumi.toml", "scripts/notes/add/spec.toml", "scripts/notes/list/spec.toml"];
    let read = || files.map(|f| std::fs::read(app.join(f)).unwrap());
    let stamps = || files.map(|f| std::fs::metadata(app.join(f)).unwrap().modified().unwrap());
    let (before, stamped) = (read(), stamps());
    for args in [&["upgrade", "--check"][..], &["upgrade"], &["upgrade"]] {
        let (code, out, err) = kumi(&app, args);
        assert_eq!(code, 0, "{out}{err}");
        assert_eq!(out, format!("kumi upgrade: nothing to do · this app is in format {0}, which this kumi reads\n", reads()));
    }
    // Not rewritten with the same bytes either: no file was touched.
    assert_eq!(read(), before);
    assert_eq!(stamps(), stamped);

    // From a folder inside the app, like every command; outside an app there is nothing to upgrade.
    assert_eq!(kumi(&app.join("scripts/notes"), &["upgrade", "--check"]).0, 0);
    let (code, _, err) = kumi(&parent, &["upgrade"]);
    assert_eq!(code, 2);
    assert!(err.contains("no kumi.toml in"), "{err}");
    // A spec that is not TOML stops an upgrade before anything is read into a plan.
    std::fs::write(app.join("kumi.toml"), "name = \n").unwrap();
    let (code, _, err) = kumi(&app, &["upgrade"]);
    assert_eq!(code, 1);
    assert!(err.contains("kumi.toml: not valid TOML"), "{err}");
    let _ = std::fs::remove_dir_all(parent);
}

#[test]
fn upgrade_dry_run_and_project_version_pin_and_self_update_work() {
    let parent = temp("pin-and-self-update");
    assert_eq!(kumi(&parent, &["init", "shop"]).0, 0);
    let app = parent.join("shop");
    assert_eq!(kumi(&app, &["new", "notes/add"]).0, 0);

    // `--dry-run` on an up-to-date app succeeds cleanly and touches nothing.
    let (code, out, err) = kumi(&app, &["upgrade", "--dry-run"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("nothing to do"), "{out}");

    // Matching pin in kumi.toml passes `check`.
    let cur = env!("CARGO_PKG_VERSION");
    std::fs::write(app.join("kumi.toml"), format!("name = \"shop\"\nformat = {}\nkumi = \"^{cur}\"\nschema = \"schema.sql\"\n", reads())).unwrap();
    let (code, out, err) = kumi(&app, &["check"]);
    assert_eq!(code, 0, "{out}{err}");

    // Mismatched pin in kumi.toml fails with E026 and points to `kumi self-update`.
    std::fs::write(app.join("kumi.toml"), format!("name = \"shop\"\nformat = {}\nkumi = \"9.9.9\"\nschema = \"schema.sql\"\n", reads())).unwrap();
    let (code, _, err) = kumi(&app, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("error[E026] kumi.toml: this app pins kumi `9.9.9`"), "{err}");
    assert!(err.contains("kumi self-update --to 9.9.9"), "{err}");

    // `.kumi-version` works the same way when `kumi.toml` omits `kumi`.
    std::fs::write(app.join("kumi.toml"), format!("name = \"shop\"\nformat = {}\nschema = \"schema.sql\"\n", reads())).unwrap();
    std::fs::write(app.join(".kumi-version"), "9.9.9\n").unwrap();
    let (code, _, err) = kumi(&app, &["check"]);
    assert_eq!(code, 1);
    assert!(err.contains("error[E026] .kumi-version: this app pins kumi `9.9.9`"), "{err}");

    // `kumi self-update --dry-run` without a release URL configured refuses clearly.
    let (code, _, err) = kumi(&app, &["self-update", "--dry-run"]);
    assert_eq!(code, 1);
    assert!(err.contains("KUMI_RELEASE_URL") && err.contains("--from"), "{err}");

    // `kumi self-update --dry-run --from <url>` reads the project pin and writes nothing.
    let (code, out, err) = kumi(&app, &["self-update", "--dry-run", "--from", "https://example.com/releases"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("project pin .kumi-version (9.9.9)") && out.contains("target 9.9.9"), "{out}");

    // `kumi self-update --from <local binary> --out <target>` validates and atomically swaps the target binary.
    let target = parent.join("installed/kumi");
    let out = Command::new(env!("CARGO_BIN_EXE_kumi"))
        .args(["self-update", "--from", env!("CARGO_BIN_EXE_kumi"), "--out", target.to_str().unwrap()])
        .current_dir(&parent)
        .output()
        .expect("run self-update");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(target.is_file(), "installed binary should exist at {}", target.display());
    let ver = Command::new(&target).arg("version").output().expect("run installed kumi");
    assert_eq!(ver.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ver.stdout).starts_with("kumi "));

    // `kumi version --json` and `kumi version --check` report version, format, and project pin.
    std::fs::write(app.join("kumi.toml"), format!("name = \"shop\"\nformat = {}\nkumi = \">={cur}\"\nschema = \"schema.sql\"\n", reads())).unwrap();
    let _ = std::fs::remove_file(app.join(".kumi-version"));
    let (code, out, err) = kumi(&app, &["version", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(&format!("\"version\":\"{cur}\"")) && out.contains("\"matches\":true"), "{out}");
    let (code, out, err) = kumi(&app, &["version", "--check"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(&format!("kumi {cur}")) && out.contains("pin: >="), "{out}");

    // Mismatched pin causes `kumi version --check` to exit 1 with the exact self-update command.
    std::fs::write(app.join("kumi.toml"), format!("name = \"shop\"\nformat = {}\nkumi = \"9.9.9\"\nschema = \"schema.sql\"\n", reads())).unwrap();
    let (code, _, err) = kumi(&app, &["version", "--check"]);
    assert_eq!(code, 1);
    assert!(err.contains("mismatch") && err.contains("kumi self-update --to 9.9.9"), "{err}");
    let _ = std::fs::remove_dir_all(parent);
}
