# Installing Aegis on Arch Linux

`contrib/arch/` holds three PKGBUILDs for the AUR. Each one is split into three packages, so a host installs only the roles it runs:

| Package | Installs |
|---------|----------|
| `aegis` | the `aegis` CLI, its shell completions and man pages |
| `aegis-agent` | `aegis-agent`, its two systemd units, `agent.env.example`, the user `aegis` (in the `docker` group) and `/var/lib/aegis` |
| `aegis-controller` | `aegis-controller`, its two systemd units and `controller.env.example`; the binary embeds the [dashboard](controller.md#dashboard) |

| PKGBUILD | Packages | Source |
|----------|----------|--------|
| `contrib/arch/aegis-bin` | `aegis-bin`, `aegis-agent-bin`, `aegis-controller-bin` | the static musl binaries of a release (x86_64 and aarch64) |
| `contrib/arch/aegis` | `aegis`, `aegis-agent`, `aegis-controller` | the source tarball of a release, built with `cargo` (after the dashboard it embeds, with `pnpm`) |
| `contrib/arch/aegis-git` | `aegis-git`, `aegis-agent-git`, `aegis-controller-git` | the head of `main`, built with `cargo` (after the dashboard it embeds, with `pnpm`) |

The three flavours provide and conflict with each other: install one flavour of a role at a time.

## Install

```sh
git clone https://github.com/jaoppb/aegis && cd aegis/contrib/arch/aegis-bin
makepkg -si
```

`makepkg` builds the packages of the PKGBUILD; install the ones you need with `pacman -U` instead of `-i` to pick roles. For a clean build use `extra-x86_64-build` from `devtools`.

A package installs the units of [systemd.md](systemd.md) under `/usr/lib/systemd/system` and enables none of them. Pick the container or the native variant of a role, copy its env example from `/usr/share/doc/<package>/` to `/etc/aegis/`, mode `0600`, and follow [systemd.md](systemd.md#install) from its step 2. The native agent needs `docker`, `docker-compose`, `sops`, `tailscale` and `git`, which the package depends on.

## Releasing

The PKGBUILDs of `aegis` and `aegis-bin` name the release in `pkgver` and its checksums. The version bump of a stable release (`just release-bump`) already writes `pkgver` and `pkgrel=1` in its commit, and the checksums follow once the release exists. Until the pull request of step 4 is merged, `main` names the new version with the previous checksums, so `makepkg` fails its checksum check there; the AUR is not affected. A release candidate changes no PKGBUILD. When a stable release is published (its archives and `.sha256` files are on the GitHub release), the `arch-pkgbuilds` job of `release.yml` runs, with no manual step:

1. `just arch-update X.Y.Z` sets `pkgver` and `pkgrel=1` (already there after the bump) and writes the checksums of the source tarball and the archives;
2. `just pkgbuild-check` checks the result;
3. `just arch-publish X.Y.Z` (`tools release arch publish`) pushes `aegis` and `aegis-bin` to the AUR with a regenerated `.SRCINFO`, using the `AUR_SSH_KEY` secret of the `release` environment (never printed);
4. `just arch-pr X.Y.Z` opens a `chore/arch-X.Y.Z` pull request with the checksums, which brings `main` in line with the AUR. It is opened with the release GitHub App token, so the required checks run on it. Merge it.

A release candidate gets no PKGBUILD, no publish and no pull request. A failed push is retried by re-running the `arch-pkgbuilds` job or running `release.yml` again with `workflow_dispatch` and the existing tag: the update, the AUR publish (an unchanged package is not pushed again) and the pull request are all idempotent. A rerun takes the publish tooling from `main`, so a fix to it needs no new version.

Do not dispatch `release.yml` again for a release older than 0.5.0 without care: its `arch-pkgbuilds` job takes the PKGBUILDs from `main`, which no longer install the dashboard's files, so those controller packages would have no dashboard (their binaries do not embed it).

A pull request that touches the release flow runs the same workflow as a rehearsal, whose `rehearsal` job checks the PKGBUILDs and previews the AUR publish with `--dry-run` (it shows each diff and pushes nothing, with no key).

### One-time setup (by the maintainer)

Nothing here is applied by the workflow or by a pull request:

1. Create an AUR account and an SSH key for it (`ssh-keygen -t ed25519 -f ~/.ssh/aur`), and add the public key to the account.
2. Claim the package names: push `aegis` and `aegis-bin` once by hand (`git clone ssh://aur@aur.archlinux.org/aegis.git`, copy the PKGBUILD, `makepkg --printsrcinfo > .SRCINFO`, commit, push), so the account is their maintainer.
3. Add the private key as the secret `AUR_SSH_KEY` of the `release` environment (limited to `main`, like the App secrets).
4. Publish `aegis-git` once by hand the same way. It follows the head of `main` through its `pkgver()`, needs no update per release and is never published by the workflow.

To publish by hand (for example after a failed job), run `just arch-update X.Y.Z`, then `AUR_SSH_KEY="$(cat ~/.ssh/aur)" just arch-publish X.Y.Z`, and commit the result.

`tools release arch` (declared in `tools.toml` under `[[release.arch.packages]]`) does the update, the check and the publish.

`just pkgbuild-check` (`tools release arch check`) checks the PKGBUILDs offline, with `makepkg` from the devShell; it is not part of `just check-offline`.
