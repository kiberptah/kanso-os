#!/usr/bin/env bash
set -euo pipefail

# Kanso OS — Calamares Target Greeter & Pacman Repo Configuration Job (inside target chroot)
# 1. Replaces live autologin /etc/greetd/config.toml with installed Acrylic greetd-regreet config.
# 2. Ensures /etc/pacman.conf places [kanso] above [extra] and uses /etc/pacman.d/kanso-mirrorlist.

echo "[kanso-calamares] Configuring installed greetd-regreet & pacman repos..."

if [[ -f /usr/share/kanso/greetd/config.toml ]]; then
    install -Dm644 /usr/share/kanso/greetd/config.toml /etc/greetd/config.toml
else
    echo "[WARN] Missing /usr/share/kanso/greetd/config.toml; writing fallback." >&2
    cat > /etc/greetd/config.toml <<'EOF'
[terminal]
vt = 1

[default_session]
command = "/usr/bin/kanso-session -c /etc/greetd/kanso-wayfire-greeter.ini"
user = "greeter"
EOF
fi

# Remove live-only [kanso-local] section from installed /etc/pacman.conf if present
if [[ -f /etc/pacman.conf ]]; then
    python3 - <<'PY'
import re
from pathlib import Path

p = Path("/etc/pacman.conf")
text = p.read_text(encoding="utf-8")
text = re.sub(r"(?ms)^\[kanso-local\]\n(?:(?!\[).*\n)*", "", text)
p.write_text(text, encoding="utf-8")
PY
fi

if [[ -x /usr/lib/kanso/sync-pacman-conf.py ]]; then
    /usr/lib/kanso/sync-pacman-conf.py /etc/pacman.conf
fi

# Wire oo7 Secret Service PAM auto-unlock and enable oo7-daemon globally for user sessions
if [[ -x /usr/lib/kanso/sync-oo7-pam.py ]]; then
    /usr/lib/kanso/sync-oo7-pam.py
fi
systemctl --global enable oo7-daemon.service >/dev/null 2>&1 || true

# Pre-generate the 4 curated Regional Format locales and configure Flatpak extra-languages out of the box
if [[ -x /usr/lib/kanso/kanso-locale-helper ]]; then
    /usr/lib/kanso/kanso-locale-helper ensure-presets || true
fi

# Initialize a fresh machine-unique offline Arch PGP keyring so pacman works immediately on first boot
if [[ ! -f /etc/pacman.d/gnupg/pubring.gpg ]]; then
    echo "[kanso-calamares] Initializing offline Arch Linux pacman keyring..."
    pacman-key --init
    pacman-key --populate archlinux
fi

# Ensure reflector.timer is never enabled under the staged-snapshot model
systemctl disable reflector.timer >/dev/null 2>&1 || true

echo "[kanso-calamares] Target greeter & pacman repo config complete."
