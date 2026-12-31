# Versioning and Releases

Kumi uses one unified **Semantic Version (`MAJOR.MINOR.PATCH`)** across the `kumi` CLI, the `kumi-rt` runtime, and all three targets — Web/Server, Desktop, and Mobile.

## 1. Unified version (`MAJOR.MINOR.PATCH`)

There is one `kumi` version number for the whole toolchain rather than separate versions for web, desktop, and mobile:

- **Pre-1.0 (`0.x.y`)**: Kumi is pre-1.0 until battle-tested in production across real workloads.
  - **`MAJOR` (`0`)**: stays `0` until the `1.0.0` stability commitment (and afterwards increments only on breaking major releases).
  - **`MINOR` (`x`)**: increments on meaningful capability milestones, new targets/features, or pre-1.0 breaking changes to specs or `Cx` APIs (paired with `kumi upgrade` when app files change).
  - **`PATCH` (`y`)**: increments on bug fixes, runtime and agent-ergonomics improvements, CLI polish, and non-breaking refinements.
- **Native shells record their generator version**: `kumi desktop` and `kumi mobile` embed the `kumi` version into their generated configuration (`AppConfig.kumiVersion` in Swift/Kotlin, `config::CLI_VERSION` in Rust) so generated projects always record which Kumi release produced them.

## 2. File format (`format = N`) vs CLI pin (`kumi = "..."`)

`kumi.toml` separates the **app file format** from the **CLI version requirement**:

```toml
name = "shop"
format = 1
kumi = ">=0.1.0"
schema = "schema.sql"
```

- `format = 1` is an integer that increments **only** when the on-disk schema of `kumi.toml`, `spec.toml`, or `body.rs` changes in a way that requires a migration via `kumi upgrade`. Never edit `format` by hand.
- `kumi = ">=0.1.0"` is the per-project CLI version pin checked on every command (`E026` on mismatch). `kumi init` writes `>=` and the version that ran it, so an app made with 0.4.2 starts at `">=0.4.2"`. Supported pin forms:
  - `">=0.1.0"` — minimum version (the form `kumi init` writes; lets patch and minor upgrades flow cleanly)
  - `"^0.1.0"` — compatible range (while `0.x`, stays within `0.1.*`; at `1.x+`, stays within the same major)
  - `"0.1.x"` or `"0.1.*"` — patch wildcard within a minor line
  - `"0.1.0"` or `"=0.1.0"` — exact version pin
- Alternatively, place the pin string in a `.kumi-version` file at the app root (`kumi` in `kumi.toml` takes precedence if both exist).

## 3. Stable releases vs pre-releases

- **Stable releases** use tags `vMAJOR.MINOR.PATCH` (for example `v0.1.0`, `v0.2.0`). `kumi version --check` and `kumi self-update` (without `--to`) resolve only stable releases.
- **Pre-releases** use tags `vMAJOR.MINOR.PATCH-rc.N` (for example `v0.2.0-rc.1`). They are skipped by `latest` checks and can be opted into explicitly via `kumi self-update --to 0.2.0-rc.1`.

## 4. Checking and updating

- `kumi version` — prints `kumi 0.1.0 (format 1)`.
- `kumi version --check` — checks the installed CLI against the current project's pin (if inside an app) and checks GitHub Releases (or `KUMI_RELEASE_URL` / `--from <url>`; set `KUMI_RELEASE_URL=""` to skip the remote check) for a newer stable release. Exits `1` if the project pin does not match or a newer stable release exists.
- `kumi version --json` — prints structured JSON (`version`, `format`, `pin`, `latest`, `update_available`).
- `kumi self-update` — downloads and atomically swaps the `kumi` binary after SHA-256 verification and a `version` probe (or builds/copies from `--from <path|url>`, previews with `--dry-run` / `--check`, targets a specific version with `--to <version>`).
- `kumi upgrade` — migrates app files when `format` advances or when non-breaking deprecations are active within the current format (`--dry-run` previews without writing, `--check` exits `1` when changes are needed). Deprecation notices are reported as non-failing `warning[...]` diagnostics so existing apps continue to check, test, and build cleanly until upgraded.

See [guide.md](guide.md#8-versions-and-upgrades) for step-by-step upgrade examples and [CHANGELOG.md](../CHANGELOG.md) for release notes.
