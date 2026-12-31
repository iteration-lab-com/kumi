//! A prebuilt cache: the runtime and its dependencies (SQLite) as a release compiled them,
//! so the first `kumi check` on a machine does not have to.
//!
//! `install.sh` unpacks one into `<cache>/prebuilt/`: a `MANIFEST` and the compiled
//! libraries under the names the build driver keeps them by, `deps/<key>/...` and
//! `rt/<key>/...`. A key is a hash of everything that decides the artifact, the whole of
//! `rustc -vV` included, so a prebuilt library is used only by the exact compiler, target
//! and kumi it was made by and for; for anything else the key is another one and the
//! library is never looked at. Before a library is used its bytes are checked against the
//! checksum in the manifest. Whenever a prebuilt cache is there and is not used, one line
//! says why, and kumi builds as it would without one.
use kumi_rt::{checksum, sha};
use std::path::{Path, PathBuf};

fn roots(cache: &Path) -> Vec<PathBuf> {
    let mut roots = vec![cache.join("prebuilt")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        roots.push(parent.join("prebuilt"));
        if let Some(grand) = parent.parent() {
            roots.push(grand.join("lib").join("kumi").join("prebuilt"));
        }
    }
    roots
}

/// Cargo builds of one recipe can have different crate hashes. Keep each release's
/// dependency set alongside local builds, never replacing libraries a running rustc
/// may still be reading. This only selects a slot; adoption still verifies every byte.
pub fn dependency_dir(cache: &Path, key: &str) -> PathBuf {
    let deps = cache.join("deps");
    let prefix = format!("deps/{key}/");
    for root in roots(cache) {
        let Ok(manifest) = std::fs::read_to_string(root.join("MANIFEST")) else { continue };
        if manifest.lines().next() != Some("kumi-prebuilt 1") {
            continue;
        }
        let mut h = checksum::Sha256::default();
        let mut found = false;
        for line in manifest.lines().filter_map(|l| l.strip_prefix("file ")) {
            if line.split_once(' ').is_some_and(|(_, path)| path.starts_with(&prefix)) {
                found = true;
                h.update(line.as_bytes());
                h.update(b"\n");
            }
        }
        if found {
            return deps.join(format!("{key}-{}", &sha::hex(&h.finish())[..32]));
        }
    }
    deps.join(key)
}

/// Fill `dir`, the cache folder of `<kind>/<key>` (`deps` or `rt`), from the prebuilt cache
/// if it holds exactly that key, and mark it done. Searches `<KUMI_CACHE>/prebuilt`,
/// `<exe_dir>/prebuilt`, and `<exe_dir>/../lib/kumi/prebuilt` (so toolchain-shipped runtimes
/// survive cache clears). False when none holds that key: the caller builds.
pub fn adopt(cache: &Path, kind: &str, key: &str, dir: &Path, rustc: &str) -> bool {
    let roots = roots(cache);
    let mut last_err: Option<String> = None;
    for root in roots {
        match adopt_from(&root, kind, key, dir, rustc) {
            Ok(true) => return true,
            Ok(false) => {}
            Err(why) => last_err = Some(why),
        }
    }
    if let Some(why) = last_err {
        eprintln!("kumi: {why}");
    }
    false
}

/// Adopt a compiler-independent prebuilt `libsqlite3.a` for `key` (target + SQLite version +
/// flags) from `<cache>/prebuilt/sqlite/<key>/` or next to the `kumi` executable. Returns
/// `true` when `dir/libsqlite3.a` and `dir/ok` are in place and checksum-verified.
pub fn adopt_sqlite(key: &str, dir: &Path) -> bool {
    let mut roots = vec![crate::driver::cache_dir().join("prebuilt")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        roots.push(parent.to_path_buf());
        if let Some(grand) = parent.parent() {
            roots.push(grand.join("lib").join("kumi"));
        }
    }
    for root in roots {
        if adopt_sqlite_from(&root, key, dir) {
            return true;
        }
    }
    false
}

fn adopt_sqlite_from(root: &Path, key: &str, dir: &Path) -> bool {
    let manifest = std::fs::read_to_string(root.join("MANIFEST")).or_else(|_| std::fs::read_to_string(root.join("sqlite.manifest"))).ok();
    let Some(manifest) = manifest else { return false };
    let target_rel = format!("sqlite/{key}/libsqlite3.a");
    let expected = manifest.lines().filter_map(|l| l.strip_prefix("file ")).find_map(|line| {
        let (sum, path) = line.split_once(' ')?;
        (path == target_rel).then_some(sum)
    });
    let Some(expected) = expected else { return false };
    let Ok(bytes) = std::fs::read(root.join(&target_rel)) else { return false };
    if sha::hex(&checksum::sha256(&bytes)) != expected {
        return false;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    if std::fs::write(dir.join("libsqlite3.a"), &bytes).is_err() || std::fs::write(dir.join("ok"), "").is_err() {
        let _ = std::fs::remove_dir_all(dir);
        return false;
    }
    true
}

/// `Err` is the line that says why a prebuilt cache that is there was not used.
fn adopt_from(prebuilt: &Path, kind: &str, key: &str, dir: &Path, rustc: &str) -> Result<bool, String> {
    // No prebuilt cache at all is the ordinary case, and nothing to talk about.
    let Ok(manifest) = std::fs::read_to_string(prebuilt.join("MANIFEST")) else { return Ok(false) };
    let building = if kind == "deps" { "SQLite is built here (once, under a minute)" } else { "the runtime is built here" };
    let field = |name: &str| manifest.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or("").trim();
    if manifest.lines().next() != Some("kumi-prebuilt 1") {
        return Err(format!("the prebuilt cache in {} is not one this kumi can read: not used, {building}", prebuilt.display()));
    }
    let prefix = format!("{kind}/{key}/");
    let mut files = Vec::new();
    for line in manifest.lines().filter_map(|l| l.strip_prefix("file ")) {
        let Some((sum, path)) = line.split_once(' ') else { continue };
        if let Some(rest) = path.strip_prefix(&prefix) {
            // A path stays inside the folder it names.
            if rest.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
                return Err(format!("the prebuilt cache names a file outside itself ({path}): not used, {building}"));
            }
            files.push((sum, path, rest));
        }
    }
    if files.is_empty() {
        let (theirs, ours) = (field("rustc"), rustc.lines().next().unwrap_or("").trim());
        return Err(match theirs == ours {
            false => format!("the prebuilt cache is for `{theirs}` and the compiler here is `{ours}`: not used, {building}"),
            true => format!("the prebuilt cache was made by another kumi ({}) or with other SQLite flags: not used, {building}", field("kumi")),
        });
    }
    // For `deps`, put the crates hashed into `deps.fp` first (largest like `rusqlite` start
    // at t=0, avoiding tail stragglers) and stream their bytes to a dedicated `deps.fp` hasher
    // thread immediately after each file read so `deps.fp` overlaps with manifest verification.
    let mut fp_entries: Vec<(&'static str, usize)> = Vec::new();
    if kind == "deps" {
        let mut ordered = Vec::with_capacity(files.len());
        let mut taken = vec![false; files.len()];
        for cname in crate::driver::DEPS_FP_CRATES {
            let prefix = format!("lib{cname}-");
            let exact = format!("lib{cname}.rlib");
            if let Some(pos) = files.iter().enumerate().find_map(|(idx, (_, _, rest))| {
                (!taken[idx]
                    && rest.starts_with("target/release/deps/")
                    && Path::new(rest).file_name().is_some_and(|n| {
                        let s = n.to_string_lossy();
                        (s.starts_with(&prefix) && s.ends_with(".rlib")) || s == exact
                    }))
                .then_some(idx)
            }) {
                taken[pos] = true;
                fp_entries.push((cname, ordered.len()));
                ordered.push(files[pos]);
            }
        }
        for (idx, item) in files.into_iter().enumerate() {
            if !taken[idx] {
                ordered.push(item);
            }
        }
        files = ordered;
    }

    // Everything is checked before anything is put in place (verified in parallel across cores).
    type CheckedFile<'a> = (PathBuf, &'a str, std::sync::Arc<Vec<u8>>);
    type FpSender = std::sync::Mutex<Option<std::sync::mpsc::SyncSender<std::sync::Arc<Vec<u8>>>>>;
    let workers = crate::driver::available_cpus().min(files.len()).max(1);
    let mut precomputed_fp: Option<String> = None;
    let checked_results: Vec<Result<CheckedFile<'_>, String>> = if workers <= 1 {
        let res: Vec<_> = files
            .iter()
            .map(|&(sum, path, rest)| {
                let src = prebuilt.join(path);
                let bytes = std::fs::read(&src).map_err(|e| format!("the prebuilt cache is incomplete ({path}: {e}): not used, {building}"))?;
                if sha::hex(&checksum::sha256(&bytes)) != sum {
                    return Err(format!("the prebuilt cache is damaged ({path} does not match its checksum): not used, {building}"));
                }
                Ok((src, rest, std::sync::Arc::new(bytes)))
            })
            .collect();
        if !fp_entries.is_empty() && res.iter().all(Result::is_ok) {
            let mut h = checksum::Sha256::default();
            for &(cname, idx) in &fp_entries {
                if let Ok((_, _, bytes)) = &res[idx] {
                    h.update(cname.as_bytes());
                    h.update(&(bytes.len() as u64).to_le_bytes());
                    h.update(bytes);
                }
            }
            precomputed_fp = Some(sha::hex(&h.finish())[..32].to_string());
        }
        res
    } else {
        let mut senders: Vec<Option<FpSender>> = (0..files.len()).map(|_| None).collect();
        let mut receivers: Vec<(&'static str, std::sync::mpsc::Receiver<std::sync::Arc<Vec<u8>>>)> = Vec::with_capacity(fp_entries.len());
        for &(cname, idx) in &fp_entries {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            senders[idx] = Some(std::sync::Mutex::new(Some(tx)));
            receivers.push((cname, rx));
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let slots: std::sync::Mutex<Vec<Option<Result<CheckedFile<'_>, String>>>> = std::sync::Mutex::new((0..files.len()).map(|_| None).collect());
        std::thread::scope(|s| {
            let fp_handle = (!receivers.is_empty()).then(|| {
                s.spawn(move || {
                    let mut h = checksum::Sha256::default();
                    for (cname, rx) in receivers {
                        let Ok(bytes) = rx.recv() else { return None };
                        h.update(cname.as_bytes());
                        h.update(&(bytes.len() as u64).to_le_bytes());
                        h.update(&bytes);
                    }
                    Some(sha::hex(&h.finish())[..32].to_string())
                })
            });
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= files.len() {
                            break;
                        }
                        let (sum, path, rest) = files[i];
                        let src = prebuilt.join(path);
                        let tx = senders[i].as_ref().and_then(|m| m.lock().unwrap().take());
                        let res = match std::fs::read(&src) {
                            Err(e) => {
                                drop(tx);
                                Err(format!("the prebuilt cache is incomplete ({path}: {e}): not used, {building}"))
                            }
                            Ok(raw) => {
                                let bytes = std::sync::Arc::new(raw);
                                if let Some(tx) = tx {
                                    let _ = tx.send(std::sync::Arc::clone(&bytes));
                                }
                                if sha::hex(&checksum::sha256(&bytes)) != sum {
                                    Err(format!("the prebuilt cache is damaged ({path} does not match its checksum): not used, {building}"))
                                } else {
                                    Ok((src, rest, bytes))
                                }
                            }
                        };
                        slots.lock().unwrap()[i] = Some(res);
                    }
                });
            }
            if let Some(h) = fp_handle {
                precomputed_fp = h.join().unwrap_or(None);
            }
        });
        slots.into_inner().unwrap().into_iter().map(Option::unwrap).collect()
    };
    let mut checked = Vec::with_capacity(checked_results.len());
    for r in checked_results {
        checked.push(r?);
    }
    let put = || -> std::io::Result<()> {
        for (src, rest, bytes) in &checked {
            let to = dir.join(rest);
            std::fs::create_dir_all(to.parent().unwrap_or(dir))?;
            let _ = std::fs::remove_file(&to);
            // Hard-link when on the same filesystem for near-instant adoption; fall back to writing verified bytes.
            if std::fs::hard_link(src, &to).is_err() {
                std::fs::write(&to, bytes.as_slice())?;
                if let Ok(meta) = std::fs::metadata(src) {
                    let _ = std::fs::set_permissions(&to, meta.permissions());
                }
            }
        }
        if let Some(fp) = &precomputed_fp {
            let _ = std::fs::write(dir.join("deps.fp"), fp);
        }
        std::fs::write(dir.join("ok"), "")
    };
    match put() {
        Ok(()) => Ok(true),
        Err(e) => {
            // Half of it in place is worse than none: the build that follows starts clean.
            let _ = std::fs::remove_dir_all(dir);
            Err(format!("the prebuilt cache could not be copied to {} ({e}): not used, {building}", dir.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUSTC: &str = "rustc 1.98.1 (48a229cea 2026-09-01)\nbinary: rustc\nhost: aarch64-apple-darwin\nrelease: 1.98.1\n";

    /// A prebuilt cache holding one dependency library and one runtime.
    fn cache(name: &str) -> std::path::PathBuf {
        let root = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-prebuilt-{}-{name}", std::process::id())));
        let _ = std::fs::remove_dir_all(&root);
        let mut manifest = String::from("kumi-prebuilt 1\nkumi 0.0.1\ntarget aarch64-apple-darwin\nrustc rustc 1.98.1 (48a229cea 2026-09-01)\n");
        for (path, bytes) in [
            ("deps/aaaa/target/release/deps/librusqlite-1.rlib", "sqlite"),
            ("deps/aaaa/target/release/deps/libother-2.rlib", "other"),
            ("rt/bbbb/libkumi_rt.rlib", "runtime"),
        ] {
            let to = root.join("prebuilt").join(path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(&to, bytes).unwrap();
            manifest.push_str(&format!("file {} {path}\n", sha::hex(&sha::sha256(bytes.as_bytes()))));
        }
        std::fs::write(root.join("prebuilt/MANIFEST"), manifest).unwrap();
        root
    }

    #[test]
    fn prebuilt_dependencies_do_not_shadow_each_other_or_local_builds() {
        let root = cache("upgrade");
        let local = root.join("deps/aaaa");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(local.join("ok"), "").unwrap();
        let first = dependency_dir(&root, "aaaa");
        assert_ne!(first, local);
        assert_eq!(dependency_dir(&root, "other"), root.join("deps/other"));
        let pre = root.join("prebuilt");
        assert_eq!(adopt_from(&pre, "deps", "aaaa", &first, RUSTC), Ok(true));
        let manifest = pre.join("MANIFEST");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replace("rt/bbbb", "rt/cccc")).unwrap();
        assert_eq!(dependency_dir(&root, "aaaa"), first);
        std::fs::write(&manifest, text.replace("librusqlite-1", "librusqlite-2")).unwrap();
        assert_ne!(dependency_dir(&root, "aaaa"), first);
        assert!(local.join("ok").exists() && first.join("ok").exists());
    }

    #[test]
    fn a_library_is_taken_only_under_its_own_key_and_only_when_its_checksum_holds() {
        let root = cache("keys");
        let pre = root.join("prebuilt");
        // The key the driver asks for is in the cache: the files are put where a build would put them.
        let deps = root.join("deps/aaaa");
        assert_eq!(adopt_from(&pre, "deps", "aaaa", &deps, RUSTC), Ok(true));
        assert_eq!(std::fs::read_to_string(deps.join("target/release/deps/librusqlite-1.rlib")).unwrap(), "sqlite");
        assert!(deps.join("target/release/deps/libother-2.rlib").exists() && deps.join("ok").exists());
        let rt = root.join("rt/bbbb");
        assert_eq!(adopt_from(&pre, "rt", "bbbb", &rt, RUSTC), Ok(true));
        assert!(rt.join("libkumi_rt.rlib").exists() && rt.join("ok").exists());

        // Another compiler has another key. The line says which compiler the cache is for.
        let other = RUSTC.replace("1.98.1 (48a229cea 2026-09-01)", "1.99.0 (0123456789 2026-10-13)");
        let why = adopt_from(&pre, "deps", "cccc", &root.join("deps/cccc"), &other).unwrap_err();
        assert_eq!(
            why,
            "the prebuilt cache is for `rustc 1.98.1 (48a229cea 2026-09-01)` and the compiler here is `rustc 1.99.0 (0123456789 2026-10-13)`: not used, SQLite is built here (once, under a minute)"
        );
        assert!(!root.join("deps/cccc").exists());
        // The same compiler and still another key: another kumi, or other flags.
        let why = adopt_from(&pre, "rt", "dddd", &root.join("rt/dddd"), RUSTC).unwrap_err();
        assert!(why.contains("made by another kumi (0.0.1)") && why.ends_with("not used, the runtime is built here"), "{why}");
        // A key of the other kind is not this kind's.
        assert!(adopt_from(&pre, "rt", "aaaa", &root.join("rt/aaaa"), RUSTC).is_err());

        // One changed byte in one file: nothing of that key is used.
        std::fs::write(pre.join("deps/aaaa/target/release/deps/libother-2.rlib"), "0ther").unwrap();
        let again = root.join("again/aaaa");
        let why = adopt_from(&pre, "deps", "aaaa", &again, RUSTC).unwrap_err();
        assert!(why.contains("damaged (deps/aaaa/target/release/deps/libother-2.rlib does not match its checksum)"), "{why}");
        assert!(!again.exists(), "a file was put in place before every file was checked");
        // A file the manifest names and the cache lacks.
        std::fs::remove_file(pre.join("rt/bbbb/libkumi_rt.rlib")).unwrap();
        assert!(adopt_from(&pre, "rt", "bbbb", &root.join("again/bbbb"), RUSTC).unwrap_err().contains("incomplete"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn no_prebuilt_cache_says_nothing_and_a_strange_one_is_refused() {
        let root = cache("none");
        assert_eq!(adopt_from(&root.join("nowhere"), "deps", "aaaa", &root.join("x"), RUSTC), Ok(false));
        let pre = root.join("prebuilt");
        let manifest = std::fs::read_to_string(pre.join("MANIFEST")).unwrap();
        // A path that leaves the folder it names.
        std::fs::write(pre.join("MANIFEST"), format!("{manifest}file 00 rt/bbbb/../../../escape\n")).unwrap();
        assert!(adopt_from(&pre, "rt", "bbbb", &root.join("x"), RUSTC).unwrap_err().contains("outside itself"));
        // A manifest of a kind this kumi does not know.
        std::fs::write(pre.join("MANIFEST"), manifest.replace("kumi-prebuilt 1", "kumi-prebuilt 2")).unwrap();
        assert!(adopt_from(&pre, "deps", "aaaa", &root.join("x"), RUSTC).unwrap_err().contains("not one this kumi can read"));
        assert!(!root.join("x").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
