#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Automatic GPU Hardware Detection Job (inside target chroot)
# - If a modern Turing+ NVIDIA GPU (PCI vendor 10de, device ID >= 0x1e00) is detected
#   AND live boot did not blacklist nvidia: keep nvidia-open-dkms stack, configure
#   /etc/environment.d/60-kanso-nvidia.conf (LIBVA_DRIVER_NAME=nvidia + NVD_BACKEND=direct),
#   avoid Firefox NVIDIA Vulkan-Video/VA-API hover-preview stalls, and enable power services.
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
    install -dm755 /etc/environment.d
    cat > /etc/environment.d/60-kanso-nvidia.conf <<'EOF'
# Kanso OS — Turing+ NVIDIA VA-API backend defaults (kept separate from
# 50-kanso.conf so kanso-desktop-config upgrades never overwrite GPU variables).
LIBVA_DRIVER_NAME=nvidia
NVD_BACKEND=direct
EOF
    install -dm755 /etc/modprobe.d
    cat > /etc/modprobe.d/kanso-nvidia.conf <<'EOF'
# Kanso OS — Preserve NVIDIA VRAM across suspend and hibernate
options nvidia NVreg_PreserveVideoMemoryAllocations=1
EOF
    if [[ -d /usr/lib/firefox/browser/defaults/preferences ]]; then
        cat > /usr/lib/firefox/browser/defaults/preferences/kanso-nvidia.js <<'EOF'
// Kanso OS — Disable Firefox hardware video decoding on NVIDIA Linux to avoid
// Vulkan-Video / VA-API RDD pipeline stalls and cursor freezes on short-lived
// video streams (e.g. YouTube hover-to-play previews), while keeping GPU
// WebRender compositing, the RDD sandbox, and native NVDEC in mpv intact.
pref("media.hardware-video-decoding.enabled", false);
EOF
    fi
    for svc in nvidia-suspend.service nvidia-hibernate.service nvidia-resume.service nvidia-suspend-then-hibernate.service; do
        systemctl enable "${svc}" >/dev/null 2>&1 || true
    done
else
    echo "[kanso-calamares] Non-NVIDIA / VM / Fallback system detected; stripping nvidia-* packages..."
    rm -f /etc/environment.d/60-kanso-nvidia.conf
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
