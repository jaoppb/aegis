#!/usr/bin/env bash
# Tests scripts/openapi-breaking-check.sh with a throwaway repository and the documents of
# scripts/tests/fixtures/openapi: an additive change passes, a removed field or status fails, and
# the api-breaking label lets a breaking change through.
set -euo pipefail

TESTS="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="${TESTS}/../openapi-breaking-check.sh"
FIXTURES="${TESTS}/fixtures/openapi"
readonly TESTS SCRIPT FIXTURES

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t

git init -q -b main "${work}/repo"
cd "${work}/repo"
git commit -q --allow-empty -m empty
git branch no-document
mkdir -p docs/openapi
cp "${FIXTURES}/base.json" docs/openapi/controller-v1.json
git add . && git commit -qm "document"

failures=0
check() {
    if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}
runs() { cp "${FIXTURES}/$1.json" docs/openapi/controller-v1.json; "${SCRIPT}" main "${2:-}" >/dev/null 2>&1; }

check "an unchanged document passes" "runs base"
check "a new value of kind passes" "runs kind-added"
check "a new response field passes" "runs field-added"
check "a removed response field fails" "! runs field-removed"
check "a removed success status fails" "! runs status-removed"
check "api-breaking lets a removed field through" "runs field-removed api-breaking,skip-changelog"
check "another label does not" "! runs field-removed skip-changelog"
check "a base without a document passes" "cp ${FIXTURES}/field-removed.json docs/openapi/controller-v1.json; ${SCRIPT} no-document >/dev/null 2>&1"

exit "${failures}"
