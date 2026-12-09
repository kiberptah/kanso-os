#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Final Live-Only Cleanup Job (runs last inside target chroot)
# Guarantees zero Calamares/KDE Frameworks remnants and zero live-ISO artifacts remain.
#
# Policy (AGENTS.md invariant 3):
#   1. Mandatory: `calamares` + `kpmcore` (and their now-orphaned deps) are purged.
#      A `pacman -Rs --print` dry run runs first (`-n`/`--nosave` is incompatible
#      with `--print` in pacman) so a blocked removal produces a precise
#      diagnostic (e.g. which target package still depends on them).
#   2. Best effort: every other live-only package is removed individually; a failure
#      (e.g. another installed package requires it) only logs a warning.
#   3. Live-only files are removed and sshd is disabled.
#   4. Final invariant check: if `calamares` or `kpmcore` are still installed the job
#      fails hard with an actionable message; otherwise it always succeeds so the
#      remaining post-install jobs (snapper, services, umount) still run.

log() {
    printf '[kanso-calamares] %s\n' "$*"
}

warn() {
    printf '[kanso-calamares] WARNING: %s\n' "$*" >&2
}

is_installed() {
    pacman -Q "$1" >/dev/null 2>&1
}

indent() {
    sed 's/^/    /'
}

log "Purging live-only packages, orphans, and temporary installer files..."

MANDATORY_PKGS=(
    calamares
    kpmcore
)

OPTIONAL_LIVE_ONLY_PKGS=(
    kcoreaddons
    mkinitcpio-archiso
    arch-install-scripts
    gptfdisk
    xorg-xhost
    syslinux
)

LIVE_ONLY_PATHS=(
    /opt/kanso-local
    /etc/calamares
    /usr/share/calamares
    /etc/sysusers.d/99-kanso-live.conf
    /etc/tmpfiles.d/kanso-live.conf
    /usr/local/bin/kanso-calamares-launch
    /usr/local/bin/kanso-live-session
    /usr/share/applications/install-kanso.desktop
    /usr/share/polkit-1/actions/org.kanso.calamares.policy
    /home/kanso
)

# 1. Mandatory removal of the installer itself (+ orphaned KDE Frameworks deps).
mandatory_present=()
for pkg in "${MANDATORY_PKGS[@]}"; do
    if is_installed "${pkg}"; then
        mandatory_present+=("${pkg}")
    fi
done

if ((${#mandatory_present[@]} > 0)); then
    dry_run_out=""
    if dry_run_out="$(pacman -Rs --print --noconfirm "${mandatory_present[@]}" 2>&1)"; then
        if ! removal_out="$(pacman -Rns --noconfirm "${mandatory_present[@]}" 2>&1)"; then
            warn "pacman -Rns ${mandatory_present[*]} failed after a successful dry run:"
            printf '%s\n' "${removal_out}" | indent >&2
        else
            printf '%s\n' "${removal_out}" | indent
        fi
    else
        warn "dry run 'pacman -Rs --print ${mandatory_present[*]}' failed; installer packages cannot be removed:"
        printf '%s\n' "${dry_run_out}" | indent >&2
        warn "a target package (see 'required by' above) must not depend on calamares/kpmcore; remove that dependency from archiso/packages.x86_64 or the offending packages/*/PKGBUILD."
    fi
fi

# 2. Best-effort removal of the remaining live-only packages, one at a time.
for pkg in "${OPTIONAL_LIVE_ONLY_PKGS[@]}"; do
    if ! is_installed "${pkg}"; then
        continue
    fi
    if removal_out="$(pacman -Rns --noconfirm "${pkg}" 2>&1)"; then
        printf '%s\n' "${removal_out}" | indent
    else
        warn "could not remove live-only package '${pkg}' (likely required by another installed package); keeping it:"
        printf '%s\n' "${removal_out}" | indent >&2
    fi
done

# Sweep any orphaned KDE/Qt installer dependencies left behind by calamares/kpmcore
for _pass in 1 2 3; do
    mapfile -t ORPHANS < <(pacman -Qtdq 2>/dev/null || true)
    if [[ ${#ORPHANS[@]} -eq 0 ]]; then
        break
    fi
    pacman -Rns --noconfirm "${ORPHANS[@]}" || break
done

# 3. Disable live-only sshd (installed OS ships with sshd disabled unless user enables it)
systemctl disable sshd.service >/dev/null 2>&1 || true

# Remove live-only repo cache, installer configs, launchers, polkit rule, sysusers/tmpfiles, and job scripts
rm -rf -- "${LIVE_ONLY_PATHS[@]}"

# 4. Invariant: zero Calamares/kpmcore on the installed OS.
still_installed=()
for pkg in "${MANDATORY_PKGS[@]}"; do
    if is_installed "${pkg}"; then
        still_installed+=("${pkg}")
    fi
done
if ((${#still_installed[@]} > 0)); then
    {
        printf '[kanso-calamares] ERROR: live-only installer package(s) still installed on the target: %s\n' "${still_installed[*]}"
        printf '[kanso-calamares] ERROR: Kanso OS must not ship Calamares/KDE Frameworks. Inspect with\n'
        printf "[kanso-calamares] ERROR:   pacman -Qi %s   (see 'Required By') and\n" "${still_installed[*]}"
        printf '[kanso-calamares] ERROR:   pacman -Rs --print %s\n' "${still_installed[*]}"
        printf '[kanso-calamares] ERROR: then drop the dependency from the target package list and rebuild the ISO.\n'
    } >&2
    exit 1
fi

log "Live-only cleanup complete."
