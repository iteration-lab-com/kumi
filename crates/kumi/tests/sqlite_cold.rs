//! The first build on a machine: SQLite is compiled from the crate as `Cargo.lock` pins it,
//! with the bindings that crate ships. Nothing generates bindings, so nothing of `bindgen`
//! is compiled and the machine needs no libclang.
//!
//! This is the one test that compiles SQLite itself (the others share what the first of them
//! built): an empty cache of its own, libclang pointed at an empty folder, and then a look at
//! what the build left.
//!
//!   cargo test -p kumi --test sqlite_cold -- --nocapture
use crate::tmpkit;
use std::path::{Path, PathBuf};
use std::process::Command;

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// One table, one script that writes it: a write is what the hook is for.
fn app(root: &Path) -> PathBuf {
    let dir = root.join("app");
    write(&dir, "kumi.toml", "name = \"cold\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);\n");
    write(
        &dir,
        "scripts/notes/add/spec.toml",
        r#"kind = "action"
route = "POST /notes"
actor = "public"

[input]
body = { type = "text", max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (body) VALUES (:body)"
args = { body = "text" }
returns = "id"

[[example]]
name = "adds a note"
input = { body = "hello" }
ok = { id = 1 }
"#,
    );
    write(
        &dir,
        "scripts/notes/add/body.rs",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { id: cx.db.insert(&input.body)? })\n}\n",
    );
    dir
}

/// kumi with a cache of its own and no libclang to be found where a build is told to look.
fn kumi(root: &Path, dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi"))
        .args(args)
        .arg("--dir")
        .arg(dir)
        .env("KUMI_CACHE", root.join("cache"))
        .env("LIBCLANG_PATH", root.join("no-libclang"))
        .env("LLVM_CONFIG_PATH", root.join("no-libclang/llvm-config"))
        .env_remove("KUMI_PREBUILT")
        .output()
        .expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn the_first_build_compiles_sqlite_without_generating_bindings() {
    let root = tmpkit::own(std::env::temp_dir().join(format!("kumi-sqlite-cold-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("no-libclang")).unwrap();
    // A machine whose cargo configuration names a compiler wrapper (a compile cache) that
    // cannot run here: cargo reads the file from every folder above the one it builds in.
    // The dependencies are built without it, by the compiler their key names.
    write(&root, "cache/.cargo/config.toml", "[build]\nrustc-wrapper = \"/nonexistent/kumi-test-wrapper\"\n");
    let dir = app(&root);

    // The first command on this "machine": SQLite is compiled, and the tests pass on it.
    let (ok, out) = kumi(&root, &dir, &["test"]);
    assert!(ok && out.contains("building SQLite for this machine") && out.contains("kumi test: ok"), "{out}");

    let built: Vec<PathBuf> = std::fs::read_dir(root.join("cache/deps")).unwrap().flatten().map(|e| e.path()).filter(|p| p.join("ok").exists()).collect();
    assert_eq!(built.len(), 1, "{built:?}");
    let deps = &built[0];
    let libs: Vec<String> =
        std::fs::read_dir(deps.join("target/release/deps")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let has = |start: &str| libs.iter().any(|l| l.starts_with(start) && l.ends_with(".rlib"));
    assert!(has("librusqlite-") && has("liblibsqlite3_sys-"), "{libs:?}");
    // Nothing that generates bindings was compiled, or even asked for.
    for part in ["libbindgen-", "libclang_sys-", "libsyn-", "libregex-"] {
        assert!(!libs.iter().any(|l| l.starts_with(part)), "{part} was compiled: {libs:?}");
    }
    let lock = std::fs::read_to_string(deps.join("Cargo.lock")).unwrap();
    assert!(lock.contains("name = \"rusqlite\"") && !lock.contains("name = \"bindgen\"") && !lock.contains("name = \"clang-sys\""), "{lock}");

    // What it was compiled from: the pinned crate with one line of its manifest changed.
    let ours = std::fs::read_to_string(env!("CARGO_MANIFEST_DIR").to_string() + "/../../Cargo.lock").unwrap();
    let pinned = ours.split("[[package]]").find(|e| e.trim_start().starts_with("name = \"libsqlite3-sys\"")).unwrap();
    let version = pinned.lines().find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"')).unwrap();
    let copy = deps.join("sys/vendor/libsqlite3-sys");
    let manifest = std::fs::read_to_string(copy.join("Cargo.toml")).unwrap();
    assert!(manifest.lines().any(|l| l == format!("version = \"{version}\"")), "{manifest}");
    assert!(manifest.lines().any(|l| l == "preupdate_hook = []") && !manifest.contains("preupdate_hook = [\"buildtime_bindgen\"]"), "{manifest}");
    // The bindings are the ones the crate ships, and they declare what the hook needs.
    let bindings = std::fs::read_to_string(copy.join("sqlite3/bindgen_bundled_version.rs")).unwrap();
    for name in ["sqlite3_preupdate_hook", "sqlite3_preupdate_old", "sqlite3_preupdate_new", "sqlite3_preupdate_count", "sqlite3_preupdate_depth"] {
        assert!(bindings.contains(&format!("pub fn {name}(")), "the shipped bindings do not declare {name}");
    }
    // Of the copy the ten megabytes of C are not kept in the cache.
    assert!(!copy.join("sqlite3/sqlite3.c").exists());

    // A whole program links against it (the hook's functions are in the compiled SQLite, or
    // this would fail with undefined symbols), and nothing is compiled a second time.
    let (ok, out) = kumi(&root, &dir, &["build"]);
    assert!(ok && !out.contains("building SQLite"), "{out}");
    let binary = out.lines().rev().find(|l| l.contains(".kumi")).unwrap().to_string();
    assert!(Path::new(&binary).exists(), "{out}");
    let (ok, out) = kumi(&root, &dir, &["build", "--release"]);
    assert!(ok && !out.contains("building SQLite"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}
