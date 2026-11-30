#!/usr/bin/env bash
# Tests scripts/rotate-changelog.sh against throwaway CHANGELOG files.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/rotate-changelog.sh"
readonly SCRIPT
ROOT="$(mktemp -d)"
ROOT="$(cd "${ROOT}" && pwd -P)"
readonly ROOT
trap 'rm -rf "${ROOT}"' EXIT

failures=0
cases=0
status=0
output=""
file=""

# A fresh CHANGELOG whose Unreleased body is $1.
setup() {
  cases=$((cases + 1))
  file="${ROOT}/case${cases}.md"
  {
    printf '# Changelog\n\n## [Unreleased]\n\n%s\n\n## [0.2.0] - 2026-11-06\n\n- old (#1)\n\n' "$1"
    printf '[Unreleased]: https://example.com/r/compare/v0.2.0...HEAD\n'
    printf '[0.2.0]: https://example.com/r/compare/v0.1.0...v0.2.0\n'
  } >"${file}"
}

run() {
  status=0
  output="$("${SCRIPT}" "$@" 2>&1)" || status=$?
}

check() {
  local name="$1" ok="$2"
  if [[ "${ok}" == "yes" ]]; then
    echo "ok   ${name}"
  else
    echo "FAIL ${name} (status ${status}): ${output}"
    failures=$((failures + 1))
  fi
}

has() { grep -qxF -- "$1" "${file}" && echo yes || echo no; }

setup "- Added a thing (#2, #3)"
run 0.3.0 2026-11-09 "${file}"
check "rotates a filled Unreleased" "$([[ ${status} -eq 0 ]] && echo yes || echo no)"
check "adds the dated heading" "$(has '## [0.3.0] - 2026-11-09')"
check "keeps an empty Unreleased on top" "$(awk '/^## /{print; exit}' "${file}" | grep -qxF '## [Unreleased]' && echo yes || echo no)"
check "puts the entries under the new version" "$(awk '/^## \[0.3.0\]/{f=1} /^## \[0.2.0\]/{f=0} f && /Added a thing/{ok=1} END{print ok ? "yes" : "no"}' "${file}")"
check "moves the Unreleased link" "$(has '[Unreleased]: https://example.com/r/compare/v0.3.0...HEAD')"
check "adds the version link from the previous tag" "$(has '[0.3.0]: https://example.com/r/compare/v0.2.0...v0.3.0')"
check "keeps older sections" "$(has '## [0.2.0] - 2026-11-06')"

setup ""
before="$(cat "${file}")"
run 0.3.0 2026-11-09 "${file}"
check "fails on an empty Unreleased" "$([[ ${status} -ne 0 && ${output} == *empty* ]] && echo yes || echo no)"
check "leaves the file untouched when empty" "$([[ "$(cat "${file}")" == "${before}" ]] && echo yes || echo no)"

setup "<!-- a comment only -->"
run 0.3.0 2026-11-09 "${file}"
check "a comment alone is empty" "$([[ ${status} -ne 0 ]] && echo yes || echo no)"

setup "<!-- TODO(bump): resolve -->
- entry (#2)"
run 0.3.0 2026-11-09 "${file}"
check "fails while TODO(bump) is present" "$([[ ${status} -ne 0 && ${output} == *TODO* ]] && echo yes || echo no)"

setup "- entry (#2)"
run 0.2.0 2026-11-09 "${file}"
check "refuses an existing version" "$([[ ${status} -ne 0 && ${output} == *already* ]] && echo yes || echo no)"

setup "- entry (#2)"
run 1.0 2026-11-09 "${file}"
check "refuses a malformed version" "$([[ ${status} -ne 0 ]] && echo yes || echo no)"
run 0.3.0 09-11-2026 "${file}"
check "refuses a malformed date" "$([[ ${status} -ne 0 ]] && echo yes || echo no)"

setup "- entry (#2)"
sed -i '/^\[Unreleased\]:/d' "${file}"
run 0.3.0 2026-11-09 "${file}"
check "fails without the Unreleased link" "$([[ ${status} -ne 0 && ${output} == *link* ]] && echo yes || echo no)"

setup "- entry (#2)"
run 0.3.0-rc.1 2026-11-09 "${file}"
check "rotates a release candidate" "$([[ ${status} -eq 0 ]] && echo yes || echo no)"
check "adds the release candidate heading" "$(has '## [0.3.0-rc.1] - 2026-11-09')"
check "links the release candidate tag" "$(has '[Unreleased]: https://example.com/r/compare/v0.3.0-rc.1...HEAD')"

# The first release has no previous tag: [Unreleased] links the history.
setup "- entry (#2)"
sed -i -e '/^\[0.2.0\]:/d' -e 's|^\[Unreleased\]:.*|[Unreleased]: https://example.com/r/commits/main|' "${file}"
run 0.1.0 2026-11-09 "${file}"
check "rotates the first release" "$([[ ${status} -eq 0 ]] && echo yes || echo no)"
check "moves the Unreleased link to compare" "$(has '[Unreleased]: https://example.com/r/compare/v0.1.0...HEAD')"
check "links the first tag" "$(has '[0.1.0]: https://example.com/r/releases/tag/v0.1.0')"

# A final release after its release candidates: the rc sections merge into it by heading.
setup_rcs() {
  cases=$((cases + 1))
  file="${ROOT}/case${cases}.md"
  {
    printf '# Changelog\n\n## [Unreleased]\n\n%s\n\n' "$1"
    printf '## [0.3.0-rc.2] - 2026-11-08\n\n### Fixed\n\n- fix two (#6)\n\n### Added\n\n- add two (#5)\n\n'
    printf '## [0.3.0-rc.1] - 2026-11-07\n\n### Added\n\n- add one (#3)\n\n### Fixed\n\n- fix one (#4)\n\n'
    printf '## [0.2.0] - 2026-11-06\n\n- old (#1)\n\n'
    printf '[Unreleased]: https://example.com/r/compare/v0.3.0-rc.2...HEAD\n'
    printf '[0.3.0-rc.2]: https://example.com/r/compare/v0.3.0-rc.1...v0.3.0-rc.2\n'
    printf '[0.3.0-rc.1]: https://example.com/r/compare/v0.2.0...v0.3.0-rc.1\n'
    printf '[0.2.0]: https://example.com/r/compare/v0.1.0...v0.2.0\n'
  } >"${file}"
}
# The lines of the section headed $1 (up to the next version heading or the links), joined by "|".
section() {
  awk -v head="$1" '
    $0 == head { inside = 1; next }
    inside && (/^## \[/ || /^\[[^]]+\]: /) { exit }
    inside && NF { printf "%s%s", sep, $0; sep = "|" }
  ' "${file}"
}

setup_rcs ""
run 0.3.0 2026-11-09 "${file}"
check "releases after candidates with an empty Unreleased" "$([[ ${status} -eq 0 ]] && echo yes || echo no)"
check "merges the candidates by heading, oldest first" "$([[ "$(section '## [0.3.0] - 2026-11-09')" == '### Added|- add one (#3)|- add two (#5)|### Fixed|- fix one (#4)|- fix two (#6)' ]] && echo yes || echo no)"
check "removes the candidate sections" "$(grep -qF '0.3.0-rc' "${file}" && echo no || echo yes)"
check "keeps older sections after a final release" "$(has '## [0.2.0] - 2026-11-06')"
check "links the final release to its tag" "$(has '[0.3.0]: https://example.com/r/releases/tag/v0.3.0')"
check "moves the Unreleased link after a final release" "$(has '[Unreleased]: https://example.com/r/compare/v0.3.0...HEAD')"
check "keeps the older links after a final release" "$(has '[0.2.0]: https://example.com/r/compare/v0.1.0...v0.2.0')"

setup_rcs "### Changed

- change three (#7)

### Added

- add three (#8)"
run 0.3.0 2026-11-09 "${file}"
check "merges Unreleased last and orders headings" "$([[ "$(section '## [0.3.0] - 2026-11-09')" == '### Added|- add one (#3)|- add two (#5)|- add three (#8)|### Changed|- change three (#7)|### Fixed|- fix one (#4)|- fix two (#6)' ]] && echo yes || echo no)"

setup_rcs ""
run 0.3.0-rc.3 2026-11-09 "${file}"
check "an empty Unreleased still blocks a candidate" "$([[ ${status} -ne 0 && ${output} == *empty* ]] && echo yes || echo no)"

setup_rcs ""
run 0.4.0 2026-11-09 "${file}"
check "an empty Unreleased still blocks a version without candidates" "$([[ ${status} -ne 0 && ${output} == *empty* ]] && echo yes || echo no)"

setup_rcs "<!-- TODO(bump): resolve -->
- entry (#2)"
run 0.3.0 2026-11-09 "${file}"
check "a TODO(bump) still blocks the merge" "$([[ ${status} -ne 0 && ${output} == *TODO* ]] && echo yes || echo no)"

setup_rcs "- loose (#9)"
run 0.3.0 2026-11-09 "${file}"
check "keeps the title of the file" "$([[ "$(head -n 1 "${file}")" == '# Changelog' ]] && echo yes || echo no)"
check "puts a bullet without a heading first" "$([[ "$(section '## [0.3.0] - 2026-11-09')" == '- loose (#9)|### Added|'* ]] && echo yes || echo no)"

# Candidates sort by number, not by text, and other versions' candidates stay.
setup_rcs ""
sed -i 's/^## \[0.2.0\] - 2026-11-06/## [0.3.0-rc.10] - 2026-11-08\n\n### Added\n\n- add ten (#10)\n\n## [0.4.0-rc.1] - 2026-11-05\n\n- other (#11)\n\n&/' "${file}"
run 0.3.0 2026-11-09 "${file}"
check "sorts candidates by number" "$([[ "$(section '## [0.3.0] - 2026-11-09')" == '### Added|- add one (#3)|- add two (#5)|- add ten (#10)|'* ]] && echo yes || echo no)"
check "also merges a candidate that follows another section" "$(has '- add ten (#10)')"
check "keeps the candidates of another version" "$(has '## [0.4.0-rc.1] - 2026-11-05')"

# A bullet keeps its blank lines and fences.
setup_rcs '### Changed

- first paragraph

  second paragraph
- fenced

  ```text
  ### not a heading

  still code
  ```'
run 0.3.0 2026-11-09 "${file}"
check "keeps a blank line inside a bullet" "$(grep -qxF '  second paragraph' "${file}" && [[ "$(grep -A1 -xF -- '- first paragraph' "${file}" | tail -n 1)" == '' ]] && echo yes || echo no)"
check "keeps a fence as written" "$(has '  ### not a heading')"
check "keeps the blank line inside a fence" "$([[ "$(grep -A1 -xF -- '  ### not a heading' "${file}" | tail -n 1)" == '' ]] && echo yes || echo no)"

# An unindented fence hides a column-0 heading; blank lines between bullets stay; dots are literal.
setup_rcs '### Changed

```text
### not a heading

code
```

- after the fence (#7)

- after a blank line (#8)'
sed -i 's/^## \[0.2.0\] - 2026-11-06/## [0.3x0-rc.1] - 2026-11-05\n\n- lookalike (#12)\n\n&/' "${file}"
run 0.3.0 2026-11-09 "${file}"
check "keeps a column-0 heading inside a fence" "$([[ "$(grep -A3 -xF '```text' "${file}" | sed -n '2,4p' | tr '\n' '|')" == '### not a heading||code|' ]] && echo yes || echo no)"
check "does not turn a fenced heading into a bucket" "$([[ "$(grep -cxF '### not a heading' "${file}")" == 1 && "$(grep -c '^### Changed$' "${file}")" == 1 ]] && echo yes || echo no)"
check "keeps a blank line between bullets" "$([[ "$(grep -A1 -xF -- '- after the fence (#7)' "${file}" | tail -n 1)" == '' ]] && echo yes || echo no)"
check "treats the dots of the version literally" "$(has '## [0.3x0-rc.1] - 2026-11-05')"

setup_rcs ""
awk '/^### /{skip=1} /^## \[0.2.0\]/{skip=0} !skip' "${file}" >"${file}.tmp" && mv "${file}.tmp" "${file}"
before="$(cat "${file}")"
run 0.3.0 2026-11-09 "${file}"
check "fails when the candidates and Unreleased hold no entries" "$([[ ${status} -ne 0 && ${output} == *nothing* && "$(cat "${file}")" == "${before}" ]] && echo yes || echo no)"

run 0.3.0 2026-11-09 "${ROOT}/missing.md"
check "fails on a missing file" "$([[ ${status} -ne 0 ]] && echo yes || echo no)"

echo "${cases} cases, ${failures} failed checks"
[[ ${failures} -eq 0 ]]
