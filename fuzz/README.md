# Coverage-guided fuzz targets

The fuzz targets that matter run with the ordinary tests: `crates/kumi-rt/tests/fuzz_*.rs`
and `crates/kumi/tests/fuzz_*.rs` generate hostile inputs from a fixed seed on every
`cargo test`, with no extra tool. [docs/security.md](../docs/security.md#how-it-is-tested) lists them.

This folder is the slower companion: three of those targets driven by libFuzzer, which
chooses the bytes by what they reach in the code. It needs a nightly compiler and
[`cargo fuzz`](https://github.com/rust-fuzz/cargo-fuzz), so it is a package of its own outside
the workspace and adds no dependency to the runtime or the CLI.

| Target | What it runs |
|---|---|
| `http` | `any_request_bytes`, `any_chunked_bytes` and `any_path` from `crates/kumi-rt/tests/fuzz_http.rs` |
| `json` | `any_json_bytes` from `crates/kumi-rt/tests/fuzz_json.rs` |
| `body` | `any_body_bytes` and the three generators of `crates/kumi/tests/fuzz_body.rs` |

The properties are the test files' own functions, not copies: a property added there is
fuzzed here.

```
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz

cd fuzz
cargo +nightly fuzz run http corpus/http seeds/http -- -fork=4 -max_total_time=600 -max_len=4096
cargo +nightly fuzz run json corpus/json seeds/json -- -fork=4 -max_total_time=600 -max_len=4096
cargo +nightly fuzz run body corpus/body seeds/body -- -fork=4 -max_total_time=600 -max_len=4096
```

`seeds/` holds a few well-formed inputs to start from. `corpus/` and `artifacts/` are made by
the run and not kept in git. An input that breaks a property is written to
`artifacts/<target>/`; run it again with `cargo +nightly fuzz run <target> <file>`, fix the
bug where it lives, and add the input as a named test to the target's test file.
