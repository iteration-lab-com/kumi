//! Lists the runtime's source files so the CLI can carry them inside its own binary
//! (the build driver compiles the runtime once per machine from that copy), and works out
//! a fingerprint of everything this CLI is built from.
use std::path::{Path, PathBuf};

// The runtime's own SHA-256: a build script has no dependencies either.
#[allow(dead_code)]
#[path = "../kumi-rt/src/sha.rs"]
mod sha;

/// Every file under `dir`, in a fixed order.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())).flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let cli = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().expect("crates/kumi");
    let rt = cli.join("../kumi-rt").canonicalize().expect("crates/kumi-rt");
    let mut rt_files = Vec::new();
    walk(&rt.join("src"), &mut rt_files);
    let mut code = String::from("pub const RT_SRC: &[(&str, &str)] = &[\n");
    for f in rt_files.iter().filter(|f| f.extension().is_some_and(|x| x == "rs")) {
        let rel = f.strip_prefix(&rt).unwrap().to_string_lossy().replace('\\', "/");
        code.push_str(&format!("    ({rel:?}, include_str!({:?})),\n", f.to_string_lossy()));
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("rt_src.rs"), code).unwrap();

    // The first-party components (`kumi add <name>`): every file of `components/<name>/`,
    // carried in the binary like the runtime's sources, so adding one needs no network.
    let components = cli.join("../../components");
    let mut code = String::from(
        "/// The files of one component: path inside its folder, and bytes.\npub type ComponentFiles = &'static [(&'static str, &'static [u8])];\npub const COMPONENTS: &[(&str, ComponentFiles)] = &[\n",
    );
    let mut names: Vec<PathBuf> = std::fs::read_dir(&components).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    names.sort();
    for dir in names {
        let mut files = Vec::new();
        walk(&dir, &mut files);
        code.push_str(&format!("    ({:?}, &[\n", dir.file_name().unwrap().to_string_lossy()));
        for f in files {
            let rel = f.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
            code.push_str(&format!("        ({rel:?}, include_bytes!({:?})),\n", f.to_string_lossy()));
        }
        code.push_str("    ]),\n");
    }
    code.push_str("];\n");
    std::fs::write(out.join("components.rs"), code).unwrap();
    println!("cargo:rerun-if-changed={}", components.display());

    // The fingerprint: every source file of the CLI and of the runtime, both manifests, the
    // lock file and this script, each with its name and length. Everything the CLI remembers
    // (compiled shards, passed tests, checked queries, a checked migration history) is kept
    // under a key that holds it, so nothing remembered by one build of the CLI is believed by
    // another: whatever in the CLI decided a result, that result does not outlive a change to it.
    let mut files = Vec::new();
    walk(&cli.join("src"), &mut files);
    files.extend(rt_files);
    files.extend([cli.join("Cargo.toml"), cli.join("build.rs"), rt.join("Cargo.toml"), cli.join("../../Cargo.lock")]);
    let mut h = sha::Sha256::new();
    h.update(env!("CARGO_PKG_VERSION").as_bytes());
    for f in &files {
        let bytes = std::fs::read(f).unwrap_or_else(|e| panic!("read {}: {e}", f.display()));
        // Named so that the result is the same wherever the repository is checked out.
        let name = match (f.strip_prefix(&cli), f.strip_prefix(&rt)) {
            (Ok(p), _) => format!("kumi/{}", p.to_string_lossy().replace('\\', "/")),
            (_, Ok(p)) => format!("kumi-rt/{}", p.to_string_lossy().replace('\\', "/")),
            _ => f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        h.update(&(name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        h.update(&(bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
    }
    let fingerprint = sha::hex(&h.finish());
    std::fs::write(
        out.join("fingerprint.rs"),
        format!("/// A checksum of everything this CLI was built from (see build.rs).\npub const BUILD: &str = {fingerprint:?};\n"),
    )
    .unwrap();

    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
    }
    println!("cargo:rerun-if-changed={}", rt.join("src").display());
    println!("cargo:rerun-if-changed={}", cli.join("src").display());
    println!("cargo:rerun-if-changed=build.rs");
}
