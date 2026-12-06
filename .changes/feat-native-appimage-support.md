Added native AppImage support across Kanso OS (`fuse2`, `fuse3`, `squashfs-tools`, and the new GTK3/Rust `kanso-appimage` handler):

* Registered `/usr/share/applications/kanso-appimage.desktop` and `/etc/xdg/mimeapps.list` so double-clicking downloaded `.AppImage` bundles in Thunar opens an Acrylic GTK3 **Run Once / Integrate & Run / Update & Run** dialog (safe pre-execution SquashFS/ISO9660 inspection, zero `binfmt_misc` interception, zero idle RAM).
* Added `/usr/share/thumbnailers/kanso-appimage.thumbnailer` so Thunar (`tumbler`) displays embedded app icons directly on `.AppImage` files.
* Added `kanso-appimage-prune.path` / `kanso-appimage-prune.service` systemd user units (`PathChanged=%h/Applications`) so manually deleted AppImages automatically clean up their `.desktop` shortcuts and cached icons.
* Added **Uninstall AppImage** right-click context menu support to `kanso-launcher` for Kanso-integrated AppImages (`X-Kanso-AppImage-Id`).
