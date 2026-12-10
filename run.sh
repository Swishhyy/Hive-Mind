#!/usr/bin/env bash
set -uo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
error() {
    local code="$1" message="$2"
    mkdir -p .hive
    printf '%s: %s\n' "$code" "$message" | tee -a .hive/errors.log >&2
    if command -v zenity >/dev/null 2>&1; then zenity --error --title="Hive-Mind error" --text="$code: $message" || true
    elif command -v kdialog >/dev/null 2>&1; then kdialog --error "$code: $message" || true
    elif [[ "$(uname)" == Darwin ]] && command -v osascript >/dev/null 2>&1; then
        osascript -e 'on run argv' -e 'display alert "Hive-Mind error" message (item 1 of argv)' -e 'end run' "$code: $message" || true
    fi
}
if ! command -v cargo >/dev/null 2>&1; then error HM-1001 "Rust/Cargo not found. Install from https://rustup.rs/."; exit 1; fi
if [ "$#" -gt 0 ]; then exec cargo run --release --no-default-features --bin hive-mind -- "$@"; fi
mkdir -p .hive
if ! cargo build --release --bin hive-mind-gui --bin hive-mind-server >.hive/build.log 2>&1; then error HM-1001 "Build failed. See .hive/build.log."; exit 1; fi
target/release/hive-mind-gui
result=$?
if [ "$result" -ne 0 ]; then error HM-1001 "Application exited with code $result. See .hive/errors.log."; fi
exit "$result"
