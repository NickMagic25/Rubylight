# The host with the files of the release packages (packaging/linux/stage.sh).
{
  lib,
  stdenv,
  rustPlatform,
  callPackage,
  autoPatchelfHook,
  getent,
  git,
  glslang,
  jq,
  makeBinaryWrapper,
  pkg-config,
  python3,
  ffmpeg,
  libdrm,
  libei,
  libgbm,
  libglvnd,
  libopus,
  libva,
  libxkbcommon,
  pipewire,
  sdl3,
  sqlite,
  systemd,
  vulkan-headers,
  vulkan-loader,
  wayland,
  x264,
}:
let
  pyrowave = callPackage ./pyrowave.nix { };
  web = callPackage ./web.nix { };
in
rustPlatform.buildRustPackage (finalAttrs: {
  pname = "rubylight";
  version = (lib.importTOML ../../Cargo.toml).workspace.package.version;
  src = callPackage ./source.nix { };
  cargoLock.lockFile = ../../Cargo.lock;

  postPatch = ''
    # The programs of the systemd this system runs.
    substituteInPlace rust/linux/io/src/process/boot.rs rust/host/web/src/web/autostart.rs \
      rust/host/web/src/web/before_sign_in.rs \
      --replace-fail '"/usr/bin/systemctl"' '"/run/current-system/sw/bin/systemctl"'
    substituteInPlace rust/host/web/src/web/before_sign_in.rs \
      --replace-fail '"/usr/bin/loginctl"' '"/run/current-system/sw/bin/loginctl"'
  '';

  nativeBuildInputs = [
    autoPatchelfHook
    git
    glslang
    jq
    makeBinaryWrapper
    pkg-config
    python3
  ];
  buildInputs = [
    ffmpeg
    libdrm
    libva
    pipewire
    sqlite
    stdenv.cc.cc.lib
    vulkan-headers
    x264
  ];
  # Loaded while it runs.
  runtimeDependencies = [
    libei
    libgbm
    libglvnd
    libopus
    libxkbcommon
    sdl3
    systemd
    vulkan-loader
    wayland
  ];
  # The graphics driver's own libraries, such as NVIDIA's CUDA and NVML: NixOS links the ones of the
  # running system there. autoPatchelfHook replaces every path set before it, so it adds this one.
  appendRunpaths = [ "/run/opengl-driver/lib" ];

  # The AWS-LC that Cargo.lock names, as in the other packages. nixpkgs' hook asks for the system's.
  preBuild = "unset AWS_LC_SYS_USE_SYSTEM";
  cargoBuildFlags = lib.concatMap (name: [ "-p" name ]) [
    "butterpollo"
    "rubylight-mcp"
    "rubylight-linux-limiter"
    "rubylight-linux-encode"
  ];
  # The project's own checks run its tests; here the service starts in a virtual machine (test.nix).
  doCheck = false;

  installPhase = ''
    runHook preInstall
    build=$NIX_BUILD_TOP/stage
    release=target/${stdenv.hostPlatform.rust.cargoShortTarget}/release
    install -Dm755 -t $build/bin $release/{butterpollo,butterpollo-start,rubylight-mcp,rubylight-encode-worker,librubylight_linux_limiter.so}
    cargo metadata --offline --format-version 1 --locked --filter-platform ${stdenv.hostPlatform.rust.rustcTarget} |
      jq '[.packages[] | {name,version,license,repository,source}]' > $build/rust-dependencies.json
    ln -s ${pyrowave} $build/pyrowave
    ln -s ${web} $build/web
    mkdir root
    patchShebangs packaging/linux/stage.sh
    packaging/linux/stage.sh $build root ${finalAttrs.version}
    mkdir -p $out
    cp -r root/usr/. $out/
    substituteInPlace $out/lib/systemd/user/rubylight.service $out/share/applications/*.desktop \
      --replace-quiet /usr/ $out/
    substituteInPlace $out/lib/udev/rules.d/*-rubylight-early-*.rules \
      --replace-fail /usr/bin/getent ${getent}/bin/getent
    substituteInPlace $out/share/vulkan/implicit_layer.d/VkLayer_rubylight_limiter.json \
      --replace-quiet '"librubylight' "\"$out/lib/librubylight"
    runHook postInstall
  '';

  passthru = { inherit pyrowave web; };
  meta = {
    description = "Game streaming host for Nightjar, Moonlight and web browsers";
    homepage = "https://github.com/RamazanKara/Rubylight";
    license = lib.licenses.gpl3Only;
    mainProgram = "rubylight";
    platforms = [ "x86_64-linux" ];
  };
})
