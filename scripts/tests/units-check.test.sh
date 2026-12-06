#!/usr/bin/env bash
# Tests scripts/units-check.sh: it passes on the shipped units and fails on any verify warning.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly ROOT
readonly SCRIPT="${ROOT}/scripts/units-check.sh"

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch}"' EXIT

failures=0
report() {
    echo "$1"
    [[ "$1" == FAIL* ]] && failures=$((failures + 1))
    return 0
}

status=0
"${SCRIPT}" "${ROOT}/contrib/systemd" >"${scratch}/good.out" 2>&1 || status=$?
if [[ ${status} -eq 0 ]]; then report "ok   the shipped units pass"; else report "FAIL the shipped units fail: $(cat "${scratch}/good.out")"; fi

mkdir "${scratch}/units"
cp "${ROOT}"/contrib/systemd/*.service "${scratch}/units/"
sed -i 's/^Restart=/Restrt=/' "${scratch}/units/aegis-agent.service"
status=0
"${SCRIPT}" "${scratch}/units" >"${scratch}/bad.out" 2>&1 || status=$?
if [[ ${status} -ne 0 ]]; then report "ok   an unknown key fails the check"; else report "FAIL an unknown key passed"; fi
if grep -q "Restrt" "${scratch}/bad.out"; then report "ok   the output names the unknown key"; else report "FAIL the output omits the key: $(cat "${scratch}/bad.out")"; fi

for unit in aegis-agent aegis-agent-native aegis-controller aegis-controller-native; do
    if grep -q '^LoadCredential=' "${ROOT}/contrib/systemd/${unit}.service"; then report "ok   ${unit} loads its secrets as credentials"; else report "FAIL ${unit} has no LoadCredential="; fi
done
if grep -rqE '^(AEGIS_TS_CLIENT_(ID|SECRET)|SOPS_AGE_KEY_FILE)=' "${ROOT}"/contrib/systemd/*.env.example; then report "FAIL an env example still carries a secret variable"; else report "ok   the env examples carry no secret variable"; fi

exit $((failures > 0))
