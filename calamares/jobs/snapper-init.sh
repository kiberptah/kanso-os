#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Snapper Baseline Configuration Job (inside target chroot)
# Initializes /etc/snapper/configs/root cleanly without requiring a live D-Bus daemon,
# only when the root filesystem is Btrfs.

echo "[kanso-calamares] Initializing snapper baseline configuration..."

ROOT_FS="$(findmnt -n -o FSTYPE / 2>/dev/null || awk '$2 == "/" { print $3; exit }' /etc/fstab || true)"
if [[ "${ROOT_FS}" != "btrfs" ]]; then
    echo "[kanso-calamares] Root filesystem is '${ROOT_FS}' (not btrfs); skipping snapper init."
    rm -rf /usr/local/lib/kanso-calamares
    exit 0
fi

mkdir -p /etc/snapper/configs /.snapshots
chmod 750 /.snapshots

if [[ -f /etc/snapper/config-templates/kanso-root ]]; then
    install -Dm640 /etc/snapper/config-templates/kanso-root /etc/snapper/configs/root
elif [[ -f /etc/snapper/config-templates/default ]]; then
    install -Dm640 /etc/snapper/config-templates/default /etc/snapper/configs/root
fi

mkdir -p /etc/conf.d
if [[ -f /etc/conf.d/snapper ]]; then
    if grep -q '^SNAPPER_CONFIGS=' /etc/conf.d/snapper; then
        sed -i 's/^SNAPPER_CONFIGS=.*/SNAPPER_CONFIGS="root"/' /etc/conf.d/snapper
    else
        echo 'SNAPPER_CONFIGS="root"' >> /etc/conf.d/snapper
    fi
else
    echo 'SNAPPER_CONFIGS="root"' > /etc/conf.d/snapper
fi

systemctl enable snapper-cleanup.timer >/dev/null 2>&1 || true

# Final job in post-boot: remove installer helper directory now that all jobs completed
rm -rf /usr/local/lib/kanso-calamares

echo "[kanso-calamares] Snapper root configuration initialized."
