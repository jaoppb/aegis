# Running the agent

The agent converges one host to a git commit. The controller tells it which commit with `POST /v1/reconciliations`; the agent moves its own git checkout to that commit, loads and validates the stacks of its host, and brings each valid stack up with `docker-compose`.

## Configuration

The agent reads its configuration from the environment and exits at start-up when a required variable is missing or invalid, or when it cannot remove the decrypted files an earlier run left in its secret directory (`$XDG_RUNTIME_DIR/aegis`, or `/dev/shm/aegis`).

| Variable | Required | Meaning |
|----------|----------|---------|
| `AEGIS_LISTEN` | yes | Socket address to listen on, normally the node's tailnet address (see [tailscale-acl.md](tailscale-acl.md)). It serves TLS only, see [HTTPS](#https). |
| `AEGIS_HOST` | yes | The host this agent deploys: the directory name under `hosts/`. |
| `AEGIS_CHECKOUT` | yes | Absolute path of a git working tree of the repository, cloned beforehand with an `origin` remote. |
| `AEGIS_STATE` | yes | Absolute path of the agent's state directory, which holds the [rollback markers](#rollback-markers). It must be writable by the agent and outside the checkout. `aegis install` sets it to `/var/lib/aegis/state`. |
| `AEGIS_CONTROLLER` | yes | Base URL of the controller API: `https` and the controller's full `MagicDNS` name, such as `https://ctl.tailnet.ts.net:7480` ([controller.md](controller.md#https)). An `http` URL is refused at start, except for a loopback host. |
| `AEGIS_DRIFT_INTERVAL` | no | How often the agent probes Docker for stacks changed outside Aegis, a whole number of seconds (default `60`; `0` turns the probe off), see [Drift probe](#drift-probe). |
| `AEGIS_BACKUP_IMAGE` | no | The image the scheduled backups of volumes are copied in; it needs `sh`, `tar`, `age`, `stat` and `chown` and runs as root ([backups.md](backups.md)). Without it a stack that declares `[backup]` reports a failed backup. |
| `AEGIS_TAILSCALE_SOCKET` | no | Absolute path of the socket of `tailscaled` (default `/var/run/tailscale/tailscaled.sock`), see [controller.md](controller.md#the-tailscaled-socket). |
| `AEGIS_LOG`, `AEGIS_LOG_FORMAT` | no | The log level (default `info`) and format (`human` or `json`), see [logging.md](logging.md). |
| `AEGIS_ALLOW_DEVICES`, `AEGIS_ALLOW_CAPS` | no | Comma-separated devices (`/dev/dri:/dev/dri`, exactly as compose writes them) and capabilities (`SYS_NICE`) the stacks of this host may declare under `[privileges.<service>]` in `aegis.toml`. Empty by default, so a stack that declares one is rejected until the operator lists it; the agent exits at start-up on an entry that is not valid. See [migrating-from-compose.md](migrating-from-compose.md#devices-and-capabilities). |
| `AEGIS_RESERVED` | no | Comma-separated names of the reserved `aegis/` stacks this host deploys. Empty by default, so nothing under `aegis/` runs unless a host opts in. |

```sh
AEGIS_LISTEN=100.64.0.7:7480 AEGIS_HOST=jao-server AEGIS_CHECKOUT=/var/lib/aegis/repo AEGIS_STATE=/var/lib/aegis/state \
  AEGIS_CONTROLLER=https://ctl.tailnet.ts.net:7480 aegis-agent
```

The images carry a minimal user database (root, home `/var/lib/aegis/home`), which OpenSSH needs to start. `aegis install` runs the agent as the host's dedicated `aegis` user (`user: <uid>:<gid>`, `group_add` of the Docker socket's group) and mounts a `passwd` and `group` that name that uid over the image's, see [install.md](install.md#the-aegis-user). The checkout must already exist: the agent runs `git fetch origin` and `git checkout --detach <commit>` in it, so the user the agent runs as needs read access to the remote (an SSH agent socket in `SSH_AUTH_SOCK` or a credential helper reachable from `HOME`) and write access to the directory. git never prompts, so SSH host keys must already be trusted: mount a `HOME` (in the image, `/var/lib/aegis/home`) holding `.ssh/known_hosts` (`aegis install --ssh-key-dir` renders that mount), or use an HTTPS remote with a credential helper. git inherits only `PATH`, `HOME`, `XDG_CONFIG_HOME`, `SSH_AUTH_SOCK`, `SSL_CERT_FILE` and `GIT_SSL_CAINFO`. In a container, the checkout path is a mounted volume owned by the agent's user (`aegis` under bootstrap), or git refuses it as a "dubious ownership" repository. `aegis install` refuses an existing checkout owned by another user and says how to fix it, or fixes it with `--chown` (see `docs/install.md`).

## HTTPS

The agent serves its API (`AEGIS_LISTEN`) over TLS with the node's own `ts.net` certificate; there is no plain `http` mode. It gets and renews the certificate exactly like the controller ([controller.md](controller.md#https)): at start it reads its full `MagicDNS` name and asks `tailscaled` for the certificate over its [socket](controller.md#the-tailscaled-socket), every twelve hours it asks again and presents the new one with no restart (a failed renewal keeps the old one, is retried hourly and is logged as `certificate_renewal_failed` only), and a plain `http` request to the port gets `308` to `https://<full name>:<port><path>`, built from the node's own name. Without a certificate the agent does not start: it writes one `Error:` line with a fixed message to stderr, exits 1 and never repeats what `tailscaled` answered ([tailscale-acl.md](tailscale-acl.md#https-certificates) covers a tailnet with HTTPS Certificates off). Every other start-up error is reported the same way, and so is a failed `aegis-agent handoff`.

- **Names.** The certificate is for the node's full `MagicDNS` name only, so the controller dials `https://<host>-aegis-agent.<tailnet>.ts.net:7480` (`AEGIS_AGENTS`, which `aegis install` renders from the tailnet of its `--controller` URL), not the tailnet address, and verifies it against the public roots. The controller refuses an `AEGIS_AGENTS` entry on `http`, except for a loopback host.
- **Permission.** `tailscaled` gives a certificate only to root and the Tailscale operator. `aegis install` runs the agent container as `aegis` beside a sidecar started with `--operator=aegis` and the same `passwd`, so it needs nothing more; the `aegis-agent.service` container unit runs as root; the native unit (`aegis-agent-native.service`, the Arch `aegis-agent` package, the NixOS module in native mode) runs as `aegis`, which you make the operator once with `tailscale set --operator=aegis` (the NixOS module does it when `services.tailscale` is enabled). **Tailscale has one operator per node**, so a host that runs the native controller and the native agent runs both as one user: give the controller unit `User=aegis` and `Group=aegis` in a drop-in (NixOS: `services.aegis-controller.user = "aegis"`, which the module asserts). Denied, the agent does not start and exits with `cannot serve over TLS: tailscaled denied the certificate: the user the controller or agent runs as must be root or the Tailscale operator (tailscale set --operator=<user>), see docs/controller.md and docs/agent.md`.
- **Docker.** The agent asks the sidecar's `tailscaled` on its socket, which `aegis install` mounts at `/var/run/tailscale`.

**Upgrading to 0.4.0.** Upgrade the controller, the agents and `aegis` together: a 0.3.x agent serves plain `http`, which the 0.4.0 controller no longer dials, and a 0.4.0 agent is not reachable by a 0.3.x controller. On every host re-run `aegis install` (with `--controller https://<host>-aegis-controller.<tailnet>.ts.net:7480`, and `--agents` entries as `https` full-name URLs), which re-renders the sidecar with `--operator=aegis` and the controller's `AEGIS_AGENTS` with `https` agent URLs. HTTPS certificates must be enabled for the tailnet. A host on the native unit runs `tailscale set --operator=aegis` and restarts the agent. An old `install.toml` record with a plain `http` agent makes `aegis render` refuse it, so re-run `aegis install` first ([render.md](render.md)).

## Docker

The agent talks to the local daemon over its unix socket: it calls the Docker Engine API itself, and runs `docker-compose` for what needs the compose file or the service order (`up`, `down`, `stop`, `start`, `config`). The `docker` client is not needed. Compose builds a `build:` service with BuildKit through the `docker-buildx` plugin, which the agent image and the NixOS module ship; on a host without it, Compose falls back to the classic builder, which cannot build BuildKit-only Dockerfiles (such as `RUN --mount`).

The socket is the path of `DOCKER_HOST=unix://...`, or `/var/run/docker.sock` when `DOCKER_HOST` is unset. Any other `DOCKER_HOST` scheme (`tcp://`, `ssh://`, `npipe://`), and a `DOCKER_CONTEXT` other than `default`, are refused: the agent exits at start-up and `aegis install` fails at its Docker step.

`docker-compose` is looked for on the `PATH`, then in the Docker CLI plugin directories (`$DOCKER_CONFIG/cli-plugins` or `~/.docker/cli-plugins`, `/usr/local/lib/docker/cli-plugins`, `/usr/local/libexec/docker/cli-plugins`, `/usr/lib/docker/cli-plugins`, `/usr/libexec/docker/cli-plugins`). Without it the agent exits at start-up and names the places it searched. Compose inherits `DOCKER_HOST`, `DOCKER_CONTEXT`, `DOCKER_CONFIG`, `DOCKER_CLI_PLUGIN_DIRS`, `DOCKER_CERT_PATH`, `DOCKER_TLS_VERIFY`, `PATH`, `HOME`, `XDG_RUNTIME_DIR` and `SSL_CERT_FILE`, and no other variable of the agent, so `COMPOSE_FILE` or `COMPOSE_PROJECT_NAME` in its environment have no effect.

The throw-away containers of the agent (the state check, backups, restores and purges) pull a missing image with no credentials: Aegis reads no registry credential and no credential helper, so pull a private helper image such as `AEGIS_BACKUP_IMAGE` on the host beforehand.

- Rootful: `DOCKER_HOST=unix:///var/run/docker.sock`.
- Rootless: `DOCKER_HOST=unix:///run/user/<uid>/docker.sock`.

In a container, mount that socket into the agent container. Under `aegis install` the agent is not root and reaches the socket through the socket's group (`group_add`), which is root-equivalent on the host ([install.md](install.md#the-aegis-user)); a rootless daemon owned by that user is the way to remove that, and `aegis install` renders the agent for it ([install.md](install.md#rootless-docker)).

### Host-specific paths and ids

A stack that mounts the rootless socket or something under the user's home must not hard-code a uid or `/home/<user>`: that ties the stack to one user and one host. Write the host's values as variables instead:

| Variable | Value |
|----------|-------|
| `AEGIS_HOST_UID`, `AEGIS_HOST_GID` | the numeric uid and gid of the user that runs Docker |
| `AEGIS_HOST_HOME` | that user's home directory, such as `/home/jao` |
| `AEGIS_HOST_DOCKER_SOCKET` | the Docker socket on the host, such as `/run/user/1000/docker.sock` |
| `AEGIS_HOST_RUNTIME_DIR` | the user's runtime directory, such as `/run/user/1000` |

```yaml
services:
  agent:
    volumes:
      - ${AEGIS_HOST_DOCKER_SOCKET}:/var/run/docker.sock
      - ${AEGIS_HOST_HOME}/.local/share/docker:/data:ro
    user: "${AEGIS_HOST_UID}:${AEGIS_HOST_GID}"
```

The agent reads the values from its own environment (`AEGIS_HOST_UID` and the like), so they are the host's, not the agent container's (whose `HOME` is `/var/lib/aegis/home`). `AEGIS_HOST_DOCKER_SOCKET` defaults to the path of a `unix://` `DOCKER_HOST` and `AEGIS_HOST_RUNTIME_DIR` has no default, because the agent's own `XDG_RUNTIME_DIR` is not the host's; a variable that is not set is not provided. The agent exits at start-up when a value that is set does not fit (the ids are numbers, the paths absolute and plain). It passes the ones it has to every `docker-compose` run, so Compose interpolates them anywhere in the stack, such as `user:` or `environment:`.

A mount source that starts with one of them is an absolute host path to Aegis, which resolves it before the mount rules apply: it is checked, and purged by `state = "purged"`, like any other host path. Only a source that starts with the variable is resolved, in the form `${AEGIS_HOST_HOME}` (`$AEGIS_HOST_HOME` and `${AEGIS_HOST_HOME:-x}` are not). A stack that uses a variable the host does not provide, or one that does not exist, is rejected and reported `failed`. Any other variable in a mount source is still rejected, and the `purge` paths of `aegis.toml` stay literal.

`aegis validate` has no host: it uses stand-ins (`1000`, `/home/aegis-host`, `/run/user/1000/docker.sock`, ...) unless `--host-value NAME=VALUE` gives the real ones ([cli.md](cli.md#aegis-validate-path)). The controller, which only displays the stacks, uses the stand-ins too; the agent decides what runs.

Every stack runs as the project `aegis-<stack>` (so the stack name must be lower-case letters, digits, `-` and `_`; otherwise it is reported `failed`), always with `-f compose.yaml`: `compose.override.yaml`, `compose.yml` and `docker-compose.yml` in the stack directory are never read. Services with `build:` are built from the checkout and also tagged `aegis-<stack>-<service>:<commit>`.

## Secrets

Each stack's SOPS-encrypted `env_file`, `secrets` and `.env` files are decrypted by the agent with its own age key onto tmpfs for the length of `docker compose up`, and removed afterwards, except `secrets` files, which stay while their stack exists ([sops.md](sops.md#file-secrets)). The agent decrypts the files itself (no `sops` binary) and needs only its age key: set `SOPS_AGE_KEY_FILE` (a systemd credential in the shipped units, [systemd.md](systemd.md)), or place the key at the default path `$XDG_CONFIG_HOME/sops/age/keys.txt`, else `$HOME/.config/sops/age/keys.txt`. Docker Compose 2.24.4 or later is required for the generated override (the release image pins compatible versions through `flake.lock`). A decryption failure marks only that stack `failed`.

A stack with tailnet nodes (`nodes` in its `aegis.toml`) also needs the Docker daemon to run the sidecar images (`tailscale/tailscale`, and `caddy` for a node with `routes` only) and a throw-away container that checks the sidecar's state volume, and the agent calls the controller's `POST /v1/enrollments`; see [exposure.md](exposure.md). See [sops.md](sops.md) for the tmpfs requirement, the container mount and the `.sops.yaml` rules.

## `POST /v1/reconciliations`

Callable only by a node tagged `tag:aegis-controller` (see the ACL snippet in [tailscale-acl.md](tailscale-acl.md)). The body names the commit as 7 to 64 lower-case hex digits, and may name one stack with `"stack"` (a stack name, such as `{"commit":"3fe0623","stack":"web"}`; `aegis sync --stack` sends it through the controller):

```sh
curl -X POST -H 'content-type: application/json' -d '{"commit":"3fe0623"}' \
  https://jao-server-aegis-agent.tailnet.ts.net:7480/v1/reconciliations
```

The answer is the status report: the host, the commit and one entry per stack with its state (`running`, `failed`, `invalid`, `orphaned` or `purged`) and details (the failure, the violations of an invalid stack, which is never deployed, or what a removal kept):

```json
{"host":"jao-server","commit":"3fe0623","stacks":[{"directory":"hosts/jao-server/pihole","state":"running","details":[]}],"took_ms":5200}
```

`took_ms` is how long the reconcile took, in milliseconds, for the controller's event history ([controller.md](controller.md#event-history-and-drift)); an older agent leaves it out.

| Status | Meaning |
|--------|---------|
| `200` | The reconcile ran; each stack's state is in the body. One failing stack does not stop the others. |
| `400` | The commit is not 7 to 64 lower-case hex digits, or the stack is not a valid stack name. A body that is not JSON with a `commit` string gets `415` or `422`. |
| `403` | The caller is not tagged `tag:aegis-controller`. |
| `502` | The checkout could not be moved to the commit (`checkout_failed`); nothing was deployed. What git said is not in the body. |
| `503` | The whois lookup failed. |

Every error is a problem body with a `kind`, the same as the controller's ([controller.md](controller.md#errors)).

Only one reconcile runs at a time; a second request waits for the first. A reconcile of one stack deploys, reports and removes that stack alone (no orphan sweep) and answers a report that lists that stack only; the agent does not post it to the controller, because it would stand for the whole host.

The agent also puts the same report to the controller's `PUT /v1/hosts/{host}/status` ([controller.md](controller.md)). The call is best effort: a failure is ignored, and the answer above is the report either way.

## Removing stacks

Removal is declarative and never deletes data on its own.

- **A stack directory deleted from git.** The agent finds the stacks it used to run from Docker labels, so nothing is stored and a restart forgets nothing: a compose project named `aegis-*` that has a container started from under `<AEGIS_CHECKOUT>/hosts/<AEGIS_HOST>/`, or that keeps labelled volumes, and whose stack the repository no longer declares. It runs `docker-compose -p aegis-<stack> down` (containers and networks, never `-v`) and reports the stack as `orphaned`, listing the volumes it kept. Reserved `aegis/` stacks, the agent's own container (`HOSTNAME`) and stacks that fail validation are never taken down, and nothing is taken down when the `hosts/` directory itself cannot be read. Host paths a removed stack mounted are kept but not listed, because its compose file is gone.
- **`state = "purged"` under `[lifecycle]` in `aegis.toml`.** The tombstone stays in git. The agent, in order: refuses unsafe paths before touching anything, runs `compose down`, asks the controller to delete every tailnet node of the stack (`DELETE /v1/nodes/{hostname}` for each key of its `nodes`, each skipped when another live stack declares a node of the same name, or while any stack of the repository is rejected, because it may still expose that name; the controller checks the name against the desired state and deletes only a device whose tags are all in `AEGIS_ENROLL_TAGS`; a node that is already gone counts as deleted: the controller answers `204` for it, and one older than 0.4.0 a `404` that says `no such node`; any other `404` and a `409` for an ambiguous hostname fail), deletes the named volumes labelled `com.docker.compose.project=aegis-<stack>` (never `external` volumes or another project's), then deletes the stack's read-write absolute host paths. Any failure stops the chain and reports `failed`; the tombstone is still in git, so the next reconcile retries. When it finishes the stack reports `purged` ("purged, safe to delete dir"); delete the directory in a later commit. Only a user stack can be purged, and a tombstone on a stack that fails validation does nothing.
- **Host path safety.** A path is deleted only if it has at least three segments, is plain (no `.`, empty segment or `:`), is not the checkout or inside or above it, and is not inside or above a path another stack of the repository mounts. Host paths are not deleted while a stack of the host, or of the reserved `aegis/` directory, is rejected, because its mounts are unknown. The delete runs in a throw-away container that mounts the host's root, so it also reaches files a rootless daemon owns, and it refuses a symlink in any segment of the path, so it never follows a link out; a path that is already gone counts as deleted, and anything that is not a directory (a socket, a device, a file) is left alone. System locations such as `/etc`, `/dev`, `/run`, `/var/run` and `/var/lib/docker` are never deleted.
- **Known limits.** The path guard knows the paths the repository declares, so it cannot see the host paths a removed (orphaned) stack kept, the `driver_opts` bind devices of named volumes, a named volume another stack uses as `external`, or a filesystem mounted under a purged path (the delete crosses it). Keep such data out of a purged stack's volumes and paths. A user stack named like a reserved `aegis/` stack is never purged (rename it), and no stack is purged while the `aegis/` directory cannot be read; both report `failed` with the reason and are retried. The controller deletes a node only when (1) the desired state marks a stack of the calling agent's host `purged` with a node of that hostname, (2) no other stack of any host and no reserved `aegis/` stack that is not purged declares a node of that name, and (3) no stack of the repository is rejected (the agent's own rule), because node names are shared by the whole tailnet. It answers `403` when the caller is no agent of a host or the check fails (recorded as a `not_purged` refusal in the status unless the caller is no agent) and `503` before a commit has loaded or when the whois lookup fails; it deletes only a device whose tags are all in `AEGIS_ENROLL_TAGS`.
- **Reporting.** `orphaned` and `purged` are stack states in the status report, carried like `running`; `aegis status` and `aegis diff` ([cli.md](cli.md)) show them.

The controller needs the `devices:core` scope on its Tailscale OAuth client for the node delete.

## Rollback markers

When the agent rolls a commit back, it writes a marker and does not try that commit again, not even after a restart, until `main` has another commit. That covers the reserved `aegis/controller` stack the agent guards and the agent's own stack, which a detached helper upgrades (see [install.md](install.md#upgrading-through-git)). One scheme holds both:

- **Where.** One file per project in the state directory (`AEGIS_STATE`), `<state>/<project>.toml`, such as `/var/lib/aegis/state/aegis-controller.toml`. The state directory is not in the checkout, so a checkout, a re-clone or an `aegis install` rerun leaves it alone. It is the agent's alone: the controller never reads it, and `aegis install` mounts only this directory into the agent (never all of `/var/lib/aegis`, which holds the age key). The helper of the agent's own stack gets the same directory through `--volumes-from` and `--state`.
- **What.** `rolled_back` is the commit, `kind` is the mechanism (`rollback` for a stack the agent deploys, `handoff` for the helper) and `reason` is a closed word: `unhealthy`, `deploy_failed`, `restore_failed` (the previous images could not be put back either) or `unspecified`. It never holds error text, so a marker cannot hold a secret; the stack's status shows `the upgrade to commit <sha> was rolled back: <what the word means>`, and the text of the failure is in the helper's `docker logs aegis-handoff-<project>` while the container exists. The rollback pins of a project sit beside its marker as `<project>.pins.yaml` while a rollback runs.
- **Applied commit.** The same file also holds `applied = "<sha>"`, the commit a reserved stack was last applied at. The agent writes it only after the stack deployed (for the controller's stack after `docker compose up` and, when guarded, its health check; for the agent's own stack the helper writes it after a good upgrade), never on a failure, and never as a compose label, which would recreate the containers on every commit. Recovery uses it: a reserved stack whose containers run but whose `applied` differs from the commit being reconciled is applied again, as is one with a `created` or stopped container (a commit rolled back is not retried this way). A missing, unreadable or never-written record is unknown and never triggers an apply on its own; the next successful deploy writes it. `aegis markers --clear` removes only the marker keys and keeps `applied` (the file goes when nothing is left), and `aegis markers` lists only files that hold a marker.
- **Inspect and clear.** On the host, `aegis markers [--state DIR]` lists the markers (exit code `1` when there is one) and `aegis markers --clear <stack>` forgets the marker of a stack, so the agent tries its commit again at the next reconcile ([cli.md](cli.md#aegis-markers)). A marker also clears itself when the stack deploys healthy.
- **Older agents.** Before 0.3.0 the markers were loose files in the `.git` directory of the checkout (`.git/aegis-handoff-failed`, `.git/aegis-rollback-failed-<project>`, `.git/aegis-rollback-pins-<project>.yaml`). Since 0.4.0 the agent ignores them: it neither reads nor deletes them, and `aegis markers` and `aegis markers --clear` do not touch them either, so a commit an old agent rolled back is tried once more. A stale file is harmless; delete it by hand if you want it gone. There is no migration: upgrade through 0.3.x first when a stack is still held back by one.

### Markers API

The agent serves its markers to the controller, which relays them to an operator ([controller.md](controller.md)). Only the controller's tag reaches these routes (`403` otherwise, `503` when the whois lookup fails), they never wait for a reconcile, and every error is a problem ([controller.md](controller.md#errors)).

| Route | Answers |
|-------|---------|
| `GET /v1/markers` | `200` with `{"markers": [{"project", "commit", "kind", "cause"}]}`, by project; an empty list when nothing is held back. |
| `DELETE /v1/markers/{project}` | `204` once the marker is forgotten, so the agent tries its commit again at the next reconcile; `400` when `{project}` is not an Aegis project name; `404` with `kind` `no_such_marker` when the project has no marker. The commit the project was applied at stays. |

## Drift probe

Between reconciles the agent looks at Docker every `AEGIS_DRIFT_INTERVAL` seconds (default 60, `0` turns it off), so a container stopped, removed or changed by hand shows without waiting for the next reconcile. It probes each stack its last reconcile reported `running`, with one `docker ps` and one `docker inspect` per stack (30 seconds each at most), only while no reconcile, backup or restore holds the agent's turn, and compares the project's containers with the services the stack's `compose.yaml` declares and the ones Aegis's override adds for each node of its `aegis.toml` (`tailscale-<node>`, `caddy-<node>`, `certs-<node>`, [exposure.md](exposure.md)). A service is reported as:

| Kind | Meaning |
|------|---------|
| `missing` | The service was deployed and has no container now. A service never deployed (a `profiles` service, or a deploy by an agent older than 0.4.0) counts only when the project has no container at all. |
| `stopped` | A container of the service is `created`, `dead`, `restarting`, `paused` or exited with an error. A job that exited with code 0 is not drift. |
| `extra` | A container of the project belongs to no declared service. |
| `changed` | The container runs another image than the `image:` the file or the override names (a name with a `$` variable is not compared), or its Compose `config-hash` label is not the one the last deploy left. |

The hash of each service is recorded after every successful deploy in `<project>.hashes` in `AEGIS_STATE` (a hash only, never a value), so nothing is decrypted at probe time. A stack that was never deployed by this agent has no hash and is checked for the other kinds only. The agent reports and never repairs: a stack that differs is brought back by the next reconcile (`aegis sync`). It pushes a new report to the controller only when what the probe found changes. Findings hold the service name and the kind, never what Docker printed. When Docker cannot be asked, the stack keeps its last finding. The status report carries them as `drift` on each stack (`[{"service": "db", "kind": "stopped"}]`), and the controller turns them into `diverged` drift ([controller.md](controller.md#event-history-and-drift)).

## Sidecar restarts

The agent shares the network namespace of its tailscale sidecar. It looks every 5 seconds for the `tailscale0` interface (once it has seen it) and exits when it is gone, so its restart policy starts it again on the sidecar's new namespace; see [install.md](install.md#limits).

The agent reconciles its own `aegis/agent` stack too, but never recreates itself: it hands the stack to a detached helper that brings it up, waits for it to be healthy and rolls it back when it is not, as [install.md](install.md#upgrading-through-git) describes. An agent older than v0.2.0 has no handoff: stop it before merging the release bump, as [install.md](install.md#upgrading) describes.

**After a handoff.** The agent reconciles the commit its checkout is at once when it starts (after recovering the reserved stacks), takes the reconcile turn like a controller request and reports the result. The agent before the handoff reconciled that commit too, and the controller counts a host as confirmed once it reported the commit, so without this a stack the old agent rejected (a feature only the new version understands, such as a `[privileges.<service>]` table) would stay `invalid` until the next commit or `aegis sync`. While a stack fails, the start-up reconcile runs again after 5, 10, 20, 40, 80 and 145 seconds, which brings back the file secrets after a reboot ([sops.md](sops.md#file-secrets)). The same start-up reconcile runs after every restart of the agent.
