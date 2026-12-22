#!/bin/sh
# Build the droidviewd daemon into bin/.
set -eu
cd "$(dirname "$0")"

command -v cargo >/dev/null || {
    echo "cargo not found: install Rust 1.88+ (Arch: sudo pacman -S rustup && rustup default stable)" >&2
    exit 1
}
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
[ -x "$sdk/emulator/emulator" ] || echo "warning: no Android emulator in $sdk; set ANDROID_HOME" >&2
[ -w /dev/kvm ] || echo "warning: /dev/kvm is not writable; the emulator will be slow" >&2

cargo build --release --locked --manifest-path rust/Cargo.toml --target-dir rust/target
mkdir -p bin
# Replace by rename: a running daemon keeps its old binary.
cp rust/target/release/droidviewd bin/droidviewd.new
mv bin/droidviewd.new bin/droidviewd
echo "built bin/droidviewd"
