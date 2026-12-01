#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Automatic GPU Hardware Detection Job (inside target chroot)
# - If a modern Turing+ NVIDIA GPU (PCI vendor 10de, device ID >= 0x1e00) is detected
#   AND live boot did not blacklist nvidia: keep nvidia-open-dkms stack, set LIBVA_DRIVER_NAME=nvidia,
#   and enable NVIDIA power management services.
# - Otherwise (AMD, Intel, VM, or Fallback/Legacy NVIDIA): cleanly remove nvidia-* packages
#   so the target OS uses a lean official mesa / vulkan-radeon / vulkan-intel stack.

echo "[kanso-calamares] Detecting GPU hardware..."

has_modern_nvidia() {
    # Respect explicit fallback boot entry blacklisting nvidia
    if [[ -r /proc/cmdline ]] && grep -q 'module_blacklist=.*nvidia' /proc/cmdline; then
        return 1
    fi

    if ! command -v lspci >/dev/null 2>&1; then
        return 1
    fi

    # Inspect VGA (0300) and 3D (0302) controllers with NVIDIA vendor ID 10de
    while IFS= read -r line; do
        # Match [10de:XXXX]
        if [[ "${line}" =~ \[10de:([0-9a-fA-F]{4})\] ]]; then
            local dev_hex="${BASH_REMATCH[1]}"
            local dev_int=$((16#${dev_hex}))
            # Turing (TU1xx) and newer NVIDIA architectures start at device ID 0x1e00+
            if (( dev_int >= 0x1e00 )); then
                echo "[kanso-calamares] Detected modern Turing+ NVIDIA GPU: ${line}"
                return 0
            fi
        fi
    done < <(lspci -nn | grep -E '\[030[02]\]' || true)

    return 1
}

if has_modern_nvidia; then
    echo "[kanso-calamares] Configuring modern NVIDIA Open stack..."
    if [[ -f /etc/environment.d/50-kanso.conf ]] && ! grep -q '^LIBVA_DRIVER_NAME=' /etc/environment.d/50-kanso.conf; then
        echo "LIBVA_DRIVER_NAME=nvidia" >> /etc/environment.d/50-kanso.conf
    fi
    install -dm755 /etc/modprobe.d
    cat > /etc/modprobe.d/kanso-nvidia.conf <<'EOF'
# Kanso OS — Preserve NVIDIA VRAM across suspend and hibernate
options nvidia NVreg_PreserveVideoMemoryAllocations=1
EOF
    if [[ -d /usr/lib/firefox/browser/defaults/preferences ]]; then
        cat > /usr/lib/firefox/browser/defaults/preferences/kanso-nvidia.js <<'EOF'
// Kanso OS — Enable sandbox-safe Vulkan Video hardware decoding on Turing+ NVIDIA GPUs
// Uses VK_KHR_video_decode_* while keeping Firefox's RDD process sandbox enabled.
pref("media.hardware-video-decoding-vulkan.enabled", true);
pref("media.hardware-video-decoding-vulkan.force-enabled", true);
EOF
    fi
    for svc in nvidia-suspend.service nvidia-hibernate.service nvidia-resume.service nvidia-suspend-then-hibernate.service; do
        systemctl enable "${svc}" >/dev/null 2>&1 || true
    done
else
    echo "[kanso-calamares] Non-NVIDIA / VM / Fallback system detected; stripping nvidia-* packages..."
    rm -f /usr/lib/firefox/browser/defaults/preferences/kanso-nvidia.js
    NVIDIA_CANDIDATES=(
        lib32-nvidia-utils
        libva-nvidia-driver
        nvidia-open-dkms
        nvidia-utils
    )
    TO_REMOVE=()
    for pkg in "${NVIDIA_CANDIDATES[@]}"; do
        if pacman -Q "${pkg}" >/dev/null 2>&1; then
            TO_REMOVE+=("${pkg}")
        fi
    done
    if [[ ${#TO_REMOVE[@]} -gt 0 ]]; then
        pacman -Rns --noconfirm "${TO_REMOVE[@]}"
    fi
fi

echo "[kanso-calamares] GPU hardware setup complete."
