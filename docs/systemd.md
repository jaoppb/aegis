# Running Aegis under systemd

`contrib/systemd/` holds hardened units that distribution packages (Arch, NixOS, later deb and rpm) share. NixOS has a module that does the install below for you: [nixos.md](nixos.md). They are an alternative to `aegis bootstrap` ([bootstrap.md](bootstrap.md)) for a host that already runs `tailscaled` and Docker.

| Unit | Runs | Needs |
|------|------|-------|
| `aegis-agent.service` | the `ghcr.io/jaoppb/aegis-agent` image | Docker, `tailscaled` |
| `aegis-controller.service` | the `ghcr.io/jaoppb/aegis-controller` image | Docker, `tailscaled` |
| `aegis-agent-native.service` | `/usr/bin/aegis-agent` | Docker, `tailscaled`, `git`, `sops`, `docker compose`, `tailscale` on the `PATH`, and a user `aegis` in the `docker` group |
| `aegis-controller-native.service` | `/usr/bin/aegis-controller` | `tailscaled`, `git` and `tailscale` on the `PATH` |

Prefer the container units: they ship the `docker`, `sops` and `tailscale` versions pinned by `flake.lock`. Install either variant of a role, never both. Docker is the only supported container runtime (rootful daemon); Podman is not supported.

## Install

1. Copy the units to `/etc/systemd/system/` (packages use `/usr/lib/systemd/system/`).
2. Copy `agent.env.example` to `/etc/aegis/agent.env` and `controller.env.example` to `/etc/aegis/controller.env`, mode `0600`, owner root. Fill them in following [agent.md](agent.md) and [controller.md](controller.md). Write values without quotes: Docker's `--env-file` keeps them.
3. Set `AEGIS_LISTEN` to the node's tailnet address. The units use `--network host` and the host's `tailscaled`, which answers `tailscale whois` through `/var/run/tailscale`; there is no sidecar unit.
4. Agent: create `/var/lib/aegis` holding the `repo` checkout (see [agent.md](agent.md)) and `/etc/aegis/age/keys.txt` (the age key, see [sops.md](sops.md)). Controller: create `/var/lib/aegis-controller`.
5. `systemctl enable --now aegis-agent.service` (or `aegis-controller.service`).

A unit does not start while its env file is missing.

## Pinning the image tag

`AEGIS_IMAGE_TAG` in the env file names the image tag (a release such as `0.1.0`); there is no `latest`. To upgrade, change it and `systemctl restart`. A drop-in works too: `systemctl edit aegis-agent` with `[Service]` and `Environment=AEGIS_IMAGE_TAG=0.2.0` (the env file wins when both set it, so use one place).

## Hardening

The container units drop every capability, set `no-new-privileges`, mount the root filesystem read-only (plus a small `/tmp` tmpfs) and mount only what the role needs: the Docker socket and the age key for the agent, the Tailscale socket (read-only) and a state directory. `--rm` and a removal in `ExecStartPre` keep the name free after a crash.

The agent's Docker socket is the host's root: anyone who controls the agent controls the host. That is inherent to driving `docker compose`, so the agent's isolation is only as strong as its access to the daemon.

The native units sandbox the process with systemd. The controller runs as a `DynamicUser` with a private `StateDirectory`. The agent runs as the user `aegis` in the `docker` group, with its checkout under `/var/lib/aegis` and `XDG_RUNTIME_DIR` at `/run/aegis-agent` for decrypted secrets.

`systemd-analyze security --offline=true` (systemd 262), recorded for these units:

| Unit | Exposure |
|------|----------|
| `aegis-controller-native.service` | 1.1 OK |
| `aegis-agent-native.service` | 1.3 OK |
| `aegis-agent.service`, `aegis-controller.service` | 9.4 UNSAFE |

The container units score badly because systemd only supervises the `docker run` client; the sandbox is Docker's (above), which the analyzer cannot see. The agent's low native score does not mean the agent is isolated: the `docker` group grants root.

## Checking the units

`just units-check` runs `systemd-analyze verify` on every unit in a scratch root that holds stand-ins for the programs and units they name, and is part of `just check-offline`.
