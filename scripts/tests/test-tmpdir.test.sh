#!/usr/bin/env bash
# Tests scripts/test-tmpdir.sh with throwaway commands: a clean run leaves nothing and passes, a run
# that leaves an aegis-* entry fails and names it, and a failing run keeps its directory and exit code.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/../test-tmpdir.sh"
readonly SCRIPT

base="$(mktemp -d)"
trap 'rm -rf "${base}"' EXIT
export TMPDIR="${base}"

failures=0
report() {
    if [[ "$1" == "$2" ]]; then echo "ok   $3"; else echo "FAIL $3 (got '$1', want '$2')"; failures=$((failures + 1)); fi
}

# run <command...>: the exit code of the script; its output goes to ${base}/out.
run() {
    local code=0
    "${SCRIPT}" "$@" >"${base}/out" 2>&1 || code=$?
    echo "${code}"
}

# left: how many directories the script left in the base.
left() { find "${base}" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' '; }

report "$(run true)" 0 "a clean run passes"
report "$(left)" 0 "a clean run removes its directory"

report "$(run bash -c 'mkdir "${TMPDIR}/aegis-leaky-1-a"')" 1 "a run that leaves an aegis entry fails"
report "$(grep -c 'aegis-leaky-1-a' "${base}/out")" 1 "the leaked entry is named"
report "$(left)" 1 "a leaking run keeps its directory for inspection"
find "${base}" -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} +

report "$(run bash -c 'touch "${TMPDIR}/other-file"')" 0 "an entry that is not an aegis one is not a leak"
report "$(left)" 0 "and the directory is still removed"

report "$(run bash -c 'exit 7')" 7 "a failing run keeps its exit code"
report "$(left)" 1 "a failing run keeps its directory"

exit "${failures}"
