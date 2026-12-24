# Image updates

The controller looks at the registries for newer versions of the images a stack pins. It detects, and when a write remote is configured it also proposes the bump as a pull request ([Committing a bump](#committing-a-bump)); it never edits a running container. A stack says what counts as newer in the `[updates]` table of its `aegis.toml`, and an operator reads what the controller found with `aegis updates` ([cli.md](cli.md)) or `GET /v1/updates` ([controller.md](controller.md)).

## The policy

```toml
[updates]
policy = "minor"            # "manual" (the default), "patch", "minor" or "major"
tag_pattern = "-alpine$"    # optional: a regular expression a candidate tag must match
commit = "pr"               # "pr" (the default) or "merge": how a bump reaches git

[updates.services.db]       # optional: replaces the stack's rule for the service `db`
policy = "patch"

[updates.services.cache]
range = "^7.2"              # a semver range instead of a policy
```

The stack's keys apply to every service of the stack; a `[updates.services.<name>]` table has the same keys and replaces the stack's rule for that service as a whole (its keys do not merge with the stack's).

| Key | Meaning |
|-----|---------|
| `policy` | How far a tag may move: `patch` (`1.2.3` to `1.2.9`), `minor` (`1.2.3` to `1.9.0`), `major` (any newer version) or `manual` (never checked, the default). |
| `range` | A semver range such as `^1.2` or `>=1, <3`: the newest tag inside it that is newer than the current one. Do not combine it with a `policy` other than `manual`; that is an error with its line. |
| `tag_pattern` | A regular expression ([syntax](https://docs.rs/regex/latest/regex/#syntax)) a tag must match to be a candidate, such as `-alpine$` for the Alpine variants. |
| `commit` | How a bump reaches git: `pr` (the default) opens a pull request that a person merges, `merge` opens one that merges itself ([Committing a bump](#committing-a-bump)). Any other value is an error with its line. |

An empty `[updates]` table, a missing one and `policy = "manual"` all mean no check and no registry call. Unknown keys are an error, with their line, like everywhere in the file.

## What counts as newer

A tag is read as a version: an optional `v`, one to three numbers (`16`, `16.4`, `16.4.1`) and an optional suffix after the first `-` (`3.20-alpine`). A tag that is not a version (`latest`, `stable`, a date) is never newer and is never a candidate. A candidate must:

- write as many numbers as the current tag, so `postgres:16` moves to `17` and not to `16.4`;
- carry the same suffix as the current tag, so `3.19-alpine` moves to `3.20-alpine` and never to `3.20` or a release candidate such as `1.3.0-rc1`; with a `tag_pattern` the pattern replaces this suffix rule, which is how a pattern can name release candidates;
- be newer than the current tag and inside the `policy` level or the `range`.

The newest such tag is the finding.

## What the controller finds

For each service of each stack of each host (the controller does not look at Aegis's own `aegis/` stacks; the sidecar images it injects have their own policy, see [Sidecar images](#sidecar-images)), the finding is one of:

| Kind | Meaning |
|------|---------|
| `newer_tag` | A newer tag exists under the policy; the detail is the tag. |
| `digest_changed` | The image pins `name:tag@sha256:...` and the tag now points at another digest; the detail is the new digest. |
| `unpinned` | Nothing newer, and the image pins no digest; the detail is the digest its tag points at now. |
| `up_to_date` | Nothing newer, and the pinned digest is still what the tag points at. |
| `manual` | The policy is `manual`: no registry was asked. |
| `built` | The service has a `build:` (with or without `image:`), so it is built from the repository and skipped. |
| `skipped` | The image cannot be checked: it holds a `${VARIABLE}`, or it names a digest and no tag. The detail says which. |
| `failed` | The registry could not answer: unreachable, denied (a private image) or missing. The detail says which; one failure never stops the others. |

A name without a tag is `latest`. The digest is the one of the manifest the tag points at, which for a multi-platform image is the index, not one platform.

## How it runs

The controller reads Docker Hub (`docker.io` and bare names), GHCR (`ghcr.io`) and any other registry that speaks the OCI distribution API, **anonymously**: it follows the registry's bearer-token challenge without credentials, so a private image is reported as `failed` (denied) and Docker Hub's anonymous rate limit applies. A registry on `localhost` or `127.0.0.1` is reached over plain HTTP; every other registry over HTTPS.

It looks at the newest good commit as soon as the first one has loaded after a start (until then the log says `update check waiting for the first commit`) and then every `AEGIS_UPDATE_CHECK_SECS` (default `21600`, six hours; `0` turns it off; otherwise at least `60`), and keeps the last result in memory only, so a restart looks again ([controller.md](controller.md)). Committing a bump back to git is described next.

## Committing a bump

The controller never changes a running image in place. When a service has a `newer_tag` or `digest_changed` finding, it rewrites the pinned image in the stack's `compose.yaml` and puts the change into git; the normal sync then deploys the merged commit, so rolling back is `git revert`.

- **What is rewritten.** `newer_tag` replaces the tag, and a digest the image pins is replaced by the digest the new tag points at. `digest_changed` replaces the digest. `unpinned`, `skipped`, `built`, `manual` and `failed` findings are never written. Only the `image:` value of the service changes; comments, quotes, order and every other byte of the file stay. A service whose `image:` is an anchor, an alias, an escaped or block string, duplicated, in flow style, or not the value that was checked is left as it is, and the pull request says so.
- **One pull request per stack.** All the bumps of a stack (all its services) go into one commit on the branch `aegis/bump/<host>/<stack>`, built on the commit that was checked, and one pull request from that branch to the followed branch (`AEGIS_REPO_BRANCH`). A later look that finds more updates for the stack force-updates the branch and the title and text of the open pull request instead of opening another; a branch that already holds the same files is not pushed again. The controller keeps nothing on disk: it finds the open pull request by its branch.
- **`commit = "pr"`** leaves the pull request for a person to review and merge. A pull request that was closed without merging is proposed again by the next look that still finds the update, so close it and change the policy (or `tag_pattern`) when a version is not wanted.
- **`commit = "merge"`** asks GitHub to enable auto-merge on the pull request with a merge commit, so it merges once the repository's required checks pass (the repository must allow auto-merge). A repository with nothing to wait for merges the pull request at once. If GitHub refuses, the pull request stays open and `aegis updates` says why. A stack merges itself only when every service it bumps says `merge`; a service with `[updates.services.<name>]` replaces the whole rule, `commit` included, so it is `pr` unless it says `merge`.
- **Credentials.** The controller needs a write remote (`AEGIS_PUSH_URL`, `AEGIS_PUSH_WORKDIR`) and a GitHub token file (`AEGIS_GITHUB_TOKEN_FILE`), all three together ([controller.md](controller.md#committing-image-bumps)). Without them it only detects. Only github.com repositories are supported.
- **Result.** `GET /v1/updates` and `aegis updates` list, per stack, the pull request that was opened (`proposed`, `merging` or `merged`, with its address) or why the bump did not reach git (`commit_failed`). A failure in one stack never stops the others.

A leaked write token can deploy anything the repository describes: give it access to this one repository only, with permission to write contents and pull requests, never the read key, and protect the followed branch so that nothing but a reviewed or checked pull request reaches it.

## Sidecar images

The images an operator pins for the sidecars Aegis adds (`tailscale` and `caddy`, see [exposure.md](exposure.md#the-sidecar-images)) are kept current by their own rule, `[images.updates]`, under the `[images]` table of the file that pins them: the fleet file `aegis/aegis.toml` or a stack's `aegis.toml`.

```toml
[images]
tailscale = "tailscale/tailscale:v1.104.7"
caddy = "caddy:2.11.9"

[images.updates]
policy = "minor"    # "manual" (the default), "patch", "minor" or "major"
commit = "pr"       # "pr" (the default) or "merge"
```

`[images.updates]` takes the keys of `[updates]` (`policy`, `range`, `tag_pattern`, `commit`, with the same meaning, [The policy](#the-policy)) and one rule covers both images of its file; there is no per-image rule. A rule governs only the pins of its own file:

- a rule in the fleet file bumps the fleet's pins, and a rule in a stack bumps that stack's pins;
- a stack's pin is never bumped by the fleet's rule, and a stack with a pin and no rule stays manual;
- a rule in a file with no pin does nothing, and the image Aegis ships with is never bumped: it is the default for a host with nothing configured, and a release of Aegis changes it.

Without `[images.updates]` (or with `policy = "manual"`) nothing is checked and no registry is asked. Detection is the one of [What the controller finds](#what-the-controller-finds): a `newer_tag` or `digest_changed` finding of a pin is written, and `unpinned`, `skipped` and `failed` ones never are. It runs in the same look as the stacks' (every `AEGIS_UPDATE_CHECK_SECS`); detecting needs no write remote, but the pull requests need the write remote and the token of [Committing a bump](#committing-a-bump), and without them nothing is written.

Each file that has an update gets its own pull request, never mixed into the pull request of a stack's services: `aegis/bump/images/fleet` for the fleet file and `aegis/bump/images/<host>/<stack>` for a stack's `aegis.toml`, force-updated while it is open like the others. Only the value of the pin changes; comments, quotes and every other byte stay. A pin that is not a plain quoted string in the `[images]` table is left as it is and the pull request says so. `commit = "merge"` asks for auto-merge as for services.

### The agent's own sidecar

The rendered `aegis/agent` and `aegis/controller` stacks hold the image of their `tailscale` sidecar as a literal ([install.md](install.md#sidecar-images)), so a pin in the fleet file alone would never reach them. The pull request of a fleet `tailscale` bump therefore also rewrites the `image:` of the `tailscale` service in `aegis/agent/compose.yaml` and `aegis/controller/compose.yaml` to the new image, whatever it held, and leaves the rest of those files as they are. After the merge, the sync deploys them as any other change, and the deploy of the agent's own stack goes through the self-upgrade handoff ([agent.md](agent.md)): the agent never recreates its own sidecar in the middle of a reconcile, and the helper puts the previous images back when the new containers are not healthy. A `caddy` bump touches no Aegis stack, because they run no Caddy.

### What the controller lists

Every look also checks the pins (it needs no write remote; only the pull requests do), and `GET /v1/updates` and `aegis updates` list one row per pin, after the stack images:

- a row for each `tailscale` and `caddy` pin of the fleet file and of each stack's `aegis.toml`: the file that holds it (`fleet`, or the host and stack), the current pin, the policy of that file's `[images.updates]` (`manual`, `patch`, `minor`, `major` or `range <range>`) and the finding of [What the controller finds](#what-the-controller-finds), whose detail is the newest candidate. `manual` asks no registry;
- a `built_in` row for each sidecar the fleet file leaves unpinned, with the image Aegis ships with and the policy `manual`: it is never checked and never bumped, because a release of Aegis changes it. A stack that pins nothing adds no row.

`aegis updates` marks them as `sidecar pin` and exits `1` for a `newer_tag`, `digest_changed` or `failed` pin, as for a service. The pull request of a pin is not listed there: it is the report.
