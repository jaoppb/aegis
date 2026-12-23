set shell := ["bash", "-euo", "pipefail", "-c"]

# Recipes run only inside the flake devShell (`nix develop`, or direnv with `.envrc`), so local runs
# and CI use the same toolchain, pinned by flake.lock and rust-toolchain.toml. `eager` makes just
# evaluate this guard before any recipe, new ones included; `just --list` still works anywhere.
# flake.nix sets AEGIS_DEVSHELL.
eager _devshell := if env("AEGIS_DEVSHELL", "") == "" { error("run just inside the flake devShell: 'nix develop -c just <recipe>', or enter it with 'nix develop' or 'direnv allow'") } else { "" }

# Show the available recipes.
default:
    @just --list

# Install the git hooks.
setup:
    lefthook install

# Format Rust and Markdown in place.
fmt:
    cargo fmt --all
    rumdl fmt .

# Fail if Rust or Markdown is not formatted.
fmt-check:
    cargo fmt --all --check
    rumdl check .

# Lint the workspace with Clippy; warnings are errors. The controller's `dashboard` feature is off, so no web build is needed (`just dashboard-check` covers it).
lint:
    cargo clippy --workspace --all-targets --no-default-features -- -D warnings

# Run the test suite, without the controller's `dashboard` feature, with TMPDIR on a fresh directory; the run fails when a test leaves an aegis-* entry in it (scripts/test-tmpdir.sh).
test:
    scripts/test-tmpdir.sh cargo nextest run --workspace --no-default-features --no-tests=pass

# Regenerate docs/openapi/controller-v1.json from the code (the drift test fails while it is stale).
openapi:
    cargo nextest run -p aegis-gitops-adapters --all-features --run-ignored only -E 'binary(openapi) and test(write_the_document)'

# Write web/src/api/v1.d.ts, the TypeScript types of the controller API, from docs/openapi/controller-v1.json (needs network the first time, for `pnpm install`). The generator is its own pnpm project, web/tools/api-types, because it needs TypeScript 6's compiler API and web/ is on TypeScript 7 (#360). After a rebase that changed the document, run `just openapi` first.
api-types:
    pnpm --dir web/tools/api-types install --frozen-lockfile
    pnpm --dir web/tools/api-types exec openapi-typescript ../../../docs/openapi/controller-v1.json --output ../../src/api/v1.d.ts

# Check the dashboard (web/): the strict Biome profile, the TypeScript 7 type check, the tokens against the Figma snapshot, the Vitest suite (Testing Library and axe) and the production build (needs network the first time, for `pnpm install`).
web-check:
    pnpm --dir web install --frozen-lockfile
    pnpm --dir web exec biome ci .
    pnpm --dir web exec tsc --noEmit
    pnpm --dir web tokens:check
    pnpm --dir web exec vitest run
    pnpm --dir web build

# Check the dashboard's layout in Chromium at phone, tablet and desktop widths (web/layout/, Playwright; the browser is the devShell's, needs network the first time, for `pnpm install`).
web-layout-check:
    pnpm --dir web install --frozen-lockfile
    pnpm --dir web exec playwright test

# Lint and test the controller with its `dashboard` feature, embedding a fresh build of web/ (needs network the first time, for `pnpm install`).
dashboard-check:
    #!/usr/bin/env bash
    set -euo pipefail
    pnpm --dir web install --frozen-lockfile
    pnpm --dir web build
    export AEGIS_DASHBOARD_DIST="$PWD/web/dist"
    cargo clippy -p aegis-gitops-controller --all-targets -- -D warnings
    scripts/test-tmpdir.sh cargo nextest run -p aegis-gitops-controller

# Build the crates the controller needs from their `cargo package` files with no node or pnpm on PATH, as `cargo install` does from crates.io: web/dist is staged into the controller crate the way the release does it (needs network for `pnpm install` and the crates.io index).
package-check:
    scripts/package-check.sh

# Build the dashboard's files the way the packages do (`nix build .#aegis-web`, needs network for the pnpm store), so a `web/pnpm-lock.yaml` change that left the Nix dependency hash stale fails here and not in the release. To refresh it, set `hash` of `pnpmDeps` in flake.nix to `lib.fakeHash`, run this recipe and copy the `got:` hash it prints.
web-nix-check:
    nix build .#aegis-web --no-link --print-build-logs

# Fail when web/src/api/v1.d.ts is not what `just api-types` writes from the document (needs network for `pnpm install`; run `just api-types` to fix).
api-types-check:
    #!/usr/bin/env bash
    set -euo pipefail
    pnpm --dir web/tools/api-types install --frozen-lockfile
    out=$(mktemp)
    trap 'rm -f "$out"' EXIT
    pnpm --dir web/tools/api-types exec openapi-typescript ../../../docs/openapi/controller-v1.json --output "$out"
    diff -u web/src/api/v1.d.ts "$out" || { echo "web/src/api/v1.d.ts is stale: run 'just api-types' and commit it" >&2; exit 1; }

# Run the tests that need a Docker daemon: the agent's self-upgrade against real containers (ignored by `just test`).
docker-test:
    cargo nextest run -p aegis-gitops-adapters --all-features --run-ignored only -E 'binary(docker_upgrade)'

# Fail if a crate breaks the layering in arch-lint.toml or a structural rule of AGENTS.md section 5.
arch-check:
    cargo test -p aegis-architecture-tests

# Run a command that writes to a container registry, retrying a failure with a backoff (scripts/registry-retry.sh; DRY_RUN=true only prints it). release.yml runs it in `devShells.release`.
[positional-arguments]
registry-retry *command:
    scripts/registry-retry.sh "$@"

# Lint the GitHub workflows and release scripts (with their tests).
workflows-check:
    actionlint
    scripts/release-flow-check.sh
    shellcheck scripts/*.sh scripts/tests/*.sh
    for t in scripts/tests/*.test.sh; do "$t"; done

# Verify the systemd units under contrib/systemd with `systemd-analyze verify`, in a scratch root that holds stand-ins for the programs and units they name.
units-check:
    scripts/units-check.sh contrib/systemd

# Fail on a banned crate, a disallowed license, an unknown source or a duplicate crate version (deny.toml; no advisory database fetch).
deny:
    cargo deny check bans licenses sources

# Fail on a RustSec advisory against a locked dependency (needs network for the advisory database).
deny-advisories:
    cargo deny check advisories

# Check the Arch PKGBUILDs declared in tools.toml offline (their lines, bash syntax and `makepkg --printsrcinfo`).
pkgbuild-check:
    tools release arch check

# Point the Arch PKGBUILDs at a published release (X.Y.Z) and refresh their checksums (needs network): a step after the release is published.
arch-update version:
    tools release arch update {{version}}

# Publish the Arch PKGBUILDs at a release (X.Y.Z) to the AUR once their pull request is merged (needs AUR_SSH_KEY in the environment); `--dry-run` shows the diffs and pushes nothing.
arch-publish version *flags:
    tools release arch publish {{version}} {{flags}}

# Open (or refresh) the pull request that carries the PKGBUILD update of a published release (X.Y.Z); run by release.yml after `just arch-publish`, needs git and gh authenticated.
arch-pr version:
    scripts/open-arch-pr.sh {{version}}

# Run every check that needs no network: format, lint, workflow lint, dependency policy, architecture rules and tests.
check-offline: fmt-check lint workflows-check units-check deny arch-check test

# Build every release artifact the way release.yml does: the static musl binaries and the controller and agent images (each image is also streamed once), for the host architecture (needs nix, and network for the Nix caches and crate sources).
build-release:
    #!/usr/bin/env bash
    set -euo pipefail
    for package in aegis aegis-controller aegis-agent aegis-controller-image aegis-agent-image; do
        out=$(nix build ".#${package}" --no-link --print-build-logs --print-out-paths)
        # An image package is a script that streams the tarball: run it, as release.yml does.
        case "$package" in *-image) "$out" >/dev/null ;; esac
        # The binaries must stay static: a dynamic one would still compile.
        case "$package" in *-image) ;; *) file -b -L "$out/bin/$package" | grep -qE '(statically|static-pie) linked' || { echo "$package is not statically linked" >&2; exit 1; } ;; esac
    done
    # The aegis package carries the generated shell completions and man pages (Nix gzips the pages).
    out=$(nix build .#aegis --no-link --print-out-paths)
    for file in share/bash-completion/completions/aegis share/zsh/site-functions/_aegis share/fish/vendor_completions.d/aegis.fish share/man/man1/aegis.1.gz share/man/man1/aegis-sync.1.gz; do
        [ -s "$out/$file" ] || { echo "aegis lacks $file" >&2; exit 1; }
    done
    # Archive the binaries as release.yml does, so a broken [release.package] fails here.
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    for package in aegis aegis-controller aegis-agent; do
        nix build ".#${package}" --out-link "$work/result-${package}"
    done
    cp LICENSE README.md tools.toml "$work/"
    version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"$/\1/p}' Cargo.toml)
    (cd "$work" && tools release package "v${version}" "$(uname -m)-unknown-linux-musl" dist)
    archive="$work/dist/aegis-v${version}-$(uname -m)-unknown-linux-musl.tar.gz"
    listing=$(tar -tzf "$archive")
    for file in aegis aegis-controller aegis-agent share/man/man1/aegis.1.gz; do
        grep -qE "^[^/]+/${file}$" <<<"$listing" || { echo "the archive lacks $file" >&2; exit 1; }
    done

# Fail on unpinned or mismatched action references (reads action versions through `gh`, so it needs network).
actions-check:
    tools actions check

# Fail when an image Aegis pins (the tailscale and caddy sidecars) does not resolve on its registry (`docker manifest inspect`: needs network, no daemon).
images-check:
    cargo nextest run -p aegis-gitops-adapters --test pinned_images --run-ignored only

# Fail when ssh cannot run inside the controller or agent image (builds and loads both: needs nix and a Docker daemon; after `build-release` the builds are cache hits).
images-ssh-check:
    cargo nextest run -p aegis-gitops-adapters --test image_ssh --run-ignored only

# Run every check: `check-offline` plus the audits that need network.
check: check-offline actions-check deny-advisories images-check release-check publish-check api-types-check web-check web-nix-check dashboard-check package-check

# Audit the live GitHub repository settings, labels and milestones against tools.toml. A token without push access cannot read the merge settings: leave them out with `--skip settings`.
repo-check *args:
    tools repo check {{ args }}

# Reconcile only the live milestones with tools.toml: Tag Release runs it after a stable tag, to close the released version's milestone. Changes GitHub milestones.
milestones-sync:
    tools repo milestones sync

# Fail when the change since `base` touches crates/, action.yml, .github/actions/ or .github/workflows/ without CHANGELOG.md (waived by the skip-changelog label in `labels`, comma-separated).
changelog-check base labels="":
    #!/usr/bin/env bash
    export BASE={{ quote(base) }} LABELS={{ quote(labels) }}
    set -euo pipefail
    tools changelog check --base "$BASE" --labels "$LABELS" --skip-label skip-changelog --changelog CHANGELOG.md --watch crates/ --watch action.yml --watch .github/actions/ --watch .github/workflows/

# Fail when docs/openapi/controller-v1.json has a breaking change against `base` (such as origin/main), unless `labels` (comma-separated) has api-breaking.
openapi-breaking-check base labels="":
    scripts/openapi-breaking-check.sh {{ quote(base) }} {{ quote(labels) }}

# Audit open issues against the workflow rules (needs `gh` auth).
issues-check:
    tools issues check

# Apply tools.toml to the live repository. Changes GitHub settings and deletes deprecated labels.
repo-sync:
    tools repo sync

# Print the planned Project Status moves without writing (exits 1 when there are any).
project-cards-check:
    tools project cards check

# Write the planned Project Status moves (needs a token with Projects write).
project-cards-sync:
    tools project cards sync

# Fail when a live ruleset differs from its file under .github/rulesets/ (needs `gh` auth with admin read).
ruleset-check:
    #!/usr/bin/env bash
    set -euo pipefail
    repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
    norm='{name, target, enforcement, conditions, bypass_actors, rules} | walk(if type == "array" then sort_by(tostring) else . end)'
    list=$(gh api "repos/$repo/rulesets")
    status=0
    for file in .github/rulesets/*.json; do
        name=$(jq -r .name "$file")
        id=$(jq -r --arg name "$name" '.[] | select(.name == $name) | .id' <<<"$list")
        if [ -z "$id" ]; then echo "no ruleset named $name on $repo"; status=1; continue; fi
        live=$(gh api "repos/$repo/rulesets/$id" | jq -S "$norm")
        want=$(jq -S "$norm" "$file")
        if [ "$live" != "$want" ]; then
            diff <(echo "$want") <(echo "$live") || true
            echo "live ruleset $name differs from $file"
            status=1
        else
            echo "ruleset $name matches $file"
        fi
    done
    exit "$status"

# Create or update every ruleset under .github/rulesets/. Changes how pull requests merge and who may create release tags.
ruleset-apply:
    #!/usr/bin/env bash
    set -euo pipefail
    repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
    for file in .github/rulesets/*.json; do
        if jq -e '.bypass_actors[]? | select(.actor_id == 0)' "$file" >/dev/null; then
            echo "$file has a bypass actor with actor_id 0: set the release GitHub App id first"
            exit 1
        fi
    done
    list=$(gh api "repos/$repo/rulesets")
    for file in .github/rulesets/*.json; do
        name=$(jq -r .name "$file")
        id=$(jq -r --arg name "$name" '.[] | select(.name == $name) | .id' <<<"$list")
        if [ -n "$id" ]; then method=PUT; url="repos/$repo/rulesets/$id"; else method=POST; url="repos/$repo/rulesets"; fi
        gh api --method "$method" "$url" --input "$file" --silent
        echo "ruleset $name applied to $repo"
    done

# File (or reuse) the issue a version bump is made for, same targets as release-bump: `just release-issue minor [--rc] [--dry-run]`. Writes to GitHub.
release-issue target *args:
    tools release issue {{ target }} {{ args }}

# Open a pull request that bumps the workspace version (major, minor, patch, rc, final, X.Y.Z or X.Y.Z-rc.N): `just release-bump minor --issue 90 [--rc] [--dry-run]`.
release-bump target *args:
    tools release bump {{ target }} {{ args }}

# Print the workspace version, its release tag and whether origin has the tag (needs network): proves the [release] table of tools.toml loads.
release-check:
    tools release check

# Package every publishable crate in dependency order without uploading (needs network: it reads the crates.io index).
publish-check:
    cargo publish --workspace --dry-run --locked --no-verify
