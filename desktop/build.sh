#!/usr/bin/env bash
# Builds the trial into desktop/build/compose/binaries/main-release/app/spotless-compose, from the repository root:
#   nix develop -c desktop/bench/run.sh desktop/bench-out --rounds 5
# The build starts the app once to make its start-up cache, so it runs in a headless compositor with a silent audio
# output and a small generated library.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
package() { nix build --no-link --print-out-paths --inputs-from "$root" "nixpkgs#$1"; }

cd "$root/linux"
cargo build --locked --release -p spotless-embed -p spotless

run=$(mktemp -d /tmp/spotless-build.XXXXXX)
trap 'rm -rf "$run"' EXIT
export SPOTLESS_TRAINING_LIBRARY=$run/library
export XDG_STATE_HOME=$run/state XDG_CONFIG_HOME=$run/config XDG_CACHE_HOME=$run/cache
python3 "$root/desktop/bench/gen_library.py" "$SPOTLESS_TRAINING_LIBRARY" --artists 5 --albums 2 --tracks 10

JAVA_HOME=$(package jdk25^out)/lib/openjdk
export JAVA_HOME
# Java looks for libGL there on NixOS.
LD_LIBRARY_PATH=$(package libglvnd^out)/lib:/run/opengl-driver/lib
export LD_LIBRARY_PATH
cd "$root/desktop"
"$root/desktop/bench/session.py" --out "$run/session" -- \
    "$root/android/gradlew" --no-daemon --console=plain -PembedDir="$CARGO_TARGET_DIR/release" createReleaseDistributable
