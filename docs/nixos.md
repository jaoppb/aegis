# Running Aegis on NixOS

The flake exposes `nixosModules.default` (the agent and the controller), `overlays.default` and a VM test. They are an alternative to `aegis install` ([install.md](install.md)) and to the hand-installed units of [systemd.md](systemd.md), whose hardening the native services copy.

## Use the flake

```nix
{
  inputs.aegis.url = "github:jaoppb/aegis";

  outputs = { nixpkgs, aegis, ... }: {
    nixosConfigurations.jao-server = nixpkgs.lib.nixosSystem {
      modules = [
        aegis.nixosModules.default
        {
          services.aegis-agent = {
            enable = true;
            ageKeyFile = "/etc/aegis/age/keys.txt";
            settings = {
              listen = "100.64.0.7:7480";
              host = "jao-server";
              controller = "https://ctl.tailnet.ts.net:7480";
            };
          };
        }
      ];
    };
  };
}
```

The module adds `overlays.default` to `nixpkgs.overlays`, which provides `pkgs.aegis` (the CLI, with its completions and man pages), `pkgs.aegis-agent`, `pkgs.aegis-controller` and the images `pkgs.aegis-agent-image` and `pkgs.aegis-controller-image`. Add the overlay yourself (`nixpkgs.overlays = [ aegis.overlays.default ]`) to use the packages without the module, for example `environment.systemPackages = [ pkgs.aegis ];`. Import `nixosModules.aegis-agent` or `nixosModules.aegis-controller` to take one role without the overlay, and set `package` and `image` yourself.

## Options

Both roles have the same options under `services.aegis-agent` and `services.aegis-controller`.

| Option | Meaning |
|--------|---------|
| `enable` | Run the role. |
| `mode` | `native` (default): a hardened systemd service running the Nix-built static binary, with `docker-compose`, `git` and `ssh` of nixpkgs on its `PATH`. `container`: the Nix-built image, run by `virtualisation.oci-containers` with Docker (Podman is not supported) and the options of the container units in [systemd.md](systemd.md). |
| `package`, `image` | The binary (native) and the image (container). |
| `settings.*` | The non-secret `AEGIS_*` variables, typed: see [agent.md](agent.md) and [controller.md](controller.md) for each. Lists join with commas; `controller.settings.agents` is an attribute set of host to URL. |
| `environmentFile` | A path read by systemd (or Docker) at start, never copied into the Nix store: written by sops-nix, agenix or by hand. Prefer the credential options below for secrets: a variable here is in the unit environment. |
| `extraEnvironment` | More variables. They are in the store: no secrets. |
| `openFirewall` | Open the TCP port of `settings.listen`. Leave it closed: the node is reached over the tailnet. |
| `user`, `group` | Native mode. The agent defaults to the user `aegis`, which the module creates in the `docker` group; the controller defaults to the user `aegis-controller`, which the module creates and, when `services.tailscale` is enabled, makes the Tailscale operator (`services.tailscale.extraSetFlags`), so `tailscaled` gives it its TLS certificate. The agent is made the operator the same way (`aegis`), and **Tailscale has one operator per node**: with both services native on one host, set `services.aegis-controller.user = "aegis"` (the module asserts the two users are the same, with that fix in its message). Any other user must be the operator too. A user you name must exist (for the agent, with access to the Docker socket). |
| `stateDirectory` | Agent: the directory with the checkout and `HOME` (default `/var/lib/aegis`). Controller: the name under `/var/lib` (default `aegis-controller`). |
| `settings.state` | Agent: `AEGIS_STATE`, the directory for its [rollback markers](agent.md#rollback-markers) (default `/var/lib/aegis/state`, which is `<stateDirectory>/state`). The module creates it, owned by the agent's user. |
| `stateDirectory` in container mode | systemd hands `/var/lib/aegis` to root at start (`StateDirectory=`), also after native mode. Another `stateDirectory` is not handed over: make root its owner yourself. Decrypted secrets stay in the host tmpfs `/run/aegis-agent`, as in [systemd.md](systemd.md#decrypted-secrets). |
| `ageKeyFile` | Agent: the age key ([sops.md](sops.md)), a path outside the store. systemd loads it as the credential `age-key` (`LoadCredential=`), in both modes. |
| `dashboard.enable` | Controller: serve the [dashboard](controller.md#dashboard) the binary embeds at `/`. On by default; `false` sets `AEGIS_DASHBOARD=off`, in both modes (`extraEnvironment` still overrides). `dashboard.package` was removed in 0.5.0: delete it from your configuration. |
| `settings.tailscaleSocket` | Both: `AEGIS_TAILSCALE_SOCKET`, the absolute path of the socket of `tailscaled` (unset: `/var/run/tailscale/tailscaled.sock`). Its directory is what the native service reads and the container mounts read-only at the same path. |
| `tailscaleClientIdFile`, `tailscaleClientSecretFile` | Controller: files with the Tailscale OAuth client, outside the store. systemd loads them as the credentials `aegis-ts-client-id` and `aegis-ts-client-secret`, in both modes, and the controller reads them through `AEGIS_TS_CLIENT_ID_FILE` and `AEGIS_TS_CLIENT_SECRET_FILE`. |

The module turns on `virtualisation.docker` for the agent (and for either role in container mode).

## What the module does not do

- It does not clone the repository: the agent needs `settings.checkout` (default `/var/lib/aegis/repo`) to be a clone with an `origin` remote, owned by the agent's user, before it starts.
- It does not run `tailscaled`: enable `services.tailscale` and give the node its tags ([tailscale-acl.md](tailscale-acl.md)). The services read `/var/run/tailscale`.
- It does not hold secrets: the age key and the Tailscale OAuth secret stay on the host, outside the store.

The agent's Docker socket is the host's root: see Hardening in [systemd.md](systemd.md).

## Checks

`nix flake check` builds two checks. `nixos-agent` is a `nixosTest` that boots a VM, enables `services.aegis-agent` from the module and checks that the agent serves TLS as the user `aegis` without restarting (it needs KVM). The VM joins no tailnet: a fake `tailscaled` gives the agent its name and a certificate made for the test. `nixos-modules` evaluates the controller in native mode and both roles in container mode, and checks that both services native under two users are refused.
