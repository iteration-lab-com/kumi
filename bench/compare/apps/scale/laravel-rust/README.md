# The scale app in Laravel for Rust

`gen.py` writes the [Laravel for Rust](https://laravel.com/rust) implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

Laravel for Rust 0.2.0 (the crate `laravel-rust`) on Rust 1.99.1, SQLite through its database layer: the invoice app's stack, versions, settings and scripts. What the framework is and why the toolchain, the release profile and the single writer are what they are is in [that app's README](../../invoices/laravel-rust/README.md).

## Layout: one application crate, a module per domain

```
Cargo.toml, Cargo.lock, build.rs
src/main.rs, src/lib.rs, src/app.rs    the application, as in the framework's skeleton
src/config/                            the connections, which one writes
src/http/guards.rs, errors.rs          the signed-in caller; the error codes, `zero_amount` among them
src/http/handlers/g00/s000.rs          an endpoint: its rules, its types, its handler and its four statements
src/http/handlers/g00/mod.rs           a domain: its endpoints
src/routes/g00.rs                      a domain's routes
src/routes/mod.rs                      GET /ping and every domain's routes, behind the guard
src/testing.rs                         the application the tests get
database/migrations/                   the tables, for the tests
tests/g00.rs                           a domain's tests: a module per endpoint, three tests each
tests/ping.rs                          the two tests of the whole app
```

**Why one crate.** A Laravel for Rust application is one crate whose library is named `app`: the skeleton is one, the directory-structure guide gives every kind of code a module in `src/`, and for a larger feature it says to "group a larger feature into a module of its own". Routes, handlers, jobs and commands are found in the application's modules. So a team with 300 endpoints has 300 handler files in one crate, grouped in folders, which is what the generator writes.

**What it costs.** Cargo compiles a crate as a whole: an edit to one handler recompiles the application (incrementally, the default of the `dev` profile) at every size, and `./check-one.sh` cannot check less than `./check.sh`. The axum implementation next to this one is a workspace with a crate per domain, which is what keeps its edits narrow.

**Where the tests are.** In `tests/`, as the testing guide says ("Place integration tests in the `tests/` directory"), one file per domain, the way the skeleton has one file per area (`tests/api.rs`, `tests/welcome.rs`). Cargo makes each file a test binary of its own that links the application and the framework, so the whole suite links one binary per domain (41 for 1,000 endpoints, the two whole-app tests included), each some 90 MB with the skeleton's `dev` profile. A domain's file is what makes a narrow run possible: `cargo test --test g02 s050::`.

Each endpoint is a file of about 70 lines with its own input struct and rules, its own response type, its handler and its four statements written out (`db::query!` has the table's name in its text; nothing is looked up in a table at run time). The three tests of an endpoint are written out too.

## What runs after an edit

- `./check.sh`: `cargo check`. `./check-one.sh <domain> <endpoint>`: the same command.
- `./test.sh`: `cargo test`: every test file, tests within a file in parallel.
- `./test-one.sh <domain> <endpoint>`: `cargo test --test <domain> <endpoint>::`: rebuilds the application and the edited domain's test file and runs the three tests of the edited endpoint.
- `./setup.sh`: `cargo fetch`.

## Choices, and the alternatives

- **The `dev` profile of the framework's skeleton**: `debug = "line-tables-only"` for the application and no debug information for dependencies, which its `Cargo.toml` sets "to make builds faster and binaries smaller". The toolchain's default linker, incremental compilation on. A faster linker and `cargo nextest` (which the testing guide says works) are alternatives that are not on.
- **Not the skeleton's shared build folder.** Its `.cargo/config.toml` puts cargo's output for every Laravel application of a user into one folder, which lets a second checkout reuse what the first compiled. The suite's rule is that a fresh checkout starts with nothing built, so every size builds into its own `target/`, as for the other Rust implementation.
- **A crate per domain** would be possible with the framework's packages guide: a crate with a service provider that registers its routes and migrations, added to the application in `src/app.rs`. That guide is written for reusable packages, not as the way to lay out an application, so the generator does not use it. It is what a team hurt by the rebuilds would try first.
- **Validation as rules on an input struct** (`required`, `min_value`, `max_value`, `present`, `max_length`), each endpoint its own struct with its own limits. The upper limit of `amount` in that attribute is the constant the benchmark edits. The note is `Option<String>` with `present`: the framework's middleware hands an empty string over as nothing, and the SPEC lets the note be empty but not be missing.
- **A zero amount** is an error type of the app with a status (`#[derive(Status)]`, `#[status(422)]`), which the error responder gives the code `zero_amount`.
- **Tests on an in-memory SQLite database each**, built from the migration, the row inserted by the test itself.

`Cargo.lock` is the same file at every size: the application is one package.
