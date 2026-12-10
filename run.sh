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
ask() {
    local answer
    if [[ -t 0 ]]; then read -r -p "$1 [y/N] " answer || return 1; [[ "$answer" =~ ^[Yy]([Ee][Ss])?$ ]]
    elif command -v zenity >/dev/null 2>&1; then zenity --question --title="Hive-Mind setup" --text="$1"
    elif command -v kdialog >/dev/null 2>&1; then kdialog --yesno "$1"
    else return 1
    fi
}
admin() { if [[ "$(id -u)" == 0 ]]; then "$@"; else sudo "$@"; fi; }
# Install only after the user opts in; do not execute a downloaded script through a pipe.
official_installer() {
    local url="$1"; shift
    command -v curl >/dev/null 2>&1 || { error HM-1001 "curl required to download installer."; return 1; }
    local tmp
    tmp="$(mktemp)" || return 1
    if ! curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$tmp"; then rm -f "$tmp"; return 1; fi
    sh "$tmp" "$@"; local result=$?
    rm -f "$tmp"
    return "$result"
}
if [[ -f "${CARGO_HOME:-$HOME/.cargo}/env" ]]; then
    # shellcheck disable=SC1090
    source "${CARGO_HOME:-$HOME/.cargo}/env"
fi
if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
    if ask "Rust/Cargo is required. Install the official Rust toolchain?"; then
        official_installer https://sh.rustup.rs -y --profile minimal || { error HM-1001 "Rust installation failed."; exit 1; }
        export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
    else error HM-1001 "Rust installation declined."; exit 1
    fi
fi
if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then error HM-1001 "Rust/Cargo still unavailable. Restart your terminal."; exit 1; fi
if [ "$#" -gt 0 ]; then exec cargo run --release --no-default-features --bin hive-mind -- "$@"; fi
if [[ "$(uname)" == Linux ]]; then
    # Check desktop build requirements using package metadata, not just a tool's PATH.
    missing=()
    if command -v dpkg-query >/dev/null 2>&1 && command -v apt-get >/dev/null 2>&1; then
        packages=(build-essential pkg-config libx11-dev libxi-dev libxcursor-dev libxrandr-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev libdbus-1-dev libkeyutils-dev)
        for p in "${packages[@]}"; do [[ "$(dpkg-query -W -f='${Status}' "$p" 2>/dev/null)" == 'install ok installed' ]] || missing+=("$p"); done
        if (("${#missing[@]}")); then
            if ask "Install missing Linux desktop build packages: ${missing[*]}?"; then
                admin apt-get update && admin apt-get install -y "${missing[@]}" || { error HM-1001 "Dependency installation failed."; exit 1; }
            else error HM-1001 "Required desktop dependencies declined."; exit 1; fi
        fi
    elif command -v dnf >/dev/null 2>&1; then
        packages=(gcc gcc-c++ make pkgconf-pkg-config libX11-devel libXi-devel libXcursor-devel libXrandr-devel libxkbcommon-devel wayland-devel mesa-libGL-devel dbus-devel keyutils-libs-devel)
        for p in "${packages[@]}"; do rpm -q "$p" >/dev/null 2>&1 || missing+=("$p"); done
        if (("${#missing[@]}")); then
            if ask "Install missing Linux desktop build packages: ${missing[*]}?"; then admin dnf install -y "${missing[@]}" || { error HM-1001 "Dependency installation failed."; exit 1; }
            else error HM-1001 "Required desktop dependencies declined."; exit 1; fi
        fi
    elif command -v pacman >/dev/null 2>&1; then
        packages=(gcc make pkgconf libx11 libxi libxcursor libxrandr libxkbcommon wayland mesa dbus keyutils)
        for p in "${packages[@]}"; do pacman -Q "$p" >/dev/null 2>&1 || missing+=("$p"); done
        if (("${#missing[@]}")); then
            if ask "Install missing Linux desktop build packages: ${missing[*]}?"; then admin pacman -S --needed --noconfirm "${missing[@]}" || { error HM-1001 "Dependency installation failed."; exit 1; }
            else error HM-1001 "Required desktop dependencies declined."; exit 1; fi
        fi
    else
        printf 'Unsupported package manager; install your distribution desktop development packages if compilation fails.\n'
    fi
elif [[ "$(uname)" == Darwin ]] && ! xcode-select -p >/dev/null 2>&1; then
    if ask "Install Apple Command Line Tools required to build Hive-Mind?"; then xcode-select --install; error HM-1001 "Finish the Apple installer, then launch Hive-Mind again."; exit 1
    else error HM-1001 "Required build tools declined."; exit 1; fi
fi
if ! command -v ollama >/dev/null 2>&1 && ask "Optional: install Ollama for local AI? You can decline if using a remote provider."; then
    if [[ "$(uname)" == Linux ]]; then official_installer https://ollama.com/install.sh || printf 'Ollama installation failed; continuing without it.\n'
    elif command -v brew >/dev/null 2>&1; then brew install ollama || printf 'Ollama installation failed; continuing without it.\n'
    else printf 'Install Ollama from https://ollama.com/download when ready.\n'; fi
fi
if ! command -v git >/dev/null 2>&1 && ask "Optional: install Git for isolated development worktrees?"; then
    if command -v apt-get >/dev/null 2>&1; then admin apt-get install -y git
    elif command -v dnf >/dev/null 2>&1; then admin dnf install -y git
    elif command -v pacman >/dev/null 2>&1; then admin pacman -S --needed --noconfirm git
    elif command -v brew >/dev/null 2>&1; then brew install git
    else printf 'Install Git manually from https://git-scm.com/.\n'; fi
fi
mkdir -p .hive
printf 'Building Hive-Mind; the first build may take several minutes.\n'
if ! cargo build --release --bin hive-mind-gui --bin hive-mind-server >.hive/build.log 2>&1; then error HM-1001 "Build failed. See .hive/build.log."; exit 1; fi
target/release/hive-mind-gui
result=$?
if [ "$result" -ne 0 ]; then error HM-1001 "Application exited with code $result. See .hive/errors.log."; fi
exit "$result"
