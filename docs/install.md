# Install

`aegis install` installs Aegis on a host once. It generates the host's age key, joins the host to the
tailnet, and starts the agent (and, with `--with-controller`, the controller) as compose stacks from the
GHCR images. After that, upgrades are git commits. To render the base stacks again for a new release, without root or a host change, run `aegis render` instead ([render.md](render.md) says which to run when).

## Before you run it

The host needs a Docker daemon on a unix socket, `docker-compose` (on the `PATH` or installed as a Docker CLI plugin) and `git` on the `PATH` (no `sops` and no `age`: Aegis generates and reads
its age key itself), and `systemd-tmpfiles` (systemd) for the agent's runtime directory. Run it as root (`sudo` is enough): it
creates files and changes owners. Everything Aegis owns on the host belongs to a dedicated `aegis` system user, see
[The `aegis` user](#the-aegis-user). The age key lands in that user's home, `/var/lib/aegis/home/.config/sops/age/keys.txt`
(mode `0600`), whoever runs `aegis install` and whatever `HOME` is under `sudo`.

`aegis install` needs the user to exist. When it does not, it exits `2` before it touches anything and prints the command that
creates it; `--create-user` runs that command for you:

```sh
useradd --system --user-group --home-dir /var/lib/aegis --shell /usr/sbin/nologin aegis
```

The agent and the controller run in their containers as that user's uid and gid (`user: <uid>:<gid>`, read from the host
after the user exists). git refuses a repository owned by another uid as "dubious ownership", and Aegis never sets
`safe.directory` for the agent, so the checkout must belong to the `aegis` user. `aegis install` checks `/var/lib/aegis`, the
`--checkout` and `--stacks` directories, the checkout's `.git`, the directory of the age key and `--ssh-key-dir` first
and, when one belongs to another user, exits `2` before it creates the age key, clones, writes or starts anything. It
names each path and the command that fixes it (`chown -R aegis:aegis '<path>'`); see
[Upgrading a root-owned install](#upgrading-a-root-owned-install). It checks each directory, and `.git` of the checkout,
not every file inside. The user running `aegis install` clones as itself, with `safe.directory` set for that one `git` call
only, and `aegis install` then hands the checkout, the stacks and `/var/lib/aegis` over to `aegis`.

The agent container fetches the repository itself on every reconcile, and so does the controller with
`--with-controller`. `--repo` is either a remote the containers can read without credentials, such as a public
HTTPS URL, or an SSH remote together with `--ssh-key-dir`. For a private repository, create a directory on the
host that holds a read-only deploy key, a `known_hosts` with the remote's host key and an ssh `config` that names
the key (`IdentityFile /var/lib/aegis/home/.ssh/<key>`), and pass it as `--ssh-key-dir`: `aegis install` mounts it
read-only as `/var/lib/aegis/home/.ssh` (the `.ssh` of `HOME` in the images) in the agent and, with
`--with-controller`, the controller, so no file needs a hand edit. The containers run as the `aegis` user, and ssh refuses a `config` or key that another user owns or that others can write: `chown -R aegis:aegis` the directory (under `/var/lib/aegis`, `--chown` does it for you), `chmod 600` the key and `chmod 644` or stricter the `config`. The user database has no usable shell, so `ProxyCommand` and `LocalCommand` in that `config` do not work. The mount is read-only, so ssh cannot add a
host to `known_hosts` itself: the file must already list the remote. Other mounts (an SSH agent socket, a
credential helper) are still yours to add to the compose files and commit. A URL with credentials in it (`https://token@host/...`) is refused.

You also need a Tailscale OAuth client with the `auth_keys` (write) scope and both `tag:aegis-agent` and
`tag:aegis-controller` selected as its tags, so it can mint keys for them. The policy must also let
`tag:aegis-controller` own both role tags in `tagOwners` (`"tag:aegis-agent": ["autogroup:admin",
"tag:aegis-controller"]`, and the same for `tag:aegis-controller`); owned by `autogroup:admin` alone, the mint
fails with `requested tags [...] are invalid or not permitted`. `docs/tailscale-acl.md` has the full snippet and
the reason. With `--with-controller` the same client becomes the controller's:
it also needs the `devices:core` scope (the controller reads the tailnet's name, the routes its devices advertise and deletes nodes) and
every tag you pass to `--enroll-tags` declared in `tagOwners` and either selected on it or owned by
`tag:aegis-controller`, or the controller's first enrolment fails (`docs/exposure.md` has the controller settings). An agent-only install needs only
`auth_keys` and the two role tags. Every install needs it in the environment, including an
agent-only one, so it spreads that client's credentials across the hosts you install.

The OAuth client id and secret are read from the environment, never from arguments, so they stay out of
the process list:

```sh
export AEGIS_TS_CLIENT_ID=...
export AEGIS_TS_CLIENT_SECRET=...
aegis install --repo https://github.com/me/infra.git --host jao-server \
  --controller https://jao-server-aegis-controller.tailnet.ts.net:7480 \
  --with-controller --enroll-tags tag:app
```

| Flag | Meaning | Default |
|------|---------|---------|
| `--repo` | The git remote of the Aegis repository. | required |
| `--host` | The host's name: the directory under `hosts/`. | required |
| `--controller` | The URL the agent reports to: `https` and the controller's full `MagicDNS` name ([controller.md](controller.md#https)); `http` is refused. | required |
| `--with-controller` | Also install the controller on this host. | agent only |
| `--agents` | With `--with-controller`: the agents of other hosts, comma-separated `host=url` pairs (`AEGIS_AGENTS` of the controller). The agent installed here is always listed first, at `https://<host>-aegis-agent.<tailnet>.ts.net:7480`, the tailnet taken from the `--controller` URL, which must therefore be a full `MagicDNS` name. Every entry is an `https` full-name URL (`http` only for a loopback host). No credentials in a URL. | this host only |
| `--enroll-tags` | With `--with-controller`: the ACL tags a stack's node may carry, comma-separated (`AEGIS_ENROLL_TAGS` of the controller). Never an Aegis role tag. | required with the controller |
| `--operators` | With `--with-controller`: the Tailscale logins, comma-separated, of the people who may use `aegis status`, `diff` and `sync` (`AEGIS_OPERATORS` of the controller, see [controller.md](controller.md)), such as `ada@example.com`. Needs `--with-controller`; the same login rules as `AEGIS_OPERATORS`; written in plaintext to the rendered compose file (a login is not a secret). | nobody |
| `--ssh-key-dir` | A host directory holding the deploy key, `known_hosts` and ssh `config`, mounted read-only as `/var/lib/aegis/home/.ssh` in the agent and, with `--with-controller`, the controller. Absolute path. | no mount |
| `--checkout` | Where the repository is cloned (`AEGIS_CHECKOUT` of the agent). | `/var/lib/aegis/repo` |
| `--state` | The agent's state directory (`AEGIS_STATE`), which holds its [rollback markers](agent.md#rollback-markers). Only this directory is mounted into the agent, never all of `/var/lib/aegis`, which holds the age key. `aegis install` creates it and hands it to `aegis`. | `/var/lib/aegis/state` |
| `--stacks` | Where the `aegis/` stack files are rendered. | `/var/lib/aegis/stacks` |
| `--image-tag` | The tag of the `ghcr.io/jaoppb/aegis-agent` and `aegis-controller` images. Another tag than the version of `aegis` is refused, see below. | the version of `aegis` |
| `--create-user` | Create the `aegis` user and group (`useradd --system`) when the user is missing; without it a missing user is refused. | refuse |
| `--chown` | Run `chown -R aegis:aegis` on the paths of an earlier install that are under `/var/lib/aegis`, `--checkout` or `--stacks`, copy an age key found in the old place, and hand over `/run/aegis-agent` when a root agent left anything in it. A directory outside them, such as an `--ssh-key-dir` elsewhere, is never changed: `aegis install` prints its command. | refuse |
| `--allow-image-tag-mismatch` | Needs `--image-tag`: go on with a tag that is not the version of `aegis`, with a warning on standard error. | refuse |

### Image tag and the version of `aegis`

`aegis version` prints the release of the binary. The files `aegis install` renders (the compose file, its mounts and environment) are the layout of that release, so images of another release may expect a different one: an older binary renders no `--ssh-key-dir` mount or `AEGIS_OPERATORS` for newer images. When `--image-tag` is not the version of `aegis`, ``aegis install`` exits `2` before it touches the host and names both versions. Install the `aegis` of the release you want, or pass `--allow-image-tag-mismatch` to go on with a warning. Without `--image-tag` the images are the binary's own release and nothing is checked. A flag this binary does not know is refused the same way (`unknown argument`), so an old binary never ignores a newer flag.

## What it does

First it finds the `aegis` user (creating it with `--create-user`), reads its uid and gid and the group that owns
`/var/run/docker.sock` (or, with a [rootless daemon](#rootless-docker), checks that the daemon is the user's), and checks that an earlier install belongs to the user. Then:

1. Generates the age key at `/var/lib/aegis/home/.config/sops/age/keys.txt` (mode `0600`, owned by `aegis`, in the
   format `age-keygen` writes), unless one exists, and prints its
   recipient. Put that recipient in `.sops.yaml` for `hosts/<host>/**`. `aegis/controller/controller.env`
   is encrypted to this host's key alone: add a `creation_rules` entry for `aegis/**` (with a backup
   recipient, as `docs/sops.md` recommends) if you want it re-encrypted for more keys.
2. Clones the repository read-only into `--checkout`, or fetches it when it is already there. `aegis install`
   never pushes.
3. Renders `aegis/agent/compose.yaml` (and `aegis/controller/` with `--with-controller`) below
   `--stacks`: a Tailscale sidecar with the `tailscale-state` volume `aegis install` probes (the stacks of `hosts/` use `tailscale-state-<hostname>` per node), and the Aegis container sharing its network.
4. Mints a single-use, pre-authorized, tagged key for each sidecar whose state volume is empty, and runs
   `docker compose up -d` for each stack. The controller starts first so the agent can report to it.
   It decrypts the secrets of those stacks with the key of step 1, whatever `SOPS_AGE_KEY_FILE`, `XDG_CONFIG_HOME` or `HOME` of the user running it say.
   The rendered agent takes `AEGIS_HOST_UID`, `AEGIS_HOST_GID`, `AEGIS_HOST_HOME`, `AEGIS_HOST_DOCKER_SOCKET` and `AEGIS_HOST_RUNTIME_DIR` from the environment of Compose (`${AEGIS_HOST_HOME:-}` and the like), which is how stacks name host-specific paths ([agent.md](agent.md#host-specific-paths-and-ids)). `aegis install` sets them for its `docker compose up` from its own environment, defaulting the uid and gid to those of the user running `aegis install` and `AEGIS_HOST_HOME` to its `HOME`. With a [rootless daemon](#rootless-docker) they are the `aegis` user's instead, written literally into the compose file. The agent then keeps passing them to every stack it deploys, so a later `aegis/agent` redeploy sees the same values.
5. Sets `AEGIS_RESERVED` on the agent to the stacks it installed, so the agent keeps deploying them from
   the repository.

The controller image serves the [dashboard](controller.md#dashboard) its binary embeds at `/`, so the rendered controller stack sets nothing for it; add `AEGIS_DASHBOARD=off` to `aegis/controller/controller.env` to turn it off.

Before step 4 it hands everything it wrote (`/var/lib/aegis`, the checkout, the stacks) to the `aegis` user and writes
`/etc/tmpfiles.d/aegis.conf` (`d /run/aegis-agent 0700 aegis aegis -`), which it applies with
`systemd-tmpfiles --create`, so the agent's decrypted-secrets directory, a tmpfs bind mount, exists owned by `aegis` at
every boot instead of being created by Docker as root. A host without `systemd-tmpfiles` is refused with that line.

### Sidecar images

The sidecars of the agent and the controller run the images the fleet file `aegis/aegis.toml` pins ([exposure.md](exposure.md#the-sidecar-images)), so a rerun never puts the built-in images back over a pin you committed. `aegis install` reads the file from the checkout as it stands when it starts, which keeps the fetch of the checkout overlapping the rest: a host with no checkout yet renders the built-in images, so after the agent has cloned the repository, rerun `aegis install` to render the pinned ones (or edit the two compose files). A fleet file that cannot be read or has an invalid `[images]` stops `aegis install` before it touches a stack. The compose files `aegis install` renders are literal, so after you bump a pin, rerun `aegis install` and commit the rendered `aegis/` again to keep `aegis/agent` and `aegis/controller` in git on the same image.

Copy the rendered `aegis/` directory into your repository and commit it. Aegis never commits for you.
Until then the agent reconciles no `aegis/` stack, and the `up` that `aegis install` ran is all that keeps them
running. A `--repo` repository that does not hold `aegis/` yet is fine. To move to a new release later, see
[Upgrading](#upgrading).

While it runs, `aegis install` prints a line to stderr when each step begins and another with its duration when it ends: the age key, the checkout, then for each stack its files, its sidecar state and `docker compose up`. A slow step is visible while it runs, and stdout keeps only the report.

Rerunning it creates nothing twice: the age key and the encrypted credentials are reused, no key is
minted while a sidecar's state volume holds a node, and the files are left alone when they have not
changed. The report says "nothing to do" in that case. Success means Compose started the containers: the
sidecar has a healthcheck and the agent and controller wait for it, but `aegis install` does not wait for the
node to appear on the tailnet, so check `tailscale status` or `docker compose ps` afterwards.

The first keyless `up` after a minted one (a rerun, or the agent's first reconcile of the committed
`aegis/agent`) recreates the sidecar once, because its `AEGIS_TS_AUTHKEY` goes from the key to empty, and with it
the agent or controller that shares its network. The node keeps its identity through the state volume. If
`up` fails after a key was minted, that unused single-use key stays valid until it expires, and the rerun
mints another.

The agent and controller share their own sidecar's network namespace, so the agent cannot repair them
when that sidecar restarts outside Compose (a crash, or `docker restart`): they stay running with no
network until restarted. Until [#147](https://github.com/jaoppb/aegis/issues/147) makes them recover,
run `docker restart` on both, then `aegis sync`. The services of a stack's own tailnet nodes are not
affected: the agent restarts those itself (`docs/exposure.md`).

## The `aegis` user

Everything Aegis owns on a host belongs to one system user and group, `aegis`, instead of root: `/var/lib/aegis` (the
checkout, the stacks, the age key and the home of the user), the agent and the controller containers
(`user: <uid>:<gid>`), and the files they write. Its uid and gid are whatever the host assigns. The images only know
root, so `aegis install` renders a `passwd` and a `group` that name `aegis` (home `/var/lib/aegis/home`, no usable shell) into
the compose file as inline `configs` and mounts them read-only at `/etc/passwd` and `/etc/group` in the agent and the
controller, which OpenSSH needs to start under that uid. `HOME` and `/var/lib/aegis/work` of the images are writable by any uid
(sticky, owned by root), so the controller clones into the subdirectory `/var/lib/aegis/work/repo` that it creates and owns: git
refuses a repository whose top belongs to another user. The Tailscale sidecar keeps its own user: it runs kernel networking.

**What it can reach.** The agent joins the group that owns the host's Docker socket (`group_add`, the numeric gid read from
`/var/run/docker.sock` when `aegis install` runs; a socket owned by root's group is refused), so it can run `docker`. **Access to
the Docker socket is root-equivalent on the host**: the agent can start a privileged container that mounts `/`. The user
does not change that, and neither does anything `aegis install` renders. It buys least privilege for everything else:
the key, the checkout and the stack files are not root-owned, the agent's own process and `git`
do not run as root, and a bug that writes outside Docker does not write as root. A Docker socket proxy would filter API
calls, but Compose needs the calls that make a container privileged or mount a host path, so it would not remove the
root-equivalence and is not provided; [rootless Docker](#rootless-docker) does (the daemon runs as `aegis`).
The controller has no Docker socket. The helper container of
[Upgrading through git](#upgrading-through-git) runs the agent image as the image's user (root), as before.

**Files the agent writes for a stack.** The agent writes the rendered override and the decrypted `env_file`, `secrets` and
`.env` files as `aegis` (modes `0600` and `0700`, on the tmpfs under `/run/aegis-agent`) and `docker compose` reads them as
the same user. It never changes the owner of a host path a stack mounts: the Docker daemon creates a missing bind source as
root, as today, and a stack whose container runs as another uid sets that owner itself (`user:` in its compose file, or an
init step). A purge still removes such a path, because the delete runs in a throw-away container that mounts `/`.

## Rootless Docker

`aegis install` renders for a rootless daemon when `DOCKER_HOST` is `unix:///run/user/<uid>/...`. The daemon must be the
`aegis` user's: a socket of another user is refused. Set it up first, following Docker's rootless guide: the user
(`aegis` exists, see [above](#the-aegis-user)), its `/etc/subuid` and `/etc/subgid` ranges, `loginctl enable-linger aegis`
so that `/run/user/<uid>` and the daemon outlive a login, and the daemon itself. `sudo` drops `DOCKER_HOST`, so pass it on
the command line; without it `aegis install` renders for the rootful daemon:

```sh
sudo DOCKER_HOST="unix:///run/user/$(id -u aegis)/docker.sock" aegis install <flags>
```

The rendered agent differs from the rootful one:

- `user: "0:0"`, which in the daemon's user namespace is `aegis` on the host, and no `group_add`. The controller runs as
  `0:0` too, so that both can read the files and the ssh key `aegis` owns.
- `/run/user/<uid>` is mounted at the same path, in place of `/var/run/docker.sock`, and `DOCKER_HOST` names the socket in it.
- The `AEGIS_HOST_*` values are literal: the uid and gid of `aegis`, `/var/lib/aegis` as the home, the socket and
  `/run/user/<uid>`. A variable set for `aegis install` wins.

Setting `AEGIS_HOST_DOCKER_SOCKET` to a socket under `/run/user/` without the matching `DOCKER_HOST` is refused, since
`aegis install` would start the stacks on another daemon. A rootless socket outside `/run/user/` is not supported, and an
existing rootful install is not migrated to a rootless daemon. [`aegis render`](render.md) reads the same environment, so
give it the same `DOCKER_HOST`.

## Upgrading a root-owned install

An install made before the `aegis` user has `/var/lib/aegis` (checkout, `.git`, stacks, ssh key directory) owned by root and
the age key under the home of the user who ran `aegis install` (`/root/.config/sops/age/keys.txt` under `sudo -H`). `aegis install`
refuses it and prints one command per path; `--chown` runs the ones under Aegis's own directories:

```sh
sudo aegis install --create-user --chown <the flags of the first install>
```

The age key is copied, never regenerated: its recipient is in `.sops.yaml` and the encrypted files, so a new key would
lock them. `aegis install` copies the old key to the new place (`install -D -m 0600 -o aegis -g aegis <old> <new>`) and leaves
the old file; remove it once the agent works. An `--ssh-key-dir` outside `/var/lib/aegis` is printed as
`chown -R aegis:aegis '<dir>'` for you to run, because Aegis never changes a directory it does not own. A running agent
older than the release that has this user keeps running as root until `aegis install` recreates it, so upgrade as under
[Upgrading](#upgrading): stop the agent, merge the pull request that moves the reserved stacks, then run `aegis install` with
`--chown`. Keep the old agent stopped until then: it still writes root-owned files into the checkout.
A root agent also leaves root-owned directories in `/run/aegis-agent` (such as `aegis`, mode `0700`) that the `aegis` agent cannot read or remove: `aegis install` lists `/run/aegis-agent` among the paths it refuses, and `--chown` runs `chown -R aegis:aegis '/run/aegis-agent'`. An agent that still finds a directory it cannot remove at start logs a warning naming the path and starts anyway; a deploy that needs that directory fails until it is fixed.

Verifying it on a live host (jao-server) is a manual step for a release that includes #26, which keeps the agent from
breaking itself when the rendered stack differs from the committed one: after `aegis install`, `docker inspect` each container
(`.Config.User` is `<uid>:<gid>`), `ls -ln /var/lib/aegis` shows the `aegis` uid, `stat /run/aegis-agent` shows it too, and
`aegis sync` prints `running` on every stack.

## Secrets

The controller's long-lived OAuth credentials are written to `aegis/controller/controller.env`, encrypted
to the host's age key, as a SOPS dotenv file, and the controller reads them through an `env_file`, which the agent
decrypts onto tmpfs exactly like any other stack (`docs/sops.md`). So the plaintext is never in git or in a
file on disk. A running container's environment is another matter: Compose copies `env_file` values into
the container's environment, which Docker stores in its container config and `docker inspect` prints, so
anyone who can reach the Docker socket can read the credentials of the running controller. That is the
same exposure as any secret an Aegis stack gets through `env_file`, and it is why the credentials are not
put in `environment:` of the rendered compose file either.

The single-use `AEGIS_TS_AUTHKEY` reaches `docker compose` through its process environment and the sidecar reads
it from there. It is consumed when the node first joins and is useless afterwards, but `docker inspect` of
the sidecar container still shows it until the container is recreated. Nothing writes it to a file, a log
or an error.

The `--repo` URL must not carry credentials (`aegis install` refuses `https://token@host` and
`https://user:password@host`): they would show in the process list and be written to the checkout's git config.
Use a public remote, an SSH remote with `--ssh-key-dir`, or a credential helper together with the agent (and
controller) mounts described in "Before you run it". The
images are pinned by tag; `--image-tag` takes the tag you trust, and the agent holds the Docker socket, so
a re-pushed tag runs on the host.

## Limits

**The sidecar's operator.** The controller and the agent serve TLS with the node's `ts.net` certificate, which each asks `tailscaled` for; only root and the Tailscale operator may. The rendered sidecar runs `tailscaled` with `--operator=aegis` (`TS_EXTRA_ARGS`) and mounts the same `passwd` and `group` as the agent and the controller, so it knows the `aegis` user they run as. An install made before 0.4.0 gets both when you re-run `aegis install`. Tailscale has one operator per node: the agent and the controller of one host sit behind their own sidecars here, each with its operator, but the native units share one node, so a host that runs both natively runs them as one user ([systemd.md](systemd.md), [nixos.md](nixos.md)).

**Upgrading to 0.4.0.** The agent now serves TLS too ([agent.md](agent.md#https)): upgrade the controller, the agents and `aegis` together and re-run `aegis install` on every host. The controller's `AEGIS_AGENTS` is rendered with `https://<host>-aegis-agent.<tailnet>.ts.net:7480`, and the `--agents` entries of other hosts must be `https` full-name URLs too.

**The sidecar's privileges.** The `tailscale` sidecar of the agent and of the controller runs kernel networking, so it has the TUN device (`devices: [/dev/net/tun:/dev/net/tun]`) and `cap_add: [NET_ADMIN]`, the same two values the `expose` sidecar has and nothing else of the privileged kind; see [exposure.md](exposure.md#why-the-sidecar-has-the-tun-device-and-net_admin) for why userspace networking is not used and how they are checked.

**Orphaned children.** The rendered `agent` and `controller` services set `init: true`, so Docker's init is PID 1 and reaps the processes `git` or `docker` leave behind (a remote helper or `ssh` that outlives a timed-out `git`). Without it they piled up as defunct processes until `git` could not start and the controller reported `remote unreachable` (#252). An install made by an earlier version gets the init when you re-run `aegis install`, which re-renders the compose files.

**The sidecar restarting.** The agent and the controller share the namespace of their own tailscale sidecar
(`network_mode: service:tailscale`). When that sidecar restarts outside Compose (a crash, `docker restart`),
Docker gives it a new namespace and leaves them on the dead one, which Docker never restarts for them. Each
of them therefore looks every 5 seconds for the `tailscale0` interface in its own namespace and, once it has
seen it and it is gone, exits with status 1 and prints `Error: LinkLost` on stderr; the
`restart: unless-stopped` policy then starts it again on the sidecar's new namespace, so no manual restart is
needed (a few seconds without serving, while it restarts). A namespace that never had `tailscale0` (userspace
networking) is never watched. The stacks' own joined services are restarted by the agent's reconcile (#141).
On a host running an image older than this watchdog, recover with `docker restart` of the `agent` and
`controller` containers after the sidecar is healthy.

**Why the sidecars restarted on the first live host (#147).** The `aegis/agent` and `aegis/controller` sidecars showed a
restart count of 11 with exit code 0, 11 minutes after the first start: the container's `tailscale up` timed
out ("context deadline exceeded", 60 seconds each) while the host could not yet reach the Tailscale control
plane (DERP lookups failed with "network is unreachable"), the container stopped `tailscaled` and exited, and
the restart policy retried until the network was up. Every one of those restarts gave the sidecar a new
namespace, which left the agent and the controller started on the first one without a network.

**The agent reconciles its own stack.** Once `aegis/agent` is committed, the agent redeploys it on every
reconcile, and the first reconcile of the committed `aegis/agent` does so once, as described under
[What it does](#what-it-does). The agent never recreates itself in the middle of a reconcile: it hands its own
stack to a detached helper, as [Upgrading through git](#upgrading-through-git) describes. A running agent older
than v0.2.0 has no handoff, so the manual order under [Upgrading](#upgrading) applies when you upgrade from it.

The `aegis/controller` stack sets the variables the controller requires to start (`docs/controller.md`): `AEGIS_TS_CLIENT_ID` and
`AEGIS_TS_CLIENT_SECRET` (the encrypted `controller.env`), `AEGIS_ENROLL_TAGS` (from `--enroll-tags`),
`AEGIS_REPO_URL` (from `--repo`), `AEGIS_WORKDIR` (`/var/lib/aegis/work/repo`, a disposable checkout inside the container, empty on
every new container) and `AEGIS_LISTEN`, plus `AEGIS_AGENTS` so it tells the agents to reconcile, and `AEGIS_OPERATORS` (from `--operators`, when given). With `--ssh-key-dir`, the agent and the controller also mount that directory read-only as `/var/lib/aegis/home/.ssh`. The
branch (`main`) and the poll interval (60 seconds) keep the controller's defaults.

## Customising the reserved stacks

Git is the source of truth for `aegis/agent` and `aegis/controller`. `aegis install` only starts a host (first install, recovery, a new
host): its plain render runs until the first reconcile puts the committed version of `main` back. So the committed stacks may
carry hand edits beyond the render, and the settings below are set by editing them, not by `aegis install` flags. An `aegis install` rerun
briefly runs the plain render (no backups, no pushes, the read-only key on the controller) until the first reconcile.

`aegis validate` checks the reserved stacks against the fleet, offline, and rejects `aegis/agent` or `aegis/controller` (the
agent and the controller apply the same rules, so a stack that fails them is not deployed). One `aegis/agent` serves every host,
so its checks cover the stacks of all hosts and name the host in a violation.

| Stack | Setting | What it needs | `aegis validate` |
|-------|---------|---------------|------------------|
| agent | `AEGIS_BACKUP_IMAGE` | An image with `sh`, `tar`, `age`, `stat` and `chown` that runs as root ([backups.md](backups.md)). | Set when any stack declares `[backup]`. |
| agent | `[backup] archive.destination` of a stack | A writable volume of the agent that mounts the path at the same path (`/srv/backup:/srv/backup`; a parent directory counts). | Every destination is mounted. |
| agent | `AEGIS_HOST_UID`, `AEGIS_HOST_GID`, `AEGIS_HOST_HOME`, `AEGIS_HOST_DOCKER_SOCKET`, `AEGIS_HOST_RUNTIME_DIR` | The values of the user running Docker ([agent.md](agent.md#host-specific-paths-and-ids)). | Reads the literal values of the `environment:` and checks the stacks' `${AEGIS_HOST_*}` mounts against them; `--host-value` overrides. A value that interpolates (`${...}`) is unknown offline and keeps its stand-in. |
| controller | `AEGIS_PUSH_URL`, `AEGIS_PUSH_WORKDIR`, `AEGIS_GITHUB_TOKEN_FILE` | Image bumps committed back to the repository ([updates.md](updates.md)), with a write-enabled deploy key. | All three or none. |
| controller | `AEGIS_UPDATE_CHECK_SECS` | Seconds between looks at the registries ([updates.md](updates.md)). | Not checked. |
| controller | `AEGIS_WEBHOOK_LISTEN` and `AEGIS_WEBHOOK_SECRET` or `AEGIS_WEBHOOK_SECRET_FILE` | A push webhook ([webhooks.md](webhooks.md)). | A listener needs its secret in the `environment:`, a `_FILE` variable or an `env_file` (whose encrypted contents are not read). |
| controller | any `_FILE` variable (`AEGIS_GITHUB_TOKEN_FILE`, `AEGIS_WEBHOOK_SECRET_FILE`) | A path inside the container. | Below a mount target, or `/run/secrets/<name>` of a declared top-level secret with `file:` or `environment:` (not `external:`); a path that interpolates passes. |

**Secrets are SOPS in git.** The GitHub token, the webhook secret and the controller's write key are SOPS-encrypted files
referenced as compose `secrets:` of `aegis/controller`. Each is a whole file in the `binary` format of `sops`
([sops.md](sops.md#file-formats)). The agent decrypts them onto tmpfs like any stack's, and rotation is a commit. Keep other
secrets out of `aegis/agent`, whose files are read as they are (see [Upgrading through git](#upgrading-through-git)).

**Split deploy keys.** The agent keeps the read-only deploy key (the `--ssh-key-dir`, such as `/var/lib/aegis/ssh`). The
controller gets its own write-enabled deploy key, a SOPS secret, used for fetch and push: with a `github.com`-only
`AEGIS_PUSH_URL`, git cannot choose between two keys for the same host by URL, so the ssh `config` offers the write key first.
Anyone holding the host's SOPS key can then push branches, so protect the followed branch so that this stays to pull requests.

### The write key and the token

The example below needs `aegis install --with-controller --ssh-key-dir /var/lib/aegis/ssh`, a directory that holds the
read-only key (here `deploy-key`), `known_hosts` and `config`. Add to `.sops.yaml` a rule for the controller's files, with the
host's age key and a backup recipient:

```yaml
creation_rules:
  - path_regex: ^aegis/controller/
    age: age1hostjaoserver...,age1backupoffline...
```

Encrypt each file from outside the repository, so no plaintext lands in it. Run these from the repository root:

```sh
read -rs TOKEN   # paste the fine-grained token, then Enter
printf %s "$TOKEN" | sops encrypt --input-type binary --output-type binary \
  --filename-override aegis/controller/github-token /dev/stdin > aegis/controller/github-token
unset TOKEN
ssh-keygen -t ed25519 -N '' -f ~/aegis-write-key   # add ~/aegis-write-key.pub as a deploy key with write access
sops encrypt --input-type binary --output-type binary \
  --filename-override aegis/controller/write-key ~/aegis-write-key > aegis/controller/write-key
rm ~/aegis-write-key ~/aegis-write-key.pub
```

Then edit the committed `aegis/controller/compose.yaml` ([Customising the reserved stacks](#customising-the-reserved-stacks)),
adding to what `aegis install` rendered:

```yaml
services:
  controller:
    environment:
      AEGIS_PUSH_URL: git@github.com:me/infra.git
      AEGIS_PUSH_WORKDIR: /var/lib/aegis/work/push
      AEGIS_GITHUB_TOKEN_FILE: /run/secrets/github-token
    secrets:
      - github-token
      - write-key
secrets:
  github-token:
    file: ./github-token
  write-key:
    file: ./write-key
```

The `config` of the `--ssh-key-dir`, which the agent and the controller share, names the write key first:

```sshconfig
Host github.com
  IdentitiesOnly yes
  IdentityFile /run/secrets/write-key
  IdentityFile /var/lib/aegis/home/.ssh/deploy-key
```

Only the controller has `/run/secrets/write-key`; in the agent ssh skips the missing file and uses `deploy-key`. The decrypted
files are mode `0600` and owned by the `aegis` user the controller runs as, which OpenSSH accepts.

**A `file:` secret does not survive a container restart.** The agent removes the decrypted files once `docker compose up`
returns, so Docker cannot start the container again by itself (after a host reboot, a crash or a
[sidecar restart](#limits)): `docker start` fails with `no such file or directory`. The next reconcile of `aegis/controller`
places the files again, but the agent is told to reconcile by the controller; if the controller is down, run
`aegis install` again on the host, then `aegis sync`.

**A controller edit that breaks at run time is rolled back.** A controller that does not start would stop the
reconciles (the agent waits for the controller's push), so the agent guards `aegis/controller` like its own stack. It
records the image of every container of the project, applies the commit and then probes the containers as the
[handoff](#upgrading-through-git) does (every 5 seconds, up to 24 times, 3 probes in a row healthy). When they are not
healthy, it runs the stack again, through the same SOPS decryption, with every service on its previous image, and
reports the stack as failed for that commit (`the upgrade to commit <sha> was rolled back: <cause>`). It does not try
that commit again, not even after an agent restart (it is written to `aegis-controller.toml` in the agent's state directory, see
[agent.md](agent.md#rollback-markers)), until `main` has another commit. A reconcile that changes the controller therefore lasts up to two minutes
longer. A controller that did not run before is deployed without a wait, and a service the new compose file removed is
not restored. If the rollback itself fails, run `docker compose up -d` for the controller stack from the checkout
(`<checkout>/aegis/controller`) after merging the fix, or rerun `aegis install`.

## Rendering again

`aegis render` writes the base stacks again for the release of this `aegis`, without root or OAuth credentials, and `aegis install` keeps what it was given in `install.toml`. [render.md](render.md) says when to run which and describes the record.

## Upgrading through git

From v0.2.0 an upgrade is a commit: change the image tag of `aegis/agent` (and `aegis/controller`) and merge it.
The agent, which reconciles its own stack, does not recreate itself. When a reconcile reaches the stack of the
container it runs in (the agent compares the Compose project label of its own container with the stack), it
starts a detached helper container named `aegis-handoff-<project>` and goes on. The helper is the agent's
current image run as `aegis-agent handoff`, with the agent's volumes (the checkout, the state directory and the Docker socket):

1. It records the image of every container of the project.
2. It runs `docker compose up -d` for the stack at the commit, which recreates the agent.
3. It probes every 5 seconds, up to 24 times (120 seconds): every container must be running (a Compose
   health check, such as the sidecar's, must pass too), and 3 probes in a row must find it so. A container that
   exits, restarts or reports `unhealthy` fails the upgrade at once.
4. When the upgrade fails, it brings the stack up again with every service on the image it had before. It exits
   non-zero (`docker logs aegis-handoff-<project>` while it exists) and writes the commit into a marker of the agent's
   state directory ([agent.md](agent.md#rollback-markers)). The agent then reports that stack as failed for that commit
   (`the upgrade to commit <sha> was rolled back: <cause>`) and does not hand it off again until `main` has
   another commit.

The helper starts from the agent's own image, so it needs that image on the host, which it is. Limits: the
agent's own stack must expose no node, and its files are read as they are (no SOPS decryption), so keep secrets
out of `aegis/agent`. The rollback pins images, so a service that the new compose file removed is not restored.

**Order of a reconcile.** The agent applies its own stack last: after every other stack, `aegis/controller`
included, and after the removals. A commit that changes both reserved stacks therefore finishes the
controller's `docker compose up` before the handoff recreates the agent. An agent older than this fix applied
`aegis/agent` first, and a commit that bumped both could cut off the controller's `up` (seen moving 0.2.2 to
0.2.3): the new container stays in `Created`, the old one is stopped and the controller stays down.

**Recovering a cut-off controller.** Do not `docker start` the `Created` container: it lacks the inline Compose
`configs` (`/etc/passwd` and `/etc/group`), so ssh fails with `No user exists for uid` and every look reports
`remote unreachable`. A manual `docker compose up` cannot rebuild the agent's override, which holds the decrypted
`controller.env` on tmpfs only for the agent's own `up`. Copy the two files in with `docker cp` and start the
container, then let the agent re-apply the stack with `aegis sync`.

## Upgrading

`aegis install` cannot do this for you. It renders into `--stacks` and compares only with its own earlier
render there, never with the `aegis/` committed in the repository, and it cannot know whether the agent is
running or whether your pull request is merged. It also always runs `docker compose up -d`, so there is no
render-only run. The repository therefore has to lead, with the agent stopped while `main` changes:

1. Install the `aegis` binary of the new release (check it against the sha256 the release publishes) and confirm it with `aegis --version`.
2. `docker stop` the agent container. Nothing reconciles from here on, so `main` can change without the
   agent redeploying itself. Leave the controller up: its pushes to this host fail until step 4, which is expected, and step 4 recreates it if its tag changed.
3. Merge the pull request that moves the reserved `aegis/agent` and `aegis/controller` stacks to the new
   release: the new `--image-tag` in both compose files, and whatever else the release notes say the new
   layout renders. Editing the tag is enough when the notes name no other change.
4. Run `aegis install --image-tag <tag>` with the flags of the first install, including `--with-controller` and `--operators` when you used them (the OAuth
   credentials must be in the environment, as in every run). Keep the `--agents` entries of other hosts, but do not
   repeat this host: the agent installed here is always listed, so repeating it duplicates `AEGIS_AGENTS`.
   `aegis install` rewrites the files in `--stacks`, runs `up -d`, and starts the new agent, whose first reconcile
   sees a `main` that already names the new release.
5. Verify: `docker ps` shows the new image tags, and `aegis sync` prints `running` on every stack line (it
   answers 409 until the controller has loaded a commit, so retry after a moment). After that first reconcile,
   `diff -r <stacks>/aegis <checkout>/aegis` shows only your hand edits ([Customising the reserved
   stacks](#customising-the-reserved-stacks)); any other difference means step 3 missed a change in the render (`aegis install` only
   fetches the checkout, so run the diff after the reconcile, not before): commit it, and the running agent
   reconciles it.

At each step the reconciles are: none while the agent is stopped (2 and 3), one at step 4 against the merged
files, and then the ordinary ones.

**Recovering from the race.** With an agent older than v0.2.0 (no handoff), running `aegis install` first, and merging afterwards, starts the new agent against a
`main` that still names the old files. It reconciles them, recreates itself and is killed (exit 137),
leaving an old-tag container in `Created` state (seen on jao-server during rc.3). Recover with the same
steps: `docker stop` the agent (and `docker rm` that leftover `Created` container, which a daemon restart could
start later), merge the pull request of step 3, rerun `aegis install` as in step 4 and verify as in
step 5.

To move existing hand-written Compose stacks into the repository, see [migrating-from-compose.md](migrating-from-compose.md).
