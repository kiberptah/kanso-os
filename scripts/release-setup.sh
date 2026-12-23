#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ "$EUID" == 0 || ! -f /etc/arch-release ]]; then
    echo "Run as the build user on Arch or Kanso OS." >&2
    exit 1
fi
case "$(findmnt -no FSTYPE -T "$root")" in
    vboxsf|9p) echo "Use a native filesystem for release builds." >&2; exit 1 ;;
esac

# Use the already synchronized system repositories. Never refresh just for tools.
if [[ -n "$(pacman -Qu)" ]]; then
    echo "Complete the pending full system upgrade before installing tools." >&2
    exit 1
fi
sudo pacman -S --needed --noconfirm base-devel archiso devtools git curl python python-yaml \
    shellcheck cage adw-gtk-theme python-gobject rsync jq pacman-contrib qemu-base qemu-hw-display-virtio-vga qemu-hw-display-virtio-gpu edk2-ovmf squashfs-tools
python3 "$root/scripts/release_vm.py" --preflight
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$units"
python3 - "$root" "$units" <<'PY'
from pathlib import Path
import sys
root, units = map(Path, sys.argv[1:])
path = str(root).replace('%','%%').replace('\\','\\\\').replace('"','\\"')
for ext in ('service', 'timer'):
    name = 'kanso-release-check.' + ext
    (units/name).write_text((root/'release'/name).read_text().replace('@ROOT@', path))
PY
systemctl --user daemon-reload
systemctl --user enable --now kanso-release-check.timer
systemctl --user list-timers kanso-release-check.timer
