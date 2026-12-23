# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

The v0.1.0 interface is a CLI. The web dashboard (a separate TypeScript app, #32) is the surface this record serves for design work: from v0.4.0 the controller serves it at `/` beside the API (from v0.5.0 the files are embedded in its binary and served by default; `AEGIS_DASHBOARD=off` turns it off), and the app reads everything it shows from `/v1` as an operator.

## Stack

- **Core:** Rust, domain-driven (Cargo workspace, domain / application / adapters layers), with boundaries enforced by `arch-lint` as in `jaoppb/tools`.
- **Adapters (v0.1.0):** shell out to the `docker-compose` CLI behind ports, call the Docker Engine API for the other Docker work, ask the local API of `tailscaled` for peers, names and certificates, and read and write SOPS files natively (age only, `crates/sops`; v0.1.0 shelled out to `sops`). Minting Tailscale keys uses the Tailscale HTTP API, because the CLI cannot mint keys. Compose stays on the `docker-compose` CLI until #402 (v0.7.0).
- **UI:** a separate TypeScript web app talking to the controller's HTTP API. It is not part of the MVP, but the API boundary exists from day one.
- **Toolchain:** Nix flake devShell, `just`, Lefthook, GitHub Actions, issue and repository rules from `jaoppb/tools`.

## Users

A self-hoster running Docker Compose stacks on one or more personal hosts, starting with the author's own `jao-server`. They want the stacks, their secrets and their tailnet exposure to live in one git repository and to converge on their own, instead of SSH-ing in and editing `compose.yml` and `.env` files by hand.

## Product Purpose

Aegis is a GitOps container manager for Compose. A git repository is the single source of truth. Aegis pulls it, decrypts secrets, exposes services on the tailnet with HTTPS, keeps images current, and reconciles every host to match it.

Success for v0.1.0: every stack on `jao-server` runs from the repo through Aegis, and no plaintext `.env` file remains on the host.

## Positioning

Komodo, Portainer GitOps, doco-cd and Dockge each cover a slice. Aegis treats **Tailscale as the network and identity plane**:

- Every tailnet node a stack declares gets its own hostname and its own key, which Aegis mints from an OAuth client.
- HTTPS comes from ts.net certificates.
- The controller and agents trust each other through tailnet identity.
- Secrets are SOPS files that only the target host can decrypt.

The tailscale sidecar and Caddy boilerplate that each stack used to hand-write is generated.

## Operating Context

- **Repo layout:** `hosts/<host>/<stack>/compose.yaml`, plus an optional `aegis.toml` per stack for exposure, update policy and lifecycle.
- **Topology:** one controller handles git sync, Tailscale OAuth, image updates and the API. A thin agent per host drives the local Docker socket, including rootless sockets under `/run/user/<uid>/docker.sock`.
- **Transport:** controller and agents talk over the tailnet. ACL tags `tag:aegis-controller` and `tag:aegis-agent` limit who can connect, and each request is checked with Tailscale WhoIs.
- **Incumbent setup:** `jao-server:~/containers`, which is not in git. One directory per stack, each with a hand-written tailscale sidecar and Caddy on the shared tailscale socket. The tailnet name is hardcoded, `TS_AUTHKEY`/`TS_AUTH_KEY` naming is inconsistent, secrets sit in plaintext `.env` files, a `scripts/certificate.sh` copies raw certs out, and `sharefile` builds local images from Dockerfiles.

## Capabilities and Constraints

### Decisions

- **Users and runtime:** self-hosters running Docker Compose on 1 to N hosts. Git is the source of truth.
- **Topology:** controller plus agents. Running stacks survive a controller outage.
- **Secrets:** SOPS in the repo. **Each agent decrypts** with its own age key; `.sops.yaml` creation rules scope recipients per host. The controller never sees plaintext. Decrypted values go to tmpfs or env and are never written to disk in plaintext.
- **Image updates:** the controller detects new tags or digests and **commits the bump back to git**, either as a PR or with auto-merge depending on per-stack policy. The normal sync deploys it, so rollback is `git revert`. Services built from the repo are skipped. The policy is a stack default with per-service overrides, an update level (`patch`, `minor`, `major`) or a semver range, and an optional tag filter ([docs/updates.md](docs/updates.md)).
- **Backups:** a stack declares scheduled backups of its named volumes in `[backup]` in `aegis.toml`. The agent copies each listed volume into an `age`-encrypted archive in a directory of its host, optionally after a pre-command or with the stack stopped, keeps the newest `keep` archives and reports failed or overdue backups in `aegis status`. Backups never go into git. Restore is a documented, tested procedure ([docs/backups.md](docs/backups.md)).
- **Tailscale:** an OAuth client mints **single-use, pre-authorized, tagged, non-ephemeral** keys, only when a sidecar has no state yet. Node state lives in a named volume, so hostnames stay stable. Purge deletes the node through the API. Agents enroll the same way. A node whose tags change in git is retagged through the API, within the tags stack nodes may carry, and reported when it cannot be.
- **Sidecars:** **Aegis injects them.** `compose.yaml` describes only the app. `[nodes.<hostname>]` in `aegis.toml` makes Aegis render, per node, a compose override with the tailscale sidecar and, for HTTPS `routes` (one or several paths of the hostname, each to a service and port), Caddy (generated Caddyfile, ts.net certificate through the socket). The rendered overrides can be viewed with `aegis diff`. A node that serves raw TCP or UDP rather than HTTP (NFS, SMB, DNS) lists the services to `join` to its network namespace instead, with no Caddy, and one node may have both. A stack may declare several nodes, each with its own hostname, key and state; every node carries the stack's `tags` unless it sets its own, which replace them for that node and never merge, every node needs at least one effective tag, a hostname belongs to one active stack, and a stack with `tags` and no node is rejected.
- **Certificates:** ts.net HTTPS only; public and own domains are a non-goal. An app that needs the raw certificate files gets them exported: `certs = ["<service>", ...]` on a node renews `fullchain.pem` and `privkey.pem` into a named volume that those services mount read-only (v0.3.0, [docs/exposure.md](docs/exposure.md#exporting-certificates)).
- **Mounts:** persistent data uses **named volumes or absolute host paths only**. A relative bind mount is valid only if the path exists in the repo and is mounted `:ro` (config files). Anything else fails validation at sync time.
- **Builds:** compose `build:` is supported. The agent builds from the checked-out repo and tags the image with the commit SHA.
- **Removal:** deleting a stack from git runs `compose down`. Volumes and data are kept and shown as orphaned. A full wipe is declarative: set `state = "purged"` under `[lifecycle]` in `aegis.toml`, a tombstone kept in git. Aegis then runs down, deletes the named volumes and declared absolute paths, and removes the tailnet node.
- **Bootstrap:** Aegis runs as containers. `aegis install` installs it once under a reserved `aegis/` directory in the repo, and from then on upgrades are git commits. The agent never recreates itself in the middle of a reconcile; it hands off to a detached process and rolls back on a failed health check. The safe handoff ships in v0.2.0; an older agent has none.
- **Sync trigger:** the controller polls git, and a signed webhook (GitHub push or any HMAC-signing sender) makes it look at once; polling stays as the fallback ([docs/webhooks.md](docs/webhooks.md)).

### Non-goals

- Scheduling, placement or orchestration across hosts. Assigning a stack to a host is a directory, not a decision Aegis makes.
- Kubernetes, Swarm or Nomad support.
- Multi-user, roles or tenancy. One operator.
- Working without Tailscale. Aegis depends on Tailscale by design.
- Deleting data implicitly. Only the `purged` tombstone deletes volumes.
- Floating-tag, in-place updates in the style of Watchtower.
- Public or own domains: no internet-facing listeners, ACME DNS-01, DNS provider credentials or managed DNS records, because the tailnet is the perimeter and an own domain would only be a nicer name than the ts.net one at a disproportionate cost.
- In v0.1.0: the web UI, image auto-update and a verified multi-host fleet. Webhooks arrived in v0.2.0.

### Open questions

- **Controller state:** decided (#30): the view of the fleet stays derived (git plus what the agents report), and the controller keeps one local store for the history of reconcile events, a `SQLite` file (`events.db` in `AEGIS_STATE_DIR`, memory when unset), at most 1000 events per host. Losing it loses history only; nothing is needed to recover the fleet, so there is nothing to back up.
- **Poll interval:** set the default during implementation. **Per-host reconcile concurrency:** decided: hosts reconcile in parallel with no cap, and one host never has two calls at once.

### Risks

- The agent mounts the Docker socket, so a compromised agent or controller means root (or rootless-user) control of the host.
- Self-upgrade handoff: a bad agent release could stop reconciling, including the fix for itself. Needs a health-checked rollback.
- Migration: hand-made tailnet nodes must be deleted before Aegis mints new ones, or hostnames become `vaultwarden-1` and certs and bookmarks break.
- Committing back to git for updates gives the controller write access to the repo. A leaked token can deploy anything. The write remote and a repository-scoped GitHub token are optional and separate from the read key, and the controller only writes branches and pull requests (never the followed branch directly); protect that branch ([docs/updates.md](docs/updates.md#committing-a-bump)).
- Parsing CLI output in the v0.1.0 adapters is brittle across docker and tailscale versions; the native SOPS reader must keep up with the SOPS format, which its MAC check and `sops` fixtures guard. The flake needs to pin them.
- Losing an age key makes that host's secrets unrecoverable unless a backup recipient is configured.

## Brand Commitments

Name: **Aegis**. Tagline: "GitOps-driven container manager".

## Evidence on Hand

No users, benchmarks or screenshots exist yet. The incumbent `jao-server` stacks (vaultwarden, monitoring, sharefile, ai-memory) are the real migration target and test corpus; ferrous and pihole are dropped and proxy stays hand-run.

## Product Principles

1. **Git is the truth, and the host is disposable.** Anything that changes running state goes through a commit, including image bumps and purges.
2. **Never lose data by accident.** Deleting data is explicit, declarative and auditable.
3. **Plain Compose stays runnable.** A stack's `compose.yaml` stays a valid Compose file. Aegis adds overrides; it does not take over the format.
4. **Boundaries before features.** The domain never knows about a CLI. Adapters are replaceable, and arch-lint enforces this.
5. **The tailnet is the perimeter.** Identity, transport and HTTPS all come from Tailscale.
