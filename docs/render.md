# Render

`aegis render` writes the base stacks `aegis/agent` and `aegis/controller` again; `aegis install` ([install.md](install.md)) installs a host once. This page says when to run which and what `render` does.

## Install or render?

| Situation | Run |
|-----------|-----|
| A host that has no Aegis yet | `aegis install` |
| You upgraded the `aegis` binary or bumped a sidecar image pin, and want the new layout in `aegis/` | `aegis render`, commit the rendered `aegis/`, let the agent apply it |
| You change a setting that shapes the files (`--controller`, `--agents`, `--enroll-tags`, `--operators`, `--ssh-key-dir`, `--state`) | `aegis render` with the flag; it replaces the setting and rewrites the record |
| An existing install from before the install record | `aegis render` with the required flags; it creates the record, no rerun of `install` |
| The `aegis` user, age key, checkout or tailnet node is missing or damaged, or the install moved to another user | `aegis install` (needs root and the Tailscale OAuth credentials) |

`render` never needs root, OAuth credentials or a host change; `install` is idempotent, so rerunning it is safe but does more than a render needs.

## Rendering again

`aegis render` writes `aegis/agent/compose.yaml` (and `aegis/controller/compose.yaml` when the controller is installed) below `--stacks` again for the release of this `aegis`, without root, the Tailscale OAuth credentials or any change to the host: it creates no user, age key or checkout, mints no key, runs no `docker compose up`, changes no owner and never rewrites `controller.env`. Use it after an upgrade of `aegis` or a pin bump, then commit the rendered `aegis/` and let the agent apply it. On a [rootless host](install.md#rootless-docker), run it as root or as `aegis` with the same `DOCKER_HOST`, or it renders for the rootful daemon.

`aegis install` keeps what it was given in `install.toml` directly in the `--stacks` directory (beside `aegis/`, so copying `aegis/` into the repository never carries it) once it succeeded. The file is TOML, `version = 1`, with an `[install]` table (`host`, `image_tag`, `state`; a record from before `state` existed reads as the default), a `[source]` table (`repo`, `controller`, `checkout`, `ssh_key_dir`) and a `[controller]` table (present only with the controller: `agents`, `enroll_tags`, `operators`); it rejects unknown fields and never holds the OAuth credentials. `aegis render` reads it:

- A flag you pass (the flags of `aegis install` that shape the files) replaces that setting, and the record is rewritten with the result; the report names what changed. `--with-controller` can be added but not removed.
- With no record, `render` needs the same required flags as `install` (`--host`, `--repo`, `--controller`, and `--enroll-tags` with `--with-controller`) and creates the record, so an existing install needs no rerun of `install`.
- The image tag is the version of `aegis`, never the recorded one; another `--image-tag` needs `--allow-image-tag-mismatch`, as for `install`.
- A missing `aegis` user, age key or `controller.env` exits `2` and says to run `aegis install` first. When nothing changed the report says "nothing to do".
