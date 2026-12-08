#!/usr/bin/env bash
# Keeps the exact `version = "=X.Y.Z"` pins of the workspace library dependencies in Cargo.toml
# equal to [workspace.package].version, which crates.io needs on every path dependency.
# `tools release bump` rewrites only [workspace.package].version and runs this in its lock step.
#
# Usage: sync-versions.sh [--check] [Cargo.toml]
#   --check  change nothing; exit 1 when a pin differs from the workspace version.
set -euo pipefail

check=false
if [ "${1:-}" = "--check" ]; then
    check=true
    shift
fi
manifest="${1:-Cargo.toml}"

version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"$/\1/p}' "${manifest}")"
[ -n "${version}" ] || {
    echo "Error: no [workspace.package].version in ${manifest}." >&2
    exit 1
}

pins='^(aegis-[a-z]+ = \{ path = "[^"]+", package = "[^"]+", version = ")=[^"]+(" \})$'
wanted="\\1=${version}\\2"
if sed -E "s/${pins}/${wanted}/" "${manifest}" | cmp -s - "${manifest}"; then
    exit 0
fi
if [ "${check}" = true ]; then
    echo "Error: the library dependency pins in ${manifest} are not =${version}; run 'just sync-versions'." >&2
    exit 1
fi
sed -E -i "s/${pins}/${wanted}/" "${manifest}"
echo "Pinned the library dependencies to =${version}."
