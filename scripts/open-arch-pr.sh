#!/usr/bin/env bash
# Opens (or refreshes) the pull request that carries the PKGBUILD update of a published release.
#
# Usage: open-arch-pr.sh <X.Y.Z>
#
# Run it from a checkout of main after `just arch-update X.Y.Z` rewrote contrib/arch/, with git
# and gh authenticated (the release App token, so the required checks run on the pull request).
# It does nothing when contrib/arch/ is unchanged. A rerun force-pushes the same bot branch and
# leaves an open pull request for it in place instead of opening a second one.
set -euo pipefail

die() {
    echo "Error: $*" >&2
    exit 1
}

[ $# -eq 1 ] || die "Usage: $0 <X.Y.Z>"
VERSION="$1"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "'$VERSION' is not X.Y.Z (a release candidate has no PKGBUILD)."
BRANCH="chore/arch-${VERSION}"
TITLE="chore: update the Arch PKGBUILDs to ${VERSION}"

if git diff --quiet -- contrib/arch; then
    echo "contrib/arch is already at ${VERSION}: no pull request."
    exit 0
fi

git switch -C "$BRANCH"
git add contrib/arch
git commit -m "${TITLE}" -m "Points the aegis and aegis-bin PKGBUILDs at the published v${VERSION} archives."
git push --force origin "$BRANCH"

if [ -n "$(gh pr list --head "$BRANCH" --state open --json number --jq '.[].number')" ]; then
    echo "A pull request for ${BRANCH} is already open: it now carries the refreshed commit."
    exit 0
fi

gh pr create --base main --head "$BRANCH" --title "$TITLE" --label skip-changelog --body "$(
    cat <<BODY
## What

\`tools release arch update ${VERSION}\` run by the release workflow once v${VERSION} was published: \`pkgver\`, \`pkgrel\` and the checksums of \`contrib/arch/aegis\` and \`aegis-bin\`.

## Notes

Opened by \`release.yml\` (the \`arch-pkgbuilds\` job), after it published these PKGBUILDs to the AUR. Merging brings \`main\` in line with the AUR.

## New dependencies

none

## Changelog

\`skip-changelog\`: only \`contrib/\` changes.
BODY
)"
