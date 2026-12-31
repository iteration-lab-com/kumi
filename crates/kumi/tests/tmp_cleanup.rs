//! What `tmpkit` promises to every test of this suite: a path a test owns is gone when its
//! test binary ends, whether the tests passed or one of them failed, and is kept (and printed)
//! under `KUMI_KEEP_TMP`. Each case runs this same binary once more as a child, because the
//! promise is about the end of a process.
mod tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The child: owns a folder with files in it and a database file with the files SQLite keeps
/// beside one, and fails when it is told to.
#[test]
#[ignore = "the child side of the tests in this file"]
fn child() {
    let Some(base) = std::env::var_os("KUMI_TMPKIT_CHILD") else { return };
    let base = PathBuf::from(base);
    let dir = tmpkit::own(base.join("folder"));
    std::fs::create_dir_all(dir.join("deep")).unwrap();
    std::fs::write(dir.join("deep/file"), "x").unwrap();
    let db = tmpkit::own(base.join("app.db"));
    for beside in ["", "-wal", "-shm"] {
        std::fs::write(format!("{}{beside}", db.display()), "x").unwrap();
    }
    // A path that was owned and never made is no trouble either.
    tmpkit::own(base.join("never-made"));
    // A program from outside is given a temp folder of its own, and leaves something in it.
    let ran = tmpkit::tool("sh").args(["-c", "mkdir -p \"$TMPDIR/left-by-a-tool\" && printf 'tools: %s\\n' \"$TMPDIR\""]).output().unwrap();
    print!("{}", String::from_utf8_lossy(&ran.stdout));
    assert!(std::env::var_os("KUMI_TMPKIT_FAIL").is_none(), "this child was told to fail");
}

/// Run the child. Returns whether it passed, what it printed, and the folder it worked in.
fn run(tag: &str, fail: bool, keep: bool) -> (bool, String, PathBuf) {
    let base = tmpkit::own(std::env::temp_dir().join(format!("kumi-tmpkit-{}-{tag}", std::process::id())));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--ignored", "--exact", "child", "--nocapture"]).env("KUMI_TMPKIT_CHILD", &base).env_remove("KUMI_TMPKIT_FAIL").env_remove("KUMI_KEEP_TMP");
    if fail {
        child.env("KUMI_TMPKIT_FAIL", "1");
    }
    if keep {
        child.env("KUMI_KEEP_TMP", "1");
    }
    let out = child.output().expect("run this test binary again");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // Where the child's outside tool worked: this binary's to remove when the child kept it.
    if let Some(tools) = tools_of(&said) {
        tmpkit::own(tools);
    }
    (out.status.success(), said, base)
}

/// The temp folder the child gave its outside tool, as the tool printed it.
fn tools_of(said: &str) -> Option<PathBuf> {
    said.lines().find_map(|l| l.strip_prefix("tools: ")).map(PathBuf::from)
}

fn left(base: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(base).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    names.sort();
    names
}

#[test]
fn what_a_passing_test_owned_is_gone_when_its_binary_ends() {
    let (ok, out, base) = run("pass", false, false);
    assert!(ok && out.contains("1 passed"), "{out}");
    assert_eq!(left(&base), Vec::<String>::new(), "{out}");
}

#[test]
fn what_a_failing_test_owned_is_gone_too() {
    let (ok, out, base) = run("fail", true, false);
    assert!(!ok && out.contains("this child was told to fail"), "{out}");
    assert_eq!(left(&base), Vec::<String>::new(), "{out}");
}

#[test]
fn what_an_outside_tool_left_in_its_temp_folder_is_gone_too() {
    let (ok, out, _) = run("tool", false, false);
    assert!(ok, "{out}");
    let tools = tools_of(&out).unwrap_or_else(|| panic!("the tool did not say where it worked:\n{out}"));
    // A folder of the child's own under the temp folder, not the temp folder itself.
    assert!(tools.starts_with(std::env::temp_dir()) && tools != std::env::temp_dir(), "{}", tools.display());
    assert!(tools.file_name().is_some_and(|n| n.to_string_lossy().starts_with("kumi-tools-")), "{}", tools.display());
    assert!(!tools.exists(), "{} is still there", tools.display());
    let (_, out, _) = run("tool-keep", false, true);
    let tools = tools_of(&out).unwrap_or_else(|| panic!("the tool did not say where it worked:\n{out}"));
    assert!(tools.join("left-by-a-tool").is_dir(), "KUMI_KEEP_TMP keeps what a tool left:\n{out}");
}

#[test]
fn kumi_keep_tmp_keeps_it_and_says_where() {
    let (ok, out, base) = run("keep", true, true);
    assert!(!ok, "{out}");
    assert_eq!(left(&base), ["app.db", "app.db-shm", "app.db-wal", "folder"], "{out}");
    assert!(base.join("folder/deep/file").is_file());
    assert!(out.contains(&format!("KUMI_KEEP_TMP: kept {}", base.join("folder").display())), "{out}");
    assert!(out.contains(&format!("KUMI_KEEP_TMP: kept {}", base.join("app.db").display())), "{out}");
    assert!(!out.contains("never-made"), "a path that is not there is not listed:\n{out}");
}
