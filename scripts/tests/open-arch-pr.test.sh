#!/usr/bin/env bash
# Tests scripts/open-arch-pr.sh with a throwaway repository and a fake gh.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/open-arch-pr.sh"
readonly SCRIPT

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
mkdir "${work}/bin"
cat >"${work}/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "gh $*" >>"${GH_LOG}"
[[ "$1 $2" == "pr list" ]] && echo "${OPEN_PR:-}"
exit 0
GH
chmod +x "${work}/bin/gh"
export GH_LOG="${work}/gh.log" PATH="${work}/bin:${PATH}"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t

git init -q --bare "${work}/remote.git"
git init -q -b main "${work}/repo"
cd "${work}/repo"
git remote add origin "${work}/remote.git"
mkdir -p contrib/arch
echo "pkgver=0.1.0" >contrib/arch/PKGBUILD
git add . && git commit -qm init

failures=0
check() {
    if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}

: >"${GH_LOG}"
"${SCRIPT}" 0.2.0 >/dev/null
check "an unchanged tree opens nothing" "[[ ! -s ${GH_LOG} ]]"

echo "pkgver=0.2.0" >contrib/arch/PKGBUILD
"${SCRIPT}" 0.2.0 >/dev/null
check "a change pushes the bot branch" "git --git-dir=${work}/remote.git rev-parse -q --verify chore/arch-0.2.0 >/dev/null"
check "a change opens one labelled pull request" "grep -c 'pr create.*--label skip-changelog' ${GH_LOG} | grep -qx 1"

: >"${GH_LOG}"
git switch -q main
echo "pkgver=0.2.0" >contrib/arch/PKGBUILD
OPEN_PR=7 "${SCRIPT}" 0.2.0 >/dev/null
check "a rerun leaves the open pull request in place" "! grep -q 'pr create' ${GH_LOG}"

check "a release candidate is refused" "! ${SCRIPT} 0.2.0-rc.1 2>/dev/null"

[[ ${failures} -eq 0 ]]
