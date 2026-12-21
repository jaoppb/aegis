#!/usr/bin/env bash
# Check that every Arch controller package installs the dashboard at the AEGIS_WEB_DIR its native unit
# sets (/usr/share/aegis/web), and that the CLI package of aegis-bin, which copies the archive's share/,
# leaves it to the controller package. Reads the package functions of each PKGBUILD without running them.
# Usage: pkgbuild-web-check.sh <arch-dir>
set -euo pipefail

if [[ $# -ne 1 || ! -d "$1" ]]; then
    echo "usage: pkgbuild-web-check.sh <arch-dir>" >&2
    exit 2
fi

# The body of the function $2 of the PKGBUILD $1.
body_of() {
    (
        # shellcheck source=/dev/null
        source "$1"
        declare -f "$2"
    )
}

failed=0
for pkgbuild in "$1"/*/PKGBUILD; do
    base="$(basename "$(dirname "$pkgbuild")")"
    suffix="${base#aegis}"
    controller="$(body_of "$pkgbuild" "package_aegis-controller${suffix}")"
    if ! grep -qF "\"\$pkgdir/usr/share/aegis/web\"" <<<"$controller"; then
        echo "${pkgbuild}: package_aegis-controller${suffix} does not install /usr/share/aegis/web" >&2
        failed=1
    fi
done
cli="$(body_of "$1/aegis-bin/PKGBUILD" package_aegis-bin)"
if ! grep -qF "rm -r \"\$pkgdir/usr/share/aegis\"" <<<"$cli"; then
    echo "$1/aegis-bin/PKGBUILD: package_aegis-bin keeps /usr/share/aegis, which the controller package owns" >&2
    failed=1
fi
exit "$failed"
