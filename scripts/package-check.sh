#!/usr/bin/env bash
# Verifies the controller's crates.io package: stages web/dist into crates/controller/dashboard the
# way publish-crates.sh does, then lets `cargo package` build the controller and the crates it
# depends on from their packaged files, with no node or pnpm on PATH. It fails when the package
# misses the files. Removes the staged copy.
#
# Usage: package-check.sh, from the repository root.
set -euo pipefail

staged=crates/controller/dashboard

pnpm --dir web install --frozen-lockfile
pnpm --dir web build
rm -rf "${staged}"
trap 'rm -rf "${staged}"' EXIT
cp -r web/dist "${staged}"

# PATH without the directories that offer node or pnpm.
path=""
IFS=: read -ra directories <<<"${PATH}"
for directory in "${directories[@]}"; do
    [[ -x "${directory}/node" || -x "${directory}/pnpm" ]] && continue
    path="${path:+${path}:}${directory}"
done

# --allow-dirty: the staged files are git-ignored and listed in `include`.
PATH="${path}" bash -c '! command -v node && ! command -v pnpm' >/dev/null
PATH="${path}" cargo package --locked --allow-dirty \
    --package aegis-gitops-api --package aegis-gitops-domain --package aegis-gitops-application \
    --package aegis-gitops-sops --package aegis-gitops-adapters --package aegis-gitops-controller
