#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
if ! command -v cargo >/dev/null 2>&1; then
    printf 'Rust/Cargo is required. Install Rust from https://rustup.rs/ and retry.\n' >&2
    exit 1
fi
if [ "$#" -eq 0 ]; then
    if [ ! -f hive.json ]; then
        cargo run --release -- init
    fi
    exec cargo run --release -- --help
fi
exec cargo run --release -- "$@"
