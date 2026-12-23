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
  containerWeb = (controllerWith { mode = "container"; }).virtualisation.oci-containers.containers.aegis-controller.environment;
  containerOff = (controllerWith { mode = "container"; dashboard.enable = false; }).virtualisation.oci-containers.containers.aegis-controller.environment;
  removedPackage = controllerWith { dashboard.package = pkgs.hello; };
  refused = c: builtins.any (a: !a.assertion) c.assertions;
  split = both { agentUser = "aegis"; controllerUser = "aegis-controller"; };
  shared = both { agentUser = "aegis"; controllerUser = "aegis"; };
in
assert refused split;
assert !(refused shared);
assert builtins.elem "--operator=aegis" shared.services.tailscale.extraSetFlags;
assert !(nativeWeb ? AEGIS_DASHBOARD);
assert dashboardOff.AEGIS_DASHBOARD == "off";
assert !(containerWeb ? AEGIS_DASHBOARD);
assert containerOff.AEGIS_DASHBOARD == "off";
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
