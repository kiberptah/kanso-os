---
type: feat
scope: session,settings,agents
---

Migrate all Kanso OS Wayfire `[autostart]` desktop shell daemons (`sfwbar`, `awww-daemon`, `kanso-launcher`, `kanso-switcher`, `kanso-volume`, `kanso-settings`, `kanso-notifications`, `kanso-opacity-watcher`, `xfce-polkit`, `kanshi`, `nm-applet`, `blueman-applet`, `swayidle`) onto a supervised `systemd --user` `kanso-session.target` / `graphical-session.target` lifecycle with `Restart=on-failure` crash recovery, `KillMode=process`, clean teardown on Wayfire exit, systemd-aware daemon restart paths in `kanso-settings`, and an `AGENTS.md` rule preventing agent-scope daemon kills.
