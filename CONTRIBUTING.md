# Contributing

Kumi is developed inside a private monorepo and published here as a read-only mirror. That shapes how contributions land:

1. Open an issue or a pull request on this repository. Discussion and review happen here.
2. An accepted change is applied in the monorepo by a maintainer, with you credited as co-author.
3. The mirror publishes it here, and the pull request is closed with a link to the published commit.

Pushing to `main` directly is not possible; the mirror overwrites it.

## Working on the code

```
cargo test                      # unit tests and end-to-end CLI tests (the first run builds the runtime)
cargo run -p kumi -- test --dir examples/invoicing
python3 bench/gen_scale.py /tmp/scale && cargo run -p kumi -- test --dir /tmp/scale
```

Compiling the command itself (`cargo build`, `cargo test`, `cargo install --path crates/kumi`, `tools/release.sh`) needs libclang besides Rust and a C compiler: in this workspace SQLite's bindings are generated during the build (libclang comes with the Xcode command line tools on macOS and is `libclang-dev` on Debian and Ubuntu, `clang-devel` on Fedora). The command does not pass that on: where it runs, the first build compiles SQLite with the bindings the crate ships, and needs a C compiler only (`sqlite_source` in `crates/kumi/src/driver.rs`; `crates/kumi/tests/sqlite_cold.rs` holds it).

Before a change lands, run the gate:

```
tools/gate.sh                          # formatting, clippy, cargo test, every example and benchmark app, the benchmark harness's tests
tools/gate.sh --timings ryzen-3600     # the same, and the 300-script app's timings against the budget for that machine class
```

It prints one table and exits non-zero when any line failed; each step's output is in `target/gate/<step>.log`. What it holds the code to:

- **Formatting** as `rustfmt.toml` says, and **clippy** with its default lints: an error fails, and so does any warning, also one that names no line (a file loaded as two modules); there is no budget for them.
- **`cargo test`** for the workspace, then **`kumi test --fresh`** in every folder under `examples/` and every `bench/compare/apps/*/kumi`. A PostgreSQL app is listed as skipped where PostgreSQL is not installed, so run the gate once on a machine that has it.
- **The benchmark harness's own tests** (`python3 -m unittest discover -s bench/compare/tests`).
- **Timings, only when asked.** `--timings <class>` generates the 300-script app, times check, test and build with nothing cached, a run with nothing changed, and the three edit-one-script loops (the fastest of three runs each, with an optimized `kumi`), and fails a step that takes more than the class's `factor` times its budget. Budgets are per machine class in `tools/gate-budget.toml`, because a number from one processor says nothing about another, and the part is opt-in because a number from a busy machine says nothing at all: on a laptop under other load the same first build took 22 s and, minutes later, 51 s. Run it on an idle machine of a class the file has. A change that moves a number changes the budget in the same commit and says why in the changelog.

Hosted CI (`.github/workflows/ci.yml`) runs formatting and clippy on Linux, and the workspace test suite and the example apps on Linux and macOS. On Windows it only type-checks the command, and a failure there does not block a change: the test suite does not compile on Windows yet. `.github/workflows/release.yml` builds tagged releases with `--prebuilt` caches across Linux and macOS. Run `tools/gate.sh` locally before opening a pull request.

- The runtime (`crates/kumi-rt`) keeps its dependencies few: SQLite (`rusqlite`), `mio`, `signal-hook` (`ctrlc` on Windows), and `rustls` with `ring` and `webpki-roots`. A new one needs a strong reason.
- **Zero cost for undeclared features:** every optional runtime subsystem must dead-strip under `CAPS` when unused and allocate zero memory eagerly. See [docs/performance-invariants.md](docs/performance-invariants.md) for the size, memory, throughput, edit-loop, and agent-efficiency invariants and regression gates.
- Generated code stays free of procedural macros and generic machinery: compile time is a feature.
- A new check comes with a diagnostic that says what is wrong and how to fix it, a code, a test under `crates/kumi/tests/` (`cli.rs`, or the file of the area the check belongs to), and an entry for the code in `docs/codes.md` (what it means, the usual cause, a before and an after: what `kumi docs <code>` prints). The docs test fails for a code without one.
- A change to what scripts can do updates `AGENTS.md` in the same change, and `docs/agents-short.md` where the short guide covers it.
- **The docs are held to the code by a test**, `crates/kumi/tests/docs_lists.rs`. It builds lists from the sources and fails when a diagnostic code, a command, a flag, an `KUMI_` variable or a key of `spec.toml` has no line in the guides, when a guide names one the code does not have, when `llms.txt` misses a document, and when a link between the documents leads nowhere.
- A change someone writing or running an app would notice gets a line under "Unreleased" in `CHANGELOG.md` in the same change.
- Anything that reads bytes from outside (a parser, a wire protocol, a file format) gets a fuzz target that runs with the ordinary tests: `crates/*/tests/fuzz_*.rs`, built on `crates/kumi-rt/tests/fuzzkit`. A bug one finds is fixed where it lives and kept as a named test at the end of that file. For a long run: `KUMI_FUZZ_SEED=random KUMI_FUZZ_CASES=2000000 cargo test --release --test fuzz_http`. [fuzz/](fuzz/README.md) has coverage-guided companions.
- **A test leaves nothing in the temp folder.** Whatever a test puts there it names with `tmpkit::own(...)` (`crates/kumi/tests/tmpkit/mod.rs`; a test file declares it with `mod tmpkit;`, one under `crates/kumi-rt/tests` with `#[path = "../../kumi/tests/tmpkit/mod.rs"]`): the path is removed when the test binary ends, whether its tests passed or failed. A server a test starts is held in a value whose `Drop` stops it and removes its data folder, never in a `static`. `KUMI_KEEP_TMP=1 cargo test ...` keeps everything and prints each path, to look at what a failed test left. `crates/kumi/tests/tmp_cleanup.rs` proves the promise. A program from outside the suite (`swiftc`, `bun`, `xcodebuild`, a Kotlin compiler) is started with `tmpkit::tool("swiftc")` instead of `Command::new`: it gets a temp folder that the test binary owns, because such programs leave folders behind in the one they are given (`swiftc` a `TemporaryDirectory.*`, Bun a `BlobRegistryFiles-*`).
- **A test names no port.** Two runs of the suite on one machine must not fail each other, so nothing a test starts listens on a port written down in the test. A listener of the test's own binds port 0 (`TcpListener::bind("127.0.0.1:0")`). An app is started with `KUMI_ADDR=127.0.0.1:0` and its address is read from the line it prints (`listening on http://…`; `kumi serve` passes that line on). `kumi`'s own PostgreSQL server is left to pick its port (no `KUMI_PG_PORT`; the helpers' `Pg::port()` reads it back). Only what has to be told a port before it listens (a PostgreSQL cluster a test starts itself, a settings file that holds an address) gets one that was free a moment ago, from binding port 0 and letting go, and tries another when somebody else took it first. `crates/kumi/tests/ports.rs` reads the test sources and the scripts and fails for a written-down port; what is not a port a test listens on (an address the product prints, a place where nobody answers) is on its list with the reason. The comparison harness under `bench/` keeps its own range and its machine-wide lock.
- A change to a boundary in [docs/security.md](docs/security.md) updates that document and the test it names. Vulnerabilities are reported as [SECURITY.md](SECURITY.md) says, not in a public issue.

## Making a release

```
tools/release.sh --prebuilt     # dist/LATEST, dist/v<version>/kumi-<version>-<target>.tar.gz and its .sha256
```

It builds the command for the machine's own target (there is no cross-compiling: run it once per platform), names the archive by version and target, and writes a checksum beside it. `--prebuilt` also packs the compiled SQLite and runtime for exactly the `rustc` it ran with, tries them on an empty cache before it writes the archive, and prints what the first run costs with and without. Put the contents of `dist/` where `install.sh` is told to look (`KUMI_RELEASES`); `crates/kumi/tests/install.rs` does the whole round with a `file://` address. The checksum guards a download against damage. It does not say who made the release: there is no signing yet.

Build on the oldest system the release should run on: the command and the prebuilt libraries link against that system's C library.

## Breaking changes

Every app pays when the format of its files changes, so such a change comes with the way through it.

**What counts.** A change is breaking when an app that passed `kumi check` and its tests with the previous release, with no file of its own changed, no longer passes, or passes and behaves differently. In practice:

- a key or a value in `kumi.toml` or `spec.toml` is renamed, removed, retyped, or means something else; a default changes;
- something a `body.rs` or a `view.html` could use is renamed or removed, or does something else;
- a check gets stricter and refuses what it let through;
- a command, an option or an `KUMI_` setting is renamed or removed, or what a command prints for another program to read (`--json`, the MCP tools' results) changes shape;
- what the server stores (the `kumi_` tables, a database made by an earlier build) can no longer be read.

A new key with a default that keeps the old behaviour, a new command, a new diagnostic for something that never worked: not breaking.

**What it ships with**, in the same change:

1. **An entry under "Changed" in `CHANGELOG.md`** that says what an app must do. "Run `kumi upgrade`" when that is all; otherwise the steps for a person, in order.
2. **When the files of an app change form (`kumi.toml`, `spec.toml`): the next format number and an upgrade step.** Raise `FORMAT` in `crates/kumi/src/upgrade.rs` by one and add one `Step` to `STEPS`: the format it reads, the one it leaves, a line that says what changes, and a function over the app's files. From then on this kumi refuses an app in the old format and names `kumi upgrade` (E024), and an older kumi refuses an app in the new one and says to install a newer kumi (E023).
3. **A test of the step** in `crates/kumi/src/upgrade.rs`: files in the old format in, the expected files out, comments and order kept.

A step changes text where the parser found the key or value it names (`rename_key`, `set_value`, `map_values`, `remove`, `insert`, each with a path such as `["query", "*", "returns"]`), so everything it does not name stays as the author wrote it:

```rust
fn step_1(files: &mut Files) -> Result<(), String> {
    files.app.rename_key(&["login"], "sign_in")?;
    for spec in &mut files.specs {
        spec.map_values(&["actor"], |v| (v == "\"user\"").then(|| "\"signed_in\"".to_string()))?;
    }
    Ok(())
}
```

Rules for a step, which `kumi upgrade` enforces before it writes anything: it leaves a file that is still TOML; run again on its own result it changes nothing (an upgrade that was cut off starts over from files that are partly done); and when it cannot do its work for some app (a value only the author can choose), it returns an error that names the file and says what to write, and nothing is written at all. A step never sets the format number: the upgrade writes it, last.

A breaking change that no step can make for the author (a body that must be written differently) still gets the changelog entry, and when it can be recognised, a check with a diagnostic that says what to write instead.

Contributions are accepted under the project's license: MIT OR Apache-2.0, as set out in [LICENSE](LICENSE).
