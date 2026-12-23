#define _GNU_SOURCE

#include "wayland_bridge.h"

#include <errno.h>
#include <fcntl.h>
#include <gdk/gdkwayland.h>
#include <glib.h>
#include <linux/input-event-codes.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>

#include "cursor-shape-v1.h"
#include "ext-foreign-toplevel-list-v1.h"
#include "ext-image-capture-source-v1.h"
#include "ext-image-copy-capture-v1.h"
#include "keyboard-shortcuts-inhibit-unstable-v1.h"
#include "single-pixel-buffer-v1.h"
#include "viewporter.h"
#include "wlr-layer-shell-unstable-v1.h"

typedef struct ks_capture_session ks_capture_session_t;

typedef struct ks_toplevel_entry {
    struct ext_foreign_toplevel_handle_v1 *handle;
    char *identifier;
    char *app_id;
    char *title;
    char *pending_app_id;
    char *pending_title;
    uint64_t seq;
    int64_t bound_view_id;
    cairo_surface_t *cached_thumb;
    ks_capture_session_t *session;
} ks_toplevel_entry_t;

struct ks_capture_session {
    ks_toplevel_entry_t *entry;
    int64_t view_id;
    int max_w;
    int max_h;
    uint32_t interval_ms;

    struct ext_image_capture_source_v1 *source;
    struct ext_image_copy_capture_session_v1 *wl_session;
    struct ext_image_copy_capture_frame_v1 *wl_frame;

    uint32_t width;
    uint32_t height;
    uint32_t shm_format;
    int constraints_ready;

    uint32_t pending_w;
    uint32_t pending_h;
    uint32_t pending_shm_fmt;
    int pending_shm_rank;

    int shm_fd;
    void *shm_data;
    size_t shm_size;
    uint32_t buf_w;
    uint32_t buf_h;
    uint32_t buf_fmt;
    struct wl_shm_pool *shm_pool;
    struct wl_buffer *wl_buf;

    gint64 request_at_us;
    int stopped;
};

static struct wl_display *g_wl_display = NULL;
static struct wl_registry *g_registry = NULL;
static struct wl_compositor *g_compositor = NULL;
static struct wl_shm *g_shm = NULL;
static struct wl_seat *g_seat = NULL;
static struct wl_keyboard *g_keyboard = NULL;
static struct wl_pointer *g_pointer = NULL;
static struct zwlr_layer_shell_v1 *g_layer_shell = NULL;
static struct wp_viewporter *g_viewporter = NULL;
static struct wp_single_pixel_buffer_manager_v1 *g_single_pixel_mgr = NULL;
static struct zwp_keyboard_shortcuts_inhibit_manager_v1 *g_inhibit_mgr = NULL;
static struct wp_cursor_shape_manager_v1 *g_cursor_shape_mgr = NULL;
static struct wp_cursor_shape_device_v1 *g_cursor_shape_dev = NULL;
static struct ext_foreign_toplevel_list_v1 *g_toplevel_list = NULL;
static struct ext_foreign_toplevel_image_capture_source_manager_v1 *g_source_mgr = NULL;
static struct ext_image_copy_capture_manager_v1 *g_copy_mgr = NULL;

static struct zwp_keyboard_shortcuts_inhibitor_v1 *g_inhibitor = NULL;
static struct wl_surface *g_inhibited_surface = NULL;
static int g_inhibit_enabled = 1;

static struct wl_buffer *g_transparent_buf = NULL;
static struct wl_surface *g_backdrop_surface = NULL;
static struct wp_viewport *g_backdrop_viewport = NULL;
static struct zwlr_layer_surface_v1 *g_backdrop_layer = NULL;
static int g_backdrop_w = 0;
static int g_backdrop_h = 0;

/* Native triple-buffered wl_shm layer-shell panel surface */
#define KS_PANEL_SLOTS 3
typedef struct {
    struct wl_buffer *buf;
    uint8_t *data;
    cairo_surface_t *cairo_surf;
    int busy;
} ks_panel_slot_t;

static struct wl_surface *g_panel_surface = NULL;
static struct zwlr_layer_surface_v1 *g_panel_layer = NULL;
static int g_panel_configured = 0;
static int g_panel_width = 0;
static int g_panel_height = 0;
static int g_panel_scale = 1;
static int g_panel_cursor_pointer = 0;

static ks_panel_slot_t g_panel_slots[KS_PANEL_SLOTS];
static uint8_t *g_panel_ring_base = NULL;
static size_t g_panel_ring_size = 0;
static int g_panel_ring_phys_w = 0;
static int g_panel_ring_phys_h = 0;
static int g_panel_draw_slot = -1;
static int g_panel_draw_w = 0;
static int g_panel_draw_h = 0;
static int g_panel_draw_scale = 1;
static int g_panel_last_slot = 0;

/* Pointer tracking shared across backdrop (1) and native panel (2) */
static int g_pointer_target = 0;
static double g_pointer_x = 0.0;
static double g_pointer_y = 0.0;
static uint32_t g_pointer_enter_serial = 0;
static double g_scroll_axis_x = 0.0;
static double g_scroll_axis_y = 0.0;
static int g_scroll_discrete_x = 0;
static int g_scroll_discrete_y = 0;
static int g_scroll_axis_stop = 0;
static int g_scroll_has_axis = 0;

/* XKB keymap state for native panel keyboard input */
static struct xkb_context *g_xkb_ctx = NULL;
static struct xkb_keymap *g_xkb_keymap = NULL;
static struct xkb_state *g_xkb_state = NULL;
static uint32_t g_mods_mask = 0;

/* Client-side Wayland key repeat for held navigation keys on native panel. */
static int32_t g_repeat_rate = 25;
static int32_t g_repeat_delay = 400;
static guint g_repeat_timer = 0;
static uint32_t g_repeat_key = 0;
static uint32_t g_repeat_sym = 0;
static int g_repeat_initial_phase = 0;

static GtkWidget *g_watched_window = NULL;
static int g_kb_focused = 0;
static int g_pending_enter_report = 0;
static int g_enter_saw_alt_key = 0;
static int g_mod1_was_held = 0;

static ks_kb_enter_cb g_enter_cb = NULL;
static ks_alt_release_cb g_release_cb = NULL;
static ks_frame_ready_cb g_frame_cb = NULL;
static ks_app_id_cb g_app_id_cb = NULL;
static ks_backdrop_click_cb g_backdrop_click_cb = NULL;
static ks_backdrop_scroll_cb g_backdrop_scroll_cb = NULL;
static ks_panel_configure_cb g_panel_configure_cb = NULL;
static ks_panel_key_cb g_panel_key_cb = NULL;
static ks_panel_motion_cb g_panel_motion_cb = NULL;
static ks_panel_leave_cb g_panel_leave_cb = NULL;
static ks_panel_button_cb g_panel_button_cb = NULL;
static ks_panel_scroll_cb g_panel_scroll_cb = NULL;
static ks_panel_closed_cb g_panel_closed_cb = NULL;
static void *g_user_data = NULL;

static GList *g_entries = NULL;
static GList *g_sessions = NULL;
static uint64_t g_seq_counter = 0;

static void ks_session_destroy(ks_capture_session_t *session);
static void ks_session_request_next(ks_capture_session_t *session);
static void ks_session_open(ks_capture_session_t *session);
static void ks_panel_free_ring(void);
static void ks_apply_cursor_shape(void);

static struct wl_surface *ks_watched_wl_surface(void) {
    if (g_panel_surface) {
        return g_panel_surface;
    }
    if (!g_watched_window) {
        return NULL;
    }
    GdkWindow *gdk_win = gtk_widget_get_window(g_watched_window);
    if (!gdk_win || !GDK_IS_WAYLAND_WINDOW(gdk_win)) {
        return NULL;
    }
    return gdk_wayland_window_get_wl_surface(gdk_win);
}

static int ks_is_alt_keycode(uint32_t key) {
    return key == KEY_LEFTALT || key == KEY_RIGHTALT;
}

static int ks_str_valid(const char *s) {
    return s != NULL && s[0] != '\0' && strcmp(s, "nil") != 0;
}

static int ks_str_eq(const char *a, const char *b) {
    if (!ks_str_valid(a) || !ks_str_valid(b)) {
        return 0;
    }
    return strcmp(a, b) == 0;
}

static int ks_str_eq_ci(const char *a, const char *b) {
    if (!ks_str_valid(a) || !ks_str_valid(b)) {
        return 0;
    }
    return g_ascii_strcasecmp(a, b) == 0;
}

/* ---------------- wl_keyboard listener (hold-Alt, fast-tap, & native keys) ---------------- */

static uint32_t ks_fallback_keysym_from_evdev(uint32_t key, uint32_t mods) {
    switch (key) {
    case KEY_TAB:
        return (mods & KS_MOD_SHIFT) ? XKB_KEY_ISO_Left_Tab : XKB_KEY_Tab;
    case KEY_ESC:
        return XKB_KEY_Escape;
    case KEY_ENTER:
        return XKB_KEY_Return;
    case KEY_KPENTER:
        return XKB_KEY_KP_Enter;
    case KEY_SPACE:
        return XKB_KEY_space;
    case KEY_LEFT:
        return XKB_KEY_Left;
    case KEY_RIGHT:
        return XKB_KEY_Right;
    case KEY_UP:
        return XKB_KEY_Up;
    case KEY_DOWN:
        return XKB_KEY_Down;
    case KEY_HOME:
        return XKB_KEY_Home;
    case KEY_END:
        return XKB_KEY_End;
    case KEY_PAGEUP:
        return XKB_KEY_Page_Up;
    case KEY_PAGEDOWN:
        return XKB_KEY_Page_Down;
    case KEY_W:
        return XKB_KEY_w;
    default:
        return XKB_KEY_NoSymbol;
    }
}

static void kb_handle_keymap(void *data,
                             struct wl_keyboard *kb,
                             uint32_t format,
                             int32_t fd,
                             uint32_t size) {
    if (fd < 0) {
        return;
    }
    if (format == WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 && size > 0) {
        char *map = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
        if (map != MAP_FAILED) {
            if (!g_xkb_ctx) {
                g_xkb_ctx = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
            }
            if (g_xkb_ctx) {
                struct xkb_keymap *km = xkb_keymap_new_from_buffer(
                    g_xkb_ctx,
                    map,
                    strnlen(map, size),
                    XKB_KEYMAP_FORMAT_TEXT_V1,
                    XKB_KEYMAP_COMPILE_NO_FLAGS);
                if (km) {
                    struct xkb_state *st = xkb_state_new(km);
                    if (st) {
                        if (g_xkb_state) {
                            xkb_state_unref(g_xkb_state);
                        }
                        if (g_xkb_keymap) {
                            xkb_keymap_unref(g_xkb_keymap);
                        }
                        g_xkb_keymap = km;
                        g_xkb_state = st;
                    } else {
                        xkb_keymap_unref(km);
                    }
                }
            }
            munmap(map, size);
        }
    }
    close(fd);
}

static void kb_handle_enter(void *data,
                            struct wl_keyboard *kb,
                            uint32_t serial,
                            struct wl_surface *surface,
                            struct wl_array *keys) {
    struct wl_surface *watched = ks_watched_wl_surface();
    if (!watched || surface != watched) {
        g_kb_focused = 0;
        g_pending_enter_report = 0;
        return;
    }

    int alt_in_keys = 0;
    if (keys && keys->data) {
        uint32_t *k = (uint32_t *)keys->data;
        size_t count = keys->size / sizeof(uint32_t);
        for (size_t i = 0; i < count; i++) {
            if (ks_is_alt_keycode(k[i])) {
                alt_in_keys = 1;
                break;
            }
        }
    }

    g_kb_focused = 1;
    g_enter_saw_alt_key = alt_in_keys;
    g_pending_enter_report = 1;
}

static void ks_stop_key_repeat(void) {
    if (g_repeat_timer) {
        g_source_remove(g_repeat_timer);
        g_repeat_timer = 0;
    }
    g_repeat_key = 0;
    g_repeat_sym = 0;
    g_repeat_initial_phase = 0;
}

static int ks_is_repeatable_sym(uint32_t sym) {
    switch (sym) {
    case XKB_KEY_Tab:
    case XKB_KEY_ISO_Left_Tab:
    case XKB_KEY_Left:
    case XKB_KEY_Right:
    case XKB_KEY_Up:
    case XKB_KEY_Down:
    case XKB_KEY_KP_Left:
    case XKB_KEY_KP_Right:
    case XKB_KEY_KP_Up:
    case XKB_KEY_KP_Down:
    case XKB_KEY_Page_Up:
    case XKB_KEY_Page_Down:
    case XKB_KEY_KP_Page_Up:
    case XKB_KEY_KP_Page_Down:
        return 1;
    default:
        return 0;
    }
}

static gboolean ks_key_repeat_tick(gpointer data) {
    if (!g_kb_focused || !g_panel_surface || !g_panel_key_cb || g_repeat_rate <= 0) {
        g_repeat_timer = 0;
        return G_SOURCE_REMOVE;
    }
    uint32_t sym = g_repeat_sym;
    uint32_t key = g_repeat_key;
    if (g_repeat_initial_phase) {
        g_repeat_initial_phase = 0;
        guint interval_ms = (guint)(1000 / g_repeat_rate);
        if (interval_ms < 16) {
            interval_ms = 16;
        }
        g_repeat_timer = g_timeout_add(interval_ms, ks_key_repeat_tick, NULL);
        g_panel_key_cb(sym, key, g_mods_mask, g_user_data);
        return G_SOURCE_REMOVE;
    }
    g_panel_key_cb(sym, key, g_mods_mask, g_user_data);
    return (g_kb_focused && g_panel_surface) ? G_SOURCE_CONTINUE : G_SOURCE_REMOVE;
}

static void kb_handle_leave(void *data,
                            struct wl_keyboard *kb,
                            uint32_t serial,
                            struct wl_surface *surface) {
    struct wl_surface *watched = ks_watched_wl_surface();
    if (!watched || surface == watched) {
        ks_stop_key_repeat();
        g_kb_focused = 0;
        g_pending_enter_report = 0;
        g_mod1_was_held = 0;
    }
}

static void kb_handle_key(void *data,
                          struct wl_keyboard *kb,
                          uint32_t serial,
                          uint32_t time,
                          uint32_t key,
                          uint32_t state) {
    if (!g_kb_focused) {
        return;
    }
    if (state == WL_KEYBOARD_KEY_STATE_RELEASED) {
        if (key == g_repeat_key) {
            ks_stop_key_repeat();
        }
        if (ks_is_alt_keycode(key)) {
            ks_stop_key_repeat();
            g_mod1_was_held = 0;
            if (g_release_cb) {
                g_release_cb(g_user_data);
            }
        }
        return;
    }
    if (state == WL_KEYBOARD_KEY_STATE_PRESSED && g_panel_surface && g_panel_key_cb) {
        uint32_t sym = XKB_KEY_NoSymbol;
        if (g_xkb_state) {
            sym = xkb_state_key_get_one_sym(g_xkb_state, key + 8);
        }
        if (sym == XKB_KEY_NoSymbol) {
            sym = ks_fallback_keysym_from_evdev(key, g_mods_mask);
        }
        ks_stop_key_repeat();
        if (g_repeat_rate > 0 && g_repeat_delay > 0 && ks_is_repeatable_sym(sym)) {
            g_repeat_key = key;
            g_repeat_sym = sym;
            g_repeat_initial_phase = 1;
            g_repeat_timer = g_timeout_add((guint)g_repeat_delay, ks_key_repeat_tick, NULL);
        }
        g_panel_key_cb(sym, key, g_mods_mask, g_user_data);
    }
}

static void kb_handle_modifiers(void *data,
                                struct wl_keyboard *kb,
                                uint32_t serial,
                                uint32_t mods_depressed,
                                uint32_t mods_latched,
                                uint32_t mods_locked,
                                uint32_t group) {
    if (g_xkb_state) {
        xkb_state_update_mask(g_xkb_state, mods_depressed, mods_latched, mods_locked, 0, 0, group);
        uint32_t mask = 0;
        if (xkb_state_mod_name_is_active(g_xkb_state, XKB_MOD_NAME_SHIFT, XKB_STATE_MODS_EFFECTIVE) > 0) {
            mask |= KS_MOD_SHIFT;
        }
        if (xkb_state_mod_name_is_active(g_xkb_state, XKB_MOD_NAME_CTRL, XKB_STATE_MODS_EFFECTIVE) > 0) {
            mask |= KS_MOD_CTRL;
        }
        if (xkb_state_mod_name_is_active(g_xkb_state, XKB_MOD_NAME_ALT, XKB_STATE_MODS_EFFECTIVE) > 0) {
            mask |= KS_MOD_ALT;
        }
        if (xkb_state_mod_name_is_active(g_xkb_state, XKB_MOD_NAME_LOGO, XKB_STATE_MODS_EFFECTIVE) > 0) {
            mask |= KS_MOD_SUPER;
        }
        g_mods_mask = mask;
    } else {
        uint32_t mask = 0;
        if (mods_depressed & (1u << 0)) mask |= KS_MOD_SHIFT;
        if (mods_depressed & (1u << 2)) mask |= KS_MOD_CTRL;
        if (mods_depressed & (1u << 3)) mask |= KS_MOD_ALT;
        if (mods_depressed & (1u << 6)) mask |= KS_MOD_SUPER;
        g_mods_mask = mask;
    }

    if (!g_kb_focused) {
        return;
    }
    int mod1_held = ((mods_depressed & (1u << 3)) != 0) || ((g_mods_mask & KS_MOD_ALT) != 0);

    if (g_pending_enter_report) {
        g_pending_enter_report = 0;
        int alt_held = (g_enter_saw_alt_key || mod1_held) ? 1 : 0;
        g_mod1_was_held = alt_held;
        if (g_enter_cb) {
            g_enter_cb(alt_held, g_user_data);
        }
        return;
    }

    if (g_mod1_was_held && !mod1_held) {
        g_mod1_was_held = 0;
        if (g_release_cb) {
            g_release_cb(g_user_data);
        }
    } else if (mod1_held) {
        g_mod1_was_held = 1;
    }
}

static void kb_handle_repeat_info(void *data,
                                  struct wl_keyboard *kb,
                                  int32_t rate,
                                  int32_t delay) {
    g_repeat_rate = rate;
    g_repeat_delay = delay;
}

static const struct wl_keyboard_listener g_kb_listener = {
    .keymap = kb_handle_keymap,
    .enter = kb_handle_enter,
    .leave = kb_handle_leave,
    .key = kb_handle_key,
    .modifiers = kb_handle_modifiers,
    .repeat_info = kb_handle_repeat_info,
};

static void ks_destroy_inhibitor(void) {
    if (g_inhibitor) {
        zwp_keyboard_shortcuts_inhibitor_v1_destroy(g_inhibitor);
        g_inhibitor = NULL;
    }
    g_inhibited_surface = NULL;
}

static void ks_ensure_inhibitor(struct wl_surface *surface) {
    if (!g_inhibit_enabled || !g_inhibit_mgr || !g_seat || !surface) {
        ks_destroy_inhibitor();
        return;
    }
    if (g_inhibitor && g_inhibited_surface == surface) {
        return;
    }
    ks_destroy_inhibitor();
    g_inhibitor = zwp_keyboard_shortcuts_inhibit_manager_v1_inhibit_shortcuts(
        g_inhibit_mgr, surface, g_seat);
    g_inhibited_surface = surface;
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

/* ---------------- Native backdrop & panel pointer + layer handlers ---------------- */

static void ks_reset_scroll_axis(void) {
    g_scroll_axis_x = 0.0;
    g_scroll_axis_y = 0.0;
    g_scroll_discrete_x = 0;
    g_scroll_discrete_y = 0;
    g_scroll_axis_stop = 0;
    g_scroll_has_axis = 0;
}

static void ks_apply_cursor_shape(void) {
    if (!g_cursor_shape_dev || g_pointer_enter_serial == 0 || g_pointer_target == 0) {
        return;
    }
    uint32_t shape = (g_pointer_target == 2 && g_panel_cursor_pointer)
                         ? WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_POINTER
                         : WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_DEFAULT;
    wp_cursor_shape_device_v1_set_shape(g_cursor_shape_dev, g_pointer_enter_serial, shape);
}

static void ptr_handle_enter(void *data,
                             struct wl_pointer *ptr,
                             uint32_t serial,
                             struct wl_surface *surface,
                             wl_fixed_t sx,
                             wl_fixed_t sy) {
    g_pointer_enter_serial = serial;
    g_pointer_x = wl_fixed_to_double(sx);
    g_pointer_y = wl_fixed_to_double(sy);
    ks_reset_scroll_axis();
    if (g_panel_surface != NULL && surface == g_panel_surface) {
        g_pointer_target = 2;
        if (g_panel_motion_cb) {
            g_panel_motion_cb(g_pointer_x, g_pointer_y, g_user_data);
        }
        ks_apply_cursor_shape();
    } else if (g_backdrop_surface != NULL && surface == g_backdrop_surface) {
        g_pointer_target = 1;
        ks_apply_cursor_shape();
    } else {
        g_pointer_target = 0;
    }
}

static void ptr_handle_leave(void *data,
                             struct wl_pointer *ptr,
                             uint32_t serial,
                             struct wl_surface *surface) {
    if (g_pointer_target == 2 && (!g_panel_surface || surface == g_panel_surface)) {
        g_pointer_target = 0;
        ks_reset_scroll_axis();
        if (g_panel_leave_cb) {
            g_panel_leave_cb(g_user_data);
        }
    } else if (g_pointer_target == 1 && (!g_backdrop_surface || surface == g_backdrop_surface)) {
        g_pointer_target = 0;
        ks_reset_scroll_axis();
    }
}

static void ptr_handle_motion(void *data,
                              struct wl_pointer *ptr,
                              uint32_t time,
                              wl_fixed_t sx,
                              wl_fixed_t sy) {
    g_pointer_x = wl_fixed_to_double(sx);
    g_pointer_y = wl_fixed_to_double(sy);
    if (g_pointer_target == 2 && g_panel_motion_cb) {
        g_panel_motion_cb(g_pointer_x, g_pointer_y, g_user_data);
    }
}

static void ptr_handle_button(void *data,
                              struct wl_pointer *ptr,
                              uint32_t serial,
                              uint32_t time,
                              uint32_t button,
                              uint32_t state) {
    int pressed = (state == WL_POINTER_BUTTON_STATE_PRESSED) ? 1 : 0;
    if (g_pointer_target == 1) {
        if (pressed && g_backdrop_click_cb) {
            g_backdrop_click_cb(g_user_data);
        }
        return;
    }
    if (g_pointer_target == 2 && g_panel_button_cb) {
        uint32_t mapped = 0;
        if (button == BTN_LEFT) {
            mapped = 1;
        } else if (button == BTN_MIDDLE) {
            mapped = 2;
        } else if (button == BTN_RIGHT) {
            mapped = 3;
        }
        if (mapped != 0) {
            g_panel_button_cb(mapped, pressed, g_pointer_x, g_pointer_y, g_user_data);
        }
    }
}

static void ptr_handle_axis(void *data,
                            struct wl_pointer *ptr,
                            uint32_t time,
                            uint32_t axis,
                            wl_fixed_t value) {
    if (g_pointer_target == 0) {
        return;
    }
    /* Match GDK Wayland's smooth-scroll scaling (surface px / 10.0). */
    double delta = wl_fixed_to_double(value) / 10.0;
    if (axis == WL_POINTER_AXIS_HORIZONTAL_SCROLL) {
        g_scroll_axis_x += delta;
    } else if (axis == WL_POINTER_AXIS_VERTICAL_SCROLL) {
        g_scroll_axis_y += delta;
    }
    g_scroll_has_axis = 1;
}

static void ptr_handle_frame(void *data, struct wl_pointer *ptr) {
    if (g_pointer_target == 0 || !g_scroll_has_axis) {
        ks_reset_scroll_axis();
        return;
    }
    double dx = g_scroll_axis_x;
    double dy = g_scroll_axis_y;
    int disc_x = g_scroll_discrete_x;
    int disc_y = g_scroll_discrete_y;
    int is_stop = g_scroll_axis_stop;
    int target = g_pointer_target;
    double px = g_pointer_x;
    double py = g_pointer_y;
    ks_reset_scroll_axis();
    if (target == 1 && g_backdrop_scroll_cb) {
        g_backdrop_scroll_cb(dx, dy, disc_x, disc_y, is_stop, g_user_data);
    } else if (target == 2 && g_panel_scroll_cb) {
        g_panel_scroll_cb(dx, dy, disc_x, disc_y, is_stop, px, py, g_user_data);
    }
}

static void ptr_handle_axis_source(void *data, struct wl_pointer *ptr, uint32_t source) {}

static void ptr_handle_axis_stop(void *data,
                                 struct wl_pointer *ptr,
                                 uint32_t time,
                                 uint32_t axis) {
    if (g_pointer_target == 0) {
        return;
    }
    g_scroll_axis_stop = 1;
    g_scroll_has_axis = 1;
}

static void ptr_handle_axis_discrete(void *data,
                                     struct wl_pointer *ptr,
                                     uint32_t axis,
                                     int32_t discrete) {
    if (g_pointer_target == 0) {
        return;
    }
    if (axis == WL_POINTER_AXIS_HORIZONTAL_SCROLL) {
        g_scroll_discrete_x += discrete;
    } else if (axis == WL_POINTER_AXIS_VERTICAL_SCROLL) {
        g_scroll_discrete_y += discrete;
    }
    g_scroll_has_axis = 1;
}

static const struct wl_pointer_listener g_ptr_listener = {
    .enter = ptr_handle_enter,
    .leave = ptr_handle_leave,
    .motion = ptr_handle_motion,
    .button = ptr_handle_button,
    .axis = ptr_handle_axis,
    .frame = ptr_handle_frame,
    .axis_source = ptr_handle_axis_source,
    .axis_stop = ptr_handle_axis_stop,
    .axis_discrete = ptr_handle_axis_discrete,
};

static void backdrop_layer_configure(void *data,
                                     struct zwlr_layer_surface_v1 *layer_surface,
                                     uint32_t serial,
                                     uint32_t width,
                                     uint32_t height) {
    if (layer_surface != g_backdrop_layer || !g_backdrop_surface || !g_backdrop_viewport) {
        return;
    }
    zwlr_layer_surface_v1_ack_configure(layer_surface, serial);
    int32_t w = width > 0 ? (int32_t)width : 1;
    int32_t h = height > 0 ? (int32_t)height : 1;
    if (g_backdrop_w == w && g_backdrop_h == h && g_transparent_buf) {
        wl_surface_commit(g_backdrop_surface);
        if (g_wl_display) {
            wl_display_flush(g_wl_display);
        }
        return;
    }
    if (!g_transparent_buf && g_single_pixel_mgr) {
        g_transparent_buf = wp_single_pixel_buffer_manager_v1_create_u32_rgba_buffer(
            g_single_pixel_mgr, 0, 0, 0, 0);
    }
    if (!g_transparent_buf) {
        return;
    }
    g_backdrop_w = w;
    g_backdrop_h = h;
    wp_viewport_set_destination(g_backdrop_viewport, w, h);
    wl_surface_attach(g_backdrop_surface, g_transparent_buf, 0, 0);
    wl_surface_damage_buffer(g_backdrop_surface, 0, 0, 1, 1);
    wl_surface_commit(g_backdrop_surface);
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

static void backdrop_layer_closed(void *data, struct zwlr_layer_surface_v1 *layer_surface) {
    if (layer_surface == g_backdrop_layer) {
        ks_wl_hide_backdrop();
    }
}

static const struct zwlr_layer_surface_v1_listener g_backdrop_layer_listener = {
    .configure = backdrop_layer_configure,
    .closed = backdrop_layer_closed,
};

static void seat_handle_capabilities(void *data, struct wl_seat *seat, uint32_t caps) {
    int has_kb = (caps & WL_SEAT_CAPABILITY_KEYBOARD) != 0;
    if (has_kb && !g_keyboard) {
        g_keyboard = wl_seat_get_keyboard(seat);
        if (g_keyboard) {
            wl_keyboard_add_listener(g_keyboard, &g_kb_listener, NULL);
        }
    } else if (!has_kb && g_keyboard) {
        wl_keyboard_destroy(g_keyboard);
        g_keyboard = NULL;
    }

    int has_ptr = (caps & WL_SEAT_CAPABILITY_POINTER) != 0;
    if (has_ptr && !g_pointer) {
        g_pointer = wl_seat_get_pointer(seat);
        if (g_pointer) {
            wl_pointer_add_listener(g_pointer, &g_ptr_listener, NULL);
            if (g_cursor_shape_mgr && !g_cursor_shape_dev) {
                g_cursor_shape_dev =
                    wp_cursor_shape_manager_v1_get_pointer(g_cursor_shape_mgr, g_pointer);
            }
        }
    } else if (!has_ptr && g_pointer) {
        if (g_cursor_shape_dev) {
            wp_cursor_shape_device_v1_destroy(g_cursor_shape_dev);
            g_cursor_shape_dev = NULL;
        }
        wl_pointer_destroy(g_pointer);
        g_pointer = NULL;
        g_pointer_target = 0;
        ks_reset_scroll_axis();
    }
}

static void seat_handle_name(void *data, struct wl_seat *seat, const char *name) {}

static const struct wl_seat_listener g_seat_listener = {
    .capabilities = seat_handle_capabilities,
    .name = seat_handle_name,
};

/* ---------------- ext-foreign-toplevel-list-v1 tracking ---------------- */

static void ks_entry_free(ks_toplevel_entry_t *e) {
    if (!e) {
        return;
    }
    if (e->session) {
        ks_session_destroy(e->session);
        e->session = NULL;
    }
    if (e->handle) {
        ext_foreign_toplevel_handle_v1_destroy(e->handle);
    }
    if (e->cached_thumb) {
        cairo_surface_destroy(e->cached_thumb);
    }
    g_free(e->identifier);
    g_free(e->app_id);
    g_free(e->title);
    g_free(e->pending_app_id);
    g_free(e->pending_title);
    g_free(e);
}

static void ext_handle_closed(void *data, struct ext_foreign_toplevel_handle_v1 *handle) {
    ks_toplevel_entry_t *e = data;
    g_entries = g_list_remove(g_entries, e);
    ks_entry_free(e);
}

static void ext_handle_done(void *data, struct ext_foreign_toplevel_handle_v1 *handle) {
    ks_toplevel_entry_t *e = data;
    if (e->pending_title) {
        g_free(e->title);
        e->title = g_steal_pointer(&e->pending_title);
    }
    if (e->pending_app_id) {
        if (g_app_id_cb && ks_str_valid(e->pending_app_id) &&
            !ks_str_eq(e->app_id, e->pending_app_id)) {
            g_app_id_cb(e->pending_app_id, g_user_data);
        }
        g_free(e->app_id);
        e->app_id = g_steal_pointer(&e->pending_app_id);
    }
}

static void ext_handle_title(void *data,
                             struct ext_foreign_toplevel_handle_v1 *handle,
                             const char *title) {
    ks_toplevel_entry_t *e = data;
    g_free(e->pending_title);
    e->pending_title = g_strdup(title ? title : "");
}

static void ext_handle_app_id(void *data,
                              struct ext_foreign_toplevel_handle_v1 *handle,
                              const char *app_id) {
    ks_toplevel_entry_t *e = data;
    g_free(e->pending_app_id);
    e->pending_app_id = g_strdup(app_id ? app_id : "");
}

static void ext_handle_identifier(void *data,
                                  struct ext_foreign_toplevel_handle_v1 *handle,
                                  const char *identifier) {
    ks_toplevel_entry_t *e = data;
    g_free(e->identifier);
    e->identifier = g_strdup(identifier ? identifier : "");
}

static const struct ext_foreign_toplevel_handle_v1_listener g_ext_handle_listener = {
    .closed = ext_handle_closed,
    .done = ext_handle_done,
    .title = ext_handle_title,
    .app_id = ext_handle_app_id,
    .identifier = ext_handle_identifier,
};

static void ext_list_toplevel(void *data,
                              struct ext_foreign_toplevel_list_v1 *list,
                              struct ext_foreign_toplevel_handle_v1 *handle) {
    ks_toplevel_entry_t *e = g_malloc0(sizeof(*e));
    e->handle = handle;
    e->seq = ++g_seq_counter;
    e->bound_view_id = -1;
    g_entries = g_list_append(g_entries, e);
    ext_foreign_toplevel_handle_v1_add_listener(handle, &g_ext_handle_listener, e);
}

static void ext_list_finished(void *data, struct ext_foreign_toplevel_list_v1 *list) {
    ext_foreign_toplevel_list_v1_destroy(list);
    if (g_toplevel_list == list) {
        g_toplevel_list = NULL;
    }
}

static const struct ext_foreign_toplevel_list_v1_listener g_ext_list_listener = {
    .toplevel = ext_list_toplevel,
    .finished = ext_list_finished,
};

/* ---------------- ext-image-copy-capture-v1 SHM capture ---------------- */

static int ks_shm_format_rank(uint32_t fmt) {
    switch (fmt) {
        case WL_SHM_FORMAT_ARGB8888:
            return 4;
        case WL_SHM_FORMAT_XRGB8888:
            return 3;
        case WL_SHM_FORMAT_ABGR8888:
            return 2;
        case WL_SHM_FORMAT_XBGR8888:
            return 1;
        default:
            return 0;
    }
}

static void ks_session_free_shm(ks_capture_session_t *session) {
    if (session->wl_buf) {
        wl_buffer_destroy(session->wl_buf);
        session->wl_buf = NULL;
    }
    if (session->shm_pool) {
        wl_shm_pool_destroy(session->shm_pool);
        session->shm_pool = NULL;
    }
    if (session->shm_data && session->shm_data != MAP_FAILED) {
        munmap(session->shm_data, session->shm_size);
        session->shm_data = NULL;
        session->shm_size = 0;
    }
    if (session->shm_fd >= 0) {
        close(session->shm_fd);
        session->shm_fd = -1;
    }
    session->buf_w = 0;
    session->buf_h = 0;
    session->buf_fmt = 0;
}

static int ks_session_ensure_shm(ks_capture_session_t *session) {
    if (!g_shm || session->width == 0 || session->height == 0) {
        return 0;
    }
    if (session->wl_buf && session->buf_w == session->width &&
        session->buf_h == session->height && session->buf_fmt == session->shm_format) {
        return 1;
    }

    ks_session_free_shm(session);

    size_t stride = (size_t)session->width * 4u;
    size_t size = stride * (size_t)session->height;
    if (size == 0 || size > (size_t)(64 * 1024 * 1024)) {
        return 0;
    }

    int fd = memfd_create("kanso-switcher-thumb", MFD_CLOEXEC);
    if (fd < 0) {
        return 0;
    }
    if (ftruncate(fd, (off_t)size) < 0) {
        close(fd);
        return 0;
    }

    void *data = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (data == MAP_FAILED) {
        close(fd);
        return 0;
    }

    session->shm_fd = fd;
    session->shm_data = data;
    session->shm_size = size;
    session->shm_pool = wl_shm_create_pool(g_shm, fd, (int32_t)size);
    if (!session->shm_pool) {
        ks_session_free_shm(session);
        return 0;
    }

    session->wl_buf = wl_shm_pool_create_buffer(session->shm_pool,
                                                0,
                                                (int32_t)session->width,
                                                (int32_t)session->height,
                                                (int32_t)stride,
                                                session->shm_format);
    if (!session->wl_buf) {
        ks_session_free_shm(session);
        return 0;
    }

    session->buf_w = session->width;
    session->buf_h = session->height;
    session->buf_fmt = session->shm_format;
    return 1;
}

/* Trim transparent CSD/shadow outer margins (e.g. Firefox bbox padding) so rounded
 * thumbnails frame the actual visible window cleanly without empty outer halo. */
static void ks_find_opaque_bounds(const uint8_t *src,
                                  uint32_t w,
                                  uint32_t h,
                                  uint32_t *out_x0,
                                  uint32_t *out_y0,
                                  uint32_t *out_x1,
                                  uint32_t *out_y1) {
    *out_x0 = 0;
    *out_y0 = 0;
    *out_x1 = w;
    *out_y1 = h;

    if (w < 64 || h < 64) {
        return;
    }

    const uint32_t step = 8;
    const uint8_t alpha_thresh = 28;
    uint32_t min_x = w, min_y = h, max_x = 0, max_y = 0;
    int found = 0;

    for (uint32_t y = 0; y < h; y += step) {
        const uint8_t *row = src + (size_t)y * (size_t)w * 4u;
        for (uint32_t x = 0; x < w; x += step) {
            if (row[x * 4u + 3u] > alpha_thresh) {
                if (x < min_x) min_x = x;
                if (x > max_x) max_x = x;
                if (y < min_y) min_y = y;
                if (y > max_y) max_y = y;
                found = 1;
            }
        }
    }

    if (!found) {
        return;
    }

    /* Expand by one coarse sample step, then refine edges by 1px inward only if needed. */
    uint32_t x0 = (min_x >= step) ? (min_x - step) : 0;
    uint32_t y0 = (min_y >= step) ? (min_y - step) : 0;
    uint32_t x1 = (max_x + step < w) ? (max_x + step + 1) : w;
    uint32_t y1 = (max_y + step < h) ? (max_y + step + 1) : h;

    /* Refine top edge */
    while (y0 < y1) {
        const uint8_t *row = src + (size_t)y0 * (size_t)w * 4u;
        int hit = 0;
        for (uint32_t x = x0; x < x1; x += 2) {
            if (row[x * 4u + 3u] > alpha_thresh) {
                hit = 1;
                break;
            }
        }
        if (hit) break;
        y0++;
    }
    /* Refine bottom edge */
    while (y1 > y0) {
        const uint8_t *row = src + (size_t)(y1 - 1) * (size_t)w * 4u;
        int hit = 0;
        for (uint32_t x = x0; x < x1; x += 2) {
            if (row[x * 4u + 3u] > alpha_thresh) {
                hit = 1;
                break;
            }
        }
        if (hit) break;
        y1--;
    }
    /* Refine left edge */
    while (x0 < x1) {
        int hit = 0;
        for (uint32_t y = y0; y < y1; y += 2) {
            if (src[((size_t)y * (size_t)w + x0) * 4u + 3u] > alpha_thresh) {
                hit = 1;
                break;
            }
        }
        if (hit) break;
        x0++;
    }
    /* Refine right edge */
    while (x1 > x0) {
        int hit = 0;
        for (uint32_t y = y0; y < y1; y += 2) {
            if (src[((size_t)y * (size_t)w + (x1 - 1)) * 4u + 3u] > alpha_thresh) {
                hit = 1;
                break;
            }
        }
        if (hit) break;
        x1--;
    }

    uint32_t cw = (x1 > x0) ? (x1 - x0) : 0;
    uint32_t ch = (y1 > y0) ? (y1 - y0) : 0;
    /* Only apply crop if it leaves a meaningful window body (>= 35% on both axes). */
    if (cw * 100 >= w * 35 && ch * 100 >= h * 35) {
        *out_x0 = x0;
        *out_y0 = y0;
        *out_x1 = x1;
        *out_y1 = y1;
    }
}

/* Fast area-average (box) downscaler producing crisp premultiplied Cairo ARGB32 thumbnails. */
static cairo_surface_t *ks_make_thumbnail(ks_capture_session_t *session) {
    if (!session->shm_data || session->buf_w == 0 || session->buf_h == 0 ||
        session->max_w <= 0 || session->max_h <= 0) {
        return NULL;
    }

    const uint8_t *src = (const uint8_t *)session->shm_data;
    const uint32_t bw = session->buf_w;
    const uint32_t bh = session->buf_h;
    const int swap_rb = (session->buf_fmt == WL_SHM_FORMAT_ABGR8888 ||
                         session->buf_fmt == WL_SHM_FORMAT_XBGR8888);
    const int force_opaque = (session->buf_fmt == WL_SHM_FORMAT_XRGB8888 ||
                              session->buf_fmt == WL_SHM_FORMAT_XBGR8888);

    uint32_t crop_x0 = 0, crop_y0 = 0, crop_x1 = bw, crop_y1 = bh;
    if (!force_opaque) {
        ks_find_opaque_bounds(src, bw, bh, &crop_x0, &crop_y0, &crop_x1, &crop_y1);
    }

    const uint32_t cw = crop_x1 - crop_x0;
    const uint32_t ch = crop_y1 - crop_y0;
    if (cw == 0 || ch == 0) {
        return NULL;
    }

    double sx = (double)session->max_w / (double)cw;
    double sy = (double)session->max_h / (double)ch;
    double scale = (sx < sy) ? sx : sy;
    if (scale > 1.0) {
        scale = 1.0;
    }

    int tw = (int)lround((double)cw * scale);
    int th = (int)lround((double)ch * scale);
    if (tw < 1) tw = 1;
    if (th < 1) th = 1;

    cairo_surface_t *thumb = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, tw, th);
    if (cairo_surface_status(thumb) != CAIRO_STATUS_SUCCESS) {
        cairo_surface_destroy(thumb);
        return NULL;
    }

    uint8_t *dst = cairo_image_surface_get_data(thumb);
    int dst_stride = cairo_image_surface_get_stride(thumb);
    if (!dst) {
        cairo_surface_destroy(thumb);
        return NULL;
    }

    for (int dy = 0; dy < th; dy++) {
        uint32_t sy0 = crop_y0 + (uint32_t)((uint64_t)dy * (uint64_t)ch / (uint64_t)th);
        uint32_t sy1 = crop_y0 + (uint32_t)((uint64_t)(dy + 1) * (uint64_t)ch / (uint64_t)th);
        if (sy1 <= sy0) sy1 = sy0 + 1;
        if (sy1 > crop_y1) sy1 = crop_y1;

        uint8_t *drow = dst + (size_t)dy * (size_t)dst_stride;

        for (int dx = 0; dx < tw; dx++) {
            uint32_t sx0 = crop_x0 + (uint32_t)((uint64_t)dx * (uint64_t)cw / (uint64_t)tw);
            uint32_t sx1 = crop_x0 + (uint32_t)((uint64_t)(dx + 1) * (uint64_t)cw / (uint64_t)tw);
            if (sx1 <= sx0) sx1 = sx0 + 1;
            if (sx1 > crop_x1) sx1 = crop_x1;

            uint64_t sum0 = 0, sum1 = 0, sum2 = 0, sum3 = 0;
            uint64_t count = 0;

            for (uint32_t py = sy0; py < sy1; py++) {
                const uint8_t *srow = src + (size_t)py * (size_t)bw * 4u;
                for (uint32_t px = sx0; px < sx1; px++) {
                    const uint8_t *p = srow + (size_t)px * 4u;
                    sum0 += p[0];
                    sum1 += p[1];
                    sum2 += p[2];
                    sum3 += force_opaque ? 255u : p[3];
                    count++;
                }
            }

            uint8_t *dp = drow + (size_t)dx * 4u;
            if (count == 0) {
                dp[0] = dp[1] = dp[2] = dp[3] = 0;
            } else {
                uint8_t c0 = (uint8_t)(sum0 / count);
                uint8_t c1 = (uint8_t)(sum1 / count);
                uint8_t c2 = (uint8_t)(sum2 / count);
                uint8_t c3 = force_opaque ? 0xffu : (uint8_t)(sum3 / count);
                /* Cairo ARGB32 on little-endian is BGRA in memory. */
                if (swap_rb) {
                    dp[0] = c2;
                    dp[1] = c1;
                    dp[2] = c0;
                    dp[3] = c3;
                } else {
                    dp[0] = c0;
                    dp[1] = c1;
                    dp[2] = c2;
                    dp[3] = c3;
                }
            }
        }
    }

    cairo_surface_mark_dirty(thumb);
    return thumb;
}

/* Each request makes Wayfire render and read back a full window. Pace all
 * sessions together, including uncached windows, so neither Wayfire nor GTK
 * has to process full-size GPU readbacks during a rapid Alt+Tab burst. */
#define CAPTURE_SPACING_US 12000
#define FIRST_PREVIEW_DELAY_US 120000
#define FIRST_PREVIEW_MAX_WAIT_US 240000
#define RESUME_LIVE_DELAY_US 120000

static guint capture_timer;
static gint64 capture_timer_due_us;
static gint64 capture_after_us;
static gint64 selection_us;
static int64_t selected_view_id;

static gboolean ks_dispatch_capture(gpointer data);

static gint64 ks_capture_due(const ks_capture_session_t *session) {
    /* Reuse cached images while stepping. Keep missing previews off the hot
     * opening/triple-tap path while bounding wait under sustained key repeat. */
    gint64 after_input = session->entry->cached_thumb
        ? selection_us + RESUME_LIVE_DELAY_US
        : MIN(selection_us + FIRST_PREVIEW_DELAY_US,
              session->request_at_us + FIRST_PREVIEW_MAX_WAIT_US);
    return MAX(session->request_at_us, after_input);
}

static void ks_schedule_capture(void) {
    gint64 earliest = G_MAXINT64;
    for (GList *it = g_sessions; it; it = it->next) {
        ks_capture_session_t *s = it->data;
        if (s->request_at_us) {
            earliest = MIN(earliest, ks_capture_due(s));
        }
    }
    gint64 due = MAX(earliest, capture_after_us);
    if (capture_timer) {
        if (capture_timer_due_us == due) {
            return;
        }
        g_source_remove(capture_timer);
        capture_timer = 0;
    }
    if (earliest == G_MAXINT64) {
        return;
    }

    capture_timer_due_us = due;
    gint64 delay = due - g_get_monotonic_time();
    capture_timer = g_timeout_add_full(G_PRIORITY_DEFAULT_IDLE,
        (guint)((MAX(delay, 0) + 999) / 1000), ks_dispatch_capture, NULL, NULL);
}

static void ks_queue_capture(ks_capture_session_t *session, uint32_t delay_ms) {
    session->request_at_us = g_get_monotonic_time() + (gint64)delay_ms * 1000;
    ks_schedule_capture();
}

static gboolean ks_dispatch_capture(gpointer data) {
    capture_timer = 0;
    gint64 now = g_get_monotonic_time();
    ks_capture_session_t *next = NULL;
    for (GList *it = g_sessions; it; it = it->next) {
        ks_capture_session_t *s = it->data;
        if (!s->request_at_us || ks_capture_due(s) > now) {
            continue;
        }
        if (s->view_id == selected_view_id && !s->entry->cached_thumb) {
            next = s;
            break;
        }
        /* Oldest first so a busy preview cannot starve another window. */
        if (!next || s->request_at_us < next->request_at_us) {
            next = s;
        }
    }
    if (next) {
        next->request_at_us = 0;
        if (next->wl_session) {
            ks_session_request_next(next);
            capture_after_us = g_get_monotonic_time() + CAPTURE_SPACING_US;
        } else {
            /* Creating a session also allocates a full-size compositor buffer. */
            ks_session_open(next);
            capture_after_us = g_get_monotonic_time() + CAPTURE_SPACING_US / 4;
        }
    }
    ks_schedule_capture();
    return G_SOURCE_REMOVE;
}

void ks_wl_selection_changed(int64_t view_id) {
    selected_view_id = view_id;
    selection_us = g_get_monotonic_time();
    ks_schedule_capture();
}

static void frame_handle_transform(void *data,
                                   struct ext_image_copy_capture_frame_v1 *frame,
                                   uint32_t transform) {}

static void frame_handle_damage(void *data,
                                struct ext_image_copy_capture_frame_v1 *frame,
                                int32_t x,
                                int32_t y,
                                int32_t width,
                                int32_t height) {}

static void frame_handle_presentation_time(void *data,
                                           struct ext_image_copy_capture_frame_v1 *frame,
                                           uint32_t tv_sec_hi,
                                           uint32_t tv_sec_lo,
                                           uint32_t tv_nsec) {}

static void frame_handle_ready(void *data, struct ext_image_copy_capture_frame_v1 *frame) {
    ks_capture_session_t *session = data;
    if (session->wl_frame == frame) {
        session->wl_frame = NULL;
    }
    ext_image_copy_capture_frame_v1_destroy(frame);

    if (session->stopped || !session->entry) {
        return;
    }

    cairo_surface_t *thumb = ks_make_thumbnail(session);
    if (thumb) {
        if (session->entry->cached_thumb) {
            cairo_surface_destroy(session->entry->cached_thumb);
        }
        session->entry->cached_thumb = thumb;

        int64_t vid = session->view_id;
        if (g_frame_cb) {
            g_frame_cb(vid, g_user_data);
        }
    }

    /* Guard against re-entrant stop inside callback */
    if (g_list_find(g_sessions, session) && !session->stopped && !session->wl_frame &&
        !session->request_at_us) {
        uint32_t delay = session->interval_ms ? session->interval_ms : 83;
        ks_queue_capture(session, delay);
    }
}

static void frame_handle_failed(void *data,
                                struct ext_image_copy_capture_frame_v1 *frame,
                                uint32_t reason) {
    ks_capture_session_t *session = data;
    if (session->wl_frame == frame) {
        session->wl_frame = NULL;
    }
    ext_image_copy_capture_frame_v1_destroy(frame);

    if (session->stopped) {
        return;
    }
    if (reason == EXT_IMAGE_COPY_CAPTURE_FRAME_V1_FAILURE_REASON_STOPPED) {
        session->stopped = 1;
        return;
    }
    if (!session->request_at_us) {
        ks_queue_capture(session, 120);
    }
}

static const struct ext_image_copy_capture_frame_v1_listener g_frame_listener = {
    .transform = frame_handle_transform,
    .damage = frame_handle_damage,
    .presentation_time = frame_handle_presentation_time,
    .ready = frame_handle_ready,
    .failed = frame_handle_failed,
};

static void ks_session_request_next(ks_capture_session_t *session) {
    if (!session || session->stopped || !session->constraints_ready || !session->wl_session ||
        session->wl_frame) {
        return;
    }
    if (!ks_session_ensure_shm(session)) {
        return;
    }

    session->wl_frame = ext_image_copy_capture_session_v1_create_frame(session->wl_session);
    if (!session->wl_frame) {
        return;
    }

    ext_image_copy_capture_frame_v1_add_listener(session->wl_frame, &g_frame_listener, session);
    ext_image_copy_capture_frame_v1_attach_buffer(session->wl_frame, session->wl_buf);
    ext_image_copy_capture_frame_v1_damage_buffer(
        session->wl_frame, 0, 0, (int32_t)session->buf_w, (int32_t)session->buf_h);
    ext_image_copy_capture_frame_v1_capture(session->wl_frame);

    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

static void session_handle_buffer_size(void *data,
                                       struct ext_image_copy_capture_session_v1 *wl_session,
                                       uint32_t width,
                                       uint32_t height) {
    ks_capture_session_t *session = data;
    session->pending_w = width;
    session->pending_h = height;
}

static void session_handle_shm_format(void *data,
                                      struct ext_image_copy_capture_session_v1 *wl_session,
                                      uint32_t format) {
    ks_capture_session_t *session = data;
    int rank = ks_shm_format_rank(format);
    if (rank > session->pending_shm_rank) {
        session->pending_shm_rank = rank;
        session->pending_shm_fmt = format;
    }
}

static void session_handle_dmabuf_device(void *data,
                                         struct ext_image_copy_capture_session_v1 *wl_session,
                                         struct wl_array *device) {}

static void session_handle_dmabuf_format(void *data,
                                         struct ext_image_copy_capture_session_v1 *wl_session,
                                         uint32_t format,
                                         struct wl_array *modifiers) {}

static void session_handle_done(void *data,
                                struct ext_image_copy_capture_session_v1 *wl_session) {
    ks_capture_session_t *session = data;
    if (session->pending_w > 0 && session->pending_h > 0) {
        session->width = session->pending_w;
        session->height = session->pending_h;
    }
    if (session->pending_shm_rank > 0) {
        session->shm_format = session->pending_shm_fmt;
    }
    session->pending_shm_rank = 0;

    if (session->width > 0 && session->height > 0 && ks_shm_format_rank(session->shm_format) > 0) {
        session->constraints_ready = 1;
    }

    if (!session->stopped && !session->wl_frame) {
        ks_queue_capture(session, 0);
    }
}

static void session_handle_stopped(void *data,
                                   struct ext_image_copy_capture_session_v1 *wl_session) {
    ks_capture_session_t *session = data;
    session->stopped = 1;
    if (session->request_at_us) {
        session->request_at_us = 0;
        ks_schedule_capture();
    }
}

static const struct ext_image_copy_capture_session_v1_listener g_session_listener = {
    .buffer_size = session_handle_buffer_size,
    .shm_format = session_handle_shm_format,
    .dmabuf_device = session_handle_dmabuf_device,
    .dmabuf_format = session_handle_dmabuf_format,
    .done = session_handle_done,
    .stopped = session_handle_stopped,
};

static void ks_session_destroy(ks_capture_session_t *session) {
    if (!session) {
        return;
    }
    g_sessions = g_list_remove(g_sessions, session);
    if (session->entry && session->entry->session == session) {
        session->entry->session = NULL;
    }
    if (session->request_at_us) {
        session->request_at_us = 0;
        ks_schedule_capture();
    }
    if (session->wl_frame) {
        ext_image_copy_capture_frame_v1_destroy(session->wl_frame);
        session->wl_frame = NULL;
    }
    if (session->wl_session) {
        ext_image_copy_capture_session_v1_destroy(session->wl_session);
        session->wl_session = NULL;
    }
    if (session->source) {
        ext_image_capture_source_v1_destroy(session->source);
        session->source = NULL;
    }
    ks_session_free_shm(session);
    g_free(session);
}

/* ---------------- wl_registry listener ---------------- */

static void registry_handle_global(void *data,
                                   struct wl_registry *registry,
                                   uint32_t name,
                                   const char *interface,
                                   uint32_t version) {
    if (strcmp(interface, wl_compositor_interface.name) == 0 && !g_compositor) {
        uint32_t ver = (version < 4) ? version : 4;
        g_compositor = wl_registry_bind(registry, name, &wl_compositor_interface, ver);
    } else if (strcmp(interface, wl_shm_interface.name) == 0 && !g_shm) {
        g_shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
    } else if (strcmp(interface, wl_seat_interface.name) == 0 && !g_seat) {
        uint32_t ver = (version < 7) ? version : 7;
        g_seat = wl_registry_bind(registry, name, &wl_seat_interface, ver);
        if (g_seat) {
            wl_seat_add_listener(g_seat, &g_seat_listener, NULL);
        }
    } else if (strcmp(interface, zwlr_layer_shell_v1_interface.name) == 0 && !g_layer_shell) {
        g_layer_shell = wl_registry_bind(registry, name, &zwlr_layer_shell_v1_interface, 1);
    } else if (strcmp(interface, wp_viewporter_interface.name) == 0 && !g_viewporter) {
        g_viewporter = wl_registry_bind(registry, name, &wp_viewporter_interface, 1);
    } else if (strcmp(interface, wp_single_pixel_buffer_manager_v1_interface.name) == 0 &&
               !g_single_pixel_mgr) {
        g_single_pixel_mgr =
            wl_registry_bind(registry, name, &wp_single_pixel_buffer_manager_v1_interface, 1);
    } else if (strcmp(interface, zwp_keyboard_shortcuts_inhibit_manager_v1_interface.name) == 0 &&
               !g_inhibit_mgr) {
        g_inhibit_mgr =
            wl_registry_bind(registry, name, &zwp_keyboard_shortcuts_inhibit_manager_v1_interface, 1);
    } else if (strcmp(interface, wp_cursor_shape_manager_v1_interface.name) == 0 &&
               !g_cursor_shape_mgr) {
        g_cursor_shape_mgr =
            wl_registry_bind(registry, name, &wp_cursor_shape_manager_v1_interface, 1);
        if (g_cursor_shape_mgr && g_pointer && !g_cursor_shape_dev) {
            g_cursor_shape_dev =
                wp_cursor_shape_manager_v1_get_pointer(g_cursor_shape_mgr, g_pointer);
        }
    } else if (strcmp(interface, ext_foreign_toplevel_list_v1_interface.name) == 0 &&
               !g_toplevel_list) {
        g_toplevel_list =
            wl_registry_bind(registry, name, &ext_foreign_toplevel_list_v1_interface, 1);
        if (g_toplevel_list) {
            ext_foreign_toplevel_list_v1_add_listener(g_toplevel_list, &g_ext_list_listener, NULL);
        }
    } else if (strcmp(interface,
                      ext_foreign_toplevel_image_capture_source_manager_v1_interface.name) == 0 &&
               !g_source_mgr) {
        g_source_mgr = wl_registry_bind(
            registry, name, &ext_foreign_toplevel_image_capture_source_manager_v1_interface, 1);
    } else if (strcmp(interface, ext_image_copy_capture_manager_v1_interface.name) == 0 &&
               !g_copy_mgr) {
        g_copy_mgr = wl_registry_bind(
            registry, name, &ext_image_copy_capture_manager_v1_interface, 1);
    }
}

static void registry_handle_global_remove(void *data,
                                          struct wl_registry *registry,
                                          uint32_t name) {}

static const struct wl_registry_listener g_registry_listener = {
    .global = registry_handle_global,
    .global_remove = registry_handle_global_remove,
};

/* ---------------- Public C API ---------------- */

int ks_wl_init(ks_kb_enter_cb enter_cb,
               ks_alt_release_cb release_cb,
               ks_frame_ready_cb frame_cb,
               ks_app_id_cb app_id_cb,
               ks_backdrop_click_cb backdrop_click_cb,
               ks_backdrop_scroll_cb backdrop_scroll_cb,
               void *user_data) {
    g_enter_cb = enter_cb;
    g_release_cb = release_cb;
    g_frame_cb = frame_cb;
    g_app_id_cb = app_id_cb;
    g_backdrop_click_cb = backdrop_click_cb;
    g_backdrop_scroll_cb = backdrop_scroll_cb;
    g_user_data = user_data;

    GdkDisplay *disp = gdk_display_get_default();
    if (!disp || !GDK_IS_WAYLAND_DISPLAY(disp)) {
        return 0;
    }

    g_wl_display = gdk_wayland_display_get_wl_display(disp);
    if (!g_wl_display) {
        return 0;
    }

    g_registry = wl_display_get_registry(g_wl_display);
    if (!g_registry) {
        return 0;
    }

    wl_registry_add_listener(g_registry, &g_registry_listener, NULL);
    wl_display_roundtrip(g_wl_display);
    wl_display_roundtrip(g_wl_display);
    return 1;
}

void ks_wl_refresh_app_ids(void) {
    if (!g_app_id_cb) {
        return;
    }
    for (GList *iter = g_entries; iter; iter = g_list_next(iter)) {
        ks_toplevel_entry_t *e = iter->data;
        if (ks_str_valid(e->app_id)) {
            g_app_id_cb(e->app_id, g_user_data);
        }
    }
}

void ks_wl_set_shortcuts_inhibit_enabled(int enabled) {
    g_inhibit_enabled = enabled ? 1 : 0;
    if (!g_inhibit_enabled) {
        ks_destroy_inhibitor();
    } else if (ks_watched_wl_surface()) {
        ks_ensure_inhibitor(ks_watched_wl_surface());
    }
}

int ks_wl_show_backdrop(void) {
    if (!g_compositor || !g_layer_shell || !g_viewporter || !g_single_pixel_mgr || !g_seat) {
        return 0;
    }
    if (g_backdrop_layer) {
        return 1;
    }

    g_backdrop_surface = wl_compositor_create_surface(g_compositor);
    if (!g_backdrop_surface) {
        return 0;
    }
    g_backdrop_viewport = wp_viewporter_get_viewport(g_viewporter, g_backdrop_surface);
    g_backdrop_layer = zwlr_layer_shell_v1_get_layer_surface(
        g_layer_shell,
        g_backdrop_surface,
        NULL,
        ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY,
        "kanso-switcher-backdrop");
    if (!g_backdrop_viewport || !g_backdrop_layer) {
        ks_wl_hide_backdrop();
        return 0;
    }

    zwlr_layer_surface_v1_set_keyboard_interactivity(
        g_backdrop_layer, ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE);
    zwlr_layer_surface_v1_set_exclusive_zone(g_backdrop_layer, -1);
    zwlr_layer_surface_v1_set_anchor(
        g_backdrop_layer,
        ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP | ZWLR_LAYER_SURFACE_V1_ANCHOR_BOTTOM |
            ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT | ZWLR_LAYER_SURFACE_V1_ANCHOR_RIGHT);
    zwlr_layer_surface_v1_set_margin(g_backdrop_layer, 0, 0, 0, 0);
    zwlr_layer_surface_v1_set_size(g_backdrop_layer, 0, 0);
    zwlr_layer_surface_v1_add_listener(g_backdrop_layer, &g_backdrop_layer_listener, NULL);
    wl_surface_commit(g_backdrop_surface);
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
    return 1;
}

void ks_wl_hide_backdrop(void) {
    g_backdrop_w = 0;
    g_backdrop_h = 0;
    if (g_pointer_target == 1) {
        g_pointer_target = 0;
        ks_reset_scroll_axis();
    }
    if (g_backdrop_layer) {
        zwlr_layer_surface_v1_destroy(g_backdrop_layer);
        g_backdrop_layer = NULL;
    }
    if (g_backdrop_viewport) {
        wp_viewport_destroy(g_backdrop_viewport);
        g_backdrop_viewport = NULL;
    }
    if (g_backdrop_surface) {
        wl_surface_destroy(g_backdrop_surface);
        g_backdrop_surface = NULL;
    }
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

/* ---------------- Native triple-buffered wl_shm layer-shell panel ---------------- */

static void ks_panel_buf_release(void *data, struct wl_buffer *buffer) {
    ks_panel_slot_t *slot = (ks_panel_slot_t *)data;
    slot->busy = 0;
}

static const struct wl_buffer_listener g_panel_buf_listener = {
    .release = ks_panel_buf_release,
};

static void ks_panel_free_ring(void) {
    for (int i = 0; i < KS_PANEL_SLOTS; i++) {
        if (g_panel_slots[i].cairo_surf) {
            cairo_surface_destroy(g_panel_slots[i].cairo_surf);
            g_panel_slots[i].cairo_surf = NULL;
        }
        if (g_panel_slots[i].buf) {
            wl_buffer_destroy(g_panel_slots[i].buf);
            g_panel_slots[i].buf = NULL;
        }
        g_panel_slots[i].data = NULL;
        g_panel_slots[i].busy = 0;
    }
    if (g_panel_ring_base && g_panel_ring_base != MAP_FAILED && g_panel_ring_size > 0) {
        munmap(g_panel_ring_base, g_panel_ring_size);
    }
    g_panel_ring_base = NULL;
    g_panel_ring_size = 0;
    g_panel_ring_phys_w = 0;
    g_panel_ring_phys_h = 0;
    g_panel_draw_slot = -1;
}

static int ks_panel_ensure_ring(int phys_w, int phys_h) {
    if (!g_shm || phys_w <= 0 || phys_h <= 0) {
        return 0;
    }
    if (g_panel_ring_base && g_panel_ring_phys_w == phys_w && g_panel_ring_phys_h == phys_h) {
        return 1;
    }
    ks_panel_free_ring();

    size_t stride = (size_t)phys_w * 4u;
    size_t frame_sz = stride * (size_t)phys_h;
    size_t total = frame_sz * KS_PANEL_SLOTS;
    int fd = memfd_create("kanso-switcher-panel", MFD_CLOEXEC);
    if (fd < 0) {
        return 0;
    }
    if (ftruncate(fd, (off_t)total) != 0) {
        close(fd);
        return 0;
    }
    uint8_t *base = mmap(NULL, total, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (base == MAP_FAILED) {
        close(fd);
        return 0;
    }
    struct wl_shm_pool *pool = wl_shm_create_pool(g_shm, fd, (int32_t)total);
    close(fd);
    if (!pool) {
        munmap(base, total);
        return 0;
    }

    g_panel_ring_base = base;
    g_panel_ring_size = total;
    g_panel_ring_phys_w = phys_w;
    g_panel_ring_phys_h = phys_h;

    for (int i = 0; i < KS_PANEL_SLOTS; i++) {
        uint8_t *slot_data = base + (size_t)i * frame_sz;
        struct wl_buffer *buf = wl_shm_pool_create_buffer(
            pool,
            (int32_t)((size_t)i * frame_sz),
            phys_w,
            phys_h,
            (int32_t)stride,
            WL_SHM_FORMAT_ARGB8888);
        if (!buf) {
            wl_shm_pool_destroy(pool);
            ks_panel_free_ring();
            return 0;
        }
        cairo_surface_t *cs = cairo_image_surface_create_for_data(
            slot_data, CAIRO_FORMAT_ARGB32, phys_w, phys_h, (int)stride);
        if (cairo_surface_status(cs) != CAIRO_STATUS_SUCCESS) {
            cairo_surface_destroy(cs);
            wl_buffer_destroy(buf);
            wl_shm_pool_destroy(pool);
            ks_panel_free_ring();
            return 0;
        }
        wl_buffer_add_listener(buf, &g_panel_buf_listener, &g_panel_slots[i]);
        g_panel_slots[i].buf = buf;
        g_panel_slots[i].data = slot_data;
        g_panel_slots[i].cairo_surf = cs;
        g_panel_slots[i].busy = 0;
    }
    wl_shm_pool_destroy(pool);
    return 1;
}

static void ks_panel_apply_input_region(int passthrough) {
    if (!g_panel_surface || !g_compositor) {
        return;
    }
    if (passthrough) {
        struct wl_region *empty = wl_compositor_create_region(g_compositor);
        if (empty) {
            wl_surface_set_input_region(g_panel_surface, empty);
            wl_region_destroy(empty);
        }
    } else {
        wl_surface_set_input_region(g_panel_surface, NULL);
    }
}

static void panel_layer_configure(void *data,
                                  struct zwlr_layer_surface_v1 *layer_surface,
                                  uint32_t serial,
                                  uint32_t width,
                                  uint32_t height) {
    if (layer_surface != g_panel_layer || !g_panel_surface) {
        return;
    }
    zwlr_layer_surface_v1_ack_configure(layer_surface, serial);
    int eff_w = (width > 0) ? (int)width : g_panel_width;
    int eff_h = (height > 0) ? (int)height : g_panel_height;
    int already_same = (g_panel_configured && eff_w == g_panel_width && eff_h == g_panel_height);
    g_panel_configured = 1;
    g_panel_width = eff_w;
    g_panel_height = eff_h;
    if (already_same) {
        wl_surface_commit(g_panel_surface);
        if (g_wl_display) {
            wl_display_flush(g_wl_display);
        }
        return;
    }
    if (g_panel_configure_cb) {
        g_panel_configure_cb(eff_w, eff_h, g_panel_scale, g_user_data);
    }
}

static void panel_layer_closed(void *data, struct zwlr_layer_surface_v1 *layer_surface) {
    if (layer_surface == g_panel_layer) {
        ks_wl_panel_hide();
        if (g_panel_closed_cb) {
            g_panel_closed_cb(g_user_data);
        }
    }
}

static const struct zwlr_layer_surface_v1_listener g_panel_layer_listener = {
    .configure = panel_layer_configure,
    .closed = panel_layer_closed,
};

void ks_wl_set_panel_callbacks(ks_panel_configure_cb configure_cb,
                               ks_panel_key_cb key_cb,
                               ks_panel_motion_cb motion_cb,
                               ks_panel_leave_cb leave_cb,
                               ks_panel_button_cb button_cb,
                               ks_panel_scroll_cb scroll_cb,
                               ks_panel_closed_cb closed_cb) {
    g_panel_configure_cb = configure_cb;
    g_panel_key_cb = key_cb;
    g_panel_motion_cb = motion_cb;
    g_panel_leave_cb = leave_cb;
    g_panel_button_cb = button_cb;
    g_panel_scroll_cb = scroll_cb;
    g_panel_closed_cb = closed_cb;
}

int ks_wl_panel_available(void) {
    return (g_compositor != NULL && g_shm != NULL && g_layer_shell != NULL) ? 1 : 0;
}

int ks_wl_panel_show(int width, int height, int scale, int passthrough) {
    if (!ks_wl_panel_available() || width <= 0 || height <= 0) {
        return 0;
    }
    if (scale < 1) {
        scale = 1;
    }
    g_panel_width = width;
    g_panel_height = height;
    g_panel_scale = scale;

    /* Pre-ensure triple-buffered ring before configure arrives so configure paints immediately. */
    if (!ks_panel_ensure_ring(width * scale, height * scale)) {
        return 0;
    }

    if (g_panel_surface && g_panel_layer) {
        zwlr_layer_surface_v1_set_size(g_panel_layer, (uint32_t)width, (uint32_t)height);
        ks_panel_apply_input_region(passthrough);
        ks_ensure_inhibitor(g_panel_surface);
        if (g_wl_display) {
            wl_display_flush(g_wl_display);
        }
        return 1;
    }

    g_panel_configured = 0;
    g_panel_cursor_pointer = 0;
    g_panel_surface = wl_compositor_create_surface(g_compositor);
    if (!g_panel_surface) {
        return 0;
    }
    g_panel_layer = zwlr_layer_shell_v1_get_layer_surface(
        g_layer_shell,
        g_panel_surface,
        NULL,
        ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY,
        "kanso-switcher");
    if (!g_panel_layer) {
        wl_surface_destroy(g_panel_surface);
        g_panel_surface = NULL;
        return 0;
    }

    zwlr_layer_surface_v1_set_size(g_panel_layer, (uint32_t)width, (uint32_t)height);
    zwlr_layer_surface_v1_set_anchor(g_panel_layer, 0);
    zwlr_layer_surface_v1_set_exclusive_zone(g_panel_layer, 0);
    zwlr_layer_surface_v1_set_keyboard_interactivity(
        g_panel_layer, ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_EXCLUSIVE);
    zwlr_layer_surface_v1_add_listener(g_panel_layer, &g_panel_layer_listener, NULL);
    ks_panel_apply_input_region(passthrough);
    ks_ensure_inhibitor(g_panel_surface);
    wl_surface_commit(g_panel_surface);
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
    return 1;
}

void ks_wl_panel_resize(int width, int height, int passthrough) {
    if (!g_panel_layer || !g_panel_surface || width <= 0 || height <= 0) {
        return;
    }
    g_panel_width = width;
    g_panel_height = height;
    zwlr_layer_surface_v1_set_size(g_panel_layer, (uint32_t)width, (uint32_t)height);
    ks_panel_apply_input_region(passthrough);
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ks_wl_panel_set_passthrough(int passthrough) {
    if (!g_panel_surface) {
        return;
    }
    ks_panel_apply_input_region(passthrough);
    wl_surface_commit(g_panel_surface);
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ks_wl_panel_set_cursor_pointer(int is_pointer) {
    int next = is_pointer ? 1 : 0;
    if (g_panel_cursor_pointer == next) {
        return;
    }
    g_panel_cursor_pointer = next;
    ks_apply_cursor_shape();
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ks_wl_panel_hide(void) {
    ks_stop_key_repeat();
    ks_destroy_inhibitor();
    if (g_pointer_target == 2) {
        g_pointer_target = 0;
        ks_reset_scroll_axis();
    }
    g_kb_focused = 0;
    g_pending_enter_report = 0;
    g_mod1_was_held = 0;
    g_panel_configured = 0;
    g_panel_cursor_pointer = 0;
    g_panel_draw_slot = -1;
    if (g_panel_layer) {
        zwlr_layer_surface_v1_destroy(g_panel_layer);
        g_panel_layer = NULL;
    }
    if (g_panel_surface) {
        wl_surface_destroy(g_panel_surface);
        g_panel_surface = NULL;
    }
    for (int i = 0; i < KS_PANEL_SLOTS; i++) {
        g_panel_slots[i].busy = 0;
    }
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

cairo_surface_t *ks_wl_panel_begin_draw(int width, int height, int scale) {
    if (!g_panel_surface || !g_panel_configured || width <= 0 || height <= 0) {
        return NULL;
    }
    if (scale < 1) {
        scale = 1;
    }
    int phys_w = width * scale;
    int phys_h = height * scale;
    if (!ks_panel_ensure_ring(phys_w, phys_h)) {
        return NULL;
    }
    int slot_idx = -1;
    for (int i = 0; i < KS_PANEL_SLOTS; i++) {
        int cand = (g_panel_last_slot + 1 + i) % KS_PANEL_SLOTS;
        if (!g_panel_slots[cand].busy) {
            slot_idx = cand;
            break;
        }
    }
    if (slot_idx < 0) {
        slot_idx = (g_panel_last_slot + 1) % KS_PANEL_SLOTS;
    }
    cairo_surface_t *cs = g_panel_slots[slot_idx].cairo_surf;
    cairo_surface_set_device_scale(cs, (double)scale, (double)scale);
    g_panel_draw_slot = slot_idx;
    g_panel_draw_w = width;
    g_panel_draw_h = height;
    g_panel_draw_scale = scale;
    return cs;
}

void ks_wl_panel_end_draw(int dirty_x, int dirty_y, int dirty_w, int dirty_h) {
    if (g_panel_draw_slot < 0 || !g_panel_surface || !g_panel_configured) {
        g_panel_draw_slot = -1;
        return;
    }
    ks_panel_slot_t *slot = &g_panel_slots[g_panel_draw_slot];
    cairo_surface_flush(slot->cairo_surf);
    slot->busy = 1;
    g_panel_last_slot = g_panel_draw_slot;
    g_panel_draw_slot = -1;

    int scale = g_panel_draw_scale > 0 ? g_panel_draw_scale : 1;
    int dx = dirty_x < 0 ? 0 : dirty_x;
    int dy = dirty_y < 0 ? 0 : dirty_y;
    int dw = (dirty_w <= 0) ? g_panel_draw_w : dirty_w;
    int dh = (dirty_h <= 0) ? g_panel_draw_h : dirty_h;

    wl_surface_set_buffer_scale(g_panel_surface, scale);
    wl_surface_attach(g_panel_surface, slot->buf, 0, 0);
    wl_surface_damage_buffer(g_panel_surface, dx * scale, dy * scale, dw * scale, dh * scale);
    wl_surface_commit(g_panel_surface);
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ks_wl_set_watched_window(GtkWidget *window) {
    g_watched_window = window;
    if (!window) {
        ks_destroy_inhibitor();
        g_kb_focused = 0;
        g_pending_enter_report = 0;
        g_mod1_was_held = 0;
    } else {
        ks_ensure_inhibitor(ks_watched_wl_surface());
    }
}

int ks_wl_capture_available(void) {
    return (g_shm != NULL && g_toplevel_list != NULL && g_source_mgr != NULL &&
            g_copy_mgr != NULL)
               ? 1
               : 0;
}

void ks_wl_begin_binding_pass(void) {
    for (GList *iter = g_entries; iter; iter = g_list_next(iter)) {
        ks_toplevel_entry_t *e = iter->data;
        e->bound_view_id = -1;
    }
}

int ks_wl_bind_view(int64_t view_id, const char *app_id, const char *title, int pass) {
    for (GList *iter = g_entries; iter; iter = g_list_next(iter)) {
        ks_toplevel_entry_t *e = iter->data;
        if (e->bound_view_id != -1 || !e->handle) {
            continue;
        }
        int matched = 0;
        if (pass == 0) {
            matched = ks_str_eq_ci(e->app_id, app_id) && ks_str_eq(e->title, title);
        } else if (pass == 1) {
            matched = ks_str_eq_ci(e->app_id, app_id);
        } else if (pass == 2) {
            matched = ks_str_eq(e->title, title);
        }
        if (matched) {
            e->bound_view_id = view_id;
            return 1;
        }
    }
    return 0;
}

static ks_toplevel_entry_t *ks_find_entry_for_view(int64_t view_id) {
    for (GList *iter = g_entries; iter; iter = g_list_next(iter)) {
        ks_toplevel_entry_t *e = iter->data;
        if (e->bound_view_id == view_id) {
            return e;
        }
    }
    return NULL;
}

cairo_surface_t *ks_wl_get_cached_thumb(int64_t view_id) {
    ks_toplevel_entry_t *e = ks_find_entry_for_view(view_id);
    return e ? e->cached_thumb : NULL;
}

int ks_wl_start_capture(int64_t view_id, int max_w_px, int max_h_px, uint32_t interval_ms) {
    if (!ks_wl_capture_available() || max_w_px <= 0 || max_h_px <= 0) {
        return 0;
    }

    ks_toplevel_entry_t *e = ks_find_entry_for_view(view_id);
    if (!e || !e->handle) {
        return 0;
    }

    if (e->session) {
        ks_session_destroy(e->session);
    }

    ks_capture_session_t *session = g_malloc0(sizeof(*session));
    session->entry = e;
    session->view_id = view_id;
    session->max_w = max_w_px;
    session->max_h = max_h_px;
    session->interval_ms = interval_ms ? interval_ms : 83;
    session->shm_fd = -1;

    e->session = session;
    g_sessions = g_list_prepend(g_sessions, session);
    ks_queue_capture(session, 0);
    return 1;
}

static void ks_session_open(ks_capture_session_t *session) {
    session->source = ext_foreign_toplevel_image_capture_source_manager_v1_create_source(
        g_source_mgr, session->entry->handle);
    if (!session->source) {
        ks_session_destroy(session);
        return;
    }

    session->wl_session =
        ext_image_copy_capture_manager_v1_create_session(g_copy_mgr, session->source, 0);
    if (!session->wl_session) {
        ks_session_destroy(session);
        return;
    }

    ext_image_copy_capture_session_v1_add_listener(
        session->wl_session, &g_session_listener, session);

    wl_display_flush(g_wl_display);
}

void ks_wl_stop_capture(int64_t view_id) {
    ks_toplevel_entry_t *e = ks_find_entry_for_view(view_id);
    if (!e) {
        return;
    }
    if (e->session) {
        ks_session_destroy(e->session);
    }
    e->bound_view_id = -1;
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ks_wl_stop_all_captures(void) {
    while (g_sessions) {
        ks_capture_session_t *session = g_sessions->data;
        ks_session_destroy(session);
    }
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ks_wl_shutdown(void) {
    g_app_id_cb = NULL;
    g_backdrop_click_cb = NULL;
    g_backdrop_scroll_cb = NULL;
    g_panel_configure_cb = NULL;
    g_panel_key_cb = NULL;
    g_panel_motion_cb = NULL;
    g_panel_leave_cb = NULL;
    g_panel_button_cb = NULL;
    g_panel_scroll_cb = NULL;
    g_panel_closed_cb = NULL;
    ks_destroy_inhibitor();
    ks_wl_panel_hide();
    ks_panel_free_ring();
    ks_wl_hide_backdrop();
    ks_wl_stop_all_captures();

    while (g_entries) {
        ks_toplevel_entry_t *e = g_entries->data;
        g_entries = g_list_remove(g_entries, e);
        ks_entry_free(e);
    }

    if (g_xkb_state) {
        xkb_state_unref(g_xkb_state);
        g_xkb_state = NULL;
    }
    if (g_xkb_keymap) {
        xkb_keymap_unref(g_xkb_keymap);
        g_xkb_keymap = NULL;
    }
    if (g_xkb_ctx) {
        xkb_context_unref(g_xkb_ctx);
        g_xkb_ctx = NULL;
    }
    if (g_cursor_shape_dev) {
        wp_cursor_shape_device_v1_destroy(g_cursor_shape_dev);
        g_cursor_shape_dev = NULL;
    }
    if (g_cursor_shape_mgr) {
        wp_cursor_shape_manager_v1_destroy(g_cursor_shape_mgr);
        g_cursor_shape_mgr = NULL;
    }
    if (g_transparent_buf) {
        wl_buffer_destroy(g_transparent_buf);
        g_transparent_buf = NULL;
    }
    if (g_pointer) {
        wl_pointer_destroy(g_pointer);
        g_pointer = NULL;
    }
    if (g_keyboard) {
        wl_keyboard_destroy(g_keyboard);
        g_keyboard = NULL;
    }
    if (g_seat) {
        wl_seat_destroy(g_seat);
        g_seat = NULL;
    }
    if (g_inhibit_mgr) {
        zwp_keyboard_shortcuts_inhibit_manager_v1_destroy(g_inhibit_mgr);
        g_inhibit_mgr = NULL;
    }
    if (g_single_pixel_mgr) {
        wp_single_pixel_buffer_manager_v1_destroy(g_single_pixel_mgr);
        g_single_pixel_mgr = NULL;
    }
    if (g_viewporter) {
        wp_viewporter_destroy(g_viewporter);
        g_viewporter = NULL;
    }
    if (g_layer_shell) {
        zwlr_layer_shell_v1_destroy(g_layer_shell);
        g_layer_shell = NULL;
    }
    if (g_copy_mgr) {
        ext_image_copy_capture_manager_v1_destroy(g_copy_mgr);
        g_copy_mgr = NULL;
    }
    if (g_source_mgr) {
        ext_foreign_toplevel_image_capture_source_manager_v1_destroy(g_source_mgr);
        g_source_mgr = NULL;
    }
    if (g_toplevel_list) {
        ext_foreign_toplevel_list_v1_destroy(g_toplevel_list);
        g_toplevel_list = NULL;
    }
    if (g_shm) {
        wl_shm_destroy(g_shm);
        g_shm = NULL;
    }
    if (g_compositor) {
        wl_compositor_destroy(g_compositor);
        g_compositor = NULL;
    }
    if (g_registry) {
        wl_registry_destroy(g_registry);
        g_registry = NULL;
    }
    g_wl_display = NULL;
    g_watched_window = NULL;
}
