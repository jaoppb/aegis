# Evaluation checks: the controller module, and both modules in container mode, build a system.
{ pkgs, module, nixpkgs }:
let
  system = nixpkgs.lib.nixosSystem {
    inherit (pkgs.stdenv.hostPlatform) system;
    modules = [
      module
      {
        boot.loader.grub.enable = false;
        fileSystems."/" = { device = "none"; fsType = "tmpfs"; };
        system.stateVersion = "25.05";
        services.tailscale.enable = true;
        services.aegis-controller = {
          enable = true;
          settings = {
            listen = "100.64.0.2:7480";
            repoUrl = "https://github.com/me/infra.git";
            enrollTags = [ "tag:app" ];
            agents.jao-server = "https://jao-server-aegis-agent.tailnet.ts.net:7480";
          };
          environmentFile = "/run/secrets/aegis-controller.env";
          tailscaleClientIdFile = "/run/secrets/aegis-ts-client-id";
          tailscaleClientSecretFile = "/run/secrets/aegis-ts-client-secret";
        };
        services.aegis-agent = {
          enable = true;
          mode = "container";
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
  config = system.config;

  # Both services natively, as different users: Tailscale has one operator per node, so this is refused.
  both = { agentUser, controllerUser }: (nixpkgs.lib.nixosSystem {
    inherit (pkgs.stdenv.hostPlatform) system;
    modules = [
      module
      {
        boot.loader.grub.enable = false;
        fileSystems."/" = { device = "none"; fsType = "tmpfs"; };
        system.stateVersion = "25.05";
        services.tailscale.enable = true;
        services.aegis-controller = {
          enable = true;
          user = controllerUser;
          settings = {
            listen = "100.64.0.2:7480";
            repoUrl = "https://github.com/me/infra.git";
            enrollTags = [ "tag:app" ];
          };
          tailscaleClientIdFile = "/run/secrets/aegis-ts-client-id";
          tailscaleClientSecretFile = "/run/secrets/aegis-ts-client-secret";
        };
        services.aegis-agent = {
          enable = true;
          user = agentUser;
          settings = {
            listen = "100.64.0.7:7480";
            host = "jao-server";
            controller = "https://ctl.tailnet.ts.net:7480";
          };
        };
      }
    ];
  }).config;
  # The controller alone, with `overrides` merged into its options.
  controllerWith = overrides: (nixpkgs.lib.nixosSystem {
    inherit (pkgs.stdenv.hostPlatform) system;
    modules = [
      module
      {
        boot.loader.grub.enable = false;
        fileSystems."/" = { device = "none"; fsType = "tmpfs"; };
        system.stateVersion = "25.05";
        virtualisation.oci-containers.backend = "docker";
        services.aegis-controller = {
          enable = true;
          settings = {
            listen = "100.64.0.2:7480";
            repoUrl = "https://github.com/me/infra.git";
            enrollTags = [ "tag:app" ];
          };
        } // overrides;
      }
    ];
  }).config;
  nativeWeb = config.systemd.services.aegis-controller.environment;
  dashboardOff = (controllerWith { dashboard.enable = false; }).systemd.services.aegis-controller.environment;
  agentContainer = (movedAgent "container");
  agentContainerRun = agentContainer.virtualisation.oci-containers.containers.aegis-agent;
  agentContainerUnit = agentContainer.systemd.services.docker-aegis-agent.serviceConfig;
  containerWeb = (controllerWith { mode = "container"; }).virtualisation.oci-containers.containers.aegis-controller.environment;
  containerOff = (controllerWith { mode = "container"; dashboard.enable = false; }).virtualisation.oci-containers.containers.aegis-controller.environment;
  containerVolumes = (controllerWith { mode = "container"; }).virtualisation.oci-containers.containers.aegis-controller.volumes;
  removedPackage = controllerWith { dashboard.package = pkgs.hello; };
  refused = c: builtins.any (a: !a.assertion) c.assertions;
  moved = { tailscaleSocket = "/run/ts/tailscaled.sock"; };
  movedSettings = {
    listen = "100.64.0.2:7480";
    repoUrl = "https://github.com/me/infra.git";
    enrollTags = [ "tag:app" ];
  } // moved;
  movedNative = (controllerWith { settings = movedSettings; }).systemd.services.aegis-controller;
  movedContainer = (controllerWith { mode = "container"; settings = movedSettings; }).virtualisation.oci-containers.containers.aegis-controller;
  movedAgent = mode: (system.extendModules {
    modules = [{ services.aegis-agent = { mode = nixpkgs.lib.mkForce mode; settings = moved; }; }];
  }).config;
  movedAgentNative = (movedAgent "native").systemd.services.aegis-agent;
  movedAgentContainer = (movedAgent "container").virtualisation.oci-containers.containers.aegis-agent;
  split = both { agentUser = "aegis"; controllerUser = "aegis-controller"; };
  shared = both { agentUser = "aegis"; controllerUser = "aegis"; };
in
assert movedNative.environment.AEGIS_TAILSCALE_SOCKET == "/run/ts/tailscaled.sock";
assert movedNative.serviceConfig.ReadOnlyPaths == [ "-/run/ts" ];
assert movedContainer.environment.AEGIS_TAILSCALE_SOCKET == "/run/ts/tailscaled.sock";
assert builtins.elem "/run/ts:/run/ts:ro" movedContainer.volumes;
assert movedAgentNative.environment.AEGIS_TAILSCALE_SOCKET == "/run/ts/tailscaled.sock";
assert movedAgentNative.serviceConfig.ReadOnlyPaths == [ "-/run/ts" ];
assert movedAgentContainer.environment.AEGIS_TAILSCALE_SOCKET == "/run/ts/tailscaled.sock";
assert builtins.elem "/run/ts:/run/ts:ro" movedAgentContainer.volumes;
assert !(nativeWeb ? AEGIS_TAILSCALE_SOCKET);
assert builtins.elem "/var/run/tailscale:/var/run/tailscale:ro" containerVolumes;
assert refused split;
assert !(refused shared);
assert builtins.elem "--operator=aegis" shared.services.tailscale.extraSetFlags;
assert !(nativeWeb ? AEGIS_DASHBOARD);
assert dashboardOff.AEGIS_DASHBOARD == "off";
assert !(containerWeb ? AEGIS_DASHBOARD);
assert containerOff.AEGIS_DASHBOARD == "off";
assert builtins.elem "/run/aegis-agent:/run/aegis-agent" agentContainerRun.volumes;
assert agentContainerRun.environment.XDG_RUNTIME_DIR == "/run/aegis-agent";
assert agentContainerUnit.User == "root";
assert agentContainerUnit.RuntimeDirectory == "aegis-agent";
assert agentContainerUnit.RuntimeDirectoryMode == "0700";
assert agentContainerUnit.RuntimeDirectoryPreserve == "yes";
assert agentContainerUnit.StateDirectory == "aegis";
assert refused removedPackage;
assert config.systemd.services.aegis-controller.serviceConfig.User == "aegis-controller";
assert config.users.users.aegis-controller.isSystemUser;
assert builtins.elem "--operator=aegis-controller" config.services.tailscale.extraSetFlags;
assert config.systemd.services.aegis-controller.environment.AEGIS_AGENTS == "jao-server=https://jao-server-aegis-agent.tailnet.ts.net:7480";
assert config.systemd.services.aegis-controller.serviceConfig.LoadCredential == [
  "aegis-ts-client-id:/run/secrets/aegis-ts-client-id"
  "aegis-ts-client-secret:/run/secrets/aegis-ts-client-secret"
];
assert builtins.elem "AEGIS_TS_CLIENT_SECRET_FILE=%d/aegis-ts-client-secret" config.systemd.services.aegis-controller.serviceConfig.Environment;
assert !(config.systemd.services.aegis-controller.environment ? AEGIS_TS_CLIENT_SECRET);
assert config.virtualisation.oci-containers.containers.aegis-agent.environment.SOPS_AGE_KEY_FILE == "/run/credentials/age-key";
assert config.systemd.services.docker-aegis-agent.serviceConfig.LoadCredential == [ "age-key:/etc/aegis/age/keys.txt" ];
assert builtins.elem "/run/credentials/docker-aegis-agent.service:/run/credentials:ro" config.virtualisation.oci-containers.containers.aegis-agent.volumes;
pkgs.runCommand "aegis-nixos-modules" { } ''
  echo ${config.systemd.services.aegis-controller.serviceConfig.ExecStart} > $out
''
