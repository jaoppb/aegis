#!/usr/bin/env bash
# Points the Arch PKGBUILDs in contrib/arch/ at a published release and refreshes their checksums.
#
# Usage: update-pkgbuilds.sh <X.Y.Z>
#
# Run it once the release is published (the archives and their .sha256 files must exist). It
# rewrites pkgver, resets pkgrel and writes the sha256sums of the source tarball (aegis, aegis-bin)
# and of the musl archives (aegis-bin). aegis-git follows main and has nothing to update.
set -euo pipefail

die() {
    echo "Error: $*" >&2
    exit 1
}

[ $# -eq 1 ] || die "Usage: $0 <X.Y.Z>"
VERSION="$1"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "'$VERSION' is not X.Y.Z (a release candidate has no PKGBUILD)."
BASE="https://github.com/jaoppb/aegis"
DIR="$(cd "$(dirname "$0")/../contrib/arch" && pwd)"

source_sum() {
    curl -fsSL "$BASE/archive/v${VERSION}/aegis-${VERSION}.tar.gz" | sha256sum | cut -d' ' -f1
}

archive_sum() {
    local sum
    sum="$(curl -fsSL "$BASE/releases/download/v${VERSION}/aegis-v${VERSION}-$1-unknown-linux-musl.tar.gz.sha256" | cut -d' ' -f1)"
    [[ "$sum" =~ ^[0-9a-f]{64}$ ]] || die "no checksum for the $1 archive of v${VERSION}."
    echo "$sum"
}

source="$(source_sum)"
x86_64="$(archive_sum x86_64)"
aarch64="$(archive_sum aarch64)"

for flavour in aegis aegis-bin; do
    sed -i -E "s/^pkgver=.*/pkgver=${VERSION}/; s/^pkgrel=.*/pkgrel=1/; s/^sha256sums=.*/sha256sums=('${source}')/" "$DIR/$flavour/PKGBUILD"
done
sed -i -E "s/^sha256sums_x86_64=.*/sha256sums_x86_64=('${x86_64}')/; s/^sha256sums_aarch64=.*/sha256sums_aarch64=('${aarch64}')/" "$DIR/aegis-bin/PKGBUILD"
echo "Updated contrib/arch/aegis and aegis-bin to ${VERSION}."
