#!/usr/bin/env bash
set -euo pipefail
[[ "$(systemd-detect-virt)" == kvm && "$(< /sys/block/vda/serial)" == KANSOQA ]]
trap 'echo "Guest exit $? at line $LINENO"; systemctl poweroff --no-block' EXIT
media=/media/kanso-qa
cd "$media/payload"
step="$1"
mapfile -t pins <pins

session() {
    systemd-run --user --machine=tester@.host --property=KillMode=process --wait --pipe --collect --quiet "$@"
}
check_pin() {
    pacman-conf -r core Server | grep -F "/$1/core/"
    [[ "$(pacman-conf --repo-list | paste -sd,)" == core,kanso,extra,multilib ]]
}
if [[ "$step" == install ]]; then
    bash install.sh "$2"
else
    [[ -d /sys/firmware/efi && "$(findmnt -n -o FSTYPE /)" == btrfs ]]
    if [[ "$2" == luks2 ]]; then
        cryptsetup status testroot | grep -i luks2
    fi
    for _ in {1..120}; do
        if pgrep -u tester -x wayfire >/dev/null && session systemctl --user is-active kanso-session.target; then break; fi
        sleep 1
    done
    systemctl is-active greetd
    session systemctl --user is-active kanso-session.target
    sed -i "s|^Server = .*|Server = file://$media/x86_64|" /etc/pacman.d/kanso-repo.conf
    if [[ "$step" == upgrade ]]; then
        check_pin "${pins[1]}"
        before=$(snapper --csvout list | wc -l)
        pacman -Syu --noconfirm
        check_pin "${pins[0]}"
        pacman -Syu --noconfirm
        (( $(snapper --csvout list | wc -l) >= before + 2 ))
    else
        check_pin "${pins[0]}"
        kernel=linux
        if [[ "$step" == linux-lts ]]; then kernel=linux-lts; fi
        [[ "$(cat "/usr/lib/modules/$(uname -r)/pkgbase")" == "$kernel" ]]
        pacman -Dk
        pacman -Q > /run/installed
        python3 - <<'PY'
from dep_policy import is_forbidden_pkg
import subprocess
names = {row.split()[0] for row in open('/run/installed')}
bad = {name for name in names if is_forbidden_pkg(name)}
if 'kwindowsystem' in bad:
    info = subprocess.check_output(['pacman', '-Qi', 'kwindowsystem'], env={'LC_ALL':'C'}, text=True)
    if any(line.startswith('Required By') and line.split(':',1)[1].split() == ['kvantum'] for line in info.splitlines()):
        bad.remove('kwindowsystem')
if bad:
    raise SystemExit(f'Forbidden packages: {bad}')
PY
        if [[ "$step" == linux ]]; then
            pacman -Syu --needed --noconfirm rebuild-detector python-gobject libsecret
            [[ -z "$(pacman -Qu)" ]]
            session bash "$media/payload/interop.sh"
            rtcwake -m mem -s 10
            pgrep -u tester -x hyprlock
            bootctl set-default kanso-linux-lts.conf
        elif [[ "$step" == linux-lts ]]; then
            # Restore a real ESP entry and a root file from separate backups before reboot.
            bootctl set-default kanso-linux.conf
            echo baseline >/etc/kanso-recovery
            id=$(snapper create --print-number -d recovery)
            cp -a /boot /root/esp
            echo changed >/etc/kanso-recovery
            echo broken >/boot/loader/entries/kanso-linux.conf
            snapper undochange "$id..0" /etc/kanso-recovery
            cp -r /root/esp/. /boot/
            diff -r /root/esp /boot
        else
            grep -qx baseline /etc/kanso-recovery
            diff /root/esp/loader/entries/kanso-linux.conf /boot/loader/entries/kanso-linux.conf
        fi
        checkrebuild -i core -i extra -i multilib -i kanso >/run/rebuild
        cat /run/rebuild
        [[ ! -s /run/rebuild ]]
        systemctl --failed --no-legend > /run/failed
        session systemctl --user --failed --no-legend >>/run/failed
        cat /run/failed
        [[ ! -s /run/failed ]]
        grep -F libblur.so "/proc/$(pgrep -u tester -x wayfire)/maps"
        journalctl -b -t kanso-session > /run/wayfire
        if grep -Ei 'shader.*(error|fail)|(error|fail).*shader' /run/wayfire; then exit 1; fi
    fi
fi
sync
echo "KANSO-PASS $step $3"
