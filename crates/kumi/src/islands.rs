//! Layer 2: opt-in isolated per-page typed client islands (`island.ts` / `island.tsx`).
//!
//! When a page folder `scripts/<shard>/<page>/` contains `island.ts` or `island.tsx`:
//! 1. Generates a typed TypeScript props declaration file
//!    `.kumi/islands/<shard>_<page>.props.d.ts` from the page's `[output]`, `[query.*]`,
//!    and `[types.*]` definitions.
//! 2. Bundles the island into a content-hashed browser ES module
//!    `.kumi/islands/<shard>_<page>.<hash>.js` using `bun build --target=browser --minify`
//!    (falling back to `esbuild` if `bun` is not installed; emits `E097` if neither is on PATH
//!    or bundling fails). Repeated builds reuse the cached bundle by source hash.
//! 3. Registers `/_kumi/islands/<shard>_<page>.<hash>.js` in `app.statics` and sets
//!    `Spec::island_href` so `codegen.rs` and `interp/harness.rs` auto-inject the safely
//!    escaped JSON props and `<script type="module" src="...">` before `</body>`.
//!
//! Pages without `island.ts`/`island.tsx` pay zero bytes.
use crate::diag::Diags;
use crate::spec::{App, Col, Field, Kind, OutTy, Spec, Ty, camel};
use kumi_rt::{checksum, sha};
use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy)]
enum Bundler {
    Bun,
    Esbuild,
}

impl Bundler {
    fn name(self) -> &'static str {
        match self {
            Bundler::Bun => "bun",
            Bundler::Esbuild => "esbuild",
        }
    }
}

/// Generate `.d.ts` props and bundle every page island in the app.
pub fn prepare(app: &mut App, d: &mut Diags) {
    let any = app.specs.iter().any(|s| s.island.is_some());
    if !any {
        return;
    }
    let out_dir = app.root.join(".kumi").join("islands");
    let _ = std::fs::create_dir_all(&out_dir);
    let bundler = detect_bundler();

    for s in &mut app.specs {
        let Some(entry) = s.island.clone() else { continue };
        let entry_name = entry.file_name().and_then(|n| n.to_str()).unwrap_or("island.ts");
        let diag_file = format!("scripts/{}/{}/{entry_name}", s.shard, s.name);

        if s.kind != Kind::Page {
            d.fix(
                "E097",
                &diag_file,
                "only a page (`kind = \"page\"`) may have an island.ts/island.tsx file",
                "remove the island file, or make this script a page (`kind = \"page\"`)",
            );
            continue;
        }
        if s.file_out.is_some() {
            d.fix(
                "E097",
                &diag_file,
                "a page that answers a file cannot have a client island",
                "remove the island file, or render HTML with view.html instead of `[output] file`",
            );
            continue;
        }
        if s.redirect.is_some() {
            d.fix(
                "E097",
                &diag_file,
                "a page with `redirect` cannot have a client island",
                "remove the island file, or remove `redirect` and render HTML with view.html",
            );
            continue;
        }

        // Discover sibling standalone worklet/worker modules (`*.worklet.ts`, `*.worker.ts`, etc.).
        let worklet_sources = discover_island_assets(&s.dir);
        let asset_keys: Vec<String> = worklet_sources.iter().map(|(k, _)| k.clone()).collect();

        // 1. Write typed props .d.ts from Output fields (always generated, even before bundling).
        let dts = generate_props_dts(s, &asset_keys);
        let dts_path = out_dir.join(format!("{}_{}.props.d.ts", s.shard, s.name));
        if std::fs::read_to_string(&dts_path).ok().as_deref() != Some(dts.as_str()) {
            let _ = std::fs::write(&dts_path, dts.as_bytes());
        }

        // 2. Locate bundler.
        let Some(bundler) = bundler else {
            d.fix(
                "E097",
                &diag_file,
                "cannot bundle client island: neither `bun` nor `esbuild` was found on PATH",
                "install bun (https://bun.sh) or esbuild so kumi can bundle island.ts/island.tsx, or remove the island file",
            );
            continue;
        };

        // 3. Cache lookup by hash of bundler + island source + sibling files + shared/lib/package files.
        let src_hash = match hash_island_inputs(bundler, &app.root, &entry, &s.dir) {
            Ok(h) => h,
            Err(e) => {
                d.fix("E097", &diag_file, format!("cannot read island source: {e}"), "check that the island file is readable UTF-8");
                continue;
            }
        };
        let meta_path = out_dir.join(format!("{}_{}.{src_hash}.meta", s.shard, s.name));
        let cached = std::fs::read_to_string(&meta_path).ok().and_then(|text| {
            let mut files = Vec::new();
            let mut assets = Vec::new();
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                if let Some(rest) = line.strip_prefix("asset:") {
                    let (k, fname) = rest.split_once('=')?;
                    assets.push((k.to_string(), fname.to_string()));
                } else {
                    files.push(line.to_string());
                }
            }
            let ok = !files.is_empty() && files.iter().all(|f| out_dir.join(f).is_file()) && assets.iter().all(|(_, f)| out_dir.join(f).is_file());
            ok.then_some((files, assets))
        });

        let (emitted_files, emitted_assets) = if let Some(hit) = cached {
            hit
        } else {
            let tmp_dir = out_dir.join(format!("{}_{}.tmp-{}", s.shard, s.name, std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp_dir);
            let _ = std::fs::create_dir_all(&tmp_dir);
            let mut asset_entries: Vec<(String, String)> = Vec::new();
            let mut asset_failed = false;
            for (key, asset_path) in &worklet_sources {
                let safe_key: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                let asset_out = tmp_dir.join(format!("asset_{safe_key}.js"));
                match run_standalone_bundler(bundler, &app.root, asset_path, &asset_out) {
                    Ok(bytes) => {
                        let h = sha::hex(&checksum::sha256(&bytes))[..12].to_string();
                        let fname = format!("{}_{}_{safe_key}.{h}.js", s.shard, s.name);
                        let dest = out_dir.join(&fname);
                        if !dest.is_file() {
                            let _ = std::fs::write(&dest, &bytes);
                        }
                        asset_entries.push((key.clone(), fname));
                    }
                    Err(why) => {
                        let asset_name = asset_path.file_name().and_then(|n| n.to_str()).unwrap_or(key);
                        d.fix(
                            "E097",
                            &format!("scripts/{}/{}/{asset_name}", s.shard, s.name),
                            format!("island module build failed ({}): {why}", bundler.name()),
                            "fix the TypeScript/JavaScript error in the worklet/worker module and run `kumi check` again",
                        );
                        asset_failed = true;
                    }
                }
            }
            if asset_failed {
                let _ = std::fs::remove_dir_all(&tmp_dir);
                continue;
            }
            // Clear standalone outputs before running the main island bundler in tmp_dir.
            let _ = std::fs::remove_dir_all(&tmp_dir);
            let _ = std::fs::create_dir_all(&tmp_dir);
            match run_bundler(bundler, &app.root, &entry, &tmp_dir) {
                Ok((entry_bytes, chunks)) => {
                    let _ = std::fs::remove_dir_all(&tmp_dir);
                    let h = sha::hex(&checksum::sha256(&entry_bytes))[..12].to_string();
                    let entry_file = format!("{}_{}.{h}.js", s.shard, s.name);
                    let final_entry = out_dir.join(&entry_file);
                    if !final_entry.is_file() {
                        let _ = std::fs::write(&final_entry, &entry_bytes);
                    }
                    let mut files = vec![entry_file];
                    for (chunk_name, chunk_bytes) in chunks {
                        let dest = out_dir.join(&chunk_name);
                        if !dest.is_file() {
                            let _ = std::fs::write(&dest, &chunk_bytes);
                        }
                        files.push(chunk_name);
                    }
                    let mut meta_lines = files.clone();
                    for (k, fname) in &asset_entries {
                        meta_lines.push(format!("asset:{k}={fname}"));
                    }
                    let _ = std::fs::write(&meta_path, meta_lines.join("\n").as_bytes());
                    (files, asset_entries)
                }
                Err(why) => {
                    let _ = std::fs::remove_dir_all(&tmp_dir);
                    d.fix(
                        "E097",
                        &diag_file,
                        format!("island build failed ({}): {why}", bundler.name()),
                        "fix the TypeScript/JSX error in island.ts/island.tsx and run `kumi check` again",
                    );
                    continue;
                }
            }
        };

        let entry_url = format!("/_kumi/islands/{}", emitted_files[0]);
        for file_name in &emitted_files {
            let url = format!("/_kumi/islands/{file_name}");
            let path = out_dir.join(file_name);
            if !app.statics.iter().any(|(u, _, _)| u == &url) {
                app.statics.push((url, path, "text/javascript"));
            }
        }
        s.island_assets.clear();
        for (key, file_name) in &emitted_assets {
            let url = format!("/_kumi/islands/{file_name}");
            let path = out_dir.join(file_name);
            if !app.statics.iter().any(|(u, _, _)| u == &url) {
                app.statics.push((url.clone(), path, "text/javascript"));
            }
            s.island_assets.push((key.clone(), url));
        }
        s.island_href = Some(entry_url);
    }
}

/// Detect `bun` (preferred) or `esbuild` on PATH.
fn detect_bundler() -> Option<Bundler> {
    if find_on_path("bun").is_some() {
        return Some(Bundler::Bun);
    }
    if find_on_path("esbuild").is_some() {
        return Some(Bundler::Esbuild);
    }
    None
}

fn find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{bin}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn hash_island_inputs(bundler: Bundler, root: &Path, entry: &Path, page_dir: &Path) -> Result<String, std::io::Error> {
    let mut h = checksum::Sha256::default();
    h.update(b"mount-v3:");
    h.update(bundler.name().as_bytes());
    h.update(&[0]);
    let entry_bytes = std::fs::read(entry)?;
    h.update(&(entry_bytes.len() as u64).to_le_bytes());
    h.update(&entry_bytes);

    let mut siblings: Vec<PathBuf> = std::fs::read_dir(page_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p != entry
                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "ts" | "tsx" | "js" | "jsx" | "mjs" | "css" | "json"))
        })
        .collect();
    siblings.sort();
    for p in siblings {
        if let Ok(bytes) = std::fs::read(&p) {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            h.update(name.as_bytes());
            h.update(&[0]);
            h.update(&(bytes.len() as u64).to_le_bytes());
            h.update(&bytes);
        }
    }

    // Include root package manifest / lockfile when present so dependency updates bust the cache.
    for root_file in ["package.json", "bun.lock"] {
        let p = root.join(root_file);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file())
            && let Ok(bytes) = std::fs::read(&p)
        {
            h.update(b"root:");
            h.update(root_file.as_bytes());
            h.update(&[0]);
            h.update(&(bytes.len() as u64).to_le_bytes());
            h.update(&bytes);
        }
    }

    // Recursively include shared TS/JS helpers under `<app.root>/shared/` and `<app.root>/lib/`.
    let mut shared_files: Vec<(String, PathBuf)> = Vec::new();
    for dir_name in ["shared", "lib"] {
        let dir = root.join(dir_name);
        if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            collect_island_deps(root, &dir, &mut shared_files);
        }
    }
    shared_files.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, p) in shared_files {
        if let Ok(bytes) = std::fs::read(&p) {
            h.update(b"shared:");
            h.update(rel.as_bytes());
            h.update(&[0]);
            h.update(&(bytes.len() as u64).to_le_bytes());
            h.update(&bytes);
        }
    }

    h.update(b"split-v2");
    Ok(sha::hex(&h.finish())[..16].to_string())
}

fn collect_island_deps(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_island_deps(root, &p, out);
        } else if meta.is_file()
            && p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "css" | "json"))
            && let Ok(rel) = p.strip_prefix(root)
        {
            out.push((rel.to_string_lossy().replace('\\', "/"), p));
        }
    }
}

type BundledIsland = (Vec<u8>, Vec<(String, Vec<u8>)>);

/// True when an island source exports a `mount` function so Kumi should auto-invoke it with
/// `(root, props)` after parsing `#kumi-island-props`. Islands without a `mount` export run
/// top-level code as-is with no double-mounting.
fn has_mount_export(src: &str) -> bool {
    src.contains("export function mount")
        || src.contains("export async function mount")
        || src.contains("export const mount")
        || src.contains("export let mount")
        || src.contains("export var mount")
        || (src.contains("export {") && src.contains("mount"))
}

fn run_bundler(bundler: Bundler, root: &Path, entry: &Path, outdir: &Path) -> Result<BundledIsland, String> {
    let src = std::fs::read_to_string(entry).map_err(|e| format!("cannot read island source: {e}"))?;
    let abs_entry = entry.canonicalize().unwrap_or_else(|_| entry.to_path_buf());
    let build_target = if has_mount_export(&src) {
        let mut quoted = String::new();
        kumi_rt::json::str_into(&mut quoted, &abs_entry.to_string_lossy());
        let wrapper = outdir.join("__kumi_mount_entry.ts");
        let code = format!(
            "import * as __m from {quoted};\n\
             if (typeof __m.mount === \"function\") {{\n\
               const __el = document.getElementById(\"kumi-island-props\");\n\
               let __props = {{}};\n\
               if (__el && __el.textContent) {{ try {{ __props = JSON.parse(__el.textContent); }} catch {{}} }}\n\
               const __ael = document.getElementById(\"kumi-island-assets\");\n\
               let __assets = {{}};\n\
               if (__ael && __ael.textContent) {{ try {{ __assets = JSON.parse(__ael.textContent); }} catch {{}} }}\n\
               const __root = document.querySelector(\"[data-island]\") || document.querySelector(\"main\") || document.body;\n\
               __m.mount(__root, __props, __assets);\n\
             }}\n"
        );
        std::fs::write(&wrapper, code.as_bytes()).map_err(|e| format!("cannot write island mount wrapper: {e}"))?;
        wrapper
    } else {
        entry.to_path_buf()
    };
    let mut cmd = match bundler {
        Bundler::Bun => {
            let mut c = Command::new("bun");
            c.arg("build").arg(&build_target).args(["--target=browser", "--format=esm", "--splitting", "--minify", "--outdir"]).arg(outdir);
            c
        }
        Bundler::Esbuild => {
            let mut c = Command::new("esbuild");
            c.arg(&build_target).args(["--bundle", "--format=esm", "--splitting", "--target=es2020", "--minify"]).arg(format!("--outdir={}", outdir.display()));
            c
        }
    };
    let out = cmd.current_dir(root).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if detail.is_empty() { format!("exited with {}", out.status) } else { detail });
    }
    let entry_stem = build_target.file_stem().and_then(|s| s.to_str()).unwrap_or("island");
    let expected_entry = format!("{entry_stem}.js");
    let mut entry_bytes: Option<Vec<u8>> = None;
    let mut chunks: Vec<(String, Vec<u8>)> = Vec::new();
    let mut emitted: Vec<PathBuf> = std::fs::read_dir(outdir)
        .map_err(|e| format!("cannot read bundler output dir: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("js"))
        .collect();
    emitted.sort();
    for p in emitted {
        let Some(fname) = p.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        let bytes = std::fs::read(&p).map_err(|e| format!("cannot read bundled output `{fname}`: {e}"))?;
        if fname == expected_entry {
            entry_bytes = Some(bytes);
        } else {
            chunks.push((fname, bytes));
        }
    }
    let entry_bytes = entry_bytes.ok_or_else(|| format!("bundler produced no `{expected_entry}` output"))?;
    Ok((entry_bytes, chunks))
}

/// Discover sibling `*.worklet.ts`/`*.worklet.js` and `*.worker.ts`/`*.worker.js` files
/// beside `island.ts`. Each is bundled as a standalone browser ESM module whose URL is exposed
/// to the island via `#kumi-island-assets` and the 3rd argument of `mount(root, props, assets)`.
fn discover_island_assets(page_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(page_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            let name = p.file_name()?.to_str()?;
            for suffix in [".worklet.ts", ".worklet.js", ".worker.ts", ".worker.js"] {
                if name.ends_with(suffix) && name.len() > suffix.len() {
                    let key = name.strip_suffix(".ts").or_else(|| name.strip_suffix(".js"))?.to_string();
                    return Some((key, p));
                }
            }
            None
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn run_standalone_bundler(bundler: Bundler, root: &Path, entry: &Path, outfile: &Path) -> Result<Vec<u8>, String> {
    let mut cmd = match bundler {
        Bundler::Bun => {
            let mut c = Command::new("bun");
            c.arg("build").arg(entry).args(["--target=browser", "--format=esm", "--minify", "--outfile"]).arg(outfile);
            c
        }
        Bundler::Esbuild => {
            let mut c = Command::new("esbuild");
            c.arg(entry).args(["--bundle", "--format=esm", "--target=es2020", "--minify"]).arg(format!("--outfile={}", outfile.display()));
            c
        }
    };
    let out = cmd.current_dir(root).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if detail.is_empty() { format!("exited with {}", out.status) } else { detail });
    }
    std::fs::read(outfile).map_err(|e| format!("cannot read bundled module: {e}"))
}

/// Format an island's bundled worklet/worker URL map as an escaped JSON object for `<script>`.
pub fn assets_json(assets: &[(String, String)]) -> String {
    let mut json = String::from("{");
    for (i, (k, url)) in assets.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        kumi_rt::json::str_into(&mut json, k);
        json.push(':');
        kumi_rt::json::str_into(&mut json, url);
    }
    json.push('}');
    escape_json_for_script(&json)
}

/// Generate a typed TypeScript declaration file for a page's `[output]` fields.
pub fn generate_props_dts(s: &Spec, asset_keys: &[String]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Generated by kumi from {}. Do not edit.", s.file);
    let _ = writeln!(out);

    // Emit declared `[types.<Name>]` interfaces used by Output.
    for td in &s.types {
        let _ = writeln!(out, "export interface {} {{", td.name);
        for f in &td.fields {
            let _ = writeln!(out, "  {}: {};", f.name, ts_field(f));
        }
        let _ = writeln!(out, "}}\n");
    }

    // Emit row interfaces for every query referenced in Output.
    let mut emitted_rows = BTreeSet::new();
    for f in &s.output {
        let qname = match &f.ty {
            OutTy::Row(q) | OutTy::OptRow(q) | OutTy::Rows(q) => Some(q.as_str()),
            _ => None,
        };
        if let Some(qn) = qname
            && emitted_rows.insert(qn.to_string())
        {
            let iface = format!("{}Row", camel(qn));
            let cols: &[Col] = s.queries.iter().find(|q| q.name == qn).map(|q| q.cols.as_slice()).unwrap_or(&[]);
            let _ = writeln!(out, "export interface {iface} {{");
            for c in cols {
                let _ = writeln!(out, "  {}: {};", c.name, ts_scalar(c.ty, c.nullable));
            }
            let _ = writeln!(out, "}}\n");
        }
    }

    // Emit top-level Props interface matching Output's JSON representation.
    let _ = writeln!(out, "export interface Props {{");
    for f in &s.output {
        let ty = match &f.ty {
            OutTy::Scalar(t, opt) => ts_scalar(*t, *opt),
            OutTy::List(t) => format!("{}[]", ts_scalar(*t, false)),
            OutTy::Row(q) => format!("{}Row", camel(q)),
            OutTy::OptRow(q) => format!("{}Row | null", camel(q)),
            OutTy::Rows(q) => format!("{}Row[]", camel(q)),
            OutTy::Obj(name, false) => name.clone(),
            OutTy::Obj(name, true) => format!("{name} | null"),
            OutTy::Objs(name) => format!("{name}[]"),
        };
        let _ = writeln!(out, "  {}: {};", f.name, ty);
    }
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "export type IslandProps = Props;");
    if !asset_keys.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "export interface IslandAssets {{");
        for key in asset_keys {
            let _ = writeln!(out, "  \"{key}\": string;");
        }
        let _ = writeln!(out, "}}");
    }
    out
}

fn ts_scalar(ty: Ty, optional: bool) -> String {
    let base = match ty {
        Ty::Int | Ty::Float => "number",
        Ty::Text | Ty::Date | Ty::DateTime | Ty::Uuid | Ty::File => "string",
        Ty::Bool => "boolean",
        Ty::Json => "unknown",
        Ty::Nested => "Record<string, unknown>",
    };
    if optional { format!("{base} | null") } else { base.to_string() }
}

fn ts_field(f: &Field) -> String {
    if let Some(name) = &f.obj {
        return if f.list {
            format!("{name}[]")
        } else if f.optional {
            format!("{name} | null")
        } else {
            name.clone()
        };
    }
    if f.list { format!("{}[]", ts_scalar(f.ty, false)) } else { ts_scalar(f.ty, f.optional) }
}

/// Safely embed a JSON string inside a `<script type="application/json">` tag so `</script>`
/// breakout XSS is impossible while keeping the payload 100% valid RFC 8259 JSON. `<!` is
/// escaped too, not only `</`: after `<!--<script` a browser no longer ends the element at
/// its closing tag, and the rest of the page would become part of the text.
/// Generated code does the same (`codegen.rs`, `kumi-island-props`).
pub fn escape_json_for_script(json: &str) -> String {
    json.replace("</", "<\\/").replace("<!", "\\u003c!")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_closing_script_tags_safely() {
        let raw = r#"{"html":"</script><script>alert(1)</SCRIPT>"}"#;
        let escaped = escape_json_for_script(raw);
        assert_eq!(escaped, r#"{"html":"<\/script><script>alert(1)<\/SCRIPT>"}"#);
        let opens_a_comment = r#"{"html":"<!--<script>"}"#;
        let escaped = escape_json_for_script(opens_a_comment);
        assert!(!escaped.contains("<!"), "{escaped}");
        assert_eq!(kumi_rt::json::parse(&escaped), kumi_rt::json::parse(opens_a_comment));
    }
}
