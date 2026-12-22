<!-- rumdl-disable MD041 -->
### Description

Release `{version}` as `{tag}` from `{base}` (currently `{previous}`), following AGENTS.md §2, Releases. From this issue's `chore/<n>` worktree, run `just release-bump {version} --issue <n>` (for a release candidate, give the candidate version or `--rc`).

After a stable release is published, merge the `chore/arch-{version}` pull request, which carries the PKGBUILD checksums.

### Dependencies

None.

### Definition of Done

- [ ] Bump pull request merged; `{tag}` tagged and published with its assets and images
- [ ] The Arch checksum pull request is merged
- [ ] Milestone `{milestone}` is closed in `tools.toml` and on GitHub
- [ ] `just check` passes with zero warnings
- [ ] `just issues-check` passes
