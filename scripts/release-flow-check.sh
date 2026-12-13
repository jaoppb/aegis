#!/usr/bin/env bash
# Checks the shape of the release flow, so a break fails a pull request instead of a release.
#
# Usage: release-flow-check.sh [workflows-dir]
#
# - release.yml is the one top-level release workflow: it is no reusable workflow and no workflow
#   calls another one in this repository, so permissions, secrets and OIDC claims cannot get lost
#   between a caller and its callee (#223, #230, #235).
# - release.yml runs on pull requests, as a rehearsal of the release.
# - Every job that uses the `release` environment is skipped on a pull request (the environment
#   is limited to main and holds the secrets the rehearsal must never see).
# - Every job that needs `plan` guards with `!cancelled()` (or `always()`) and `needs.plan.result`:
#   the implicit success() is false when any ancestor job is skipped, and `tag` is skipped on a pull
#   request, which would skip the whole rehearsal.
set -euo pipefail

dir="${1:-.github/workflows}"
release="${dir}/release.yml"
status=0

fail() {
    echo "Error: $*" >&2
    status=1
}

[ -f "${release}" ] || {
    echo "Error: ${release} is missing." >&2
    exit 1
}

grep -Eq '^[[:space:]]+workflow_call:' "${release}" && fail "release.yml is a reusable workflow: keep the release in one top-level file."
grep -Eqn 'uses:[[:space:]]+\./\.github/workflows/' "${dir}"/*.yml && fail "a workflow calls another workflow of this repository: fold it into its caller."
grep -Eq '^  pull_request:' "${release}" || fail "release.yml has no pull_request trigger: the release is not rehearsed."

# A job with `environment: release` needs an `if:` that keeps it off pull requests: the job's
# `if:` or its `needs.plan.outputs.publish == 'true'` guard.
awk '
    /^  [a-z][a-z0-9-]*:[[:space:]]*$/ { job = $1; guarded[job] = 0 }
    /^    if:.*(publish == .true.|event_name != .pull_request.)/ { guarded[job] = 1 }
    /^    environment:[[:space:]]+release/ { env[job] = 1 }
    END { for (j in env) if (!guarded[j]) { print j; bad = 1 } exit bad }
' "${release}" | while read -r job; do
    echo "Error: job ${job%:} uses the release environment but runs on pull requests." >&2
done
[ "${PIPESTATUS[0]}" -eq 0 ] || status=1

awk '
    /^  [a-z][a-z0-9-]*:[[:space:]]*$/ { job = $1; sub(/:$/, "", job); planned[job] = 0 }
    /^    needs:.*plan/ { planned[job] = 1; jobs[job] = 1 }
    /^    if:.*(!cancelled\(\)|always\(\)).*needs\.plan\.result/ { guarded[job] = 1 }
    END { for (j in jobs) if (!guarded[j]) { print j; bad = 1 } exit bad }
' "${release}" | while read -r job; do
    echo "Error: job ${job} needs plan without an if: of !cancelled() and needs.plan.result: a skipped ancestor skips it." >&2
done
[ "${PIPESTATUS[0]}" -eq 0 ] || status=1

exit "${status}"
