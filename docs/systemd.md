# Running Aegis under systemd

`contrib/systemd/` holds hardened units that distribution packages (Arch, NixOS, later deb and rpm) share. NixOS has a module that does the install below for you: [nixos.md](nixos.md). They are an alternative to `aegis install` ([install.md](install.md)) for a host that already runs `tailscaled` and Docker.

| Unit | Runs | Needs |
|------|------|-------|
| `aegis-agent.service` | the `ghcr.io/jaoppb/aegis-agent` image | Docker, `tailscaled` |
| `aegis-controller.service` | the `ghcr.io/jaoppb/aegis-controller` image | Docker, `tailscaled` |
| `aegis-agent-native.service` | `/usr/bin/aegis-agent` | Docker, `tailscaled`, `git`, `docker-compose` on the `PATH`, and a user `aegis` in the `docker` group |
| `aegis-controller-native.service` | `/usr/bin/aegis-controller` | `tailscaled`, and `git` on the `PATH` |

Prefer the container units: they ship the `docker-compose` version pinned by `flake.lock`. Install either variant of a role, never both. Docker is the only supported container runtime (rootful daemon); Podman is not supported.

## Install

1. Copy the units to `/etc/systemd/system/` (packages use `/usr/lib/systemd/system/`).
2. Copy `agent.env.example` to `/etc/aegis/agent.env` and `controller.env.example` to `/etc/aegis/controller.env`, mode `0600`, owner root. Fill them in following [agent.md](agent.md) and [controller.md](controller.md). Write values without quotes: Docker's `--env-file` keeps them.
3. Set `AEGIS_LISTEN` to the node's tailnet address. The units use `--network host` and the host's `tailscaled`, which answers on its socket in `/var/run/tailscale`; there is no sidecar unit.
4. Agent: create `/var/lib/aegis` holding the `repo` checkout (see [agent.md](agent.md)). The container unit runs the agent as root without capabilities, so at start systemd hands `/var/lib/aegis` and everything in it to root when the directory has another owner, such as the `aegis` of the Arch packages or of the native unit (which takes it back the same way). Controller: create `/var/lib/aegis-controller`.
5. Write the secrets as credential files in `/etc/aegis/credentials/` (mode `0600`, owner root; see below).
6. `systemctl enable --now aegis-agent.service` (or `aegis-controller.service`).

A unit does not start while its env file is missing.

The controller serves the [dashboard](controller.md#dashboard) its binary embeds at `/` by default. Put `AEGIS_DASHBOARD=off` in `controller.env` to turn it off.

## Secrets as systemd credentials

The units load every secret with `LoadCredential=`, so no secret is in the unit environment, in `/proc/<pid>/environ` or in `systemctl show`. systemd copies each file into a private, per-unit tmpfs directory (`%d`, `/run/credentials/<unit>`), readable only by the service, and removes it when the unit stops.

| Role | Credential file | Read through |
|------|-----------------|--------------|
| Controller | `/etc/aegis/credentials/aegis-ts-client-id` | `AEGIS_TS_CLIENT_ID_FILE` |
| Controller | `/etc/aegis/credentials/aegis-ts-client-secret` | `AEGIS_TS_CLIENT_SECRET_FILE` |
| Agent | `/etc/aegis/credentials/age-key` (the age key, see [sops.md](sops.md)) | `SOPS_AGE_KEY_FILE` |

The native units set the variable to `%d/<name>`. The container units mount `%d` read-only at `/run/credentials` and set the variable to the file there. The binaries read a secret from the variable itself or, when `<NAME>_FILE` names a file, from that file (one trailing newline is trimmed); an empty file, an unreadable file, or both `<NAME>` and `<NAME>_FILE` set, stops the start with an error that names the variables and never shows a value. `AEGIS_TS_CLIENT_ID` is not a secret: `AEGIS_TS_CLIENT_ID=...` in the env file works when you drop the id credential from a drop-in.

A unit does not start while a credential file is missing. Create them with, for example, `install -m 0600 /dev/stdin /etc/aegis/credentials/aegis-ts-client-secret`.

To keep them encrypted at rest with the host's TPM or credential key, encrypt each file and switch the directive in a drop-in (`systemctl edit aegis-controller`):

```sh
systemd-creds encrypt --name=aegis-ts-client-secret secret.txt /etc/aegis/credentials/aegis-ts-client-secret
```

```ini
[Service]
LoadCredential=
LoadCredentialEncrypted=aegis-ts-client-secret:/etc/aegis/credentials/aegis-ts-client-secret
LoadCredential=aegis-ts-client-id:/etc/aegis/credentials/aegis-ts-client-id
```

Upgrading from an env file: move `AEGIS_TS_CLIENT_ID` and `AEGIS_TS_CLIENT_SECRET` (controller) or the age key at `SOPS_AGE_KEY_FILE` (agent) into credential files and delete them from the env file, because a variable and its `_FILE` twin together are refused.

## Decrypted secrets

The agent decrypts a stack's secrets to tmpfs, and the Docker daemon reads the source of a compose `file:` secret from the host, so both agent units keep them in the host directory `/run/aegis-agent` (`XDG_RUNTIME_DIR`). The container unit mounts it at the same path inside the container, as `aegis install` does, and has systemd create it, owned by root with mode `0700`. `RuntimeDirectoryPreserve=yes` keeps it when the unit stops, so containers with a file secret can restart while the agent is down.

## Pinning the image tag

`AEGIS_IMAGE_TAG` in the env file names the image tag (a release such as `0.1.0`); there is no `latest`. To upgrade, change it and `systemctl restart`. A drop-in works too: `systemctl edit aegis-agent` with `[Service]` and `Environment=AEGIS_IMAGE_TAG=0.2.0` (the env file wins when both set it, so use one place).

## Hardening

The container units drop every capability, set `no-new-privileges`, mount the root filesystem read-only (plus a small `/tmp` tmpfs) and mount only what the role needs: for the agent the Docker socket, the credentials directory, the Tailscale socket (read-only), its state directory and `/run/aegis-agent`; for the controller the Tailscale socket and a state directory. `--rm` and a removal in `ExecStartPre` keep the name free after a crash.

The agent's Docker socket is the host's root: anyone who controls the agent controls the host. That is inherent to driving the Docker daemon, so the agent's isolation is only as strong as its access to the daemon.

The native units sandbox the process with systemd. The controller runs as the fixed user `aegis-controller` (created by the Arch packages through `sysusers.d`; elsewhere `useradd --system aegis-controller`), which must be the Tailscale operator, `tailscale set --operator=aegis-controller`, because `tailscaled` gives the TLS certificate only to root and the operator ([controller.md](controller.md#https)); the container unit runs as root in the container and needs nothing. It has a private `StateDirectory` (`/var/lib/aegis-controller`), which also holds the event history when the env file sets `AEGIS_STATE_DIR=/var/lib/aegis-controller/state` ([controller.md](controller.md#event-history-and-drift)). The agent runs as the user `aegis` in the `docker` group and, for the same reason (it serves TLS with its own certificate), must be the Tailscale operator: `tailscale set --operator=aegis` (the container unit runs as root and needs nothing). **Tailscale has one operator per node**, so on a host that runs the native controller and the native agent both units run as one user: add a drop-in for the controller with `User=aegis` and `Group=aegis` and make `aegis` the operator, or the other way round. It runs in the `docker` group, with its checkout under `/var/lib/aegis` and `XDG_RUNTIME_DIR` at `/run/aegis-agent` for decrypted secrets.

`systemd-analyze security --offline=true` (systemd 262), recorded for these units:

| Unit | Exposure |
|------|----------|
| `aegis-controller-native.service` | 1.1 OK |
| `aegis-agent-native.service` | 1.3 OK |
| `aegis-agent.service`, `aegis-controller.service` | 9.4 UNSAFE |

The container units score badly because systemd only supervises the `docker run` client; the sandbox is Docker's (above), which the analyzer cannot see. The agent's low native score does not mean the agent is isolated: the `docker` group grants root.

## Checking the units

`just units-check` runs `systemd-analyze verify` on every unit in a scratch root that holds stand-ins for the programs and units they name, and is part of `just check-offline`.
