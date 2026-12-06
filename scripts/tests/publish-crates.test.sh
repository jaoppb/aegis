#!/usr/bin/env bash
# Tests scripts/publish-crates.sh with `curl` and `cargo` replaced by stubs on PATH.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/publish-crates.sh"
readonly SCRIPT
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
mkdir "${work}/bin"

# curl succeeds (the version is published) for the crates listed in $PUBLISHED.
cat >"${work}/bin/curl" <<'STUB'
#!/usr/bin/env bash
for crate in ${PUBLISHED:-}; do
    case "$*" in *"/crates/${crate}/"*) exit 0 ;; esac
done
exit 22
STUB
cat >"${work}/bin/cargo" <<'STUB'
#!/usr/bin/env bash
echo "${@: -1}" >>"${CARGO_LOG}"
STUB
chmod +x "${work}/bin/curl" "${work}/bin/cargo"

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

run() {
    : >"${work}/log"
    PATH="${work}/bin:${PATH}" CARGO_LOG="${work}/log" "${SCRIPT}" "$@" >/dev/null 2>&1 || return 1
}

for bad in v0.1.0-rc.1 0.1.0 v0.1; do
    status=0
    run "${bad}" || status=1
    check "refuses ${bad}" "1 " "${status} $(tr -d '\n' <"${work}/log")"
done

PUBLISHED="" run v0.1.0
check "publishes every crate in dependency order" \
    "aegis-gitops-api aegis-gitops-domain aegis-gitops-application aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller" \
    "$(tr '\n' ' ' <"${work}/log" | sed 's/ $//')"

export PUBLISHED="aegis-gitops-api aegis-gitops-domain"
run v0.1.0
check "skips a version already on crates.io" \
    "aegis-gitops-application aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller" \
    "$(tr '\n' ' ' <"${work}/log" | sed 's/ $//')"

[[ "${failures}" -eq 0 ]]
