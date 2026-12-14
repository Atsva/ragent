#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
command -v rustup >/dev/null || {
    echo 'Install rustup first: https://rustup.rs' >&2
    exit 1
}
rustup show active-toolchain
cargo fetch --locked
