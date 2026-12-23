#!/usr/bin/env bash
# Publishes the workspace crates to crates.io in dependency order, skipping a version that is
# already there, so a rerun after a partial failure finishes the job.
#
# Usage: publish-crates.sh <tag>, from the root of the tag's source.
#
# Needs CARGO_REGISTRY_TOKEN (the short-lived token of crates.io trusted publishing). The tag
# must be vX.Y.Z: a release candidate is never published. A source whose controller embeds the
# dashboard (crates/controller/build.rs) needs `nix`: the built files are copied into that crate
# and checked before anything is uploaded.
set -euo pipefail

[ $# -eq 1 ] || {
    echo "Usage: $0 <tag>" >&2
    exit 1
}
if [[ ! "$1" =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
    echo "Error: '$1' is not vX.Y.Z; only a stable release is published to crates.io." >&2
    exit 1
fi
version="${BASH_REMATCH[1]}"

# Dependency order: api and domain first, the binaries last.
crates=(aegis-gitops-api aegis-gitops-domain aegis-gitops-application aegis-gitops-sops aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller)

# Copy the built dashboard into the controller crate and fail unless the package will carry it.
stage_dashboard() {
    local work files
    work="$(mktemp -d)"
    nix build .#aegis-web --out-link "${work}/web"
    rm -rf crates/controller/dashboard
    cp -r "${work}/web/share/aegis/web" crates/controller/dashboard
    chmod -R u+w crates/controller/dashboard
    rm -rf "${work}"
    files="$(cargo package --list --allow-dirty --package aegis-gitops-controller)"
    if ! grep -qx 'dashboard/index.html' <<<"${files}" || ! grep -q '^dashboard/assets/' <<<"${files}"; then
        echo "Error: the controller package lacks the dashboard's files; nothing was published." >&2
        exit 1
    fi
}

published() {
    curl --silent --fail --output /dev/null --user-agent "aegis-release (${GITHUB_REPOSITORY:-jaoppb/aegis})" \
        "https://crates.io/api/v1/crates/$1/${version}"
}

if [[ -f crates/controller/build.rs ]] && ! published aegis-gitops-controller; then
    stage_dashboard
fi

for crate in "${crates[@]}"; do
    if published "${crate}"; then
        echo "${crate} ${version} is already on crates.io, skipping"
        continue
    fi
    flags=()
    # The copied files are git-ignored and listed in `include`, which cargo counts as uncommitted.
    if [[ "${crate}" == aegis-gitops-controller && -d crates/controller/dashboard ]]; then
        flags=(--allow-dirty)
    fi
    cargo publish --locked "${flags[@]}" --package "${crate}"
done
