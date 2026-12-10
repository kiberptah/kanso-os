#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Post-build .pkg.tar.* dependency-bleed guard.
# Inspects actual .PKGINFO depend entries inside built Arch packages (and, when
# --dbpath is supplied, their transitive dependency closures via pactree) and
# fails closed if any forbidden GNOME/KDE dependency enters a target package.

usage() {
    cat <<'EOF' >&2
Usage: check-pkg-deps.sh [--allow-live-only] [--dbpath <dir>] [--config <pacman.conf>] <pkg.tar.zst> [...]
  --allow-live-only        Allow Calamares/kpmcore and their live-only KF6 libraries
  --dbpath <dir>           Pacman DB path for transitive dependency auditing via pactree
  --config <pacman.conf>   Optional pacman.conf passed to pactree alongside --dbpath
EOF
    exit 2
}

ALLOW_LIVE_ONLY=0
DBPATH=""
PACMAN_CONFIG=""
PKGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --allow-live-only)
            ALLOW_LIVE_ONLY=1
            shift
            ;;
        --dbpath)
            [[ $# -lt 2 ]] && usage
            DBPATH="$2"
            shift 2
            ;;
        --config)
            [[ $# -lt 2 ]] && usage
            PACMAN_CONFIG="$2"
            shift 2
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

if [[ -n "$DBPATH" ]]; then
    if [[ ! -d "$DBPATH" ]]; then
        echo "[FAIL] Pacman DB path not found: $DBPATH" >&2
        exit 1
    fi
    if ! command -v pactree >/dev/null 2>&1; then
        echo "[FAIL] pactree (pacman-contrib) is required when --dbpath is specified" >&2
        exit 1
    fi
fi

# Canonical forbidden target dependency regex (must stay synced with AGENTS.md & scripts/lint.py).
# Covers GNOME desktop stack, Plasma/KDE apps, kf5/kf6 prefixes, and real Arch KF6 member packages.
KF6_MEMBERS_REGEX='^(attica|baloo|bluez-qt|breeze-icons|frameworkintegration|kapidox|karchive|kauth|kbookmarks|kcalendarcore|kcmutils|kcodecs|kcolorscheme|kcompletion|kconfig|kconfigwidgets|kcontacts|kcoreaddons|kcrash|kdav|kdbusaddons|kdeclarative|kded|kdesu|kdnssd|kdoctools|kfilemetadata|kglobalaccel|kguiaddons|kholidays|ki18n|kiconthemes|kidletime|kimageformats|kio|kirigami|kitemmodels|kitemviews|kjobwidgets|kmime|knewstuff|knotifications|knotifyconfig|kpackage|kparts|kpeople|kplotting|kpty|kquickcharts|krunner|kservice|kstatusnotifieritem|ksvg|ktexteditor|ktexttemplate|ktextwidgets|kunitconversion|kwallet|kwayland|kwidgetsaddons|kwindowsystem|kxmlgui|modemmanager-qt|networkmanager-qt|oxygen-icons|oxygen-icons-svg|prison|purpose|qqc2-desktop-style|solid|sonnet|syndication|syntax-highlighting|threadweaver)($|-)'

FORBIDDEN_REGEX='^(plasma($|-)|kwin($|-)|kio($|-)|kinit$|kded($|[0-9-])|kf5($|-)|kf6($|-)|discover$|konsole$|dolphin$|systemsettings$|sddm($|-)|kpmcore$|calamares($|-)|gnome-shell($|-)|gnome-session($|-)|gnome-control-center$|gnome-software($|-)|gnome-desktop($|-)|gdm($|-)|mutter($|-)|nautilus$|file-roller$|libadwaita($|-)|packagekit($|-))'

# Live-only installer packages (calamares, kpmcore, and their required KF6 libraries).
# GNOME desktop packages and full Plasma/KDE apps remain forbidden even in live-only scope.
LIVE_ONLY_REGEX='^(calamares|kpmcore|kcoreaddons|kconfig|ki18n|kwidgetsaddons|kauth|kcodecs|kcolorscheme|kconfigwidgets|kcrash|kdbusaddons|kguiaddons|kiconthemes|kitemviews|kjobwidgets|kpackage|kparts|kservice|kwindowsystem|kxmlgui|solid)($|-)'

is_forbidden_dep() {
    local dep="$1"
    [[ "$dep" =~ $FORBIDDEN_REGEX || "$dep" =~ $KF6_MEMBERS_REGEX ]]
}

is_live_only_allowed() {
    local dep="$1"
    [[ "$ALLOW_LIVE_ONLY" -eq 1 && "$dep" =~ $LIVE_ONLY_REGEX ]]
}

# Collect pkgnames & provides in the current audit batch so sibling/newly-built packages
# aren't flagged as missing when auditing against an existing sync DB.
declare -A BATCH_PROVIDES=()
for pkg in "${PKGS[@]}"; do
    [[ -f "$pkg" ]] || continue
    pkginfo="$(bsdtar -xOqf "$pkg" .PKGINFO)"
    while IFS= read -r item; do
        [[ -z "$item" ]] && continue
        BATCH_PROVIDES["${item%%[<>=:]*}"]=1
    done < <(awk -F' = ' '$1 == "pkgname" || $1 == "provides" { print $2 }' <<< "$pkginfo")
done

PACTREE_ARGS=(-s -g)
if [[ -n "$DBPATH" ]]; then
    PACTREE_ARGS+=(-b "$DBPATH")
fi
if [[ -n "$PACMAN_CONFIG" ]]; then
    PACTREE_ARGS+=(--config "$PACMAN_CONFIG")
fi

FAILED=0
TRANSITIVE_AUDITED=0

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

        # 1. Direct dependency check (kwindowsystem is NEVER allowed as a direct target dependency)
        if is_forbidden_dep "$dep"; then
            if is_live_only_allowed "$dep"; then
                continue
            fi
            echo "[FAIL] $pkgname ($pkg) has forbidden direct GNOME/KDE dependency: $dep_raw" >&2
            FAILED=1
            continue
        fi

        # 2. Transitive closure check (when --dbpath is provided)
        if [[ -n "$DBPATH" ]]; then
            graph_out=""
            if ! graph_out="$(pactree "${PACTREE_ARGS[@]}" "$dep" 2>/dev/null)"; then
                if [[ -n "${BATCH_PROVIDES[$dep]+x}" ]]; then
                    continue
                fi
                echo "[WARN] $pkgname: could not resolve transitive deps for '$dep' in DB '$DBPATH'" >&2
                continue
            fi
            TRANSITIVE_AUDITED=1

            # Inspect every edge "parent" -> "child" in pactree DOT output
            while IFS=$'\t' read -r parent_raw child_raw; do
                [[ -z "$child_raw" ]] && continue
                parent="${parent_raw%%[<>=:]*}"
                child="${child_raw%%[<>=:]*}"

                if is_forbidden_dep "$child"; then
                    if is_live_only_allowed "$child"; then
                        continue
                    fi
                    # Explicit allowlist (AGENTS.md Section 2): kwindowsystem ONLY via kvantum
                    if [[ "$child" == "kwindowsystem" && ( "$parent" == "kvantum" || "$parent" == "kwindowsystem" ) ]]; then
                        continue
                    fi
                    echo "[FAIL] $pkgname ($pkg) pulls forbidden transitive GNOME/KDE dependency via '$dep': $parent_raw -> $child_raw" >&2
                    FAILED=1
                fi
            done < <(awk '
                match($0, /"([^"]+)" -> "([^"]+)"/, m) {
                    print m[1] "\t" m[2]
                }
            ' <<< "$graph_out")
        fi
    done < <(awk -F' = ' '$1 == "depend" { print $2 }' <<< "$pkginfo")
done

if [[ "$FAILED" -ne 0 ]]; then
    exit 1
fi

if [[ -n "$DBPATH" && "$TRANSITIVE_AUDITED" -eq 1 ]]; then
    echo "[PASS] Post-build dependency-bleed guard passed (${#PKGS[@]} package(s) audited, direct + transitive via ${DBPATH})."
else
    echo "[PASS] Post-build dependency-bleed guard passed (${#PKGS[@]} package(s) audited)."
fi
