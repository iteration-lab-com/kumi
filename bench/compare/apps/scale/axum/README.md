# The scale app in axum

`gen.py` writes the axum implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

axum 0.8 on tokio, rusqlite (bundled SQLite) through deadpool-sqlite, serde: the invoice app's stack and versions. `common` holds that app's `db.rs`, `auth.rs` and `error.rs`.

## Layout: a workspace with one crate per domain

```
Cargo.toml                the workspace: members, shared dependency versions, the release profile
Cargo.lock
crates/
  common/                 the database pools, the error type, the signed-in caller
  testkit/                the test helper: routes on a fresh database (a dev-dependency)
  g00/                    a domain
    src/lib.rs            its routes
    src/s000.rs           an endpoint: limits, request and response types, the handler, and its three tests
  g01/ ...
  server/                 the binary: GET /ping and every domain's routes; tests/ping.rs
```

**Why several crates.** Cargo compiles, caches and tests per crate. In one crate, an edit to one handler recompiles the whole app and relinks one test binary that holds every test. Split by domain, the edit recompiles one crate of 25 handlers and the binary that links them, and `cargo test -p <domain>` builds one small test binary. This is the standard advice for build times in a Rust project of this size (a flat `crates/` folder with a virtual manifest at the root, shared versions in `[workspace.dependencies]`), and it is what a team with 300 endpoints would have arrived at.

**What it costs.** More crates means more to link: the cold figures and the whole-suite run after an edit link one test binary per domain. A single crate with a module per domain would be faster cold and slower on every edit.

Each endpoint is a module with its own types, handler and SQL, about 60 lines, and its tests in `#[cfg(test)] mod tests` at the end of the file, the usual place for tests in Rust.

## What runs after an edit

- `./check.sh`: `cargo check` in the workspace. `./check-one.sh <domain> <endpoint>`: `cargo check -p <domain>`.
- `./test.sh`: `cargo test` in the workspace: every crate's tests, tests within a binary in parallel.
- `./test-one.sh <domain> <endpoint>`: `cargo test -p <domain> <endpoint>::`: builds the tests of the edited crate and runs the three of the edited module.

## Choices, and the alternatives

- **Cargo's default `dev` and `test` profiles**, the toolchain's default linker, incremental compilation on (the default). Documented ways to make edits faster, none of them on: a faster linker (`mold`, `wild`), `debug = "line-tables-only"` or no debug info in `[profile.dev]`, `opt-level = 1` for dependencies only, `cargo nextest` as the test runner.
- **Tests inside the crate**, not in `tests/`: one test binary per domain instead of two.
- **No compiled-crate cache between checkouts.** A fresh checkout compiles its dependencies into its own `target/`; `sccache` can share them and the harness switches it off for every implementation.
- **The release profile** is the invoice app's (fat LTO, one codegen unit). It is used only for the sample's server, never in the sweep.
- **`Cargo.lock`** names every crate of the workspace, so the generator writes it: the crates.io part is `Cargo.lock.in` (what `cargo generate-lockfile` wrote), and the workspace's own crates are added. The scripts run cargo with `--locked`, which fails if that file is not exactly what cargo would write.
- The sources are laid out by hand, not passed through `rustfmt`.
