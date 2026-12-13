# Installing Aegis on Arch Linux

`contrib/arch/` holds three PKGBUILDs for the AUR. Each one is split into three packages, so a host installs only the roles it runs:

| Package | Installs |
|---------|----------|
| `aegis` | the `aegis` CLI, its shell completions and man pages |
| `aegis-agent` | `aegis-agent`, its two systemd units, `agent.env.example`, the user `aegis` (in the `docker` group) and `/var/lib/aegis` |
| `aegis-controller` | `aegis-controller`, its two systemd units and `controller.env.example` |

| PKGBUILD | Packages | Source |
|----------|----------|--------|
| `contrib/arch/aegis-bin` | `aegis-bin`, `aegis-agent-bin`, `aegis-controller-bin` | the static musl binaries of a release (x86_64 and aarch64) |
| `contrib/arch/aegis` | `aegis`, `aegis-agent`, `aegis-controller` | the source tarball of a release, built with `cargo` |
| `contrib/arch/aegis-git` | `aegis-git`, `aegis-agent-git`, `aegis-controller-git` | the head of `main`, built with `cargo` |

The three flavours provide and conflict with each other: install one flavour of a role at a time.

## Install

```sh
git clone https://github.com/jaoppb/aegis && cd aegis/contrib/arch/aegis-bin
makepkg -si
```

`makepkg` builds the packages of the PKGBUILD; install the ones you need with `pacman -U` instead of `-i` to pick roles. For a clean build use `extra-x86_64-build` from `devtools`.

A package installs the units of [systemd.md](systemd.md) under `/usr/lib/systemd/system` and enables none of them. Pick the container or the native variant of a role, copy its env example from `/usr/share/doc/<package>/` to `/etc/aegis/`, mode `0600`, and follow [systemd.md](systemd.md#install) from its step 2. The native agent needs `docker`, `docker-compose`, `sops`, `tailscale` and `git`, which the package depends on.

## Releasing

The PKGBUILDs of `aegis` and `aegis-bin` name the release in `pkgver` and its checksums. When a stable release is published (its archives and `.sha256` files are on the GitHub release), the `arch-pkgbuilds` job of `release.yml` runs `just arch-update X.Y.Z` and opens a `chore/arch-X.Y.Z` pull request (`just arch-pr X.Y.Z`) that rewrites `pkgver`, resets `pkgrel` and writes the checksums of the source tarball and the archives. The pull request is opened with the release GitHub App token, so the required checks run on it. A release candidate gets no PKGBUILD and no pull request, an unchanged tree opens none, and a rerun refreshes the open one. The job also previews the AUR publish with `--dry-run`, which shows each diff and pushes nothing. Merge the pull request, then publish the PKGBUILDs to the AUR with `AUR_SSH_KEY` (the private key of the AUR account) in the environment:

```sh
AUR_SSH_KEY="$(cat ~/.ssh/aur)" just arch-publish X.Y.Z
```

`aegis-git` needs no update and is never published. `tools release arch` (declared in `tools.toml` under `[[release.arch.packages]]`) does the update, the check and the publish; the key is never printed.

To update by hand (for example after a failed job), run `just arch-update X.Y.Z` and commit the result.

`just pkgbuild-check` (`tools release arch check`) checks the PKGBUILDs offline, with `makepkg` from the devShell; it is not part of `just check-offline`.
