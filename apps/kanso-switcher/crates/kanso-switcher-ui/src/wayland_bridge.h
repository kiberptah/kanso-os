#ifndef KANSO_SWITCHER_WAYLAND_BRIDGE_H
#define KANSO_SWITCHER_WAYLAND_BRIDGE_H

#include <cairo.h>
#include <gtk/gtk.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef void (*ks_kb_enter_cb)(int alt_held, void *user_data);
typedef void (*ks_alt_release_cb)(void *user_data);
typedef void (*ks_app_id_cb)(const char *app_id, void *user_data);
typedef void (*ks_frame_ready_cb)(int64_t view_id, void *user_data);
typedef void (*ks_backdrop_click_cb)(void *user_data);
typedef void (*ks_backdrop_scroll_cb)(double dx,
                                      double dy,
                                      int discrete_x,
                                      int discrete_y,
                                      int is_stop,
                                      void *user_data);

/* Initialize Wayland registry bindings on GTK's shared wl_display. */
int ks_wl_init(ks_kb_enter_cb enter_cb,
               ks_alt_release_cb release_cb,
               ks_frame_ready_cb frame_cb,
               ks_app_id_cb app_id_cb,
               ks_backdrop_click_cb backdrop_click_cb,
               ks_backdrop_scroll_cb backdrop_scroll_cb,
               void *user_data);

/* Enable or disable compositor shortcut inhibition while the switcher holds focus. */
void ks_wl_set_shortcuts_inhibit_enabled(int enabled);

/* Zero-SHM native fullscreen overlay backdrop (1x1 transparent single-pixel buffer + viewport).
 * Returns 1 when handled natively, 0 if caller should fall back to GTK backdrop window. */
int ks_wl_show_backdrop(void);
void ks_wl_hide_backdrop(void);

/* Re-announce existing apps after a local icon theme or layout change. */
void ks_wl_refresh_app_ids(void);

/* Register the switcher's main GtkWindow so wl_keyboard.enter/leave checks match its surface. */
void ks_wl_set_watched_window(GtkWidget *window);

/* Returns 1 if ext-foreign-toplevel-list + ext-image-copy-capture + wl_shm are bound. */
int ks_wl_capture_available(void);

/* Reset transient view_id -> ext_toplevel bindings before matching a fresh Wayfire window list. */
void ks_wl_begin_binding_pass(void);

/* Match a Wayfire view_id to an unbound ext_foreign_toplevel handle.
 * pass: 0 = exact (app_id + title), 1 = case-insensitive app_id, 2 = exact title.
 * Returns 1 if matched, 0 otherwise. */
int ks_wl_bind_view(int64_t view_id, const char *app_id, const char *title, int pass);

/* Give opening and navigation priority over full-window preview readbacks. */
void ks_wl_selection_changed(int64_t view_id);

/* Start (or update) live SHM capture for a bound view_id.
 * max_w_px / max_h_px are physical pixels (logical * scale_factor).
 * interval_ms paces subsequent live frame captures while the switcher stays open. */
int ks_wl_start_capture(int64_t view_id, int max_w_px, int max_h_px, uint32_t interval_ms);

/* Return the latest cached Cairo ARGB32 thumbnail for view_id (borrowed pointer; do not destroy). */
cairo_surface_t *ks_wl_get_cached_thumb(int64_t view_id);

/* Stop the active live capture session for a single view_id without disturbing other windows. */
void ks_wl_stop_capture(int64_t view_id);

/* Stop all active live capture sessions and release SHM buffers (keeps cached thumbnails). */
void ks_wl_stop_all_captures(void);

/* Clean shutdown of all Wayland proxies, cached surfaces, and timers. */
void ks_wl_shutdown(void);

#ifdef __cplusplus
}
#endif

#endif /* KANSO_SWITCHER_WAYLAND_BRIDGE_H */
