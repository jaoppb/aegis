# `services.aegis-controller`: the controller, as a hardened systemd service or an OCI container.
{ config, lib, pkgs, ... }:
let
  cfg = config.services.aegis-controller;
  helpers = import ./lib.nix { inherit lib; };
  inherit (helpers) mkSetting renderEnvironment;

  environment = renderEnvironment {
    AEGIS_LISTEN = cfg.settings.listen;
    AEGIS_REPO_URL = cfg.settings.repoUrl;
    AEGIS_WORKDIR = cfg.settings.workdir;
    AEGIS_REPO_BRANCH = cfg.settings.repoBranch;
    AEGIS_ENROLL_TAGS = cfg.settings.enrollTags;
    AEGIS_OPERATORS = cfg.settings.operators;
    AEGIS_AGENTS = lib.mapAttrsToList (host: url: "${host}=${url}") cfg.settings.agents;
    AEGIS_TS_CLIENT_ID = cfg.settings.tailscaleClientId;
  } // cfg.extraEnvironment;

  cliPath = with pkgs; [ git openssh tailscale ];
  image = cfg.image;
in
{
  options.services.aegis-controller = helpers.commonOptions { role = "controller"; inherit pkgs; } // {
    user = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "The user the controller runs as (native mode). `null` runs it as a systemd `DynamicUser`; a named user must exist.";
    };
    group = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "The group the controller runs as (native mode), with `user`.";
    };
    stateDirectory = lib.mkOption {
      type = lib.types.str;
      default = "aegis-controller";
      description = "The directory under `/var/lib` that holds the disposable checkout; `settings.workdir` lives in it.";
    };
    settings = {
      listen = mkSetting lib.types.str "`AEGIS_LISTEN`: the socket address to serve on, normally the tailnet address.";
      repoUrl = mkSetting lib.types.str "`AEGIS_REPO_URL`: the repository to follow, without credentials.";
      workdir = lib.mkOption {
        type = lib.types.str;
        default = "/var/lib/aegis-controller/work";
        description = "`AEGIS_WORKDIR`: the disposable checkout, a directory of its own.";
      };
      repoBranch = mkSetting lib.types.str "`AEGIS_REPO_BRANCH`: the branch to follow (default `main`).";
      enrollTags = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [ ];
        example = [ "tag:app" ];
        description = "`AEGIS_ENROLL_TAGS`: the ACL tags a stack's node may carry. Required.";
      };
      operators = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [ ];
        description = "`AEGIS_OPERATORS`: the Tailscale logins of the people who may use `aegis status`, `diff` and `sync`.";
      };
      agents = lib.mkOption {
        type = lib.types.attrsOf lib.types.str;
        default = { };
        example = { jao-server = "http://100.64.0.7:7480"; };
        description = "`AEGIS_AGENTS`: the agent URL of each host.";
      };
      tailscaleClientId = mkSetting lib.types.str "`AEGIS_TS_CLIENT_ID`: the Tailscale OAuth client id. The secret (`AEGIS_TS_CLIENT_SECRET`) belongs in `environmentFile`.";
    };
  };

  config = lib.mkIf cfg.enable (lib.mkMerge [
    {
      assertions = [
        {
          assertion = cfg.settings.listen != null && cfg.settings.repoUrl != null && cfg.settings.enrollTags != [ ];
          message = "services.aegis-controller.settings.listen, repoUrl and enrollTags are required.";
        }
        {
          assertion = cfg.mode != "container" || config.virtualisation.oci-containers.backend == "docker";
          message = "services.aegis-controller.mode = \"container\" needs virtualisation.oci-containers.backend = \"docker\".";
        }
      ];
      networking.firewall.allowedTCPPorts = lib.optional (cfg.openFirewall && cfg.settings.listen != null)
        (helpers.portOf cfg.settings.listen);
    }

    (lib.mkIf (cfg.mode == "native") {
      systemd.services.aegis-controller = {
        description = "Aegis controller";
        documentation = [ "https://github.com/jaoppb/aegis/blob/main/docs/nixos.md" ];
        wantedBy = [ "multi-user.target" ];
        wants = [ "network-online.target" ];
        after = [ "network-online.target" "tailscaled.service" ];
        path = cliPath;
        environment = environment // {
          HOME = "/var/lib/${cfg.stateDirectory}";
          SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
        };
        # The controller keeps no state: it needs a disposable checkout and the tailscale socket.
        serviceConfig = helpers.sandbox // {
          ExecStart = lib.getExe' cfg.package "aegis-controller";
          DynamicUser = cfg.user == null;
          User = lib.mkIf (cfg.user != null) cfg.user;
          Group = lib.mkIf (cfg.group != null) cfg.group;
          PrivateUsers = cfg.user == null;
          StateDirectory = cfg.stateDirectory;
          ReadOnlyPaths = [ "-/var/run/tailscale" ];
          EnvironmentFile = lib.mkIf (cfg.environmentFile != null) cfg.environmentFile;
        };
      };
    })

    (lib.mkIf (cfg.mode == "container") {
      virtualisation.docker.enable = lib.mkDefault true;
      virtualisation.oci-containers.containers.aegis-controller = {
        image = "${image.imageName}:${image.imageTag}";
        imageStream = image;
        inherit environment;
        environmentFiles = lib.optional (cfg.environmentFile != null) cfg.environmentFile;
        extraOptions = helpers.containerOptions;
        volumes = [
          "/var/run/tailscale:/var/run/tailscale:ro"
          "/var/lib/${cfg.stateDirectory}:/var/lib/aegis-controller"
        ];
      };
    })
  ]);
}
