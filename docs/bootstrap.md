# Bootstrap

`aegis bootstrap` installs Aegis on a host once. It generates the host's age key, joins the host to the
tailnet, and starts the agent (and, with `--with-controller`, the controller) as compose stacks from the
GHCR images. After that, upgrades are git commits.

## Before you run it

The host needs `docker` with the compose plugin, `git`, `age` (for `age-keygen`) and `sops` 3.9 or later on
the `PATH`. Run it as root, or as a user who can reach the Docker socket and owns `/var/lib/aegis` (or point
`--checkout` and `--stacks` at directories it owns). The age key lands in the home of that user:
`/root/.config/sops/age/keys.txt` for root. Under `sudo`, `HOME` may still be the caller's, so check where
the key ends up before you rely on the path.

The agent runs as root in its container, so the checkout must be owned by root: git refuses a repository
owned by another uid as "dubious ownership", and Aegis never sets `safe.directory`. Bootstrap checks the
owner of an existing `--checkout` directory first and, when it is not uid 0, exits before it creates the
age key, clones, writes or starts anything, naming the owner and the fix: `chown -R 0:0 '<checkout>'`, or
remove the directory so bootstrap clones it again as root. It assumes rootful Docker, where the agent is
uid 0 on the host, and it checks the directory only, not the files inside (a `.git` owned by another uid
still fails in the agent). A checkout that does not exist yet is cloned as the user running bootstrap, so
run it as root (`sudo` is enough) when `--checkout` is the default.

The agent container fetches the repository itself on every reconcile, and so does the controller with
`--with-controller`. `--repo` is either a remote the containers can read without credentials, such as a public
HTTPS URL, or an SSH remote together with `--ssh-key-dir`. For a private repository, create a directory on the
host that holds a read-only deploy key, a `known_hosts` with the remote's host key and an ssh `config` that names
the key (`IdentityFile /var/lib/aegis/home/.ssh/<key>`), and pass it as `--ssh-key-dir`: bootstrap mounts it
read-only as `/var/lib/aegis/home/.ssh` (the `.ssh` of `HOME` in the images) in the agent and, with
`--with-controller`, the controller, so no file needs a hand edit. The containers run as root, and ssh refuses a `config` or key that another user owns or that others can write: `chown -R root:root` the directory, `chmod 600` the key and `chmod 644` or stricter the `config`. The user database has no usable shell, so `ProxyCommand` and `LocalCommand` in that `config` do not work. The mount is read-only, so ssh cannot add a
host to `known_hosts` itself: the file must already list the remote. Other mounts (an SSH agent socket, a
credential helper) are still yours to add to the compose files and commit. A URL with credentials in it (`https://token@host/...`) is refused.

You also need a Tailscale OAuth client with the `auth_keys` (write) scope and both `tag:aegis-agent` and
`tag:aegis-controller` selected as its tags, so it can mint keys for them. The policy must also let
`tag:aegis-controller` own both role tags in `tagOwners` (`"tag:aegis-agent": ["autogroup:admin",
"tag:aegis-controller"]`, and the same for `tag:aegis-controller`); owned by `autogroup:admin` alone, the mint
fails with `requested tags [...] are invalid or not permitted`. `docs/tailscale-acl.md` has the full snippet and
the reason. With `--with-controller` the same client becomes the controller's:
it also needs the `devices:core` scope (the controller reads the tailnet's name and deletes nodes) and
every tag you pass to `--enroll-tags` declared in `tagOwners` and either selected on it or owned by
`tag:aegis-controller`, or the controller's first enrolment fails (`docs/exposure.md` has the controller settings). An agent-only bootstrap needs only
`auth_keys` and the two role tags. Every bootstrap needs it in the environment, including an
agent-only one, so it spreads that client's credentials across the hosts you bootstrap.

The OAuth client id and secret are read from the environment, never from arguments, so they stay out of
the process list:

```sh
export AEGIS_TS_CLIENT_ID=...
export AEGIS_TS_CLIENT_SECRET=...
aegis bootstrap --repo https://github.com/me/infra.git --host jao-server \
  --controller http://jao-server-aegis-controller:7480 \
  --with-controller --enroll-tags tag:app
```

| Flag | Meaning | Default |
|------|---------|---------|
| `--repo` | The git remote of the Aegis repository. | required |
| `--host` | The host's name: the directory under `hosts/`. | required |
| `--controller` | The URL the agent reports to. | required |
| `--with-controller` | Also install the controller on this host. | agent only |
| `--agents` | With `--with-controller`: the agents of other hosts, comma-separated `host=url` pairs (`AEGIS_AGENTS` of the controller). The agent installed here is always listed first, at `http://<host>-aegis-agent:7480`. No credentials in a URL. | this host only |
| `--enroll-tags` | With `--with-controller`: the ACL tags a stack's node may carry, comma-separated (`AEGIS_ENROLL_TAGS` of the controller). Never an Aegis role tag. | required with the controller |
| `--operators` | With `--with-controller`: the Tailscale logins, comma-separated, of the people who may use `aegis status`, `diff` and `sync` (`AEGIS_OPERATORS` of the controller, see [controller.md](controller.md)), such as `ada@example.com`. Needs `--with-controller`; the same login rules as `AEGIS_OPERATORS`; written in plaintext to the rendered compose file (a login is not a secret). | nobody |
| `--ssh-key-dir` | A host directory holding the deploy key, `known_hosts` and ssh `config`, mounted read-only as `/var/lib/aegis/home/.ssh` in the agent and, with `--with-controller`, the controller. Absolute path. | no mount |
| `--checkout` | Where the repository is cloned (`AEGIS_CHECKOUT` of the agent). | `/var/lib/aegis/repo` |
| `--stacks` | Where the `aegis/` stack files are rendered. | `/var/lib/aegis/stacks` |
| `--image-tag` | The tag of the `ghcr.io/jaoppb/aegis-agent` and `aegis-controller` images. Another tag than the version of `aegis` is refused, see below. | the version of `aegis` |
| `--allow-image-tag-mismatch` | Needs `--image-tag`: go on with a tag that is not the version of `aegis`, with a warning on standard error. | refuse |

### Image tag and the version of `aegis`

`aegis version` prints the release of the binary. The files `bootstrap` renders (the compose file, its mounts and environment) are the layout of that release, so images of another release may expect a different one: an older binary renders no `--ssh-key-dir` mount or `AEGIS_OPERATORS` for newer images. When `--image-tag` is not the version of `aegis`, `bootstrap` exits `2` before it touches the host and names both versions. Install the `aegis` of the release you want, or pass `--allow-image-tag-mismatch` to go on with a warning. Without `--image-tag` the images are the binary's own release and nothing is checked. A flag this binary does not know is refused the same way (`unknown argument`), so an old binary never ignores a newer flag.

## What it does

1. Generates the age key at `$XDG_CONFIG_HOME/sops/age/keys.txt` (else `~/.config/sops/age/keys.txt`,
   the file `sops` reads by default; mode `0600`) with `age-keygen`, unless one exists, and prints its
   recipient. Put that recipient in `.sops.yaml` for `hosts/<host>/**`. `aegis/controller/controller.env`
   is encrypted to this host's key alone: add a `creation_rules` entry for `aegis/**` (with a backup
   recipient, as `docs/sops.md` recommends) if you want it re-encrypted for more keys.
2. Clones the repository read-only into `--checkout`, or fetches it when it is already there. Bootstrap
   never pushes.
3. Renders `aegis/agent/compose.yaml` (and `aegis/controller/` with `--with-controller`) below
   `--stacks`: a Tailscale sidecar with the `tailscale-state` volume bootstrap probes (the stacks of `hosts/` use `tailscale-state-<hostname>` per node), and the Aegis container sharing its network.
4. Mints a single-use, pre-authorized, tagged key for each sidecar whose state volume is empty, and runs
   `docker compose up -d` for each stack. The controller starts first so the agent can report to it.
   The rendered agent takes `AEGIS_HOST_UID`, `AEGIS_HOST_GID`, `AEGIS_HOST_HOME`, `AEGIS_HOST_DOCKER_SOCKET` and `AEGIS_HOST_RUNTIME_DIR` from the environment of Compose (`${AEGIS_HOST_HOME:-}` and the like), which is how stacks name host-specific paths ([agent.md](agent.md#host-specific-paths-and-ids)). Bootstrap sets them for its `docker compose up` from its own environment, defaulting the uid and gid to those of the user running `aegis bootstrap` and `AEGIS_HOST_HOME` to its `HOME`. Set `AEGIS_HOST_DOCKER_SOCKET` (and `AEGIS_HOST_RUNTIME_DIR`) when you run a rootless daemon. The agent then keeps passing them to every stack it deploys, so a later `aegis/agent` redeploy sees the same values.
5. Sets `AEGIS_RESERVED` on the agent to the stacks it installed, so the agent keeps deploying them from
   the repository.

### Sidecar images

The sidecars of the agent and the controller run the images the fleet file `aegis/aegis.toml` pins ([exposure.md](exposure.md#the-sidecar-images)), so a rerun never puts the built-in images back over a pin you committed. Bootstrap reads the file from the checkout as it stands when it starts, which keeps the fetch of the checkout overlapping the rest: a host with no checkout yet renders the built-in images, so after the agent has cloned the repository, rerun `aegis bootstrap` to render the pinned ones (or edit the two compose files). A fleet file that cannot be read or has an invalid `[images]` stops bootstrap before it touches a stack. The compose files bootstrap renders are literal, so after you bump a pin, rerun bootstrap and commit the rendered `aegis/` again to keep `aegis/agent` and `aegis/controller` in git on the same image.

Copy the rendered `aegis/` directory into your repository and commit it. Aegis never commits for you.
Until then the agent reconciles no `aegis/` stack, and the `up` that bootstrap ran is all that keeps them
running. A `--repo` repository that does not hold `aegis/` yet is fine. To move to a new release later, see
[Upgrading](#upgrading).

While it runs, bootstrap prints a line to stderr when each step begins and another with its duration when it ends: the age key, the checkout, then for each stack its files, its sidecar state and `docker compose up`. A slow step is visible while it runs, and stdout keeps only the report.

Rerunning it creates nothing twice: the age key and the encrypted credentials are reused, no key is
minted while a sidecar's state volume holds a node, and the files are left alone when they have not
changed. The report says "nothing to do" in that case. Success means Compose started the containers: the
sidecar has a healthcheck and the agent and controller wait for it, but bootstrap does not wait for the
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

## Secrets

The controller's long-lived OAuth credentials are written to `aegis/controller/controller.env`, encrypted
with `sops` to the host's age key, and the controller reads them through an `env_file`, which the agent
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

The `--repo` URL must not carry credentials (bootstrap refuses `https://token@host` and
`https://user:password@host`): they would show in the process list and be written to the checkout's git config.
Use a public remote, an SSH remote with `--ssh-key-dir`, or a credential helper together with the agent (and
controller) mounts described in "Before you run it". The
images are pinned by tag; `--image-tag` takes the tag you trust, and the agent holds the Docker socket, so
a re-pushed tag runs on the host.

## Limits

**The sidecar's privileges.** The `tailscale` sidecar of the agent and of the controller runs kernel networking, so it has the TUN device (`devices: [/dev/net/tun:/dev/net/tun]`) and `cap_add: [NET_ADMIN]`, the same two values the `expose` sidecar has and nothing else of the privileged kind; see [exposure.md](exposure.md#why-the-sidecar-has-the-tun-device-and-net_admin) for why userspace networking is not used and how they are checked.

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
`AEGIS_REPO_URL` (from `--repo`), `AEGIS_WORKDIR` (a disposable checkout inside the container, empty on
every new container) and `AEGIS_LISTEN`, plus `AEGIS_AGENTS` so it tells the agents to reconcile, and `AEGIS_OPERATORS` (from `--operators`, when given). With `--ssh-key-dir`, the agent and the controller also mount that directory read-only as `/var/lib/aegis/home/.ssh`. The
branch (`main`) and the poll interval (60 seconds) keep the controller's defaults.

## Upgrading through git

From v0.2.0 an upgrade is a commit: change the image tag of `aegis/agent` (and `aegis/controller`) and merge it.
The agent, which reconciles its own stack, does not recreate itself. When a reconcile reaches the stack of the
container it runs in (the agent compares the Compose project label of its own container with the stack), it
starts a detached helper container named `aegis-handoff-<project>` and goes on. The helper is the agent's
current image run as `aegis-agent handoff`, with the agent's volumes (the checkout and the Docker socket):

1. It records the image of every container of the project.
2. It runs `docker compose up -d` for the stack at the commit, which recreates the agent.
3. It probes every 5 seconds, up to 24 times (120 seconds): every container must be running (a Compose
   health check, such as the sidecar's, must pass too), and 3 probes in a row must find it so. A container that
   exits, restarts or reports `unhealthy` fails the upgrade at once.
4. When the upgrade fails, it brings the stack up again with every service on the image it had before. It exits
   non-zero (`docker logs aegis-handoff-<project>` while it exists) and writes the commit into
   `.git/aegis-handoff-failed` in the checkout. The agent then reports that stack as failed for that commit
   (`the upgrade to commit <sha> was rolled back: <reason>`) and does not hand it off again until `main` has
   another commit.

The helper starts from the agent's own image, so it needs that image on the host, which it is. Limits: the
agent's own stack must expose no node, and its files are read as they are (no SOPS decryption), so keep secrets
out of `aegis/agent`. The rollback pins images, so a service that the new compose file removed is not restored.

## Upgrading

`aegis bootstrap` cannot do this for you. It renders into `--stacks` and compares only with its own earlier
render there, never with the `aegis/` committed in the repository, and it cannot know whether the agent is
running or whether your pull request is merged. It also always runs `docker compose up -d`, so there is no
render-only run. The repository therefore has to lead, with the agent stopped while `main` changes:

1. Install the `aegis` binary of the new release (check it against the sha256 the release publishes) and confirm it with `aegis --version`.
2. `docker stop` the agent container. Nothing reconciles from here on, so `main` can change without the
   agent redeploying itself. Leave the controller up: its pushes to this host fail until step 4, which is expected, and step 4 recreates it if its tag changed.
3. Merge the pull request that moves the reserved `aegis/agent` and `aegis/controller` stacks to the new
   release: the new `--image-tag` in both compose files, and whatever else the release notes say the new
   layout renders. Editing the tag is enough when the notes name no other change.
4. Run `aegis bootstrap --image-tag <tag>` with the flags of the first install, including `--with-controller` and `--operators` when you used them (the OAuth
   credentials must be in the environment, as in every run). Keep the `--agents` entries of other hosts, but do not
   repeat this host: the agent installed here is always listed, so repeating it duplicates `AEGIS_AGENTS`.
   Bootstrap rewrites the files in `--stacks`, runs `up -d`, and starts the new agent, whose first reconcile
   sees a `main` that already names the new release.
5. Verify: `docker ps` shows the new image tags, and `aegis sync` prints `running` on every stack line (it
   answers 409 until the controller has loaded a commit, so retry after a moment). After that first reconcile,
   `diff -r <stacks>/aegis <checkout>/aegis` is empty; a difference means step 3 missed a change (bootstrap only
   fetches the checkout, so run the diff after the reconcile, not before): commit it, and the running agent
   reconciles it.

At each step the reconciles are: none while the agent is stopped (2 and 3), one at step 4 against the merged
files, and then the ordinary ones.

**Recovering from the race.** With an agent older than v0.2.0 (no handoff), running bootstrap first, and merging afterwards, starts the new agent against a
`main` that still names the old files. It reconciles them, recreates itself and is killed (exit 137),
leaving an old-tag container in `Created` state (seen on jao-server during rc.3). Recover with the same
steps: `docker stop` the agent (and `docker rm` that leftover `Created` container, which a daemon restart could
start later), merge the pull request of step 3, rerun bootstrap as in step 4 and verify as in
step 5.

To move existing hand-written Compose stacks into the repository, see [migrating-from-compose.md](migrating-from-compose.md).
