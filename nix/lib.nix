# Helpers the agent and controller modules share: option builders, the environment a role is
# configured with and the systemd sandbox of the native units (the same as contrib/systemd).
{ lib }:
rec {
  # `AEGIS_*` variables whose value is null are left out; a list joins with commas.
  renderEnvironment = values:
    lib.mapAttrs (_: value: if builtins.isList value then lib.concatStringsSep "," value else toString value)
      (lib.filterAttrs (_: value: value != null && value != [ ]) values);

  # Where the socket of `tailscaled` lives: the directory a unit reads and a container mounts.
  tailscaleDirectory = socket: if socket == null then "/var/run/tailscale" else builtins.dirOf socket;

  mkSetting = type: description: lib.mkOption { type = lib.types.nullOr type; inherit description; default = null; };

  # Options every role has: the service switch, how it runs, who runs it and where its secrets are.
  commonOptions = { role, pkgs }: {
    enable = lib.mkEnableOption "the Aegis ${role}";
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs."aegis-${role}";
      defaultText = lib.literalExpression "pkgs.aegis-${role}";
      description = "The static `aegis-${role}` binary (native mode).";
    };
    image = lib.mkOption {
      type = lib.types.package;
      default = pkgs."aegis-${role}-image";
      defaultText = lib.literalExpression "pkgs.aegis-${role}-image";
      description = "The image Nix builds for the ${role}: it ships the pinned `docker-compose` and `sops` (container mode).";
    };
    mode = lib.mkOption {
      type = lib.types.enum [ "native" "container" ];
      default = "native";
      description = ''
        `native` runs the Nix-built binary as a hardened systemd service. `container` runs the
        Nix-built image through `virtualisation.oci-containers` with Docker (Podman is not supported).
      '';
    };
    environmentFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      example = "/run/secrets/aegis-${role}.env";
      description = ''
        A file of `NAME=value` lines read by systemd (or Docker), for the values that must not
        reach the world-readable Nix store. It is a path as a string: Nix never copies it.
      '';
    };
    extraEnvironment = lib.mkOption {
      type = lib.types.attrsOf lib.types.str;
      default = { };
      description = "More environment variables, written to the unit and so readable in the Nix store: no secrets.";
    };
    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Open the TCP port of `settings.listen` on every interface. Normally leave it closed: the node is reached over the tailnet.";
    };
  };

  # The systemd credentials of a role: `{ name = path; }` becomes `LoadCredential=` lines, and the
  # credentials directory of a unit is `%d`. Secrets reach the process as files there, never as
  # environment variables.
  loadCredential = credentials: lib.mapAttrsToList (name: path: "${name}:${path}") credentials;

  # The directory of the credentials a container mounts, as the container sees it.
  containerCredentials = "/run/credentials";

  # The TCP port of a `host:port` listen address.
  portOf = listen: lib.toInt (lib.last (lib.splitString ":" listen));

  # The sandbox both native units share (see docs/systemd.md for what each line is for).
  sandbox = {
    CapabilityBoundingSet = "";
    AmbientCapabilities = "";
    NoNewPrivileges = true;
    PrivateTmp = true;
    PrivateDevices = true;
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectKernelTunables = true;
    ProtectKernelModules = true;
    ProtectKernelLogs = true;
    ProtectControlGroups = true;
    ProtectClock = true;
    ProtectHostname = true;
    ProtectProc = "invisible";
    ProcSubset = "pid";
    RestrictAddressFamilies = [ "AF_UNIX" "AF_INET" "AF_INET6" ];
    RestrictNamespaces = true;
    RestrictRealtime = true;
    RestrictSUIDSGID = true;
    LockPersonality = true;
    MemoryDenyWriteExecute = true;
    SystemCallArchitectures = "native";
    SystemCallFilter = [ "@system-service" "~@privileged @resources" ];
    UMask = "0077";
    Restart = "on-failure";
    RestartSec = "5s";
  };

  # What a container gets: the `docker run` flags of the container units in contrib/systemd.
  containerOptions = [
    "--network=host"
    "--read-only"
    "--tmpfs=/tmp:rw,noexec,nosuid,size=64m"
    "--cap-drop=ALL"
    "--security-opt=no-new-privileges"
  ];
}
