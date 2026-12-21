# `overlays.default`: the flake's binaries and images as `pkgs.aegis*`.
packages:
final: _prev:
let
  built = packages.${final.stdenv.hostPlatform.system};
in
{
  inherit (built) aegis aegis-agent aegis-controller aegis-web aegis-agent-image aegis-controller-image;
}
