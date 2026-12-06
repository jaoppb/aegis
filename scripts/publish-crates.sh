#!/usr/bin/env bash
# Publishes the workspace crates to crates.io in dependency order, skipping a version that is
# already there, so a rerun after a partial failure finishes the job.
#
# Usage: publish-crates.sh <tag>
#
# Needs CARGO_REGISTRY_TOKEN (the short-lived token of crates.io trusted publishing). The tag
# must be vX.Y.Z: a release candidate is never published.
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
crates=(aegis-gitops-api aegis-gitops-domain aegis-gitops-application aegis-gitops-adapters aegis-gitops aegis-gitops-agent aegis-gitops-controller)

published() {
    curl --silent --fail --output /dev/null --user-agent "aegis-release (${GITHUB_REPOSITORY:-jaoppb/aegis})" \
        "https://crates.io/api/v1/crates/$1/${version}"
}

for crate in "${crates[@]}"; do
    if published "${crate}"; then
        echo "${crate} ${version} is already on crates.io, skipping"
        continue
    fi
    cargo publish --locked --package "${crate}"
done
