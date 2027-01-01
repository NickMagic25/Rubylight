# The virtual display module for the kernel of the system it is added to.
{
  lib,
  stdenv,
  kernel,
  kernelModuleMakeFlags,
}:
stdenv.mkDerivation {
  pname = "rubylight-vdisplay";
  version = "${
    builtins.head (
      lib.concatMap (
        line:
        let
          found = builtins.match "#define RVD_VERSION[[:space:]]+\"(.*)\"" line;
        in
        if found == null then [ ] else found
      ) (lib.splitString "\n" (builtins.readFile ../../kernel/rubylight-vdisplay/rvd_drv.h))
    )
  }-${kernel.version}";
  src = ../../kernel/rubylight-vdisplay;
  nativeBuildInputs = kernel.moduleBuildDependencies;
  hardeningDisable = [ "pic" ];
  makeFlags = kernelModuleMakeFlags ++ [
    "KDIR=${kernel.dev}/lib/modules/${kernel.modDirVersion}/build"
    "INSTALL_MOD_PATH=$(out)"
  ];
  buildFlags = [ "modules" ];
  installTargets = [ "modules_install" ];
  postInstall = ''
    install -Dm644 ${../dkms/60-rubylight-vdisplay.rules} $out/lib/udev/rules.d/60-rubylight-vdisplay.rules
  '';
  meta = {
    description = "Virtual displays for the Rubylight streaming host";
    license = lib.licenses.gpl2Only;
    platforms = [ "x86_64-linux" ];
    broken = lib.versionOlder kernel.version "6.8";
  };
}
