#!/usr/bin/env bash
# shellcheck disable=SC2034
# Kanso OS — UEFI-only (x86_64) archiso profile definition

iso_name="kanso-os"
iso_label="KANSO_OS_$(date --date="@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y%m)"
iso_publisher="Kanso OS <https://github.com/kiberptah/kanso-os>"
iso_application="Kanso OS Live & Offline Installer"
iso_version="0.1.0-dev-$(date --date="@${SOURCE_DATE_EPOCH:-$(date +%s)}" +%Y.%m.%d)"
install_dir="kanso"
bootmodes=('uefi.systemd-boot')
pacman_conf="pacman.conf"
airootfs_image_type="squashfs"
airootfs_image_tool_options=('-comp' 'zstd' '-Xcompression-level' '15' '-b' '1M')
bootstrap_tarball_compression=('zstd' '-c' '-T0' '--auto-threads=logical' '--long' '-15')

file_permissions=(
  ["/etc/shadow"]="0:0:400"
  ["/etc/gshadow"]="0:0:400"
  ["/etc/sudoers.d/kanso-live"]="0:0:440"
  ["/root"]="0:0:750"
  ["/usr/local/bin/kanso-live-session"]="0:0:755"
  ["/usr/local/bin/kanso-calamares-launch"]="0:0:755"
  ["/usr/local/lib/kanso-calamares/pre-cleanup.sh"]="0:0:755"
  ["/usr/local/lib/kanso-calamares/greetd-target.sh"]="0:0:755"
  ["/usr/local/lib/kanso-calamares/gpu-detect.sh"]="0:0:755"
  ["/usr/local/lib/kanso-calamares/snapper-init.sh"]="0:0:755"
  ["/usr/local/lib/kanso-calamares/boot-entries.sh"]="0:0:755"
  ["/usr/local/lib/kanso-calamares/cleanup-live.sh"]="0:0:755"
)
