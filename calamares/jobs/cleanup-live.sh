#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Final Live-Only Cleanup Job (runs last inside target chroot)
# Guarantees zero Calamares/KDE Frameworks remnants and zero live-ISO artifacts remain.

echo "[kanso-calamares] Purging live-only packages, orphans, and temporary installer files..."

LIVE_ONLY_PKGS=(
    calamares
    kpmcore
    kcoreaddons
    mkinitcpio-archiso
    arch-install-scripts
    gptfdisk
    squashfs-tools
    xorg-xhost
    syslinux
)

TO_REMOVE=()
for pkg in "${LIVE_ONLY_PKGS[@]}"; do
    if pacman -Q "${pkg}" >/dev/null 2>&1; then
        TO_REMOVE+=("${pkg}")
    fi
done

if [[ ${#TO_REMOVE[@]} -gt 0 ]]; then
    pacman -Rns --noconfirm "${TO_REMOVE[@]}" || true
fi

# Sweep any orphaned KDE/Qt installer dependencies left behind by calamares/kpmcore
for _pass in 1 2 3; do
    mapfile -t ORPHANS < <(pacman -Qtdq 2>/dev/null || true)
    if [[ ${#ORPHANS[@]} -eq 0 ]]; then
        break
    fi
    pacman -Rns --noconfirm "${ORPHANS[@]}" || break
done

# Disable live-only sshd (installed OS ships with sshd disabled unless user enables it)
systemctl disable sshd.service >/dev/null 2>&1 || true

# Remove live-only repo cache, installer configs, launchers, polkit rule, sysusers/tmpfiles, and job scripts
rm -rf /opt/kanso-local
rm -rf /etc/calamares
rm -rf /usr/share/calamares
rm -f /etc/sysusers.d/99-kanso-live.conf
rm -f /etc/tmpfiles.d/kanso-live.conf
rm -f /usr/local/bin/kanso-calamares-launch
rm -f /usr/local/bin/kanso-live-session
rm -f /usr/share/applications/install-kanso.desktop
rm -f /usr/share/polkit-1/actions/org.kanso.calamares.policy
rm -rf /home/kanso

echo "[kanso-calamares] Live-only cleanup complete."
