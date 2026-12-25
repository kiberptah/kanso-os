#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Clean-chroot package & repository builder (Stage 1+ / Tier 1 & Tier 2).
# Builds all pinned local PKGBUILDs under packages/ (zero AUR dependency; every upstream
# package is fetched directly from its official release/repo with pinned checksums)
# strictly against SNAPSHOT_DATE from snapshot.env, audits every package with check-pkg-deps.sh,
# and produces:
#   - build/repo/x86_64/        ([kanso-local]: ALL packages incl. live-only for offline archiso)
#   - build/repo-public/x86_64/ ([kanso]: target-only packages for GitHub Pages / installed OS)

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../snapshot.env
source "${REPO_ROOT}/snapshot.env"

usage() {
    cat <<'EOF' >&2
Usage: build-repo.sh [--only <pkg>]... [--force] [--skip-live-only] [--nocheck]
  --only <pkg>       Build only the named package(s) (repeatable; Tier 1 fast build)
  --force            Rebuild even if a matching .pkg.tar.zst already exists in build/repo/
  --skip-live-only   Skip live-only packages (e.g. calamares)
  --nocheck          Pass --nocheck to makepkg inside the clean chroot
EOF
    exit 2
}

ONLY_PKGS=()
FORCE=0
SKIP_LIVE_ONLY=0
NOCHECK=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --only)
            [[ $# -lt 2 ]] && usage
            ONLY_PKGS+=("$2")
            shift 2
            ;;
        --force)
            FORCE=1
            shift
            ;;
        --skip-live-only)
            SKIP_LIVE_ONLY=1
            shift
            ;;
        --nocheck)
            NOCHECK=1
            shift
            ;;
        -h|--help)
            usage
            ;;
        *)
            echo "[FAIL] Unknown argument: $1" >&2
            usage
            ;;
    esac
done

if [[ ! -f /etc/arch-release ]]; then
    echo "[FAIL] build-repo.sh must be run inside the Arch Linux build VM." >&2
    exit 1
fi

if [[ "${EUID}" -eq 0 ]]; then
    echo "[FAIL] Run as your non-root wheel user (makechrootpkg requires sudo, not root)." >&2
    exit 1
fi

FSTYPE="$(findmnt -n -o FSTYPE --target "${REPO_ROOT}" || true)"
if [[ "${FSTYPE}" == "vboxsf" || "${FSTYPE}" == "9p" ]]; then
    echo "[FAIL] Cannot build inside '${FSTYPE}'. Keep repo on native Linux filesystem (~/kanso-os)." >&2
    exit 1
fi

for cmd in mkarchroot arch-nspawn makechrootpkg repo-add bsdtar git curl; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "[FAIL] Missing required tool '$cmd'. Run: bash scripts/bootstrap-build-vm.sh" >&2
        exit 1
    fi
done

SNAP_TAG="${SNAPSHOT_DATE//\//-}"
ALA_MIRROR="Server = ${ALA_BASE_URL}/${SNAPSHOT_DATE}/\$repo/os/\$arch"
CHROOT_DIR="/var/lib/kanso-chroot/ala-${SNAP_TAG}"

LOCAL_REPO_DIR="${REPO_ROOT}/build/repo/x86_64"
PUBLIC_REPO_DIR="${REPO_ROOT}/build/repo-public/x86_64"
SRC_CACHE_DIR="${REPO_ROOT}/build/src-cache"
CHROOT_CONF_DIR="${REPO_ROOT}/build/chroot-conf"
LIVE_MANIFEST="${REPO_ROOT}/build/live-only-pkgs.txt"

mkdir -p "${LOCAL_REPO_DIR}" "${PUBLIC_REPO_DIR}" "${SRC_CACHE_DIR}" "${CHROOT_CONF_DIR}"
export SRCDEST="${SRC_CACHE_DIR}"

PACMAN_CONF_INIT="${CHROOT_CONF_DIR}/pacman-init.conf"
PACMAN_CONF_BUILD="${CHROOT_CONF_DIR}/pacman-build.conf"
MAKEPKG_CONF="${CHROOT_CONF_DIR}/makepkg.conf"

# Initial chroot pacman.conf (before kanso-local exists)
cat > "${PACMAN_CONF_INIT}" <<EOF
[options]
HoldPkg = pacman glibc
Architecture = x86_64
ParallelDownloads = 5
SigLevel = Required DatabaseOptional
LocalFileSigLevel = Optional

[core]
${ALA_MIRROR}

[extra]
${ALA_MIRROR}

[multilib]
${ALA_MIRROR}
EOF

# Build-time chroot pacman.conf with [kanso-local] bind-mounted ABOVE [extra]
cat > "${PACMAN_CONF_BUILD}" <<EOF
[options]
HoldPkg = pacman glibc
Architecture = x86_64
ParallelDownloads = 5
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

# Clean chroot makepkg.conf: parallel build, fast zstd, disable bloated -debug packages
cp /etc/makepkg.conf "${MAKEPKG_CONF}"
cat >> "${MAKEPKG_CONF}" <<EOF

# Kanso OS build overrides
MAKEFLAGS="-j$(nproc)"
COMPRESSZST=(zstd -c -T0 --auto-threads=logical -)
OPTIONS=(strip docs !libtool !staticlibs emptydirs zipman purge !debug lto)
EOF

should_build_pkg() {
    local name="$1"
    if [[ ${#ONLY_PKGS[@]} -eq 0 ]]; then
        return 0
    fi
    local wanted
    for wanted in "${ONLY_PKGS[@]}"; do
        if [[ "${wanted}" == "${name}" ]]; then
            return 0
        fi
    done
    return 1
}

init_or_refresh_chroot() {
    echo "[INFO] Preparing ALA-pinned clean chroot (${SNAPSHOT_DATE}) at ${CHROOT_DIR}..."
    sudo mkdir -p "${CHROOT_DIR}"

    if [[ ! -d "${CHROOT_DIR}/root" ]]; then
        sudo mkarchroot -C "${PACMAN_CONF_INIT}" -M "${MAKEPKG_CONF}" "${CHROOT_DIR}/root" base-devel
    fi

    # Ensure empty kanso-local DB exists so pacman inside the chroot always succeeds
    if [[ ! -f "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz" ]]; then
        repo-add "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz"
    fi

    sudo install -m 644 "${PACMAN_CONF_BUILD}" "${CHROOT_DIR}/root/etc/pacman.conf"
    sudo install -m 644 "${MAKEPKG_CONF}" "${CHROOT_DIR}/root/etc/makepkg.conf"
    printf '%s\n' "${ALA_MIRROR}" | sudo tee "${CHROOT_DIR}/root/etc/pacman.d/mirrorlist" >/dev/null
    sudo arch-nspawn -C "${PACMAN_CONF_INIT}" "${CHROOT_DIR}/root" pacman -Syu --noconfirm
    sudo install -m 644 "${PACMAN_CONF_BUILD}" "${CHROOT_DIR}/root/etc/pacman.conf"
    sudo cp -L -f "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz" "${CHROOT_DIR}/root/var/lib/pacman/sync/${KANSO_LOCAL_REPO_NAME}.db"
}

sync_repo_dbs() {
    echo "[INFO] Rebuilding [${KANSO_LOCAL_REPO_NAME}] and [${KANSO_REPO_NAME}] Pacman databases..."
    rm -f "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db"* "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.files"*
    rm -rf "${PUBLIC_REPO_DIR}"
    mkdir -p "${PUBLIC_REPO_DIR}"

    local all_pkgs=()
    mapfile -t all_pkgs < <(find "${LOCAL_REPO_DIR}" -maxdepth 1 -type f -name '*.pkg.tar.*' ! -name '*.sig' | sort)
    if [[ ${#all_pkgs[@]} -gt 0 ]]; then
        repo-add --remove "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz" "${all_pkgs[@]}"
    else
        repo-add "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz"
    fi

    # Populate target-only [kanso] repo (strictly excluding live-only packages like calamares)
    local pub_pkgs=()
    local pkg pkgname is_live
    for pkg in "${all_pkgs[@]}"; do
        pkgname="$(bsdtar -xOqf "${pkg}" .PKGINFO | awk -F' = ' '$1 == "pkgname" { print $2; exit }')"
        is_live=0
        if [[ -f "${LIVE_MANIFEST}" ]] && grep -Fxq "${pkgname}" "${LIVE_MANIFEST}"; then
            is_live=1
        fi
        if [[ "${is_live}" -eq 0 ]]; then
            cp -f "${pkg}" "${PUBLIC_REPO_DIR}/"
            pub_pkgs+=("${PUBLIC_REPO_DIR}/$(basename "${pkg}")")
        fi
    done

    if [[ ${#pub_pkgs[@]} -gt 0 ]]; then
        repo-add --remove "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.db.tar.gz" "${pub_pkgs[@]}"
    else
        repo-add "${PUBLIC_REPO_DIR}/${KANSO_REPO_NAME}.db.tar.gz"
    fi
}

build_one_pkgdir() {
    local pkgname="$1"
    local src_dir="$2"
    local scope="$3" # target | live-only

    # Skip if matching package already built (unless --force)
    if [[ "${FORCE}" -eq 0 ]]; then
        local existing_ver=""
        existing_ver="$(
            (
                cd "${src_dir}"
                pkgver=""
                pkgrel=""
                epoch=""
                # shellcheck disable=SC1091
                source ./PKGBUILD >/dev/null 2>&1
                if [[ -n "${epoch}" ]]; then
                    printf '%s:%s-%s' "${epoch}" "${pkgver}" "${pkgrel}"
                elif [[ -n "${pkgver}" && -n "${pkgrel}" ]]; then
                    printf '%s-%s' "${pkgver}" "${pkgrel}"
                fi
            ) || true
        )"
        if [[ -n "${existing_ver}" ]] && compgen -G "${LOCAL_REPO_DIR}/${pkgname}-${existing_ver}-*.pkg.tar.*" >/dev/null; then
            if [[ "${scope}" == "live-only" ]]; then
                local existing_pkg
                for existing_pkg in "${LOCAL_REPO_DIR}/${pkgname}-${existing_ver}-"*.pkg.tar.*; do
                    [[ -f "${existing_pkg}" ]] || continue
                    [[ "${existing_pkg}" == *.sig || "${existing_pkg}" == *-debug-*.pkg.tar.* ]] && continue
                    bsdtar -xOqf "${existing_pkg}" .PKGINFO | awk -F' = ' '$1 == "pkgname" { print $2; exit }' >> "${LIVE_MANIFEST}"
                done
                printf '%s\n' "${pkgname}" >> "${LIVE_MANIFEST}"
                sort -u -o "${LIVE_MANIFEST}" "${LIVE_MANIFEST}"
            fi
            echo "[SKIP] ${pkgname} (${existing_ver}) already present in ${LOCAL_REPO_DIR} (use --force to rebuild)."
            return 0
        fi
    fi

    echo
    echo "================================================================"
    echo "[BUILD] ${pkgname} (scope=${scope}) from ${src_dir}"
    echo "================================================================"

    local stage_dir
    stage_dir="$(mktemp -d "${TMPDIR:-/tmp}/kanso-pkg-${pkgname}.XXXXXX")"
    cp -a "${src_dir}/." "${stage_dir}/"

    # Stage monorepo configs/ or apps/ archive cleanly inside the isolated chroot build dir
    if [[ "${pkgname}" == "kanso-desktop-config" ]]; then
        tar -C "${REPO_ROOT}" --exclude='__pycache__' -czf "${stage_dir}/configs.tar.gz" \
            configs apps/kanso-ui/src/components{,-dark}.css
    elif [[ "${pkgname}" == "kanso-settings" ]]; then
        bash "${REPO_ROOT}/scripts/stage-settings.sh" "${stage_dir}/kanso-settings-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-launcher" ]]; then
        bash "${REPO_ROOT}/scripts/stage-launcher.sh" "${stage_dir}/kanso-launcher-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-switcher" ]]; then
        bash "${REPO_ROOT}/scripts/stage-session-app.sh" kanso-switcher "${stage_dir}/kanso-switcher-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-prompter" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-prompter "${stage_dir}/kanso-prompter-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-archives" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-archives "${stage_dir}/kanso-archives-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-appimage" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-appimage "${stage_dir}/kanso-appimage-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-flatpak" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-flatpak "${stage_dir}/kanso-flatpak-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-media" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-media "${stage_dir}/kanso-media-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-share-picker" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-share-picker "${stage_dir}/kanso-share-picker-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-storage" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-storage "${stage_dir}/kanso-storage-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-paint" ]]; then
        bash "${REPO_ROOT}/scripts/stage-ui-app.sh" kanso-paint "${stage_dir}/kanso-paint-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-volume" ]]; then
        bash "${REPO_ROOT}/scripts/stage-volume.sh" "${stage_dir}/kanso-volume-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-studio" ]]; then
        bash "${REPO_ROOT}/scripts/stage-studio.sh" "${stage_dir}/kanso-studio-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-calendar" ]]; then
        bash "${REPO_ROOT}/scripts/stage-session-app.sh" kanso-calendar "${stage_dir}/kanso-calendar-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-window-menu" ]]; then
        bash "${REPO_ROOT}/scripts/stage-session-app.sh" kanso-window-menu "${stage_dir}/kanso-window-menu-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-audio-router" ]]; then
        bash "${REPO_ROOT}/scripts/stage-session-app.sh" kanso-audio-router "${stage_dir}/kanso-audio-router-src.tar.gz"
    elif [[ "${pkgname}" == "kanso-notifications" ]]; then
        bash "${REPO_ROOT}/scripts/stage-session-app.sh" kanso-notifications "${stage_dir}/kanso-notifications-src.tar.gz"
    fi

    (
        cd "${stage_dir}"
        if [[ "${NOCHECK}" -eq 1 ]]; then
            makechrootpkg -c -r "${CHROOT_DIR}" -D "${LOCAL_REPO_DIR}" -- --syncdeps --noconfirm --log --holdver --nocheck
        else
            makechrootpkg -c -r "${CHROOT_DIR}" -D "${LOCAL_REPO_DIR}"
        fi
    )

    local built_pkgs=()
    mapfile -t built_pkgs < <(find "${stage_dir}" -maxdepth 1 -type f -name '*.pkg.tar.*' ! -name '*.sig' ! -name '*-debug-*.pkg.tar.*' | sort)
    if [[ ${#built_pkgs[@]} -eq 0 ]]; then
        rm -rf "${stage_dir}"
        echo "[FAIL] No package archive produced for ${pkgname}." >&2
        exit 1
    fi

    # Audit every built package with post-build dependency-bleed guard (direct + transitive via ALA chroot DB)
    if [[ "${scope}" == "live-only" ]]; then
        bash "${REPO_ROOT}/scripts/check-pkg-deps.sh" \
            --allow-live-only \
            --dbpath "${CHROOT_DIR}/root/var/lib/pacman" \
            --config "${PACMAN_CONF_BUILD}" \
            "${built_pkgs[@]}"
        for bp in "${built_pkgs[@]}"; do
            bsdtar -xOqf "${bp}" .PKGINFO | awk -F' = ' '$1 == "pkgname" { print $2; exit }' >> "${LIVE_MANIFEST}"
        done
        sort -u -o "${LIVE_MANIFEST}" "${LIVE_MANIFEST}"
    else
        bash "${REPO_ROOT}/scripts/check-pkg-deps.sh" \
            --dbpath "${CHROOT_DIR}/root/var/lib/pacman" \
            --config "${PACMAN_CONF_BUILD}" \
            "${built_pkgs[@]}"
    fi

    # Remove older versions of the same pkgname in LOCAL_REPO_DIR before copying new ones
    local bp bp_name
    local copied_pkgs=()
    for bp in "${built_pkgs[@]}"; do
        bp_name="$(bsdtar -xOqf "${bp}" .PKGINFO | awk -F' = ' '$1 == "pkgname" { print $2; exit }')"
        find "${LOCAL_REPO_DIR}" -maxdepth 1 -type f -name "${bp_name}-*.pkg.tar.*" -print0 | while IFS= read -r -d '' old; do
            local old_name
            old_name="$(bsdtar -xOqf "${old}" .PKGINFO | awk -F' = ' '$1 == "pkgname" { print $2; exit }')"
            if [[ "${old_name}" == "${bp_name}" ]]; then
                rm -f "${old}"
            fi
        done
        cp -f "${bp}" "${LOCAL_REPO_DIR}/"
        copied_pkgs+=("${LOCAL_REPO_DIR}/$(basename "${bp}")")
    done

    # Immediately refresh kanso-local.db and sync it into the chroot's pacman sync DB
    repo-add --remove "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz" "${copied_pkgs[@]}"
    sudo cp -L -f "${LOCAL_REPO_DIR}/${KANSO_LOCAL_REPO_NAME}.db.tar.gz" "${CHROOT_DIR}/root/var/lib/pacman/sync/${KANSO_LOCAL_REPO_NAME}.db"

    rm -rf "${stage_dir}"
    echo "[PASS] Built and added ${pkgname} to [${KANSO_LOCAL_REPO_NAME}]."
}

main() {
    touch "${LIVE_MANIFEST}"
    init_or_refresh_chroot

    # 1. Core, compositor, and asset packages required before distro meta-config/app packages
    local ordered_local=(
        kanso-mirrorlist
        kanso-repo-config
        wlroots0.20
        wayfire
        wayfire-plugins-extra
        pixdecor
        sfwbar
        thunar
        kanso-archives
        kanso-prompter
        kanso-screenshot-freeze
        kanso-appimage
        kanso-flatpak
        kanso-share-picker
        phinger-cursors
        ttf-google-sans
        ttf-google-sans-flex
        ttf-google-sans-code
        ttf-plus-jakarta-sans
        ttf-geist
        ttf-outfit
        xfce-polkit
        paru
        kanso-desktop-config
        kanso-volume
        kanso-notifications
        slurp
        satty
        kanso-media
    )
    local seen_local=" "
    local pkg

    for pkg in "${ordered_local[@]}"; do
        if [[ -f "${REPO_ROOT}/packages/${pkg}/PKGBUILD" ]]; then
            seen_local+="${pkg} "
            if should_build_pkg "${pkg}"; then
                local scope="target"
                grep -q '# kanso:live-only' "${REPO_ROOT}/packages/${pkg}/PKGBUILD" && scope="live-only"
                if [[ "${scope}" == "live-only" && "${SKIP_LIVE_ONLY}" -eq 1 ]]; then
                    echo "[SKIP] Skipping live-only package: ${pkg}"
                    continue
                fi
                build_one_pkgdir "${pkg}" "${REPO_ROOT}/packages/${pkg}" "${scope}"
            fi
        fi
    done

    # 2. Remaining Kanso packages under packages/ (e.g. kanso-settings, live-only calamares)
    for pkgbuild in "${REPO_ROOT}"/packages/*/PKGBUILD; do
        [[ -f "${pkgbuild}" ]] || continue
        pkg="$(basename "$(dirname "${pkgbuild}")")"
        if [[ "${seen_local}" == *" ${pkg} "* ]]; then
            continue
        fi
        if should_build_pkg "${pkg}"; then
            local scope="target"
            grep -q '# kanso:live-only' "${pkgbuild}" && scope="live-only"
            if [[ "${scope}" == "live-only" && "${SKIP_LIVE_ONLY}" -eq 1 ]]; then
                echo "[SKIP] Skipping live-only package: ${pkg}"
                continue
            fi
            build_one_pkgdir "${pkg}" "$(dirname "${pkgbuild}")" "${scope}"
        fi
    done

    sync_repo_dbs

    echo
    echo "[PASS] Repository build complete."
    echo "  Local ISO repo  (${KANSO_LOCAL_REPO_NAME}): ${LOCAL_REPO_DIR}"
    ls -lh "${LOCAL_REPO_DIR}"/*.pkg.tar.* 2>/dev/null || true
    echo "  Target GitHub repo (${KANSO_REPO_NAME}):  ${PUBLIC_REPO_DIR}"
    ls -lh "${PUBLIC_REPO_DIR}"/*.pkg.tar.* 2>/dev/null || true
}

main "$@"
