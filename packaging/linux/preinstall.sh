#!/bin/sh
# The group for controllers before sign-in comes before the files: udev reads its number together
# with the rule that names it, and a rule read too early gives nobody access until a restart. It
# stays empty until the user joins it.
PATH="${PATH:+$PATH:}/usr/sbin:/sbin"
echo 'g rubylight-input -' | systemd-sysusers - 2>/dev/null || groupadd --system --force rubylight-input 2>/dev/null
exit 0
