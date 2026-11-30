#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Post-build .pkg.tar.* dependency-bleed guard.
# Inspects actual .PKGINFO depend entries inside built Arch packages and fails closed
# if any forbidden GNOME/KDE dependency enters a target package.

usage() {
    cat <<'EOF' >&2
Usage: check-pkg-deps.sh [--allow-live-only] <pkg.tar.zst> [...]
EOF
    exit 2
}

ALLOW_LIVE_ONLY=0
PKGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --allow-live-only)
            ALLOW_LIVE_ONLY=1
            shift
            ;;
        -h|--help)
            usage
            ;;
        *)
            PKGS+=("$1")
            shift
            ;;
    esac
done

if [[ ${#PKGS[@]} -eq 0 ]]; then
    usage
fi

if ! command -v bsdtar >/dev/null 2>&1; then
    echo "[FAIL] bsdtar (libarchive) is required to inspect .PKGINFO" >&2
    exit 1
fi

FORBIDDEN_REGEX='^(plasma($|-)|kwin($|-)|kio($|-)|kinit$|kded($|[0-9-])|kf5($|-)|kf6($|-)|kcoreaddons($|-)|discover$|konsole$|dolphin$|systemsettings$|sddm($|-)|kpmcore$|calamares($|-)|gnome-shell($|-)|gnome-session($|-)|gnome-control-center$|gnome-software($|-)|gnome-desktop($|-)|gdm($|-)|mutter($|-)|nautilus$|file-roller$|libadwaita($|-)|packagekit($|-))'
LIVE_ONLY_REGEX='^(calamares|kpmcore|kcoreaddons)$'

FAILED=0

for pkg in "${PKGS[@]}"; do
    if [[ ! -f "$pkg" ]]; then
        echo "[FAIL] Package archive not found: $pkg" >&2
        FAILED=1
        continue
    fi

    pkginfo="$(bsdtar -xOqf "$pkg" .PKGINFO)"
    pkgname="$(awk -F' = ' '$1 == "pkgname" { print $2; exit }' <<< "$pkginfo")"

    while IFS= read -r dep_raw; do
        [[ -z "$dep_raw" ]] && continue
        dep="${dep_raw%%[<>=:]*}"
        if [[ "$dep" =~ $FORBIDDEN_REGEX ]]; then
            if [[ "$ALLOW_LIVE_ONLY" -eq 1 && "$dep" =~ $LIVE_ONLY_REGEX ]]; then
                continue
            fi
            echo "[FAIL] $pkgname ($pkg) has forbidden GNOME/KDE dependency: $dep_raw" >&2
            FAILED=1
        fi
    done < <(awk -F' = ' '$1 == "depend" { print $2 }' <<< "$pkginfo")
done

if [[ "$FAILED" -ne 0 ]]; then
    exit 1
fi

echo "[PASS] Post-build dependency-bleed guard passed (${#PKGS[@]} package(s) audited)."
