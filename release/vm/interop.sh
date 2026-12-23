#!/usr/bin/env bash
set -euo pipefail
cd "$HOME"
test -s .config/user-dirs.dirs
systemctl --user is-active xdg-desktop-autostart.target
[[ "$(pgrep -fc '^/usr/bin/kanso-settings bluetooth --applet$')" == 1 ]]
for app in nm-applet xfce-polkit; do [[ "$(pgrep -cx "$app")" == 1 ]]; done
downloads=$(xdg-user-dir DOWNLOAD)
[[ "$downloads" != "$HOME" && -d "$downloads" ]]
touch "$downloads/kanso-test"
bash /media/kanso-qa/payload/download.sh "$downloads/kanso-test"
python3 /media/kanso-qa/payload/portal.py "$downloads/kanso-test"
xdg-terminal-exec /usr/bin/touch "$HOME/terminal-ok"
cat >probe.desktop <<DESKTOP
[Desktop Entry]
Name=Kanso terminal test
Type=Application
Terminal=true
Exec=/usr/bin/touch $HOME/glib-ok
DESKTOP
gio launch probe.desktop
for _ in {1..30}; do
    if [[ -f terminal-ok && -f glib-ok ]]; then break; fi
    sleep 1
done
[[ -f terminal-ok && -f glib-ok ]]
printf kanso-test | timeout 30 secret-tool store --label=Test kanso probe
[[ "$(timeout 30 secret-tool lookup kanso probe)" == kanso-test ]]
systemctl --user is-active oo7-daemon.service
kanso-lock --sleep
grep -F 'onLockLocked called' "$XDG_RUNTIME_DIR/kanso-lock/hyprlock-sleep.log"
