#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Calamares Pre-Initcpio Cleanup Job (runs inside target chroot before initcpiocfg)
# Strips live-ISO archiso mkinitcpio configs and live autologin overrides so initcpiocfg
# generates a clean installed-system mkinitcpio.conf.

echo "[kanso-calamares] Running pre-initcpio live artifact cleanup..."

# Remove archiso live mkinitcpio drop-ins
rm -f /etc/mkinitcpio.conf.d/archiso.conf
rm -rf /etc/systemd/system/getty@tty1.service.d
rm -rf /etc/systemd/system/pacman-init.service
rm -f /etc/systemd/system/multi-user.target.wants/pacman-init.service
rm -f /etc/systemd/system/systemd-firstboot.service
rm -f /etc/sudoers.d/kanso-live

# Ensure clean default Arch mkinitcpio.conf exists for initcpiocfg to patch
cat > /etc/mkinitcpio.conf <<'EOF'
MODULES=()
BINARIES=()
FILES=()
HOOKS=(base systemd autodetect microcode modconf kms keyboard sd-vconsole block filesystems fsck)
EOF

# Copy kernel images into /boot early so pacman ALPM hooks (e.g. gpu-detect) find readable vmlinuz files
for kdir in /usr/lib/modules/*; do
    [[ -f "${kdir}/vmlinuz" && -f "${kdir}/pkgbase" ]] || continue
    pkgbase="$(<"${kdir}/pkgbase")"
    install -Dm644 "${kdir}/vmlinuz" "/boot/vmlinuz-${pkgbase}"
done

# Ensure standard mkinitcpio presets for linux and linux-lts exist
cat > /etc/mkinitcpio.d/linux.preset <<'EOF'
ALL_kver="/boot/vmlinuz-linux"
PRESETS=('default')
default_image="/boot/initramfs-linux.img"
EOF

cat > /etc/mkinitcpio.d/linux-lts.preset <<'EOF'
ALL_kver="/boot/vmlinuz-linux-lts"
PRESETS=('default')
default_image="/boot/initramfs-linux-lts.img"
EOF

# Ensure /etc/vconsole.conf exists so sd-vconsole hook has zero warnings
if [[ ! -f /etc/vconsole.conf ]]; then
    echo "KEYMAP=us" > /etc/vconsole.conf
fi

# Remove live desktop autostart/shortcut from /etc/skel before Calamares users job copies it
rm -f /etc/skel/Desktop/install-kanso.desktop
rm -f /etc/skel/.config/autostart/install-kanso.desktop

echo "[kanso-calamares] Pre-cleanup complete."
