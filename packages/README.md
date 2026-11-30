# Kanso OS Packages

This directory contains:

* **`aur-packages.txt`** — Unpatched upstream AUR packages compiled into `[kanso-local]` and GitHub `[kanso]` against the snapshot date in `snapshot.env`.
* **Custom PKGBUILDs (Stage 1+):**
  * `wayfire/` — Arch official `wayfire` PKGBUILD + `patches/acrylic-kawase.patch` (live-tunable Acrylic Kawase shader on `plugins/blur/kawase.cpp` and `metadata/blur.xml`).
  * `kanso-desktop-config/` — Packages `configs/` into `/etc/skel`, `/etc/`, `/usr/local/bin`, and `/usr/share/backgrounds`.
  * `kanso-repo-config/` — Configures `[kanso]` above `[extra]` in Pacman.
  * `kanso-mirrorlist/` — Generates `/etc/pacman.d/mirrorlist` pinned to `SNAPSHOT_DATE` from `snapshot.env`.
  * `kanso-settings/` — Packages `apps/kanso-settings/` (Stage 5).

Every `target` package built here must pass `scripts/check-pkg-deps.sh` (zero GNOME/KDE dependency bleed).
