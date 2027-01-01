#!/usr/bin/env bash
# Install, upgrade, break, remove and purge the driver's package in the folder $1, with the headers
# of the distribution's kernels. Nothing is loaded. It changes the system it runs on, so only in a
# container that is thrown away:
#
#   docker run --rm -v "$PWD:/check:ro" debian:13 bash /check/packaging/dkms/check-deb.sh /check/<folder>
set -euo pipefail
[[ -e /.dockerenv ]] || { echo "Only in a container: this installs and removes packages." >&2; exit 64; }
package=$(realpath -e "$1"/rubylight-vdisplay-dkms_*_all.deb)
export DEBIAN_FRONTEND=noninteractive
# Unpacking compiler and headers takes a minute if each file has to reach the disk.
echo force-unsafe-io >/etc/dpkg/dpkg.cfg.d/check
fail() { echo "error: $*" >&2; exit 1; }
# A mirror that is away for a moment must not hold up a release.
for pause in 10 30 60 0; do
	! apt-get update -q -o APT::Update::Error-Mode=any || break
	[[ $pause != 0 ]] || fail "no package lists"
	sleep "$pause"
done
# What the distribution's own kernel has, and Ubuntu's newer one for the same release.
headers=()
for name in linux-headers-amd64 "linux-headers-generic-hwe-$(. /etc/os-release && echo "$VERSION_ID")" linux-headers-generic; do
	[[ $(apt-cache policy "$name") != *'Candidate: '[0-9]* ]] || headers+=("$name")
done
tools=(apt-get install -y -q --no-install-recommends dkms gcc "${headers[@]}")
"${tools[@]}" --download-only || { sleep 30; "${tools[@]}" --download-only; }
"${tools[@]}"
mapfile -t kernels < <(cd /lib/modules && ls -d */build | cut -d/ -f1)
[[ ${#kernels[@]} -gt 0 ]] || fail "no headers"

# Without the indexes that depmod writes for every kernel.
files() { find /etc /usr /var/lib/dkms -not -path '*/modules/*/modules.*' | sort; }
module() { find "/lib/modules/$1/updates" -name 'rubylight_vdisplay.ko*' 2>/dev/null; }
built() {
	for kernel in "${kernels[@]}"; do
		[[ -n $(module "$kernel") ]] || { cat /var/lib/dkms/rubylight-vdisplay/*/build/make.log; fail "$1: not built for $kernel"; }
		[[ $(modinfo -F vermagic "$(module "$kernel")") == "$kernel "* ]] || fail "$1: built for another kernel than $kernel"
	done
	[[ $(dpkg-query -W -f '${db:Status-Abbrev}' rubylight-vdisplay-dkms) == 'ii ' ]] || fail "$1: not configured"
}
files >/tmp/before

apt-get install -y -q --no-install-recommends "$package"
built install
getent group rubylight >/dev/null || fail "no group"
dpkg -i "$package" | tee /tmp/upgrade
built upgrade
# The container's running kernel is never one of its own, as after headers that came with a newer one.
grep -q "a kernel that is not running yet. Restart to use it" /tmp/upgrade || fail "nothing says to restart"

# A kernel it doesn't compile for: its package's hook goes on, and so does an installation.
source=(/usr/src/rubylight-vdisplay-*)
dkms remove -m rubylight-vdisplay -v "${source##*-}" --all >/dev/null
echo '#error broken on purpose' >>"$source/rvd_drv.c"
[[ -x /etc/kernel/header_postinst.d/rubylight-vdisplay ]] || fail "no hook for headers"
/etc/kernel/postinst.d/rubylight-vdisplay "${kernels[0]}" "/boot/vmlinuz-${kernels[0]}" >/tmp/hook 2>&1 || fail "the hook stops apt"
grep "was not built for the kernel ${kernels[0]}," /tmp/hook || { cat /tmp/hook; fail "the hook says nothing"; }
dpkg-reconfigure rubylight-vdisplay-dkms
[[ -z $(module "${kernels[0]}") ]] || fail "a broken driver was installed"
dpkg -i "$package"
built repair

apt-get remove -y -q rubylight-vdisplay-dkms
[[ -e /etc/modprobe.d/rubylight-vdisplay.conf ]] || fail "removing took the settings"
for kernel in "${kernels[@]}"; do [[ -z $(module "$kernel") ]] || fail "the driver for $kernel is still there"; done
run-parts --exit-on-error --arg="${kernels[0]}" /etc/kernel/header_postinst.d >/dev/null || fail "a kernel's hooks fail after removing"
apt-get purge -y -q rubylight-vdisplay-dkms
! getent group rubylight >/dev/null || fail "the group is still there"
files >/tmp/after
diff /tmp/before /tmp/after || fail "purging left or took these files"
echo "driver installed, upgraded, removed and purged on $(. /etc/os-release && echo "$PRETTY_NAME") for ${kernels[*]}"
