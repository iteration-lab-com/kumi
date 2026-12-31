# The scale app in Kumi

`gen.py` writes the Kumi implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

## Layout

```
kumi.toml  schema.sql  seed.sql
scripts/
  health/ping/            GET /ping
  g00/                    a domain is a shard: a folder of scripts
    s000/spec.toml        the contract: route, input with its limits, output, errors, the four queries, the three examples
    s000/body.rs          the logic
    s001/ ...
  g01/ ...
```

This is the only layout Kumi has: one script per endpoint in a folder of its own, grouped in shards. The scripts are the ones `bench/gen_scale.py` writes, with the limits of the SPEC. 16 lines of `body.rs` and about 60 of `spec.toml` per endpoint, of which 18 are the examples.

## What runs after an edit

`kumi check` and `kumi test` decide by themselves. A shard is one compiler call, and every result (a shard's check, its compiled tests, its test run) is stored under a hash of everything it depends on. After an edit to one script, the shard that holds it is rechecked, recompiled and retested, and the others are answered from the cache. `./check-one.sh` and `./test-one.sh` are therefore the same commands as `./check.sh` and `./test.sh`.

`./quick.sh` is `kumi test --quick --json`: a quick answer after an edit that is not the verdict (the interpreter runs the examples and the property tests of what changed while the compiler type-checks; no test is built). The sweep times it at every size beside `./test-one.sh`, and the report never compares it.

`kumi test <shard>/<script>` runs one script's tests; it is not used here, because the measured claim is that the unfiltered command is already narrow.

## Choices

- **Tests.** The three examples of the SPEC per script, and the property test Kumi generates for every script: four tests per endpoint where the other implementations have three. The property test cannot be switched off.
- **The cache.** `env.sh` puts Kumi's cache into this folder (`.cache`), as in the other apps of the suite, so that deleting the build output empties it. For the generated sizes the harness gives each app a cache of its own that holds only the compiled runtime and SQLite, which Kumi builds once per machine: the same position as installed packages for the others. Nothing of the app is in it before the first check.
- **Dependencies.** None to install: `setup.sh` does nothing.

Kumi is the framework of this repository; `../../../../../target/release/kumi` is built by the harness's prepare step.
