# `services.aegis-agent`: the per-host agent, as a hardened systemd service or an OCI container.
{ config, lib, pkgs, ... }:
let
  cfg = config.services.aegis-agent;
  controller = config.services.aegis-controller;
  helpers = import ./lib.nix { inherit lib; };
  inherit (helpers) mkSetting renderEnvironment;
  tailscaleDirectory = helpers.tailscaleDirectory cfg.settings.tailscaleSocket;

  environment = renderEnvironment {
    AEGIS_LISTEN = cfg.settings.listen;
    AEGIS_HOST = cfg.settings.host;
    AEGIS_CHECKOUT = cfg.settings.checkout;
    AEGIS_STATE = cfg.settings.state;
    AEGIS_CONTROLLER = cfg.settings.controller;
    AEGIS_RESERVED = cfg.settings.reserved;
    AEGIS_TAILSCALE_SOCKET = cfg.settings.tailscaleSocket;
    SOPS_AGE_KEY_FILE = if cfg.mode == "container" && cfg.ageKeyFile != null then "${helpers.containerCredentials}/age-key" else null;
  } // cfg.extraEnvironment;

  # The CLIs the agent shells out to: the versions nixpkgs pins, like the image's `runtimeClis`.
  cliPath = with pkgs; [ docker-compose git openssh ];
  image = cfg.image;
  credentials = lib.optionalAttrs (cfg.ageKeyFile != null) { age-key = cfg.ageKeyFile; };
in
{
  options.services.aegis-agent = helpers.commonOptions { role = "agent"; inherit pkgs; } // {
    user = lib.mkOption {
      type = lib.types.str;
      default = "aegis";
      description = "The user the agent runs as (native mode). `aegis` is created, in the `docker` group, and made the Tailscale operator when `services.tailscale` is enabled, since `tailscaled` gives the certificate only to root and the operator; any other user must exist, be able to use the Docker socket and be the operator. A host that also runs the native controller needs both services under one user (Tailscale has one operator per node).";
    };
    group = lib.mkOption {
      type = lib.types.str;
      default = "aegis";
      description = "The group the agent runs as (native mode).";
    };
    stateDirectory = lib.mkOption {
      type = lib.types.path;
      default = "/var/lib/aegis";
      description = "Holds the checkout, the agent's `state` directory and its HOME. Container mode mounts it at `/var/lib/aegis`.";
    };
    ageKeyFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = "/etc/aegis/age/keys.txt";
      description = "The agent's age key (see docs/sops.md), as a path outside the Nix store. systemd loads it as the credential `age-key` (`LoadCredential=`), so the unit environment never holds it.";
    };
    settings = {
      listen = mkSetting lib.types.str "`AEGIS_LISTEN`: the socket address to serve on, normally the node's tailnet address.";
      host = mkSetting lib.types.str "`AEGIS_HOST`: the host this agent deploys, the directory name under `hosts/`.";
      checkout = lib.mkOption {
        type = lib.types.str;
        default = "/var/lib/aegis/repo";
        description = "`AEGIS_CHECKOUT`: a git working tree of the repository with an `origin` remote, cloned beforehand. The module does not clone it.";
      };
      state = lib.mkOption {
        type = lib.types.str;
        default = "/var/lib/aegis/state";
        description = "`AEGIS_STATE`: the directory outside the checkout that holds the agent's rollback markers. The module creates `<stateDirectory>/state` for the agent's user; set this to that path (in container mode, its path inside the container, under `/var/lib/aegis`).";
      };
      controller = mkSetting lib.types.str "`AEGIS_CONTROLLER`: the controller's base URL.";
      tailscaleSocket = mkSetting lib.types.str "`AEGIS_TAILSCALE_SOCKET`: the absolute path of the socket of `tailscaled` (default `/var/run/tailscale/tailscaled.sock`). Its directory is what the service reads and the container mounts.";
      reserved = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [ ];
        description = "`AEGIS_RESERVED`: the reserved `aegis/` stacks this host deploys.";
      };
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      assertions = [
        {
          assertion = cfg.settings.listen != null && cfg.settings.host != null && cfg.settings.controller != null;
          message = "services.aegis-agent.settings.listen, host and controller are required.";
        }
        {
          # Tailscale has one operator per node, and `tailscaled` gives a certificate only to root and the operator.
          assertion = !(cfg.mode == "native" && controller.enable && controller.mode == "native") || cfg.user == controller.user;
          message = "services.aegis-agent and services.aegis-controller both run natively, but Tailscale has one operator per node and `tailscaled` gives their TLS certificate only to the operator: set services.aegis-controller.user = \"${cfg.user}\" (or services.aegis-agent.user to the controller's user) so both run as one user.";
        }
        {
          assertion = cfg.mode != "container" || config.virtualisation.oci-containers.backend == "docker";
          message = "services.aegis-agent.mode = \"container\" needs virtualisation.oci-containers.backend = \"docker\".";
        }
      ];
      virtualisation.docker.enable = lib.mkDefault true;
      # The agent's rollback markers: native mode owns them as its user, the container runs as root.
      systemd.tmpfiles.rules = [
        "d ${cfg.stateDirectory}/state 0700 ${if cfg.mode == "native" then "${cfg.user} ${cfg.group}" else "root root"} -"
      ];
      networking.firewall.allowedTCPPorts = lib.optional (cfg.openFirewall && cfg.settings.listen != null)
        (helpers.portOf cfg.settings.listen);
    }

    (lib.mkIf (cfg.mode == "native") {
      users.users = lib.mkIf (cfg.user == "aegis") {
        aegis = {
          isSystemUser = true;
          group = cfg.group;
          home = cfg.stateDirectory;
          extraGroups = [ "docker" ];
        };
      };
      users.groups = lib.mkIf (cfg.group == "aegis") { aegis = { }; };
      # The agent asks `tailscaled` for its TLS certificate, which only root and the operator may.
      services.tailscale.extraSetFlags = lib.mkIf config.services.tailscale.enable [ "--operator=${cfg.user}" ];

      systemd.services.aegis-agent = {
        description = "Aegis agent";
        documentation = [ "https://github.com/jaoppb/aegis/blob/main/docs/nixos.md" ];
        wantedBy = [ "multi-user.target" ];
        wants = [ "network-online.target" ];
        after = [ "network-online.target" "docker.service" "tailscaled.service" ];
        requires = [ "docker.service" ];
        path = cliPath;
        environment = environment // {
          HOME = cfg.stateDirectory;
          XDG_RUNTIME_DIR = "/run/aegis-agent";
          # Where `docker-compose` finds the buildx plugin it builds with.
          DOCKER_CLI_PLUGIN_DIRS = "${pkgs.docker-buildx}/libexec/docker/cli-plugins";
          SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
        } // cfg.extraEnvironment;
        # Whoever can use the Docker socket controls the host: the docker group is the trust boundary.
        serviceConfig = helpers.sandbox // {
          ExecStart = lib.getExe' cfg.package "aegis-agent";
          User = cfg.user;
          Group = cfg.group;
          SupplementaryGroups = [ "docker" ];
          StateDirectory = lib.mkIf (cfg.stateDirectory == "/var/lib/aegis") "aegis";
          RuntimeDirectory = "aegis-agent";
          ReadWritePaths = [ cfg.stateDirectory "/run/aegis-agent" ];
          ReadOnlyPaths = [ "-${tailscaleDirectory}" ];
          EnvironmentFile = lib.mkIf (cfg.environmentFile != null) cfg.environmentFile;
          LoadCredential = helpers.loadCredential credentials;
          Environment = lib.optional (cfg.ageKeyFile != null) "SOPS_AGE_KEY_FILE=%d/age-key";
        };
      };
    })

    (lib.mkIf (cfg.mode == "container") {
      # The agent is root without capabilities: systemd hands the directories to `User=root` at
      # start, also when native mode left them to another user (see contrib/systemd).
      systemd.services.docker-aegis-agent.serviceConfig = {
        LoadCredential = helpers.loadCredential credentials;
        User = "root";
        StateDirectory = lib.mkIf (cfg.stateDirectory == "/var/lib/aegis") "aegis";
        StateDirectoryMode = lib.mkIf (cfg.stateDirectory == "/var/lib/aegis") "0750";
        RuntimeDirectory = "aegis-agent";
        RuntimeDirectoryMode = "0700";
        RuntimeDirectoryPreserve = "yes";
      };
      virtualisation.oci-containers.containers.aegis-agent = {
        image = "${image.imageName}:${image.imageTag}";
        imageStream = image;
        # A host tmpfs at the same path inside, so the Docker daemon sees the decrypted `file:` secrets.
        environment = { XDG_RUNTIME_DIR = "/run/aegis-agent"; } // environment;
        environmentFiles = lib.optional (cfg.environmentFile != null) cfg.environmentFile;
        extraOptions = helpers.containerOptions;
        volumes = [
          "/var/run/docker.sock:/var/run/docker.sock"
          "${tailscaleDirectory}:${tailscaleDirectory}:ro"
          "${cfg.stateDirectory}:/var/lib/aegis"
          "/run/aegis-agent:/run/aegis-agent"
        ] ++ lib.optional (cfg.ageKeyFile != null)
          "/run/credentials/docker-aegis-agent.service:${helpers.containerCredentials}:ro";
      };
    })
  ]);
}
