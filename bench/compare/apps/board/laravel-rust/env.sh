# Sourced by the scripts: the Rust toolchain this framework needs (1.99 or later), from the folder
# ./prepare.sh fills. The repository's own toolchain is older.
RUST_HOME="${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}/rust-1.99.1"
PATH="$RUST_HOME/bin:$PATH"
export PATH
