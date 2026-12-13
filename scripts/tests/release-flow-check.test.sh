#!/usr/bin/env bash
# Tests scripts/release-flow-check.sh against small workflow directories.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/release-flow-check.sh"
readonly SCRIPT
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

failures=0
expect() {
    local name="$1" want="$2" dir="$3" got=0
    "${SCRIPT}" "${dir}" >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
        echo "ok   ${name}"
    else
        echo "FAIL ${name}: want exit ${want}, got ${got}"
        failures=$((failures + 1))
    fi
}

good() {
    mkdir -p "$1"
    cat >"$1/release.yml" <<'YAML'
name: Release
on:
  pull_request:
    paths:
      - scripts/**
jobs:
  plan:
    runs-on: ubuntu-latest
  publish:
    needs: plan
    if: ${{ !cancelled() && needs.plan.result == 'success' && needs.plan.outputs.publish == 'true' }}
    environment: release
    runs-on: ubuntu-latest
YAML
}

good "${work}/good"
expect "the release in one rehearsed file passes" 0 "${work}/good"

good "${work}/reusable"
sed -i 's/^on:/on:\n  workflow_call:/' "${work}/reusable/release.yml"
expect "a reusable release workflow fails" 1 "${work}/reusable"

good "${work}/caller"
printf 'jobs:\n  go:\n    uses: ./.github/workflows/release.yml\n' >"${work}/caller/other.yml"
expect "a workflow calling another one fails" 1 "${work}/caller"

good "${work}/norehearsal"
sed -i '/pull_request:/,/scripts/d' "${work}/norehearsal/release.yml"
sed -i 's/^on:/on:\n  workflow_dispatch:/' "${work}/norehearsal/release.yml"
expect "a release with no pull request rehearsal fails" 1 "${work}/norehearsal"

good "${work}/unguarded"
sed -i '/^    if: /d' "${work}/unguarded/release.yml"
expect "an environment job that runs on pull requests fails" 1 "${work}/unguarded"

good "${work}/skipped"
sed -i "s/!cancelled() && needs.plan.result == 'success' && //" "${work}/skipped/release.yml"
expect "a job after plan without the skipped-ancestor guard fails" 1 "${work}/skipped"

expect "a missing release workflow fails" 1 "${work}/none"

[ "${failures}" -eq 0 ]
