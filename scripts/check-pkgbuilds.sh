#!/usr/bin/env bash
# Checks the Arch PKGBUILDs in contrib/arch/ offline: bash syntax and a parse by makepkg.
# Skipped, successfully, where makepkg is absent (it is not part of the devShell).
set -euo pipefail

DIR="$(cd "$(dirname "$0")/../contrib/arch" && pwd)"
if ! command -v makepkg >/dev/null; then
    echo "makepkg not found: skipping the PKGBUILD check."
    exit 0
fi
for pkgbuild in "$DIR"/*/PKGBUILD; do
    bash -n "$pkgbuild"
    (cd "$(dirname "$pkgbuild")" && makepkg --printsrcinfo >/dev/null)
    echo "ok: $pkgbuild"
done
