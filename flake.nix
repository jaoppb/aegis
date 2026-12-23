{
  description = "Aegis developer environment";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    tools = {
      url = "github:jaoppb/tools/v0.7.1";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay, tools }:
    let
      forAllSystems = nixpkgs.lib.genAttrs [ "x86_64-linux" "aarch64-linux" ];
      pkgsFor = system: import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      workspaceVersion = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
      # The CLIs the adapters shell out to: pinned by flake.lock, shared by the devShell and the
      # container images so a release ships the versions CI tested against. `tailscale` is not one:
      # the adapters ask `tailscaled` on its socket, so only the devShell has the CLI (live tests).
      runtimeClis = pkgs: with pkgs; [
        docker-compose
        git
        openssh
      ];
      # The static (musl) workspace binaries: one package per binary crate.
      binaries = system:
        let
          dashboard = "${web system}/share/aegis/web";
          pkgs = pkgsFor system;
          static = pkgs.pkgsStatic;
          toolchain = (pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml).override {
            targets = [ static.stdenv.hostPlatform.rust.rustcTarget ];
          };
          rustPlatform = static.makeRustPlatform {
            cargo = toolchain;
            rustc = toolchain;
          };
          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./clippy.toml
              ./rust-toolchain.toml
              ./crates
              ./tests
            ];
          };
          # The `aegis` binary writes its own shell completions and man pages (from the definition it
          # parses its command line with), so they land in the standard `share/` layout that
          # packagers copy as they are. The build runs on its own platform, so the binary runs here.
          completions = ''
            mkdir -p $out/share/bash-completion/completions $out/share/zsh/site-functions \
              $out/share/fish/vendor_completions.d $out/share/man/man1
            $out/bin/aegis completions bash > $out/share/bash-completion/completions/aegis
            $out/bin/aegis completions zsh > $out/share/zsh/site-functions/_aegis
            $out/bin/aegis completions fish > $out/share/fish/vendor_completions.d/aegis.fish
            $out/bin/aegis man --dir $out/share/man/man1
          '';
          # The crates.io package of a binary: `aegis` is `aegis-gitops`, `aegis-agent` is `aegis-gitops-agent`.
          cratePackage = crate:
            if crate == "aegis" then "aegis-gitops" else "aegis-gitops-${pkgs.lib.removePrefix "aegis-" crate}";
          mkBinary = crate: rustPlatform.buildRustPackage ({
            pname = crate;
            version = workspaceVersion;
            inherit src;
            cargoLock.lockFile = ./Cargo.lock;
            cargoBuildFlags = [ "--package" (cratePackage crate) ];
            # `just check` runs the tests; a release build only has to compile.
            doCheck = false;
            # pkgsStatic exports `-static` in NIX_CFLAGS_LINK, which the build-platform (glibc)
            # compiler also reads: cargo then links every build script statically against glibc
            # and the binary jumps to a null `__libc_start_main` (SIGSEGV in whichever build script
            # runs first, e.g. `icu_normalizer_data`). The musl target links static through
            # `-C target-feature=+crt-static`, so the variable is not needed.
            # nixpkgs' cargo setup hook exports LIBSQLITE3_SYS_USE_PKG_CONFIG=1, which makes
            # libsqlite3-sys (the event history, #30) link a system libsqlite3 instead of the SQLite
            # it bundles; there is none for the static musl target, and the binary must carry its own.
            preBuild = ''
              unset NIX_CFLAGS_LINK
              export LIBSQLITE3_SYS_USE_PKG_CONFIG=0
            '';
            postInstall = pkgs.lib.optionalString (crate == "aegis") completions;
            meta = {
              description = "Aegis: GitOps for Docker Compose stacks (${crate})";
              license = pkgs.lib.licenses.asl20;
              mainProgram = crate;
            };
          } // pkgs.lib.optionalAttrs (crate == "aegis-controller") {
            # The files the controller embeds (crates/controller/build.rs): no node in this build.
            AEGIS_DASHBOARD_DIST = dashboard;
          });
        in
        {
          aegis = mkBinary "aegis";
          aegis-controller = mkBinary "aegis-controller";
          aegis-agent = mkBinary "aegis-agent";
        };
      # The dashboard's files (`web/`, built by Vite), in `share/aegis/web`: what the controller
      # embeds. `pnpmDeps` pins the pnpm store of `web/pnpm-lock.yaml`; `just web-nix-check` fails
      # when a lockfile change leaves its hash stale (the recipe says how to refresh it).
      web = system:
        let
          pkgs = pkgsFor system;
        in
        pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
          pname = "aegis-web";
          version = workspaceVersion;
          src = pkgs.lib.fileset.toSource {
            root = ./web;
            fileset = pkgs.lib.fileset.unions [
              ./web/package.json
              ./web/pnpm-lock.yaml
              ./web/index.html
              ./web/tsconfig.json
              ./web/vite.config.ts
              ./web/src
            ];
          };
          nativeBuildInputs = [ pkgs.nodejs pkgs.pnpm pkgs.pnpmConfigHook ];
          pnpmDeps = pkgs.fetchPnpmDeps {
            inherit (finalAttrs) pname version src;
            inherit (pkgs) pnpm;
            fetcherVersion = 5;
            hash = "sha256-UbBlzkp1EFHDunIin1nSc9lyeBZL5BX4Zau58aqMNm0=";
          };
          buildPhase = ''
            runHook preBuild
            pnpm build
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            mkdir -p $out/share/aegis
            cp -r dist $out/share/aegis/web
            runHook postInstall
          '';
          meta = {
            description = "Aegis: the dashboard the controller embeds";
            license = pkgs.lib.licenses.asl20;
          };
        });
      # A container image for one daemon: the static binary plus the pinned CLIs. Streamed
      # (`nix build .#aegis-controller-image && ./result | docker load`), no tarball in the store.
      image = system: name: binary:
        let
          pkgs = pkgsFor system;
        in
        pkgs.dockerTools.streamLayeredImage {
          inherit name;
          tag = workspaceVersion;
          contents = [ binary pkgs.cacert ] ++ runtimeClis pkgs;
          # compose writes temporary files. OpenSSH looks its own uid up before anything
          # else, so the image needs a user database: root, with the HOME the daemons run in.
          # `aegis install` mounts a passwd and group that name the host's `aegis` user over
          # these two files, and runs the containers as that uid, which the image does not know in
          # advance: HOME and the controller's work directory are writable by any uid (sticky, so
          # one uid cannot remove another's files).
          extraCommands = ''
            mkdir -m 1777 tmp
            mkdir -p -m 1777 var/lib/aegis/home var/lib/aegis/work
            mkdir -p etc
            echo 'root:x:0:0:root:/var/lib/aegis/home:/sbin/nologin' > etc/passwd
            echo 'root:x:0:' > etc/group
          '';
          config = {
            Entrypoint = [ "/bin/${name}" ];
            Env = [
              "SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
              "HOME=/var/lib/aegis/home"
            ]
            # `docker-compose` builds with BuildKit only through the buildx plugin; nixpkgs has
            # it look in the directories of this variable. No `docker` client is shipped.
            ++ pkgs.lib.optional (name == "aegis-agent")
              "DOCKER_CLI_PLUGIN_DIRS=${pkgs.docker-buildx}/libexec/docker/cli-plugins";
            Labels = {
              "org.opencontainers.image.source" = "https://github.com/jaoppb/aegis";
              "org.opencontainers.image.licenses" = "Apache-2.0";
              "org.opencontainers.image.version" = workspaceVersion;
            };
          };
        };
    in
    {
      packages = forAllSystems (system:
        let
          bins = binaries system;
        in
        bins // {
          aegis-web = web system;
          aegis-controller-image = image system "aegis-controller" bins.aegis-controller;
          aegis-agent-image = image system "aegis-agent" bins.aegis-agent;
          default = bins.aegis;
        }
      );

      overlays.default = import ./nix/overlay.nix self.packages;

      nixosModules = {
        default = import ./nix/module.nix self.overlays.default;
        aegis-agent = import ./nix/agent.nix;
        aegis-controller = import ./nix/controller.nix;
      };

      # `nix flake check` boots the VM test (it needs KVM); the other two only evaluate a module.
      checks = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          module = self.nixosModules.default;
        in
        {
          nixos-agent = import ./nix/test-agent.nix { inherit pkgs module; };
          nixos-modules = import ./nix/test-modules.nix { inherit pkgs module nixpkgs; };
        }
      );

      devShells = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
        in
        {
          # What release.yml needs to run a release recipe on a runner: no Rust and no Docker, so
          # the runner's own `docker` talks to the registry.
          release = pkgs.mkShellNoCC {
            packages = with pkgs; [ bash coreutils just ];
            AEGIS_DEVSHELL = "1";
          };
          default = pkgs.mkShell {
            packages = runtimeClis pkgs ++ (with pkgs; [
              rustToolchain
              cargo-nextest
              cargo-deny
              just
              lefthook
              rumdl
              gh
              # `oasdiff breaking` gates changes to the OpenAPI document (just openapi-breaking-check).
              oasdiff
              # Issue workflow and repository config (tools.toml).
              tools.packages.${system}.tools
              jq
              # `just api-types` generates the TypeScript types of the controller API (web/).
              nodejs
              pnpm
              # `systemd-analyze verify` for the units in contrib/systemd (just units-check).
              systemd
              # The adapters' `docker-compose` comes from `runtimeClis`, at the same pinned version
              # the container images ship; the devShell adds the engine, its `docker` client and
              # the tools the live tests drive: `sops` and `age` check Aegis's files, `tailscale`
              # the daemon.
              docker
              sops
              tailscale
              age
              # Workflow lint (actionlint runs shellcheck on `run:` blocks).
              actionlint
              shellcheck
              # build-release checks the binaries are static.
              file
              # `makepkg` for `tools release arch check|publish` (the Arch PKGBUILDs).
              pacman
            ]);
            # The Chromium of `just web-layout-check`: `@playwright/test` in web/package.json is pinned
            # to this playwright-driver's version, which is the only one that finds these browsers.
            PLAYWRIGHT_BROWSERS_PATH = pkgs.playwright-driver.browsers.override {
              withFirefox = false;
              withWebkit = false;
            };
            PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS = "true";
            # Checked by the justfile's `_devshell` guard.
            AEGIS_DEVSHELL = "1";
            # Outside Arch there is no /etc/makepkg.conf: use the one the Nix package ships, so
            # `makepkg --printsrcinfo` (the PKGBUILD check and the AUR publish) runs on a CI runner.
            MAKEPKG_CONF = "${pkgs.pacman}/etc/makepkg.conf";
          };
        }
      );
    };
}
