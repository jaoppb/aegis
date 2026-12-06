# Image updates

The controller looks at the registries for newer versions of the images a stack pins. It only detects: it changes no file and starts nothing. A stack says what counts as newer in the `[updates]` table of its `aegis.toml`, and an operator reads what the controller found with `aegis updates` ([cli.md](cli.md)) or `GET /v1/updates` ([controller.md](controller.md)).

## The policy

```toml
[updates]
policy = "minor"            # "manual" (the default), "patch", "minor" or "major"
tag_pattern = "-alpine$"    # optional: a regular expression a candidate tag must match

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

An empty `[updates]` table, a missing one and `policy = "manual"` all mean no check and no registry call. Unknown keys are an error, with their line, like everywhere in the file.

## What counts as newer

A tag is read as a version: an optional `v`, one to three numbers (`16`, `16.4`, `16.4.1`) and an optional suffix after the first `-` (`3.20-alpine`). A tag that is not a version (`latest`, `stable`, a date) is never newer and is never a candidate. A candidate must:

- write as many numbers as the current tag, so `postgres:16` moves to `17` and not to `16.4`;
- carry the same suffix as the current tag, so `3.19-alpine` moves to `3.20-alpine` and never to `3.20` or a release candidate such as `1.3.0-rc1`; with a `tag_pattern` the pattern replaces this suffix rule, which is how a pattern can name release candidates;
- be newer than the current tag and inside the `policy` level or the `range`.

The newest such tag is the finding.

## What the controller finds

For each service of each stack of each host (the controller does not look at Aegis's own `aegis/` stacks or at the sidecar images it injects), the finding is one of:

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

It looks at the newest good commit once at start and then every `AEGIS_UPDATE_CHECK_SECS` (default `21600`, six hours; `0` turns it off; otherwise at least `60`), and keeps the last result in memory only, so a restart looks again ([controller.md](controller.md)). Committing a bump back to git is a separate step that is not part of this.
