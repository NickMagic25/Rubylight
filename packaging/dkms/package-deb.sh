#!/usr/bin/env bash
# Build the driver's .deb for Debian and Ubuntu, with the files of the Arch package:
#
#   packaging/dkms/package-deb.sh <nfpm> <output directory>
#
# packaging/linux/package.sh runs it for a release, check-deb.sh tries the result.
set -euo pipefail
umask 022
nfpm=$(realpath -e "${1:?usage: package-deb.sh <nfpm> <output directory>}")
out=$(realpath -m "${2:?usage: package-deb.sh <nfpm> <output directory>}")
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out" "$work/root"

./stage.sh "$work/root"
source=("$work"/root/usr/src/rubylight-vdisplay-*)
version=${source[0]##*-}
release=$(sed -n 's/^pkgrel=//p' PKGBUILD)
# deb/build does this instead, because DKMS's own hook stops apt when a module doesn't compile.
sed -i '/^AUTOINSTALL=/d' "${source[0]}/dkms.conf"
install -Dm755 deb/build "$work/root/usr/lib/rubylight-vdisplay/build"
install -Dm644 -t "$work/root/usr/share/doc/rubylight-vdisplay-dkms" deb/copyright
install -m755 -t "$work" deb/postinst deb/prerm deb/postrm
sed -i "s/@VERSION@/$version/g" "$work"/{postinst,prerm,postrm} "$work/root/usr/lib/rubylight-vdisplay/build"

{
  cat <<YAML
name: rubylight-vdisplay-dkms
arch: all
platform: linux
version: "$version"
version_schema: none
release: $release
section: kernel
priority: optional
maintainer: "RamazanKara <github@r-kara.de>"
homepage: https://github.com/RamazanKara/Rubylight
license: GPL-2.0-only
description: |
  Virtual displays for streaming with the Rubylight host
  A graphics driver whose monitors have the size and refresh rate of the device
  that streams, for PCs with and without a monitor. DKMS builds it for every
  installed kernel, which needs that kernel's headers.
depends: [dkms, passwd]
# Any headers will do: Ubuntu's HWE kernels and Proxmox bring others. DKMS makes its key with openssl.
recommends: [linux-headers-amd64 | linux-headers-generic | linux-headers, openssl]
scripts:
  postinstall: $work/postinst
  preremove: $work/prerm
  postremove: $work/postrm
contents:
  - {src: "$work/root/etc/modprobe.d/rubylight-vdisplay.conf", dst: /etc/modprobe.d/rubylight-vdisplay.conf, type: config}
  - {src: /usr/lib/rubylight-vdisplay/build, dst: /etc/kernel/postinst.d/rubylight-vdisplay, type: symlink}
  - {src: /usr/lib/rubylight-vdisplay/build, dst: /etc/kernel/header_postinst.d/rubylight-vdisplay, type: symlink}
YAML
  find "$work/root/usr" -type f -printf '  - {src: "%p", dst: "/usr/%P", file_info: {mode: 0%m}}\n'
} >"$work/nfpm.yaml"
"$nfpm" package -f "$work/nfpm.yaml" -p deb -t "$out/rubylight-vdisplay-dkms_$version-${release}_all.deb"
