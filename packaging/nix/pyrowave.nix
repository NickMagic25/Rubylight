# The PyroWave library with Rubylight's patches: rust/tools/build_pyrowave_linux.sh for Nix.
{
  lib,
  stdenv,
  fetchFromGitHub,
  cmake,
  ninja,
  git,
}:
let
  codecs = ../../rust/codec-patches/pyrowave;
  # The one rust/tools/build_pyrowave.sh names. With a new one the hashes change too, and
  # tools/test_linux_packaging.py says so.
  commit = "a32b05e03d70826b19d4d11ff74fe166ed74371b";
  patchesIn =
    folder:
    map (name: folder + "/${name}") (
      lib.filter (lib.hasSuffix ".patch") (lib.attrNames (builtins.readDir folder))
    );
  # The commit checkout_granite.sh asks for, and the two submodules a build needs.
  granite = fetchFromGitHub {
    owner = "Themaister";
    repo = "Granite";
    rev = "53090429539bf3404250d18fe58db971f0907c04";
    hash = "sha256-9ro0Tsf22ZQEG9CID5/7AbpZmrzZb0DyBlr/rnvvfHE=";
  };
  volk = fetchFromGitHub {
    owner = "zeux";
    repo = "volk";
    rev = "47cddf7ed97b94118a08aacb548a411188e016cc";
    hash = "sha256-46z0o6AnID2RGZn0jJTmEwZW/S0kP5TFb2bR5PfqEuw=";
  };
  vulkanHeaders = fetchFromGitHub {
    owner = "KhronosGroup";
    repo = "Vulkan-Headers";
    rev = "6802bb4733b63ed5efd3adb308a6c885ef180ea1";
    hash = "sha256-E/SBlMW1oUeUT0MtWzQp0k+OSZLc9ho7g+1oTd7z7+Y=";
  };
in
stdenv.mkDerivation (finalAttrs: {
  pname = "pyrowave-rubylight";
  version = builtins.substring 0 8 commit;
  src = fetchFromGitHub {
    owner = "Themaister";
    repo = "pyrowave";
    rev = commit;
    hash = "sha256-kUxx8fPohVoeNK3mDaowWrGgqMdD90Swr1MPge22uH8=";
  };
  patches = patchesIn codecs ++ patchesIn (codecs + "/linux");
  postUnpack = ''
    grep -qx "GRANITE_COMMIT=${granite.rev}" $sourceRoot/checkout_granite.sh
    cp -r ${granite} $sourceRoot/Granite
    chmod -R u+w $sourceRoot/Granite
    cp -rT ${volk} $sourceRoot/Granite/third_party/volk
    cp -rT ${vulkanHeaders} $sourceRoot/Granite/third_party/khronos/vulkan-headers
    chmod -R u+w $sourceRoot/Granite/third_party
  '';
  nativeBuildInputs = [
    cmake
    ninja
    git
  ];
  cmakeFlags = [
    (lib.cmakeFeature "CMAKE_INSTALL_LIBDIR" "lib")
    (lib.cmakeBool "PYROWAVE_DEVEL" false)
    (lib.cmakeBool "PYROWAVE_UTILS" false)
  ];
  # packaging/linux/stage.sh reads these.
  postInstall = ''
    install -Dm644 -t $out/share/licenses/pyrowave ../LICENSE
    install -Dm644 ../Granite/LICENSE $out/share/licenses/pyrowave/LICENSE.Granite
    install -Dm644 ../Granite/third_party/volk/LICENSE.md $out/share/licenses/pyrowave/LICENSE.volk.md
    mkdir -p $out/share/pyrowave-shared
    printf 'pyrowave_commit=%s\npatch_sha256=%s\nplatform=linux\n' ${commit} \
      "$(cat ${lib.escapeShellArgs finalAttrs.patches} | git hash-object --stdin)" \
      > $out/share/pyrowave-shared/build-info.txt
  '';
  meta = {
    homepage = "https://github.com/Themaister/pyrowave";
    license = lib.licenses.mit;
    platforms = [ "x86_64-linux" ];
  };
})
