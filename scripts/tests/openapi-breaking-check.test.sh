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
report() {
    if [[ "$1" == "$2" ]]; then echo "ok   $3"; else echo "FAIL $3"; failures=$((failures + 1)); fi
}

# run <fixture> <base-ref> [labels]: the exit code of the check on the fixture as the document.
run() {
    cp "${FIXTURES}/$1.json" docs/openapi/controller-v1.json
    local code=0
    "${SCRIPT}" "$2" "${3:-}" >/dev/null 2>&1 || code=$?
    echo "${code}"
}

report "$(run base main)" 0 "an unchanged document passes"
report "$(run kind-added main)" 0 "a new value of kind passes"
report "$(run field-added main)" 0 "a new response field passes"
report "$(run field-removed main)" 1 "a removed response field fails"
report "$(run status-removed main)" 1 "a removed success status fails"
report "$(run field-removed main api-breaking,skip-changelog)" 0 "api-breaking lets a removed field through"
report "$(run field-removed main skip-changelog)" 1 "another label does not"
report "$(run field-removed no-document)" 0 "a base without a document passes"

exit "${failures}"
