#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Non-interactive UEFI-only (x86_64) archiso builder (Stage 3+ / Tier 2)
# Stages archiso/, calamares/, calamares/jobs/, and [kanso-local] into work/profile/
# and invokes mkarchiso to emit out/kanso-os-*.iso + .sha256.

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../snapshot.env
source "${REPO_ROOT}/snapshot.env"

if [[ ! -f /etc/arch-release ]]; then
    echo "[FAIL] build-iso.sh must be run inside the Arch Linux build VM." >&2
    exit 1
fi

if [[ "${EUID}" -eq 0 ]]; then
    echo "[FAIL] Run as your non-root wheel user (build-iso.sh invokes sudo for mkarchiso)." >&2
    exit 1
fi

FSTYPE="$(findmnt -n -o FSTYPE --target "${REPO_ROOT}" || true)"
if [[ "${FSTYPE}" == "vboxsf" || "${FSTYPE}" == "9p" ]]; then
    echo "[FAIL] Cannot build archiso inside '${FSTYPE}'. Keep repo on native Linux filesystem (~/kanso-os)." >&2
    exit 1
fi

for cmd in mkarchiso sha256sum python3; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "[FAIL] Missing required tool '$cmd'. Run: bash scripts/bootstrap-build-vm.sh" >&2
        exit 1
    fi
done

LOCAL_REPO_DIR="${REPO_ROOT}/build/repo/x86_64"
if [[ ! -f "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz" ]]; then
    echo "[FAIL] Missing ${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz. Run 'make repo' first." >&2
    exit 1
fi

# Always enforce Tier 1 invariants before cutting an ISO
python3 "${REPO_ROOT}/scripts/lint.py" --strict

WORK_ROOT="${REPO_ROOT}/work"
PROFILE_STAGE="${WORK_ROOT}/profile"
ARCHISO_WORK="${WORK_ROOT}/archiso"
OUT_DIR="${REPO_ROOT}/out"
ALA_MIRROR="Server = ${ALA_BASE_URL}/${SNAPSHOT_DATE}/\$repo/os/\$arch"

echo "[INFO] Staging archiso profile for Kanso OS ${KANSO_VERSION} (ALA ${SNAPSHOT_DATE})..."
sudo rm -rf "${WORK_ROOT}"
mkdir -p "${PROFILE_STAGE}" "${OUT_DIR}"

# Copy base profile from archiso/
cp -a "${REPO_ROOT}/archiso/." "${PROFILE_STAGE}/"

# Generate pinned pacman.conf placing [kanso-local] ABOVE [extra]
cat > "${PROFILE_STAGE}/pacman.conf" <<EOF
[options]
HoldPkg = pacman glibc
Architecture = x86_64
Color
ParallelDownloads = 2
SigLevel = Required DatabaseOptional
LocalFileSigLevel = Optional

[core]
${ALA_MIRROR}

[${KANSO_LOCAL_REPO_NAME}]
SigLevel = Optional TrustAll
Server = file://${LOCAL_REPO_DIR}

[extra]
${ALA_MIRROR}

[multilib]
${ALA_MIRROR}
EOF

# Stage Calamares v1 MVP config, branding, modules, and backend jobs into airootfs
mkdir -p \
    "${PROFILE_STAGE}/airootfs/etc/calamares" \
    "${PROFILE_STAGE}/airootfs/usr/local/lib/kanso-calamares" \
    "${PROFILE_STAGE}/airootfs/opt/kanso-local" \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/multi-user.target.wants" \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/sysinit.target.wants"

cp -a "${REPO_ROOT}/calamares/settings.conf" "${PROFILE_STAGE}/airootfs/etc/calamares/"
cp -a "${REPO_ROOT}/calamares/branding" "${PROFILE_STAGE}/airootfs/etc/calamares/"
cp -a "${REPO_ROOT}/calamares/modules" "${PROFILE_STAGE}/airootfs/etc/calamares/"
cp -a "${REPO_ROOT}/calamares/jobs/." "${PROFILE_STAGE}/airootfs/usr/local/lib/kanso-calamares/"
chmod 755 "${PROFILE_STAGE}/airootfs/usr/local/lib/kanso-calamares/"*.sh
chmod 755 "${PROFILE_STAGE}/airootfs/usr/local/bin/kanso-live-session"
chmod 755 "${PROFILE_STAGE}/airootfs/usr/local/bin/kanso-calamares-launch"

# Embed offline [kanso-local] repo on the live ISO
cp -a "${LOCAL_REPO_DIR}/." "${PROFILE_STAGE}/airootfs/opt/kanso-local/"

# Wire live-ISO systemd service symlinks and zero-touch live defaults on native Linux fs
ln -sf /usr/share/zoneinfo/UTC "${PROFILE_STAGE}/airootfs/etc/localtime"
printf 'KEYMAP=us\n' > "${PROFILE_STAGE}/airootfs/etc/vconsole.conf"
ln -sf /dev/null "${PROFILE_STAGE}/airootfs/etc/systemd/system/systemd-firstboot.service"

ln -sf /usr/lib/systemd/system/NetworkManager.service \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/multi-user.target.wants/NetworkManager.service"
ln -sf /usr/lib/systemd/system/greetd.service \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/multi-user.target.wants/greetd.service"
ln -sf /usr/lib/systemd/system/bluetooth.service \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/multi-user.target.wants/bluetooth.service"
ln -sf /usr/lib/systemd/system/power-profiles-daemon.service \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/multi-user.target.wants/power-profiles-daemon.service"
ln -sf /usr/lib/systemd/system/sshd.service \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/multi-user.target.wants/sshd.service"
ln -sf /usr/lib/systemd/system/systemd-timesyncd.service \
    "${PROFILE_STAGE}/airootfs/etc/systemd/system/sysinit.target.wants/systemd-timesyncd.service"

# Remove previous ISOs of the same build stamp before running mkarchiso
rm -f "${OUT_DIR}"/kanso-os-*.iso "${OUT_DIR}"/kanso-os-*.iso.sha256

echo "[INFO] Running mkarchiso (UEFI-only x86_64)..."
sudo mkarchiso -v -w "${ARCHISO_WORK}" -o "${OUT_DIR}" "${PROFILE_STAGE}"

# Restore ownership of out/ artifacts to builder user and generate checksum
sudo chown -R "$(id -u):$(id -g)" "${OUT_DIR}"
ISO_FILE="$(find "${OUT_DIR}" -maxdepth 1 -type f -name 'kanso-os-*.iso' | sort | tail -n 1)"
if [[ -z "${ISO_FILE}" ]]; then
    echo "[FAIL] mkarchiso finished but no kanso-os-*.iso found in ${OUT_DIR}." >&2
    exit 1
fi

(
    cd "${OUT_DIR}"
    sha256sum "$(basename "${ISO_FILE}")" > "$(basename "${ISO_FILE}").sha256"
)

echo
echo "[PASS] Built Kanso OS UEFI live ISO:"
ls -lh "${ISO_FILE}" "${ISO_FILE}.sha256"
cat "${ISO_FILE}.sha256"
