#!/usr/bin/env bash
# Tests scripts/sync-versions.sh on a scratch manifest.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/sync-versions.sh"
readonly SCRIPT
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
manifest="${work}/Cargo.toml"

write() {
    cat >"${manifest}" <<TOML
[workspace.package]
version = "$1"

[workspace.dependencies]
aegis-domain = { path = "crates/domain", package = "aegis-gitops-domain", version = "=$2" }
serde = { version = "=1.0.229" }
TOML
}

failures=0
expect() {
    local name="$1" want="$2" got="$3"
    if [[ "${got}" == "${want}" ]]; then
        echo "ok   ${name}"
    else
        echo "FAIL ${name}: '${got}', want '${want}'"
        failures=$((failures + 1))
    fi
}

write 0.1.0 0.1.0
"${SCRIPT}" --check "${manifest}" && status=0 || status=$?
expect "matching pins pass the check" 0 "${status}"

write 0.1.1 0.1.0
"${SCRIPT}" --check "${manifest}" 2>/dev/null && status=0 || status=$?
expect "a stale pin fails the check" 1 "${status}"

"${SCRIPT}" "${manifest}" >/dev/null
expect "sync rewrites the pin" '1' "$(grep -c 'version = "=0.1.1" }' "${manifest}")"
expect "sync leaves other dependencies alone" '1' "$(grep -c 'serde = { version = "=1.0.229" }' "${manifest}")"

[[ "${failures}" -eq 0 ]]
