#!/usr/bin/env bash
# Tests the version ordering rules of scripts/bump-version.sh (always with --dry-run) against
# throwaway repositories: a bare `origin` and a clone, with stub `cargo` and `gh` programs.
set -euo pipefail

# Git hooks (Lefthook's pre-push hook) export GIT_DIR, GIT_INDEX_FILE and
# friends, which would point every git command below at the repository being pushed.
# shellcheck disable=SC2046 # word splitting is intended: one name per variable
unset $(git rev-parse --local-env-vars)

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/bump-version.sh"
readonly SCRIPT
# Two assignments: a failed mktemp must stop the script before the trap below can
# remove anything (`cd ""` succeeds in bash 5.2 and would leave ROOT as the cwd).
ROOT="$(mktemp -d)"
ROOT="$(cd "${ROOT}" && pwd -P)"
readonly ROOT
trap 'rm -rf "${ROOT}"' EXIT

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

# Stubs: `cargo metadata` reports the version in ./Cargo.toml; `gh` is always authenticated.
mkdir -p "${ROOT}/bin"
cat >"${ROOT}/bin/cargo" <<'STUB'
#!/usr/bin/env bash
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)"
printf '{"packages":[{"version":"%s"}]}\n' "${version}"
STUB
printf '#!/usr/bin/env bash\nexit 0\n' >"${ROOT}/bin/gh"
chmod +x "${ROOT}/bin/cargo" "${ROOT}/bin/gh"
export PATH="${ROOT}/bin:${PATH}"
export ALLOW_NON_MAIN=1

failures=0
cases=0
status=0
out=""

# A fresh origin and clone per case, at workspace version $1, with a changelog to rotate;
# the clone is the working directory. Extra arguments are tags created on origin.
setup() {
  local version="$1" tag dir="${ROOT}/case${cases}"
  shift
  git init --quiet --bare --initial-branch=main "${dir}/origin.git"
  git clone --quiet "${dir}/origin.git" "${dir}/work" 2>/dev/null
  cd "${dir}/work"
  # Never run a case against any repository but this throwaway clone.
  [[ "$(git rev-parse --absolute-git-dir)" == "${dir}/work/.git" ]] || {
    echo "bump-version.test.sh: git resolves outside ${dir}/work; aborting" >&2
    exit 1
  }
  printf '[workspace.package]\nversion = "%s"\n' "${version}" >Cargo.toml
  printf '# Changelog\n\n## [Unreleased]\n\n- Something changed.\n\n[Unreleased]: https://example.com/compare/HEAD\n' >CHANGELOG.md
  git add Cargo.toml CHANGELOG.md
  git commit --quiet -m "version ${version}"
  git push --quiet origin HEAD:main
  for tag in "$@"; do
    git tag "${tag}"
    git push --quiet origin "${tag}"
  done
}

# Runs a dry-run bump to $2 in a case whose workspace is at $1 (the tags that follow exist on
# origin); sets `status` and `out`.
run() {
  local current="$1" target="$2"
  shift 2
  cases=$((cases + 1))
  setup "${current}" "$@"
  status=0
  out="$("${SCRIPT}" "${target}" --issue 1 --dry-run 2>&1)" || status=$?
}

# Expects the bump to $2 from $1 to be allowed.
allowed() {
  local name="$1"
  shift
  run "$@"
  if [[ ${status} -eq 0 && ${out} == *"Version: $1 -> $2"* ]]; then
    echo "ok   ${name}"
  else
    echo "FAIL ${name} (status ${status}): ${out}"
    failures=$((failures + 1))
  fi
}

# Expects the bump to be refused with a message containing $2 (the arguments of run follow).
refused() {
  local name="$1" message="$2"
  shift 2
  run "$@"
  if [[ ${status} -ne 0 && ${out} == *"${message}"* ]]; then
    echo "ok   ${name}"
  else
    echo "FAIL ${name} (status ${status}): ${out}"
    failures=$((failures + 1))
  fi
}

allowed "a release candidate of the unreleased current version is allowed" 0.1.0 0.1.0-rc.1
allowed "a later release candidate of an unreleased current version is allowed" 0.1.0 0.1.0-rc.2
allowed "a release candidate is allowed while only other versions are tagged" 0.1.0 0.1.0-rc.1 v0.0.9
allowed "a plain increase is still allowed" 0.1.0 0.2.0
allowed "the first release at the current version is still allowed" 0.1.0 0.1.0
refused "a release candidate of an already tagged version is refused" "must be greater" 0.1.0 0.1.0-rc.1 v0.1.0
refused "a release candidate of another version than the current one is refused" "must be greater" 0.1.0 0.0.9-rc.1
refused "a lower release candidate of a release candidate is refused" "must be greater" 0.1.0-rc.2 0.1.0-rc.1
refused "a lower version is refused" "must be greater" 0.2.0 0.1.0
refused "the final release below a later release candidate is refused" "must be greater" 0.2.0-rc.1 0.1.0

# The final release after its candidates: an empty Unreleased is fine and the dry-run shows the merge.
cases=$((cases + 1))
setup 0.1.0-rc.2
printf '# Changelog\n\n## [Unreleased]\n\n## [0.1.0-rc.2] - 2026-11-02\n\n### Fixed\n\n- fix two (#2)\n\n## [0.1.0-rc.1] - 2026-11-01\n\n### Added\n\n- add one (#1)\n\n[Unreleased]: https://example.com/compare/v0.1.0-rc.2...HEAD\n[0.1.0-rc.2]: https://example.com/compare/v0.1.0-rc.1...v0.1.0-rc.2\n[0.1.0-rc.1]: https://example.com/releases/tag/v0.1.0-rc.1\n' >CHANGELOG.md
git commit --quiet -am "changelog with candidates"
git push --quiet origin HEAD:main
status=0
out="$("${SCRIPT}" 0.1.0 --issue 1 --dry-run 2>&1)" || status=$?
if [[ ${status} -eq 0 && ${out} == *"- add one (#1)"* && ${out} == *"- fix two (#2)"* && "${out#*Release notes of}" != *"0.1.0-rc"* ]]; then
  echo "ok   the final release after candidates succeeds and shows the merged notes"
else
  echo "FAIL the final release after candidates succeeds and shows the merged notes (status ${status}): ${out}"
  failures=$((failures + 1))
fi

# A plain release with an empty Unreleased and no candidates is still refused.
cases=$((cases + 1))
setup 0.1.0 v0.1.0
printf '# Changelog\n\n## [Unreleased]\n\n[Unreleased]: https://example.com/compare/v0.1.0...HEAD\n' >CHANGELOG.md
git commit --quiet -am "empty changelog"
git push --quiet origin HEAD:main
status=0
out="$("${SCRIPT}" 0.2.0 --issue 1 --dry-run 2>&1)" || status=$?
if [[ ${status} -ne 0 && ${out} == *"Unreleased is empty"* ]]; then
  echo "ok   a plain release with an empty Unreleased is refused"
else
  echo "FAIL a plain release with an empty Unreleased is refused (status ${status}): ${out}"
  failures=$((failures + 1))
fi

# An unreachable origin must abort instead of letting the release candidate through.
cases=$((cases + 1))
setup 0.1.0
git remote set-url origin "${ROOT}/missing.git"
status=0
out="$("${SCRIPT}" 0.1.0-rc.1 --issue 1 --dry-run 2>&1)" || status=$?
if [[ ${status} -ne 0 && ${out} == *"Could not check origin"* ]]; then
  echo "ok   an unreachable origin aborts a release candidate"
else
  echo "FAIL an unreachable origin aborts a release candidate (status ${status}): ${out}"
  failures=$((failures + 1))
fi

[[ ${failures} -eq 0 ]]
