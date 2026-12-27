#!/usr/bin/env bash
# Build and measure both apps from the repo root on NixOS with a graphics card and PipeWire:
#   nix develop -c desktop/bench/run.sh OUT [bench.py arguments]
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
out=$1
shift
package() { nix build --no-link --print-out-paths --inputs-from "$root" "nixpkgs#$1"; }

for tool in sway grim dbus pulseaudio wtype file; do PATH=$(package "$tool^out")/bin:$PATH; done
PATH=$(package at-spi2-core^out)/libexec:$PATH
PATH=$(package glib.bin)/bin:$PATH
export PATH
# Xwayland wants its socket folder to be root's or ours. In a job's user namespace root's files are nobody's.
owner=$(stat -c %u /tmp/.X11-unix 2>/dev/null || echo 0)
if [ "$owner" != 0 ] && [ "$owner" != "$(id -u)" ]; then
	exec "$(package bubblewrap)/bin/bwrap" --dev-bind / / --perms 1777 --tmpfs /tmp/.X11-unix -- "$0" "$out" "$@"
fi
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
pactl info | grep 'Server Name:.*PipeWire'
export CARGO_PROFILE_RELEASE_STRIP=symbols SKIKO_RENDER_API=OPENGL LC_NUMERIC=C
export CARGO_TARGET_DIR="$HOME/.cache/spotless-fair/target"
"$root/desktop/build.sh"
gtk=$CARGO_TARGET_DIR/release/spotless
scratch=$(mktemp -d /tmp/spotless-fair.XXXXXX)
cleanup() {
	mkdir -p "$out"
	for log in "$scratch"/rounds/*-*/*.log; do
		if [ -f "$log" ] && [[ $log != */sway.log ]]; then
			cp "$log" "$out/$(basename "$(dirname "$log")")-$(basename "$log")"
		fi
	done
	for f in "$scratch"/profile/*.{json,txt,png,log} "$scratch"/rounds/results.json "$scratch"/rounds/pictures/*.png; do
		if [ -f "$f" ]; then cp "$f" "$out/"; fi
	done
	rm -rf "$scratch"
}
trap cleanup EXIT
library=$scratch/library
python3 "$root/desktop/bench/gen_library.py" "$library"
mkdir -p "$out"
compose=$root/desktop/build/compose/binaries/main-release/app/spotless-compose/bin/spotless-compose
strip --strip-unneeded "$compose"
libraries=$(package libglvnd^out)/lib:/run/opengl-driver/lib
apps=(--gtk "$gtk" --compose "$compose" --compose-libraries "$libraries" --library "$library")
{
	date -Is
	hostname
	uptime
	nproc
	lscpu
	cargo --version
	git -C "$root" rev-parse HEAD
	"$(package jdk25^out)/lib/openjdk/bin/java" -version 2>&1
	grep distributionUrl "$root/android/gradle/wrapper/gradle-wrapper.properties"
	sha256sum "$gtk" "$compose" "$library/Playlists/Everything.m3u8"
	file "$gtk" "$compose"
	du -sb "$gtk" "$(dirname "$(dirname "$compose")")"
	for item in "$gtk" "$(dirname "$(dirname "$compose")")"; do
		tar -C "$(dirname "$item")" -cf - "$(basename "$item")" | gzip -n | wc -c
	done
} | tee "$out/host.txt"
python3 "$root/desktop/bench/bench.py" "${apps[@]}" --out "$scratch/rounds" "$@"
python3 "$root/desktop/bench/limits.py" "${apps[@]}" --out "$scratch/profile"
