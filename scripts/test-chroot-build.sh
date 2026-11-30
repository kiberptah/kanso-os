#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Stage 0 Exit Gate: ALA-pinned clean-chroot package build smoke test.
# Verifies that the Arch Build VM can build a package cleanly in an isolated chroot
# pinned strictly to SNAPSHOT_DATE from snapshot.env, and pass check-pkg-deps.sh.

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../snapshot.env
source "${REPO_ROOT}/snapshot.env"

if [[ ! -f /etc/arch-release ]]; then
    echo "[FAIL] Must be run inside the Arch Linux build VM." >&2
    exit 1
fi

if [[ "${EUID}" -eq 0 ]]; then
    echo "[FAIL] Run as a non-root wheel user (makechrootpkg requires sudo, not direct root)." >&2
    exit 1
fi

FSTYPE="$(findmnt -n -o FSTYPE --target "${REPO_ROOT}" || true)"
if [[ "${FSTYPE}" == "vboxsf" || "${FSTYPE}" == "9p" ]]; then
    echo "[FAIL] Cannot run clean-chroot builds inside '${FSTYPE}'. Move repo to native Linux storage (~/kanso-os)." >&2
    exit 1
fi

for cmd in mkarchroot arch-nspawn makechrootpkg bsdtar; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "[FAIL] Missing required tool '$cmd'. Run: bash scripts/bootstrap-build-vm.sh" >&2
        exit 1
    fi
done

SNAP_TAG="${SNAPSHOT_DATE//\//-}"
ALA_MIRROR="Server = ${ALA_BASE_URL}/${SNAPSHOT_DATE}/\$repo/os/\$arch"
CHROOT_DIR="/var/lib/kanso-chroot/ala-${SNAP_TAG}"

WORK_TMP="$(mktemp -d "${TMPDIR:-/tmp}/kanso-chroot-smoke.XXXXXX")"
cleanup() {
    rm -rf "${WORK_TMP}"
}
trap cleanup EXIT

MIRRORLIST_FILE="${WORK_TMP}/mirrorlist"
PACMAN_CONF="${WORK_TMP}/pacman.conf"
MAKEPKG_CONF="${WORK_TMP}/makepkg.conf"
PKG_DIR="${WORK_TMP}/kanso-chroot-smoke"

printf '%s\n' "${ALA_MIRROR}" > "${MIRRORLIST_FILE}"

cat > "${PACMAN_CONF}" <<EOF
[options]
HoldPkg = pacman glibc
Architecture = x86_64
ParallelDownloads = 5
SigLevel = Required DatabaseOptional
LocalFileSigLevel = Optional

[core]
Include = ${MIRRORLIST_FILE}

[extra]
Include = ${MIRRORLIST_FILE}
EOF

cp /etc/makepkg.conf "${MAKEPKG_CONF}"

echo "[INFO] Preparing ALA-pinned clean chroot (${SNAPSHOT_DATE}) at ${CHROOT_DIR}..."
sudo mkdir -p "${CHROOT_DIR}"

if [[ ! -d "${CHROOT_DIR}/root" ]]; then
    sudo mkarchroot -C "${PACMAN_CONF}" -M "${MAKEPKG_CONF}" "${CHROOT_DIR}/root" base-devel
else
    # Ensure chroot mirrorlist stays pinned to SNAPSHOT_DATE
    printf '%s\n' "${ALA_MIRROR}" | sudo tee "${CHROOT_DIR}/root/etc/pacman.d/mirrorlist" >/dev/null
    sudo arch-nspawn "${CHROOT_DIR}/root" pacman -Syu --noconfirm
fi

mkdir -p "${PKG_DIR}"
cat > "${PKG_DIR}/PKGBUILD" <<EOF
pkgname=kanso-chroot-smoke
pkgver=0.1.0
pkgrel=1
pkgdesc='Stage 0 clean-chroot ALA smoke test package (disposable)'
arch=('any')
license=('MIT')
depends=('bash')

package() {
    install -dm755 "\${pkgdir}/usr/share/kanso-chroot-smoke"
    printf 'snapshot=%s\n' '${SNAPSHOT_DATE}' > "\${pkgdir}/usr/share/kanso-chroot-smoke/stamp"
}
EOF

echo "[INFO] Building disposable smoke package inside ALA-pinned chroot..."
(
    cd "${PKG_DIR}"
    makechrootpkg -c -r "${CHROOT_DIR}"
)

BUILT_PKG="$(find "${PKG_DIR}" -maxdepth 1 -name 'kanso-chroot-smoke-*.pkg.tar.*' ! -name '*.sig' | head -n 1)"
if [[ -z "${BUILT_PKG}" ]]; then
    echo "[FAIL] Smoke build did not produce a .pkg.tar.* archive." >&2
    exit 1
fi

echo "[INFO] Verifying built package with check-pkg-deps.sh..."
bash "${REPO_ROOT}/scripts/check-pkg-deps.sh" "${BUILT_PKG}"

echo "[PASS] Stage 0 clean-chroot smoke build succeeded against ALA ${SNAPSHOT_DATE} ($(basename "${BUILT_PKG}"))."
