# shellcheck shell=sh
# Kanso OS — Prepend desktop-activation overlay ahead of Flatpak exports in XDG_DATA_DIRS
# Runs alphabetically after /etc/profile.d/flatpak.sh.
if [ -n "${HOME:-}" ]; then
    _kanso_act_dir="${XDG_STATE_HOME:-${HOME}/.local/state}/kanso/desktop-activation"
    case ":${XDG_DATA_DIRS:-}:" in
        *":${_kanso_act_dir}:"*) ;;
        *)
            export XDG_DATA_DIRS="${_kanso_act_dir}:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
            ;;
    esac
    unset _kanso_act_dir
fi
