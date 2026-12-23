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
# cargo logs the crate it publishes (and `+dirty` with --allow-dirty); `package --list` answers
# with $PACKAGED.
cat >"${work}/bin/cargo" <<'STUB'
#!/usr/bin/env bash
if [[ "$1" == package ]]; then
    printf '%s\n' ${PACKAGED:-}
    exit 0
fi
case "$*" in *--allow-dirty*) echo "${@: -1}+dirty" ;; *) echo "${@: -1}" ;; esac >>"${CARGO_LOG}"
STUB
# nix builds a dashboard into the out-link.
cat >"${work}/bin/nix" <<'STUB'
#!/usr/bin/env bash
out="${@: -1}/share/aegis/web"
mkdir -p "${out}/assets"
echo page >"${out}/index.html"
echo script >"${out}/assets/app.js"
STUB
chmod +x "${work}/bin/curl" "${work}/bin/cargo" "${work}/bin/nix"

# A source without an embedded dashboard (an older tag) and one with it.
mkdir -p "${work}/old/crates/controller" "${work}/new/crates/controller"
: >"${work}/new/crates/controller/build.rs"
source_dir="${work}/old"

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
    (cd "${source_dir}" && PATH="${work}/bin:${PATH}" CARGO_LOG="${work}/log" "${SCRIPT}" "$@") >/dev/null 2>&1 || return 1
}

for bad in v0.1.0-rc.1 0.1.0 v0.1; do
    status=0
    run "${bad}" || status=1
    check "refuses ${bad}" "1 " "${status} $(tr -d '\n' <"${work}/log")"
done

PUBLISHED="" run v0.1.0
check "publishes every crate in dependency order" \
    "aegis-gitops-api aegis-gitops-domain aegis-gitops-application aegis-gitops-sops aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller" \
    "$(tr '\n' ' ' <"${work}/log" | sed 's/ $//')"

export PUBLISHED="aegis-gitops-api aegis-gitops-domain"
run v0.1.0
check "skips a version already on crates.io" \
    "aegis-gitops-application aegis-gitops-sops aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller" \
    "$(tr '\n' ' ' <"${work}/log" | sed 's/ $//')"

source_dir="${work}/new"
export PUBLISHED=""
export PACKAGED="src/main.rs dashboard/index.html dashboard/assets/app.js"
run v0.1.0
check "stages the dashboard and lets only the controller be dirty" \
    "aegis-gitops-api aegis-gitops-domain aegis-gitops-application aegis-gitops-sops aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller+dirty page" \
    "$(tr '\n' ' ' <"${work}/log")$(cat "${source_dir}/crates/controller/dashboard/index.html")"

export PACKAGED="src/main.rs"
status=0
run v0.1.0 || status=1
check "publishes nothing when the package lacks the dashboard" "1 " "${status} $(tr -d '\n' <"${work}/log")"

[[ "${failures}" -eq 0 ]]
