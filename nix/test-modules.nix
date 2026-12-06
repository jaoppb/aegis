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
        services.aegis-controller = {
          enable = true;
          settings = {
            listen = "100.64.0.2:7480";
            repoUrl = "https://github.com/me/infra.git";
            enrollTags = [ "tag:app" ];
            agents.jao-server = "http://100.64.0.7:7480";
          };
          environmentFile = "/run/secrets/aegis-controller.env";
        };
        services.aegis-agent = {
          enable = true;
          mode = "container";
          ageKeyFile = "/etc/aegis/age/keys.txt";
          settings = {
            listen = "100.64.0.7:7480";
            host = "jao-server";
            controller = "http://100.64.0.2:7480";
          };
        };
      }
    ];
  };
  config = system.config;
in
assert config.systemd.services.aegis-controller.serviceConfig.DynamicUser;
assert config.systemd.services.aegis-controller.environment.AEGIS_AGENTS == "jao-server=http://100.64.0.7:7480";
assert config.virtualisation.oci-containers.containers.aegis-agent.environment.SOPS_AGE_KEY_FILE == "/etc/aegis/age/keys.txt";
pkgs.runCommand "aegis-nixos-modules" { } ''
  echo ${config.systemd.services.aegis-controller.serviceConfig.ExecStart} > $out
''
