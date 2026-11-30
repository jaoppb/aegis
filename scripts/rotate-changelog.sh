#!/usr/bin/env bash
# Move the CHANGELOG "Unreleased" section under a new version heading.
#
# Usage: rotate-changelog.sh <X.Y.Z> <YYYY-MM-DD> [file]   (file defaults to CHANGELOG.md)
#
# Fails, leaving the file untouched, when Unreleased is missing or empty, still has a
# TODO(bump) marker, or the version already has a section. Also moves the compare links:
# `[Unreleased]` now compares from the new tag and `[X.Y.Z]` compares from the previous one (or links its tag for the first release).
#
# A final X.Y.Z whose file has X.Y.Z-rc.N sections is a release after its candidates: the new
# section holds the bullets of those sections (oldest first) and of Unreleased (last), merged under
# one Keep a Changelog heading each (Added, Changed, Deprecated, Removed, Fixed, Security, then any
# other in order of appearance), copied as they are. The candidate sections and their links are
# removed, `[X.Y.Z]` links its tag, and an empty Unreleased is allowed in that case only.
set -euo pipefail

die() {
    echo "Error: $*" >&2
    exit 1
}

[ $# -ge 2 ] && [ $# -le 3 ] || die "Usage: $0 <X.Y.Z> <YYYY-MM-DD> [file]"
VERSION="$1"
DATE="$2"
FILE="${3:-CHANGELOG.md}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] || die "'$VERSION' is not X.Y.Z or X.Y.Z-rc.N."
[[ "$DATE" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || die "'$DATE' is not YYYY-MM-DD."
[ -f "$FILE" ] || die "$FILE not found."

grep -qxF "## [Unreleased]" "$FILE" || die "$FILE has no '## [Unreleased]' heading."
if grep -qE "^## \\[$VERSION\\]" "$FILE"; then
    die "$FILE already has a section for $VERSION."
fi

# The Unreleased body: everything between its heading and the next version heading or link block.
body="$(awk '
    /^## \[Unreleased\]$/ { inside = 1; next }
    inside && (/^## \[/ || /^\[[^]]+\]: /) { exit }
    inside { print }
' "$FILE")"
if grep -qF "TODO(bump)" <<<"$body"; then
    die "Unreleased still has a TODO(bump) marker: resolve it first."
fi
# A final release after its candidates merges their sections into its own.
MERGE=0
VERSION_RE="${VERSION//./\\.}"
if [[ "$VERSION" != *-rc.* ]] && grep -qE "^## \\[$VERSION_RE-rc\\.[0-9]+\\]" "$FILE"; then
    MERGE=1
fi
# Content is anything but blank lines and one-line HTML comments.
if [ "$MERGE" = "0" ] && ! grep -qvE '^[[:space:]]*$|^[[:space:]]*<!--.*-->[[:space:]]*$' <<<"$body"; then
    die "Unreleased is empty: nothing to release."
fi

# Before the first release `[Unreleased]` links the history (`<repo>/commits/main`); after it,
# `<repo>/compare/vX.Y.Z...HEAD`. The first version links its tag instead of a comparison.
previous="$(sed -nE 's|^\[Unreleased\]: .*/compare/v([0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?)\.\.\.HEAD$|\1|p' "$FILE")"
repo_url="$(sed -nE 's|^\[Unreleased\]: (.*)/(compare/.*\|commits/main)$|\1|p' "$FILE")"
[ -n "$repo_url" ] || die "$FILE has no '[Unreleased]: <repo>/commits/main' or '[Unreleased]: <repo>/compare/vX.Y.Z...HEAD' link."

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
if [ "$MERGE" = "1" ]; then
    # One read: the candidate sections (wherever they sit) and Unreleased fill buckets by candidate
    # number, Unreleased last; every other line is kept, and the merged section is written in place of
    # Unreleased at the end. Blank lines inside a bucket are kept, so a bullet stays as written.
    merge_status=0
    VERSION_RE="$VERSION_RE" awk -v version="$VERSION" -v date="$DATE" -v url="$repo_url" '
        function bucket(h) {
            if (!(h in known)) { known[h] = 1; heads[++nheads] = h }
        }
        function emit(h,    o, text, kept) {
            for (o = 1; o <= norders; o++) {
                text = body[order[o], h]
                if (text == "") continue
                if (!kept && h != "") { merged = merged "### " h "\n\n" }
                kept = 1
                merged = merged text
            }
            if (kept) merged = merged "\n"
        }
        function sort_orders(    i, j, tmp) {
            for (i = 2; i <= norders; i++)
                for (j = i; j > 1 && order[j - 1] > order[j]; j--) {
                    tmp = order[j]; order[j] = order[j - 1]; order[j - 1] = tmp
                }
        }
        function build(    i, j, std) {
            sort_orders()
            split("Added Changed Deprecated Removed Fixed Security", std, " ")
            emit("")
            for (i = 1; i <= 6; i++) if (std[i] in known) emit(std[i])
            for (j = 1; j <= nheads; j++) {
                for (i = 1; i <= 6; i++) if (heads[j] == std[i]) break
                if (i > 6) emit(heads[j])
            }
        }
        function keep(text) { lines[++count] = text }
        function add(text) {
            if (!((n) in seenorder)) { seenorder[n] = 1; order[++norders] = n }
            body[n, head] = body[n, head] pending text "\n"
            pending = ""
        }
        function collect(    comment) {
            comment = /^[[:space:]]*<!--.*-->[[:space:]]*$/
            if (fenced) { fenced = ($0 !~ /^[[:space:]]*(```|~~~)/); add($0); return }
            if (/^### /) { head = substr($0, 5); bucket(head); pending = ""; return }
            if (comment) return
            if (/^[[:space:]]*$/) { if (body[n, head] != "") pending = pending "\n"; return }
            fenced = ($0 ~ /^[[:space:]]*(```|~~~)/)
            add($0)
        }
        BEGIN { rc = "^## \\[" ENVIRON["VERSION_RE"] "-rc\\.[0-9]+\\]" }
        /^## \[Unreleased\]$/ { cur = "sect"; n = 1000000; head = ""; fenced = 0; pending = ""; keep("@@MERGED@@"); next }
        $0 ~ rc {
            cur = "sect"; head = ""; fenced = 0; pending = ""
            n = $0; sub(/^.*-rc\./, "", n); sub(/\].*$/, "", n); n += 0
            next
        }
        /^## \[/ { cur = "other" }
        /^\[[^]]+\]: / { cur = "links" }
        cur == "sect" { collect(); next }
        $0 ~ "^\\[" ENVIRON["VERSION_RE"] "-rc\\.[0-9]+\\]: " { next }
        /^\[Unreleased\]: / {
            keep("[Unreleased]: " url "/compare/v" version "...HEAD")
            keep("[" version "]: " url "/releases/tag/v" version)
            next
        }
        { keep($0) }
        END {
            build()
            if (merged == "") exit 3
            for (i = 1; i <= count; i++) {
                if (lines[i] != "@@MERGED@@") { print lines[i]; continue }
                print "## [Unreleased]\n\n## [" version "] - " date "\n"
                printf "%s", merged
            }
        }
    ' "$FILE" >"$tmp" || merge_status=$?
    [ "$merge_status" != "3" ] || die "The release candidate sections and Unreleased of $FILE hold no entries: nothing to release."
    [ "$merge_status" = "0" ] || die "Merging the release candidate sections of $FILE failed (awk exited with status $merge_status)."
    cat "$tmp" >"$FILE"
    exit 0
fi

awk -v version="$VERSION" -v date="$DATE" -v previous="$previous" -v url="$repo_url" '
    /^## \[Unreleased\]$/ { print; print ""; print "## [" version "] - " date; next }
    /^\[Unreleased\]: / {
        print "[Unreleased]: " url "/compare/v" version "...HEAD"
        if (previous == "") print "[" version "]: " url "/releases/tag/v" version
        else print "[" version "]: " url "/compare/v" previous "...v" version
        next
    }
    { print }
' "$FILE" >"$tmp"
cat "$tmp" >"$FILE" # keep the file's mode and ownership
