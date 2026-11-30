#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Idempotent Arch Linux Build VM bootstrap script (Stage 0).
# Run once as a non-root wheel user inside the `kanso-build` VirtualBox VM.

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
CHROOT_BASE="/var/lib/kanso-chroot"

if [[ ! -f /etc/arch-release ]]; then
    echo "[FAIL] This script must be run inside an Arch Linux build VM." >&2
    exit 1
fi

if [[ "${EUID}" -eq 0 ]]; then
    echo "[FAIL] Run as your non-root wheel user (e.g., builder), not as root." >&2
    exit 1
fi

FSTYPE="$(findmnt -n -o FSTYPE --target "${REPO_ROOT}" || true)"
if [[ "${FSTYPE}" == "vboxsf" || "${FSTYPE}" == "9p" ]]; then
    echo "[FAIL] Repo at ${REPO_ROOT} is on '${FSTYPE}'." >&2
    echo "       Never build inside a VirtualBox Shared Folder (vboxsf); clone into ~/kanso-os on native ext4/btrfs." >&2
    exit 1
fi

echo "[INFO] Detected native filesystem '${FSTYPE}' at ${REPO_ROOT}."
echo "[INFO] Installing Kanso OS Stage 0 build & lint toolchain..."

PACKAGES=(
    archiso
    base-devel
    curl
    devtools
    git
    jq
    namcap
    openssh
    pacman-contrib
    python
    python-pytest
    python-yaml
    rsync
    rustup
    shellcheck
)

sudo pacman -Syu --needed --noconfirm "${PACKAGES[@]}"

echo "[INFO] Configuring user makepkg.conf for parallel builds..."
mkdir -p "${HOME}/.config/pacman"
MAKEPKG_USER_CONF="${HOME}/.config/pacman/makepkg.conf"
if [[ ! -f "${MAKEPKG_USER_CONF}" ]]; then
    cat > "${MAKEPKG_USER_CONF}" <<'EOF'
# Kanso OS Build VM makepkg overrides
MAKEFLAGS="-j$(nproc)"
COMPRESSZST=(zstd -c -T0 --auto-threads=logical -)
BUILDENV=(!distcc color !ccache check !sign)
EOF
    echo "[INFO] Created ${MAKEPKG_USER_CONF}"
else
    echo "[INFO] Keeping existing ${MAKEPKG_USER_CONF}"
fi

echo "[INFO] Preparing clean-chroot workspace at ${CHROOT_BASE}..."
sudo mkdir -p "${CHROOT_BASE}"

if command -v systemctl >/dev/null 2>&1; then
    if ! systemctl is-enabled sshd.service >/dev/null 2>&1; then
        sudo systemctl enable --now sshd.service
    fi
fi

echo
echo "[PASS] Arch Build VM bootstrap complete."
echo "       Tools ready: $(mkarchiso -V 2>/dev/null || echo 'archiso installed'), shellcheck $(shellcheck --version | awk '/^version:/ {print $2}'), python $(python3 --version | awk '{print $2}')"
echo
echo "Next Stage 0 exit-gate checks:"
echo "  cd \"${REPO_ROOT}\""
echo "  make lint-strict"
echo "  make test-chroot"
