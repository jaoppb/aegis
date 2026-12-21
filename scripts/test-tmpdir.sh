#!/usr/bin/env bash
# Runs a command (the test suite) with TMPDIR pointing at a fresh directory, so a test that leaves
# an aegis-* entry behind is caught and the run leaves the real temporary directory as it found it.
#
# A green run that leaves an aegis-* entry fails and names the entries; the directory is removed
# only when the run is green and leaks nothing, otherwise it is kept and its path printed.
set -euo pipefail

if [[ $# -eq 0 ]]; then
    echo "usage: test-tmpdir.sh <command> [argument...]" >&2
    exit 2
fi

scratch="$(mktemp -d)"
readonly scratch

code=0
TMPDIR="${scratch}" "$@" || code=$?

if [[ "${code}" -ne 0 ]]; then
    echo "test-tmpdir: the run failed; its temporary directory is kept at ${scratch}" >&2
    exit "${code}"
fi

leaked="$(find "${scratch}" -mindepth 1 -maxdepth 1 -name 'aegis-*' | sort)"
if [[ -n "${leaked}" ]]; then
    echo "test-tmpdir: tests left these entries behind (kept in ${scratch}):" >&2
    echo "${leaked}" >&2
    exit 1
fi

rm -rf "${scratch}"
