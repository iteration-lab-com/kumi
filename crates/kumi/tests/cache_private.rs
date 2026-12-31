//! kumi's cache folder is one user's alone: what is compiled from it becomes part of the
//! app. kumi makes it with mode 0700 and refuses one that belongs to someone else or that
//! its group or everyone can write to, with what to run.
//!
//!   cargo test -p kumi --test cache_private
#![cfg(unix)]
use crate::tmpkit;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// A command that looks into the cache and builds nothing: where kumi's own PostgreSQL server would be.
fn kumi(cache: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi"))
        .args(["pg", "status"])
        .env("KUMI_CACHE", cache)
        .env_remove("KUMI_PG")
        .env_remove("KUMI_PG_DIR")
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn mode(dir: &Path) -> u32 {
    std::fs::metadata(dir).unwrap().permissions().mode() & 0o7777
}

#[test]
fn the_cache_folder_is_made_private_and_one_that_is_not_is_refused() {
    let root = tmpkit::own(std::env::temp_dir().join(format!("kumi-cache-private-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // A new one, with a new folder on the way to it: this user's alone.
    let new = root.join("deeper").join("cache");
    let (ok, out) = kumi(&new);
    assert!(ok, "{out}");
    assert_eq!((mode(&new), mode(&root.join("deeper"))), (0o700, 0o700));

    // One that everyone, or its group, can write to: refused, with the two ways out.
    for (open, who) in [(0o777, "every user of this machine"), (0o775, "its group"), (0o770, "its group"), (0o707, "every user of this machine")] {
        let dir = root.join(format!("open-{open:o}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(open)).unwrap();
        let (ok, out) = kumi(&dir);
        assert!(!ok, "a cache with mode {open:o} was used:\n{out}");
        assert!(out.contains(&format!("the cache folder {} can be written by {who} (mode {open:o})", dir.display())), "{out}");
        assert!(out.contains(&format!("fix: chmod 700 {}", dir.display())) && out.contains("or set KUMI_CACHE to a folder of your own"), "{out}");
        // Nothing was put into it.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "{out}");
        // Made private, it is used.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (ok, out) = kumi(&dir);
        assert!(ok, "{out}");
    }
    // Readable by others is not writable by others: that one is used as it is.
    let read = root.join("readable");
    std::fs::create_dir_all(&read).unwrap();
    std::fs::set_permissions(&read, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (ok, out) = kumi(&read);
    assert!(ok && mode(&read) == 0o755, "{out}");

    // One that belongs to somebody else (the system's own folders do): refused.
    let (ok, out) = kumi(Path::new("/usr"));
    assert!(!ok && out.contains("the cache folder /usr does not belong to you") && out.contains("or set KUMI_CACHE to a folder of your own"), "{out}");
    // And a file where the folder should be.
    let file = root.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let (ok, out) = kumi(&file);
    assert!(!ok && out.contains("is not a folder"), "{out}");
    let _ = std::fs::remove_dir_all(&root);
}
