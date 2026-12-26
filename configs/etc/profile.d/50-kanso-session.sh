# shellcheck shell=sh
# Kanso OS — Login session environment & VM-only Mesa llvmpipe GLES2 fallback
# Sourced by /etc/profile (including greetd sessions). Bare-metal GPUs are untouched.

for _env_file in \
    /etc/environment.d/50-kanso.conf \
    "${XDG_CONFIG_HOME:-${HOME}/.config}/environment.d/60-kanso-fonts.conf" \
    "${XDG_CONFIG_HOME:-${HOME}/.config}/environment.d/65-kanso-locale.conf"; do
    if [ -f "${_env_file}" ]; then
        while IFS='=' read -r _k _v; do
            case "${_k}" in
                ''|'#'*) continue ;;
            esac
            _k="$(printf '%s' "${_k}" | tr -d '[:space:]')"
            _v="${_v#\"}"
            _v="${_v%\"}"
            _v="${_v#\'}"
            _v="${_v%\'}"
            export "${_k}=${_v}"
        done < "${_env_file}"
        unset _k _v
    fi
done
unset _env_file

if [ -x /usr/lib/systemd/user-environment-generators/91-kanso-time ]; then
    _kanso_time=$(/usr/lib/systemd/user-environment-generators/91-kanso-time)
    case "$_kanso_time" in
        LC_TIME=*) export LC_TIME="${_kanso_time#LC_TIME=}" ;;
    esac
    unset _kanso_time
fi

_kanso_virt="$(systemd-detect-virt --vm 2>/dev/null || true)"
if [ -n "${_kanso_virt}" ] && [ "${_kanso_virt}" != "none" ]; then
    if [ "${_kanso_virt}" = "oracle" ] || [ ! -e /dev/dri/renderD128 ]; then
        export WLR_RENDERER_ALLOW_SOFTWARE=1
        export LIBGL_ALWAYS_SOFTWARE=1
        export GALLIUM_DRIVER=llvmpipe
        export WLR_RENDERER=gles2
        export WLR_NO_HARDWARE_CURSORS=1
    fi
fi
unset _kanso_virt
