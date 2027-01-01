#!/usr/bin/env bash
# Put the files of the driver's packages (PKGBUILD, package-deb.sh) into the empty root $1.
set -euo pipefail
umask 022
root=$(realpath -e "${1:?expected an empty staging directory}")
cd "$(dirname "$0")"
driver=../../kernel/rubylight-vdisplay
version=$(awk -F'"' '/^#define RVD_VERSION[[:space:]]/ {print $2}' "$driver/rvd_drv.h")
src=$root/usr/src/rubylight-vdisplay-$version

# A local kernel build leaves generated .mod.c files in the same folder.
install -Dm644 -t "$src" "$driver"/{Kbuild,Makefile} "$driver"/rvd_*.[ch]
sed "s/@VERSION@/$version/g" dkms.conf >"$src/dkms.conf"
install -Dm644 -t "$src/include/uapi" "$driver"/include/uapi/*.h
install -Dm644 -t "$root/usr/include" "$driver"/include/uapi/rubylight_vdisplay.h
install -Dm644 -t "$root/usr/lib/udev/rules.d" 60-rubylight-vdisplay.rules
install -Dm644 sysusers.conf "$root/usr/lib/sysusers.d/rubylight-vdisplay.conf"
install -Dm644 modules-load.conf "$root/usr/lib/modules-load.d/rubylight-vdisplay.conf"
install -Dm644 modprobe.conf "$root/etc/modprobe.d/rubylight-vdisplay.conf"
install -Dm644 -t "$root/usr/share/doc/rubylight-vdisplay-dkms" ../../docs/linux-vdisplay*.md
