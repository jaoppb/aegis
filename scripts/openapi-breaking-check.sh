#!/usr/bin/env bash
# Fails when the OpenAPI document of the controller API on this branch has a breaking change
# against the document of the base branch, unless the pull request carries the api-breaking label.
#
# Usage: openapi-breaking-check.sh <base-ref> [labels]
#   base-ref  the git ref of the base branch, such as origin/main
#   labels    the labels of the pull request, comma-separated
set -euo pipefail

readonly DOCUMENT="docs/openapi/controller-v1.json"
readonly LABEL="api-breaking"

base="${1:?usage: openapi-breaking-check.sh <base-ref> [labels]}"
labels="${2:-}"

if [[ ",${labels}," == *",${LABEL},"* ]]; then
    echo "openapi-breaking-check: the pull request carries ${LABEL}; breaking changes are allowed."
    exit 0
fi

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

if ! git show "${base}:${DOCUMENT}" >"${work}/base.json" 2>/dev/null; then
    echo "openapi-breaking-check: ${base} has no ${DOCUMENT}; nothing to compare."
    exit 0
fi

# Errors fail the check; a warning (for example a new value of an enum) passes.
oasdiff breaking --fail-on ERR "${work}/base.json" "${DOCUMENT}"
