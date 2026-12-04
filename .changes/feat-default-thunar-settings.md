# feat: set default Thunar settings for new installs

- Updated `configs/skel/.config/xfce4/xfconf/xfce-perchannel-xml/thunar.xml` with the full default Thunar configuration (Details view at 38% zoom, expandable folders, embedded image preview, hidden menubar, visible statusbar, shortcuts side pane, button location bar, middle-click in tab, double-click activation, default window size and column widths).
- Added unit test coverage in `scripts/tests/test_theme_toggle.py` validating the default Thunar xfconf properties.
- Bumped `kanso-desktop-config` `pkgrel` to `79`.
