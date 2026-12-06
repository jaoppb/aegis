# Publishing to crates.io

A stable release publishes seven crates (the `publish-crates` job of `release.yml`, run by `scripts/publish-crates.sh`). The plain `aegis*` names on crates.io belong to other projects, so the packages carry the `aegis-gitops` prefix:

| Package | Contents |
|---------|----------|
| `aegis-gitops` | the CLI, binary `aegis` |
| `aegis-gitops-controller` | binary `aegis-controller` |
| `aegis-gitops-agent` | binary `aegis-agent` |
| `aegis-gitops-domain`, `-application`, `-adapters`, `-api` | the libraries the binaries need (crates.io requires every dependency to be published); not a supported API |

The job runs after the GitHub release and the binaries, so the binstall archives exist, and never for a release candidate (a crates.io version cannot be removed). It publishes in dependency order and skips a version that is already there, so a rerun finishes a partial publish. `just publish-check` packages every crate without uploading.

## One-time setup (by the maintainer)

The job uses [trusted publishing](https://crates.io/docs/trusted-publishing): no crates.io token is stored, the job swaps the OIDC identity of the run for a short-lived token. crates.io can only attach a trusted publisher to a crate that exists, so:

1. Publish the first version of each of the seven crates by hand with your own crates.io token (in dependency order: `aegis-gitops-api`, `-domain`, `-application`, `-adapters`, then `aegis-gitops`, `-agent`, `-controller`).
2. In each crate's settings on crates.io, add a trusted publisher: repository `jaoppb/aegis`, workflow `release.yml`, environment `release`.
3. Later versions are published by the workflow alone.
