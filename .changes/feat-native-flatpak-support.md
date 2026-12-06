Added native Flatpak & Flathub install support across Kanso OS (`kanso-flatpak` GTK3/Rust handler, mirroring `kanso-appimage` with zero idle RAM and zero GNOME/KDE dependencies):

* Registered `/usr/share/applications/kanso-flatpak.desktop` and `/etc/xdg/mimeapps.list` as the default handler for `.flatpakref`, `.flatpak` single-file bundles, `.flatpakrepo` repositories, `flatpak+https://` Flathub browser links, and `appstream://` deep links.
* Added safe pre-install inspection (`libflatpak` `FlatpakBundleRef` for `.flatpak` bundles, strict HTTPS-only bounded fetches for `flatpak+https://`, Flathub API v2 metadata & verification enrichment, and human-readable sandbox permission summaries) with an Acrylic GTK3 confirmation, in-place PTY progress/cancel, and one-click launch flow.
* Added `/usr/share/thumbnailers/kanso-flatpak.thumbnailer` so Thunar (`tumbler`) displays embedded app icons on `.flatpak` single-file bundles.
* Added **Uninstall Flatpak** right-click context menu support to `kanso-launcher` for exported Flatpak apps (`X-Flatpak`), opening the Acrylic `kanso-flatpak uninstall --gui` dialog with optional app-data cleanup.
