//! A release, from making it to using it, without publishing anything: `tools/release.sh`
//! packages the `kumi` under test with its prebuilt cache, `install.sh` installs it from a
//! `file://` address into a home folder of its own, and the installed command creates an app
//! and passes its tests there without compiling SQLite. Then what must not install does not:
//! a damaged archive, a prebuilt cache for another compiler, a damaged prebuilt library.
#![cfg(unix)]
use crate::tmpkit;
use kumi_rt::sha;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn said(out: std::process::Output) -> (i32, String) {
    (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A command as someone whose home folder is `home` runs it: kumi's settings are theirs
/// to make, and Rust is found where this machine has it.
fn at_home(program: &str, home: &Path) -> Command {
    let real = PathBuf::from(std::env::var("HOME").expect("HOME"));
    let or_default = |var: &str, dir: &str| std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| real.join(dir));
    let mut cmd = Command::new(program);
    cmd.env("RUSTUP_HOME", or_default("RUSTUP_HOME", ".rustup")).env("CARGO_HOME", or_default("CARGO_HOME", ".cargo")).env("HOME", home);
    for var in ["KUMI_CACHE", "KUMI_HOME", "KUMI_RELEASES", "KUMI_LATEST_URL", "KUMI_VERSION", "KUMI_TARGET", "KUMI_PREBUILT"] {
        cmd.env_remove(var);
    }
    cmd
}

fn install(home: &Path, releases: &Path, envs: &[(&str, &str)]) -> (i32, String) {
    std::fs::create_dir_all(home).unwrap();
    let mut cmd = at_home("sh", home);
    cmd.arg(repo().join("install.sh")).env("KUMI_RELEASES", format!("file://{}", releases.display())).envs(envs.iter().copied());
    said(cmd.current_dir(home).output().expect("run install.sh"))
}

fn kumi(bin: &Path, home: &Path, dir: &Path, args: &[&str]) -> (i32, String) {
    said(at_home(bin.to_str().unwrap(), home).args(args).current_dir(dir).output().expect("run the installed kumi"))
}

/// A new app in `<home>/work`, and what `kumi test` says there.
fn first_test(bin: &Path, home: &Path) -> (i32, String) {
    let work = home.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (code, out) = kumi(bin, home, &work, &["init", "shop"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = kumi(bin, home, &work.join("shop"), &["new", "notes/add"]);
    assert_eq!(code, 0, "{out}");
    kumi(bin, home, &work.join("shop"), &["test"])
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        match e.path().is_dir() {
            true => copy_dir(&e.path(), &to.join(e.file_name())),
            false => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
        }
    }
}

fn write_checksum(archive: &Path) {
    let sum = sha::hex(&sha::sha256(&std::fs::read(archive).unwrap()));
    std::fs::write(format!("{}.sha256", archive.display()), format!("{sum}  {}\n", archive.file_name().unwrap().to_string_lossy())).unwrap();
}

#[test]
fn a_release_is_made_installed_and_used_and_what_does_not_fit_is_left_out() {
    let tmp = tmpkit::own(std::env::temp_dir().join(format!("kumi-install-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp = tmp.canonicalize().unwrap();
    let version = env!("CARGO_PKG_VERSION");

    // Make the release: the command under test, and the prebuilt cache it builds for this compiler.
    let dist = tmp.join("dist");
    let out = Command::new("sh")
        .arg(repo().join("tools/release.sh"))
        .args(["--binary", env!("CARGO_BIN_EXE_kumi"), "--prebuilt", "--out"])
        .arg(&dist)
        .env_remove("KUMI_CACHE")
        .output()
        .expect("run tools/release.sh");
    let (code, text) = said(out);
    assert_eq!(code, 0, "{text}");
    assert_eq!(std::fs::read_to_string(dist.join("LATEST")).unwrap(), format!("{version}\n"));
    let names: Vec<String> =
        std::fs::read_dir(dist.join(format!("v{version}"))).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let archive = names.iter().find(|n| n.ends_with(".tar.gz") && !n.contains("prebuilt")).unwrap_or_else(|| panic!("no archive in {names:?}"));
    let target = archive.strip_prefix(&format!("kumi-{version}-")).and_then(|r| r.strip_suffix(".tar.gz")).unwrap_or_else(|| panic!("{archive}")).to_string();
    let vdir = dist.join(format!("v{version}"));
    let prebuilt = format!("kumi-{version}-{target}-prebuilt.tar.gz");
    for file in [archive.as_str(), prebuilt.as_str()] {
        // The checksum beside each archive is the archive's, in the form `shasum -c` reads.
        let sum = sha::hex(&sha::sha256(&std::fs::read(vdir.join(file)).unwrap()));
        assert_eq!(std::fs::read_to_string(vdir.join(format!("{file}.sha256"))).unwrap(), format!("{sum}  {file}\n"));
    }
    assert!(
        text.contains("At run time the command needs rustc and cargo (1.98 or newer) and a C compiler.\n")
            && text.contains("The prebuilt cache is used only with exactly: rustc "),
        "{text}"
    );

    // Install it into a home that has never seen kumi.
    let home = tmp.join("home");
    let (code, text) = install(&home, &dist, &[]);
    assert_eq!(code, 0, "{text}");
    let bin = home.join(".local/bin/kumi");
    assert!(text.contains(&format!("installed kumi {version} ({target}) to {} (checksum ok)", bin.display())), "{text}");
    // The two things it needs, and how it found them here.
    assert!(text.contains("kumi needs on this machine:") && text.contains("[ok]      Rust: rustc ") && text.contains("[ok]      a C compiler: "), "{text}");
    // And nothing else: the first build generates no bindings, so libclang is not asked for.
    assert!(!text.contains("libclang"), "{text}");
    assert!(text.contains(&format!("prebuilt cache: installed to {}", home.join(".local/lib/kumi/prebuilt").display())), "{text}");
    assert!(text.contains("is not on your PATH") && text.contains("next: kumi init myapp"), "{text}");
    let (code, v) = kumi(&bin, &home, &home, &["version"]);
    assert!(code == 0 && v.starts_with(&format!("kumi {version} (format ")), "{v}");

    // The first test on this "machine": it passes, and SQLite is not compiled for it.
    let (code, text) = first_test(&bin, &home);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("kumi test: ok") && text.contains("2 tests passed"), "{text}");
    assert!(!text.contains("building SQLite") && !text.contains("prebuilt cache"), "{text}");
    let cache = home.join(".cache/kumi");
    let built = |kind: &str| std::fs::read_dir(cache.join(kind)).map(|d| d.flatten().filter(|e| e.path().join("ok").exists()).count()).unwrap_or(0);
    assert_eq!((built("deps"), built("rt")), (1, 1));
    // Nothing was compiled by cargo: the dependency folder holds libraries and no build of its own.
    let deps = std::fs::read_dir(cache.join("deps")).unwrap().flatten().next().unwrap().path();
    assert!(!deps.join("Cargo.toml").exists() && deps.join("target/release/deps").exists());
    // A release build takes the other prebuilt runtime.
    let (code, text) = kumi(&bin, &home, &home.join("work/shop"), &["build", "--release"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("building SQLite") && home.join("work/shop/.kumi/release/shop").exists(), "{text}");
    assert_eq!(built("rt"), 2);

    // Installing again replaces the command; a named version, another folder, no prebuilt cache.
    let other = tmp.join("opt");
    let (code, text) = install(&tmp.join("home-b"), &dist, &[("KUMI_VERSION", version), ("KUMI_HOME", other.to_str().unwrap()), ("KUMI_PREBUILT", "0")]);
    assert_eq!(code, 0, "{text}");
    assert!(other.join("bin/kumi").exists() && !tmp.join("home-b/.local").exists(), "{text}");
    assert!(text.contains("prebuilt cache: skipped (KUMI_PREBUILT=0)") && !tmp.join("home-b/.cache").exists(), "{text}");

    // An archive that does not match its checksum: nothing is installed.
    let bad = tmp.join("dist-damaged");
    copy_dir(&dist, &bad);
    let bad_archive = bad.join(format!("v{version}")).join(archive);
    let mut bytes = std::fs::read(&bad_archive).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&bad_archive, bytes).unwrap();
    let (code, text) = install(&tmp.join("home-c"), &bad, &[]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains(&format!("{archive} does not match its checksum, so nothing was installed")), "{text}");
    assert!(!tmp.join("home-c/.local").exists() && !tmp.join("home-c/.cache").exists());
    // An archive without a checksum beside it, a platform the release lacks, no release at all.
    std::fs::remove_file(format!("{}.sha256", bad_archive.display())).unwrap();
    let (code, text) = install(&tmp.join("home-c"), &bad, &[]);
    assert!(code == 1 && text.contains("has no checksum beside it") && !tmp.join("home-c/.local").exists(), "{text}");
    let (code, text) = install(&tmp.join("home-c"), &dist, &[("KUMI_TARGET", "riscv64gc-unknown-linux-gnu")]);
    assert!(
        code == 1 && text.contains(&format!("there is no kumi {version} for riscv64gc-unknown-linux-gnu")) && text.contains("cargo install --path crates/kumi"),
        "{text}"
    );
    let (code, text) = install(&tmp.join("home-c"), &tmp.join("nowhere"), &[]);
    assert!(code == 1 && text.contains("cannot read the newest version from"), "{text}");
    let (code, text) = said(at_home("sh", &tmp.join("home-c")).arg(repo().join("install.sh")).env("KUMI_RELEASES", "").output().unwrap());
    assert!(code == 1 && text.contains("no place to fetch releases from is set"), "{text}");
    assert!(!tmp.join("home-c/.local").exists());
    let script = std::fs::read_to_string(repo().join("install.sh")).unwrap();
    assert!(
        script.contains("DEFAULT_RELEASES=\"https://github.com/iteration-lab-com/kumi/releases/download\"")
            && script.contains("DEFAULT_LATEST_URL=\"https://github.com/iteration-lab-com/kumi/releases/latest/download/LATEST\""),
        "install.sh must default to GitHub Releases for iteration-lab-com/kumi"
    );

    // A prebuilt cache made for another compiler: the command is installed, the cache is
    // left out, and one line says why.
    let foreign = tmp.join("dist-foreign");
    copy_dir(&dist, &foreign);
    let unpack = tmp.join("unpack");
    std::fs::create_dir_all(&unpack).unwrap();
    let foreign_pre = foreign.join(format!("v{version}")).join(&prebuilt);
    assert!(Command::new("tar").arg("-xzf").arg(&foreign_pre).arg("-C").arg(&unpack).status().unwrap().success());
    let manifest = std::fs::read_to_string(unpack.join("prebuilt/MANIFEST")).unwrap();
    let rustc_line = manifest.lines().find(|l| l.starts_with("rustc ")).expect("a rustc line").to_string();
    std::fs::write(unpack.join("prebuilt/MANIFEST"), manifest.replace(&rustc_line, "rustc rustc 1.90.0 (0000000000 2025-01-01)")).unwrap();
    assert!(Command::new("tar").arg("-czf").arg(&foreign_pre).arg("-C").arg(&unpack).arg("prebuilt").status().unwrap().success());
    write_checksum(&foreign_pre);
    let (code, text) = install(&tmp.join("home-d"), &foreign, &[]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("prebuilt cache: skipped, it is for `rustc 1.90.0 (0000000000 2025-01-01)` and the compiler here is `rustc "), "{text}");
    assert!(tmp.join("home-d/.local/bin/kumi").exists() && !tmp.join("home-d/.cache").exists(), "{text}");
    // Without the cache the first run compiles SQLite, which takes nothing more than a C compiler.
    assert!(text.contains("[ok]      a C compiler: ") && !text.contains("libclang"), "{text}");

    // A prebuilt library that changed on disk after it was installed: kumi says so in one
    // line, builds that part itself, and still uses the parts that are whole.
    let home_e = tmp.join("home-e");
    let (code, text) = install(&home_e, &dist, &[]);
    assert_eq!(code, 0, "{text}");
    let pre_rt = home_e.join(".local/lib/kumi/prebuilt/rt");
    for key in std::fs::read_dir(&pre_rt).unwrap().flatten() {
        let lib = ["libkumi_rt.rlib", "libkumi_rt.so", "libkumi_rt.dylib"]
            .into_iter()
            .map(|name| key.path().join(name))
            .find(|p| p.exists())
            .expect("a runtime library in prebuilt/rt/<key>");
        let mut bytes = std::fs::read(&lib).unwrap();
        bytes.push(0);
        std::fs::write(&lib, bytes).unwrap();
    }
    let (code, text) = first_test(&home_e.join(".local/bin/kumi"), &home_e);
    assert_eq!(code, 0, "{text}");
    let why: Vec<&str> = text.lines().filter(|l| l.contains("prebuilt cache")).collect();
    assert_eq!(why.len(), 1, "{text}");
    assert!(
        why[0].starts_with("kumi: the prebuilt cache is damaged (rt/") && why[0].ends_with("does not match its checksum): not used, the runtime is built here"),
        "{text}"
    );
    assert!(text.contains("kumi test: ok") && !text.contains("building SQLite"), "{text}");

    // The same release directory also serves `kumi self-update` and `kumi version --check`.
    assert!(dist.join(format!("download/v{version}/SHA256SUMS")).is_file(), "missing download/v{version}/SHA256SUMS");
    // Case-insensitive filesystems (e.g. macOS APFS) treat `LATEST` and `latest` as the same
    // entry, so `release.sh` skips `latest/download/` when `LATEST` already exists as a file.
    if !dist.join("latest").is_file() {
        assert!(dist.join("latest/download/SHA256SUMS").is_file(), "missing latest/download/SHA256SUMS");
    }
    let file_url = format!("file://{}", dist.display());
    let (code, text) = kumi(&bin, &home, &home, &["version", "--check", "--from", &file_url]);
    assert_eq!(code, 0, "version --check against release dir failed:\n{text}");
    let su_dest = tmp.join("self-updated/kumi");
    let (code, text) = kumi(&bin, &home, &home, &["self-update", "--from", &file_url, "--out", su_dest.to_str().unwrap()]);
    assert_eq!(code, 0, "self-update from release dir failed:\n{text}");
    assert!(text.contains("kumi self-update: ok") && su_dest.is_file(), "{text}");
    let (code, v) = kumi(&su_dest, &home, &home, &["version"]);
    assert!(code == 0 && v.starts_with(&format!("kumi {version} (format ")), "{v}");

    let _ = std::fs::remove_dir_all(&tmp);
}
