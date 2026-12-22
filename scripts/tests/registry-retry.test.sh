#!/usr/bin/env bash
# Tests scripts/registry-retry.sh with the retried command and `sleep` replaced by stubs on PATH.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/registry-retry.sh"
readonly SCRIPT
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
mkdir "${work}/bin"

# push logs its arguments and fails its first $FAILS calls with status 7.
cat >"${work}/bin/push" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${CALLS}"
[ "$(wc -l <"${CALLS}")" -gt "${FAILS:-0}" ] || exit 7
STUB
cat >"${work}/bin/sleep" <<'STUB'
#!/usr/bin/env bash
echo "$1" >>"${SLEEPS}"
STUB
chmod +x "${work}/bin/push" "${work}/bin/sleep"

failures=0
check() {
    local name="$1" want="$2" got="$3"
    if [[ "${got}" == "${want}" ]]; then
        echo "ok   ${name}"
    else
        echo "FAIL ${name}: '${got}', want '${want}'"
        failures=$((failures + 1))
    fi
}

# Runs the script and leaves its status in $status, the calls and waits in $calls and $sleeps.
run() {
    : >"${work}/calls"
    : >"${work}/sleeps"
    status=0
    PATH="${work}/bin:${PATH}" CALLS="${work}/calls" SLEEPS="${work}/sleeps" "${SCRIPT}" "$@" >"${work}/out" 2>&1 || status=$?
    calls="$(wc -l <"${work}/calls")"
    sleeps="$(tr '\n' ' ' <"${work}/sleeps" | sed 's/ $//')"
}

FAILS=0 run push image:1
check "runs a command that succeeds once" "0 1 " "${status} ${calls} ${sleeps}"

FAILS=2 run push image:1
check "retries until the command succeeds" "0 3 10 20" "${status} ${calls} ${sleeps}"

FAILS=4 run push image:1
check "succeeds on the fifth attempt" "0 5 10 20 40 80" "${status} ${calls} ${sleeps}"

FAILS=9 run push image:1
check "gives up after five attempts with the command's status" "7 5 10 20 40 80" "${status} ${calls} ${sleeps}"

FAILS=0 run push --tag image:latest image:1-amd64
check "passes the arguments through" "--tag image:latest image:1-amd64" "$(cat "${work}/calls")"

DRY_RUN=true run push image:1
check "a dry run runs nothing" "0 0" "${status} ${calls}"
check "a dry run prints the command" "Dry run, not running: push image:1" "$(cat "${work}/out")"

run
check "refuses to run without a command" "1 0" "${status} ${calls}"

[[ "${failures}" -eq 0 ]]
