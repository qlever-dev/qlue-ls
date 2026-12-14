test target="":
	cargo test {{target}} --bin qlue-ls

init_dev:
	echo "Installing nodejs dependencies..."
	cd editor && npm install
	echo "building qlue-ls wasm binary"
	wasm-pack build --release --target web
	echo "building ll-sparql-parser wasm binary"
	cd ./crates/parser/ && wasm-pack build --release --target web
	echo "linking against local packages"
	cd ./pkg/ && npm link
	cd ./crates/parser/pkg/ && npm link
	cd editor && npm link ll-sparql-parser qlue-ls
	echo "starting dev server"
	cd editor && npm run dev

build-native:
	cargo build --release --bin qlue-ls

build-wasm profile="release" target="web":
	wasm-pack build --{{profile}} --target {{target}}

watch-and recipe="test":
	watchexec --restart --watch src --watch crates --watch Cargo.toml -- just {{recipe}}

# NOTE: Nothing is published from this machine. `cargo release` bumps the
# version, dates the CHANGELOG, commits, tags `vX.Y.Z` and pushes to origin
# (see `[package.metadata.release]` in Cargo.toml). The tag starts
# `.github/workflows/release.yml`, which builds every package (wasm, wheels
# for each platform, sdist) and publishes them via trusted publishing.
# `level` is patch, minor, major or an exact version such as 3.14.0.

# Release to crates.io, npm and PyPI (dry run unless mode is `execute`)
release level mode="dry-run":
	#!/usr/bin/env bash
	set -euo pipefail
	if [[ "{{mode}}" != "dry-run" && "{{mode}}" != "execute" ]]; then
		echo "error: mode must be 'dry-run' or 'execute', got '{{mode}}'" >&2
		exit 1
	fi
	if [[ "$(git branch --show-current)" != "main" ]]; then
		echo "error: releases are cut from main" >&2
		exit 1
	fi
	git fetch --quiet origin main
	if ! git merge-base --is-ancestor origin/main HEAD; then
		echo "error: main is behind origin/main, pull first" >&2
		exit 1
	fi
	# INFO: The section between `## [Unreleased]` and the next `## [` must
	# list at least one change, or the release would have empty notes.
	if ! awk '/^## \[Unreleased\]/ {in_section = 1; next} /^## \[/ {in_section = 0} in_section && /^- /' CHANGELOG.md | grep -q .; then
		echo "error: the Unreleased section of CHANGELOG.md is empty" >&2
		exit 1
	fi
	if [[ "{{mode}}" == "execute" ]]; then
		cargo test
		cargo release "{{level}}" --execute
	else
		cargo release "{{level}}"
		echo
		echo "dry run only, run 'just release {{level}} execute' to release"
	fi
