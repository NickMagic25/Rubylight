# Rubylight for NixOS: the host, its virtual display module and a NixOS module.
# docs/linux-nixos.md says how to use it.
{
  description = "Rubylight, a game streaming host for Nightjar, Moonlight and web browsers";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      rubylight = pkgs.callPackage ./package.nix { };
    in
    {
      packages.${system} = {
        inherit rubylight;
        default = rubylight;
      };
      overlays.default = final: _: { rubylight = final.callPackage ./package.nix { }; };
      nixosModules = {
        rubylight = ./module.nix;
        default = ./module.nix;
      };
      # nix flake check builds the package and starts the service in a virtual machine.
      checks.${system} = {
        inherit rubylight;
        service = pkgs.testers.runNixOSTest (import ./test.nix ./module.nix);
      };
    };
}
