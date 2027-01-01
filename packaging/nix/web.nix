# The console, built for a Linux host.
{
  lib,
  buildNpmPackage,
  importNpmLock,
  callPackage,
}:
let
  source = callPackage ./source.nix { };
in
buildNpmPackage {
  pname = "rubylight-console";
  version = (lib.importTOML ../../Cargo.toml).workspace.package.version;
  src = source;
  sourceRoot = "source/rust/web";
  # From the lock file's own checksums: a new dependency needs no change here.
  npmDeps = importNpmLock { npmRoot = ../../rust/web; };
  inherit (importNpmLock) npmConfigHook;
  env.RUBYLIGHT_TARGET = "linux";
  # stage.sh takes the build folder: dist, and the licenses beside it.
  installPhase = ''
    runHook preInstall
    mkdir -p $out/node_modules/svelte
    cp -r dist public $out/
    cp node_modules/svelte/LICENSE.md $out/node_modules/svelte/
    runHook postInstall
  '';
}
