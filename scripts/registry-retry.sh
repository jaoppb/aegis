#!/usr/bin/env bash
# Runs a command that writes to a container registry (`docker push`, `docker buildx imagetools
# create`), retrying any failure: ghcr.io answers with transient errors such as `unknown blob`
# after every layer is pushed (#376).
#
# Usage: registry-retry.sh <command> [argument...]
#
# Five attempts, waiting 10s, 20s, 40s and 80s between them; then exits with the command's last
# status. DRY_RUN=true prints the command and runs nothing (the release rehearsal).
set -euo pipefail

[ $# -ge 1 ] || {
    echo "Usage: $0 <command> [argument...]" >&2
    exit 1
}

if [ "${DRY_RUN:-}" = true ]; then
    echo "Dry run, not running: $*"
    exit 0
fi

attempts=5
delay=10
for ((attempt = 1; ; attempt++)); do
    status=0
    "$@" || status=$?
    [ "${status}" -ne 0 ] || exit 0
    if [ "${attempt}" -eq "${attempts}" ]; then
        echo "Error: '$*' failed ${attempts} times (status ${status})." >&2
        exit "${status}"
    fi
    echo "Warning: '$*' failed (status ${status}), attempt ${attempt} of ${attempts}; retrying in ${delay}s." >&2
    sleep "${delay}"
    delay=$((delay * 2))
done
