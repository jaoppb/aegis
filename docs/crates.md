# Publishing to crates.io

A stable release publishes eight crates (the `publish-crates` job of `release.yml`, run by `scripts/publish-crates.sh`). The plain `aegis*` names on crates.io belong to other projects, so the packages carry the `aegis-gitops` prefix:

| Package | Contents |
|---------|----------|
| `aegis-gitops` | the CLI, binary `aegis` |
| `aegis-gitops-controller` | binary `aegis-controller` |
| `aegis-gitops-agent` | binary `aegis-agent` |
| `aegis-gitops-domain`, `-application`, `-adapters`, `-api`, `-sops` | the libraries the binaries need (crates.io requires every dependency to be published); not a supported API |

The job runs after the GitHub release and the binaries, so the binstall archives exist, and never for a release candidate (a crates.io version cannot be removed). It publishes in dependency order and skips a version that is already there, so a rerun finishes a partial publish. `just publish-check` packages every crate without uploading.

The controller crate carries the built dashboard, which is not in git: before the first upload the script builds `.#aegis-web`, copies it into `crates/controller/dashboard`, checks that `cargo package --list` holds it, and publishes that crate with `--allow-dirty`. `just package-check` (part of `just check`) builds the packaged controller with no node on `PATH`. When publishing by hand, copy a built `web/dist` to `crates/controller/dashboard` first and pass `--allow-dirty` for the controller.

## One-time setup (by the maintainer)

The job uses [trusted publishing](https://crates.io/docs/trusted-publishing): no crates.io token is stored, the job swaps the OIDC identity of the run for a short-lived token. crates.io can only attach a trusted publisher to a crate that exists, so:

1. At the first stable release after #175 (v0.2.0), check out its tag (`git checkout v0.2.0`) and publish that version of each of the crates by hand with your own crates.io token, never from `main` or a branch (the crates.io version must match the tag, whose binaries `cargo binstall` downloads). Do it right after the tag is created; the `publish-crates` job of that release fails until the crates and their trusted publishers exist, so rerun it afterwards (it skips what is already published). Dependency order: `aegis-gitops-api`, `-domain`, `-application`, `-sops`, `-adapters`, then `aegis-gitops`, `-agent`, `-controller`.
2. In each crate's settings on crates.io, add a trusted publisher: repository `jaoppb/aegis`, workflow `release.yml`, environment `release`. `release.yml` is the one top-level release workflow, so it is the file crates.io matches. Before #237 the workflow was `tag-release.yml`: rebind the crates to `release.yml` before the first release after that change, or `publish-crates` fails (rerun it afterwards: it skips what is published).
3. Later versions are published by the workflow alone.

## The `aegis-gitops-sops` crate (before v0.5.0)

`aegis-gitops-sops` is new in v0.5.0, so it does not exist on crates.io and has no trusted publisher yet. Before the v0.5.0 release, or right after its tag is created, check out the tag, publish `aegis-gitops-sops` by hand with your own token (`cargo publish --locked --package aegis-gitops-sops`), add its trusted publisher as in step 2, and rerun `publish-crates` if it already failed.
