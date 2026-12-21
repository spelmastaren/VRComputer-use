#!/usr/bin/env bash
# shellcheck disable=SC2034

iso_name="vrcu-os"
iso_label="VRCU_$(date --date="@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y%m)"
iso_publisher="VR Computer Use"
iso_application="VR Computer Use"
iso_version="$(date --date="@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y.%m.%d)"
install_dir="arch"
buildmodes=('iso')
# UEFI only: the stick then gets a plain GPT table, which the login partition
# is added to. Computers from about 2012 and later have UEFI.
bootmodes=('uefi.systemd-boot')
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '15' '-b' '1M')
file_permissions=(
  ["/etc/shadow"]="0:0:400"
  ["/etc/gshadow"]="0:0:400"
  ["/etc/sudoers.d"]="0:0:750"
  ["/etc/sudoers.d/vrcu"]="0:0:440"
  ["/usr/local/bin/vrcu-helper"]="0:0:755"
  ["/usr/local/bin/vrcu-shell"]="0:0:755"
  ["/usr/local/bin/vrcu-session"]="0:0:755"
  ["/usr/local/bin/vrcu-start"]="0:0:755"
  ["/usr/local/bin/vrcu-power"]="0:0:755"
  ["/usr/local/bin/vrcu-client"]="0:0:755"
)
