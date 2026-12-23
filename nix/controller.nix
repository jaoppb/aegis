# `services.aegis-controller`: the controller, as a hardened systemd service or an OCI container.
{ config, lib, pkgs, ... }:
let
  cfg = config.services.aegis-controller;
  helpers = import ./lib.nix { inherit lib; };
  inherit (helpers) mkSetting renderEnvironment;
  tailscaleDirectory = helpers.tailscaleDirectory cfg.settings.tailscaleSocket;

  environment = renderEnvironment {
    AEGIS_LISTEN = cfg.settings.listen;
    AEGIS_REPO_URL = cfg.settings.repoUrl;
    AEGIS_WORKDIR = cfg.settings.workdir;
    AEGIS_REPO_BRANCH = cfg.settings.repoBranch;
    AEGIS_ENROLL_TAGS = cfg.settings.enrollTags;
    AEGIS_OPERATORS = cfg.settings.operators;
    AEGIS_AGENTS = lib.mapAttrsToList (host: url: "${host}=${url}") cfg.settings.agents;
    AEGIS_TS_CLIENT_ID = cfg.settings.tailscaleClientId;
    AEGIS_TAILSCALE_SOCKET = cfg.settings.tailscaleSocket;
  } // lib.optionalAttrs (!cfg.dashboard.enable) {
    AEGIS_DASHBOARD = "off";
  } // lib.optionalAttrs (cfg.mode == "container") (
    lib.mapAttrs' (name: _: lib.nameValuePair (credentialVariable name) "${helpers.containerCredentials}/${name}") credentials
  ) // cfg.extraEnvironment;

  # The Tailscale OAuth client files, each a systemd credential read through its `_FILE` variable.
  credentials = lib.filterAttrs (_: path: path != null) {
    aegis-ts-client-id = cfg.tailscaleClientIdFile;
    aegis-ts-client-secret = cfg.tailscaleClientSecretFile;
  };
  credentialVariable = name: {
    aegis-ts-client-id = "AEGIS_TS_CLIENT_ID_FILE";
    aegis-ts-client-secret = "AEGIS_TS_CLIENT_SECRET_FILE";
  }.${name};

  cliPath = with pkgs; [ git openssh ];
  image = cfg.image;
in
{
  imports = [
    (lib.mkRemovedOptionModule [ "services" "aegis-controller" "dashboard" "package" ]
      "The controller embeds the dashboard in its binary; remove this option. `services.aegis-controller.dashboard.enable = false` turns the dashboard off.")
  ];

  options.services.aegis-controller = helpers.commonOptions { role = "controller"; inherit pkgs; } // {
    user = lib.mkOption {
      type = lib.types.str;
      default = "aegis-controller";
      description = "The user the controller runs as (native mode). `aegis-controller` is created, and made the Tailscale operator when `services.tailscale` is enabled, since `tailscaled` gives the certificate only to root and the operator; any other user must exist and be the operator.";
    };
    group = lib.mkOption {
      type = lib.types.str;
      default = "aegis-controller";
      description = "The group the controller runs as (native mode).";
    };
    stateDirectory = lib.mkOption {
      type = lib.types.str;
      default = "aegis-controller";
      description = "The directory under `/var/lib` that holds the disposable checkout; `settings.workdir` lives in it.";
    };
    dashboard.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Serve the dashboard the controller embeds at `/`. `false` sets `AEGIS_DASHBOARD=off`, in both modes.";
    };
    tailscaleClientIdFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = "/run/secrets/aegis-ts-client-id";
      description = "A file with the Tailscale OAuth client id, outside the Nix store. systemd loads it as the credential `aegis-ts-client-id`; use it instead of `settings.tailscaleClientId`.";
    };
    tailscaleClientSecretFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = "/run/secrets/aegis-ts-client-secret";
      description = "A file with the Tailscale OAuth client secret, outside the Nix store. systemd loads it as the credential `aegis-ts-client-secret`, so the unit environment never holds it.";
    };
    settings = {
      listen = mkSetting lib.types.str "`AEGIS_LISTEN`: the socket address to serve on, normally the tailnet address.";
      repoUrl = mkSetting lib.types.str "`AEGIS_REPO_URL`: the repository to follow, without credentials.";
      workdir = lib.mkOption {
        type = lib.types.str;
        default = "/var/lib/aegis-controller/work";
        description = "`AEGIS_WORKDIR`: the disposable checkout, a directory of its own.";
      };
      tailscaleSocket = mkSetting lib.types.str "`AEGIS_TAILSCALE_SOCKET`: the absolute path of the socket of `tailscaled` (default `/var/run/tailscale/tailscaled.sock`). Its directory is what the service reads and the container mounts.";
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
        example = { jao-server = "https://jao-server.tailnet.ts.net:7480"; };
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
        {
          assertion = cfg.settings.tailscaleClientId == null || cfg.tailscaleClientIdFile == null;
          message = "services.aegis-controller: set only one of settings.tailscaleClientId and tailscaleClientIdFile.";
        }
      ];
      networking.firewall.allowedTCPPorts = lib.optional (cfg.openFirewall && cfg.settings.listen != null)
        (helpers.portOf cfg.settings.listen);
    }

    (lib.mkIf (cfg.mode == "native") {
      users.users = lib.mkIf (cfg.user == "aegis-controller") {
        aegis-controller = {
          isSystemUser = true;
          group = cfg.group;
        };
      };
      users.groups = lib.mkIf (cfg.group == "aegis-controller") { aegis-controller = { }; };
      # The controller asks `tailscaled` for its TLS certificate, which only root and the operator may.
      services.tailscale.extraSetFlags = lib.mkIf config.services.tailscale.enable [ "--operator=${cfg.user}" ];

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
          User = cfg.user;
          Group = cfg.group;
          StateDirectory = cfg.stateDirectory;
          ReadOnlyPaths = [ "-${tailscaleDirectory}" ];
          EnvironmentFile = lib.mkIf (cfg.environmentFile != null) cfg.environmentFile;
          LoadCredential = helpers.loadCredential credentials;
          Environment = lib.mapAttrsToList (name: _: "${credentialVariable name}=%d/${name}") credentials;
        };
      };
    })

    (lib.mkIf (cfg.mode == "container") {
      systemd.services.docker-aegis-controller.serviceConfig.LoadCredential = helpers.loadCredential credentials;
      virtualisation.docker.enable = lib.mkDefault true;
      virtualisation.oci-containers.containers.aegis-controller = {
        image = "${image.imageName}:${image.imageTag}";
        imageStream = image;
        inherit environment;
        environmentFiles = lib.optional (cfg.environmentFile != null) cfg.environmentFile;
        extraOptions = helpers.containerOptions;
        volumes = [
          "${tailscaleDirectory}:${tailscaleDirectory}:ro"
          "/var/lib/${cfg.stateDirectory}:/var/lib/aegis-controller"
        ] ++ lib.optional (credentials != { })
          "/run/credentials/docker-aegis-controller.service:${helpers.containerCredentials}:ro";
      };
    })
  ]);
}
