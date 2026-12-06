# `nixosModules.default`: both services, and the overlay their package defaults come from.
overlay:
{ ... }:
{
  imports = [ ./agent.nix ./controller.nix ];
  nixpkgs.overlays = [ overlay ];
}
