#define _GNU_SOURCE

#include "wayland_bridge.h"

#include <errno.h>
#include <fcntl.h>
#include <gdk/gdkwayland.h>
#include <glib.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>

#include "ext-foreign-toplevel-list-v1.h"
#include "ext-image-capture-source-v1.h"
#include "ext-image-copy-capture-v1.h"
#include "xdg-output-unstable-v1.h"

typedef struct ksp_capture_session ksp_capture_session_t;

typedef struct ksp_output_entry {
    uint32_t global_name;
    struct wl_output *wl_output;
    struct zxdg_output_v1 *xdg_output;

    char *name;
    char *description;
    int32_t logical_x;
    int32_t logical_y;
    int32_t logical_w;
    int32_t logical_h;
    int32_t physical_w;
    int32_t physical_h;
    int32_t refresh_mhz;
    int32_t scale;

    uint64_t active_source_id;
    cairo_surface_t *cached_thumb;
    ksp_capture_session_t *session;
} ksp_output_entry_t;

typedef struct ksp_toplevel_entry {
    struct ext_foreign_toplevel_handle_v1 *handle;
    char *identifier;
    char *app_id;
    char *title;
    char *pending_app_id;
    char *pending_title;

    uint64_t active_source_id;
    cairo_surface_t *cached_thumb;
    ksp_capture_session_t *session;
} ksp_toplevel_entry_t;

struct ksp_capture_session {
    int is_monitor;
    ksp_output_entry_t *output_owner;
    ksp_toplevel_entry_t *toplevel_owner;
    uint64_t source_id;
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

    guint next_frame_timer;
    int stopped;
};

static struct wl_display *g_wl_display = NULL;
static struct wl_registry *g_registry = NULL;
static struct wl_shm *g_shm = NULL;
static struct zxdg_output_manager_v1 *g_xdg_output_mgr = NULL;
static struct ext_foreign_toplevel_list_v1 *g_toplevel_list = NULL;
static struct ext_output_image_capture_source_manager_v1 *g_output_source_mgr = NULL;
static struct ext_foreign_toplevel_image_capture_source_manager_v1 *g_toplevel_source_mgr = NULL;
static struct ext_image_copy_capture_manager_v1 *g_copy_mgr = NULL;

static ksp_frame_ready_cb g_frame_cb = NULL;
static void *g_user_data = NULL;

static GList *g_outputs = NULL;
static GList *g_toplevels = NULL;
static GList *g_sessions = NULL;

static void ksp_session_destroy(ksp_capture_session_t *session);
static void ksp_session_request_next(ksp_capture_session_t *session);

static int ksp_str_valid(const char *s) {
    return s != NULL && s[0] != '\0';
}

/* ---------------- wl_output + zxdg_output_v1 tracking ---------------- */

static void xdg_output_handle_logical_position(void *data,
                                               struct zxdg_output_v1 *xdg_output,
                                               int32_t x,
                                               int32_t y) {
    ksp_output_entry_t *o = data;
    o->logical_x = x;
    o->logical_y = y;
}

static void xdg_output_handle_logical_size(void *data,
                                           struct zxdg_output_v1 *xdg_output,
                                           int32_t width,
                                           int32_t height) {
    ksp_output_entry_t *o = data;
    o->logical_w = width;
    o->logical_h = height;
}

static void xdg_output_handle_done(void *data, struct zxdg_output_v1 *xdg_output) {}

static void xdg_output_handle_name(void *data,
                                   struct zxdg_output_v1 *xdg_output,
                                   const char *name) {
    ksp_output_entry_t *o = data;
    if (ksp_str_valid(name)) {
        g_free(o->name);
        o->name = g_strdup(name);
    }
}

static void xdg_output_handle_description(void *data,
                                          struct zxdg_output_v1 *xdg_output,
                                          const char *description) {
    ksp_output_entry_t *o = data;
    if (ksp_str_valid(description)) {
        g_free(o->description);
        o->description = g_strdup(description);
    }
}

static const struct zxdg_output_v1_listener g_xdg_output_listener = {
    .logical_position = xdg_output_handle_logical_position,
    .logical_size = xdg_output_handle_logical_size,
    .done = xdg_output_handle_done,
    .name = xdg_output_handle_name,
    .description = xdg_output_handle_description,
};

static void ksp_output_attach_xdg(ksp_output_entry_t *o) {
    if (!o || o->xdg_output || !g_xdg_output_mgr || !o->wl_output) {
        return;
    }
    o->xdg_output = zxdg_output_manager_v1_get_xdg_output(g_xdg_output_mgr, o->wl_output);
    if (o->xdg_output) {
        zxdg_output_v1_add_listener(o->xdg_output, &g_xdg_output_listener, o);
    }
}

static void wl_output_handle_geometry(void *data,
                                      struct wl_output *wl_output,
                                      int32_t x,
                                      int32_t y,
                                      int32_t physical_width,
                                      int32_t physical_height,
                                      int32_t subpixel,
                                      const char *make,
                                      const char *model,
                                      int32_t transform) {
    ksp_output_entry_t *o = data;
    if (!o->xdg_output) {
        o->logical_x = x;
        o->logical_y = y;
    }
    if (!ksp_str_valid(o->description) && (ksp_str_valid(make) || ksp_str_valid(model))) {
        g_free(o->description);
        if (ksp_str_valid(make) && ksp_str_valid(model)) {
            o->description = g_strdup_printf("%s %s", make, model);
        } else {
            o->description = g_strdup(ksp_str_valid(model) ? model : make);
        }
    }
}

static void wl_output_handle_mode(void *data,
                                  struct wl_output *wl_output,
                                  uint32_t flags,
                                  int32_t width,
                                  int32_t height,
                                  int32_t refresh) {
    ksp_output_entry_t *o = data;
    if (flags & WL_OUTPUT_MODE_CURRENT) {
        o->physical_w = width;
        o->physical_h = height;
        o->refresh_mhz = refresh;
        if (o->logical_w <= 0 || o->logical_h <= 0) {
            o->logical_w = width;
            o->logical_h = height;
        }
    }
}

static void wl_output_handle_done(void *data, struct wl_output *wl_output) {}

static void wl_output_handle_scale(void *data, struct wl_output *wl_output, int32_t factor) {
    ksp_output_entry_t *o = data;
    o->scale = factor > 0 ? factor : 1;
}

static void wl_output_handle_name(void *data, struct wl_output *wl_output, const char *name) {
    ksp_output_entry_t *o = data;
    if (ksp_str_valid(name)) {
        g_free(o->name);
        o->name = g_strdup(name);
    }
}

static void wl_output_handle_description(void *data,
                                         struct wl_output *wl_output,
                                         const char *description) {
    ksp_output_entry_t *o = data;
    if (ksp_str_valid(description)) {
        g_free(o->description);
        o->description = g_strdup(description);
    }
}

static const struct wl_output_listener g_wl_output_listener = {
    .geometry = wl_output_handle_geometry,
    .mode = wl_output_handle_mode,
    .done = wl_output_handle_done,
    .scale = wl_output_handle_scale,
    .name = wl_output_handle_name,
    .description = wl_output_handle_description,
};

static void ksp_output_free(ksp_output_entry_t *o) {
    if (!o) {
        return;
    }
    if (o->session) {
        ksp_session_destroy(o->session);
        o->session = NULL;
    }
    if (o->xdg_output) {
        zxdg_output_v1_destroy(o->xdg_output);
    }
    if (o->wl_output) {
        wl_output_destroy(o->wl_output);
    }
    if (o->cached_thumb) {
        cairo_surface_destroy(o->cached_thumb);
    }
    g_free(o->name);
    g_free(o->description);
    g_free(o);
}

/* ---------------- ext-foreign-toplevel-list-v1 tracking ---------------- */

static void ksp_toplevel_free(ksp_toplevel_entry_t *t) {
    if (!t) {
        return;
    }
    if (t->session) {
        ksp_session_destroy(t->session);
        t->session = NULL;
    }
    if (t->handle) {
        ext_foreign_toplevel_handle_v1_destroy(t->handle);
    }
    if (t->cached_thumb) {
        cairo_surface_destroy(t->cached_thumb);
    }
    g_free(t->identifier);
    g_free(t->app_id);
    g_free(t->title);
    g_free(t->pending_app_id);
    g_free(t->pending_title);
    g_free(t);
}

static void ext_handle_closed(void *data, struct ext_foreign_toplevel_handle_v1 *handle) {
    ksp_toplevel_entry_t *t = data;
    g_toplevels = g_list_remove(g_toplevels, t);
    ksp_toplevel_free(t);
}

static void ext_handle_done(void *data, struct ext_foreign_toplevel_handle_v1 *handle) {
    ksp_toplevel_entry_t *t = data;
    if (t->pending_title) {
        g_free(t->title);
        t->title = g_steal_pointer(&t->pending_title);
    }
    if (t->pending_app_id) {
        g_free(t->app_id);
        t->app_id = g_steal_pointer(&t->pending_app_id);
    }
}

static void ext_handle_title(void *data,
                             struct ext_foreign_toplevel_handle_v1 *handle,
                             const char *title) {
    ksp_toplevel_entry_t *t = data;
    g_free(t->pending_title);
    t->pending_title = g_strdup(title ? title : "");
}

static void ext_handle_app_id(void *data,
                              struct ext_foreign_toplevel_handle_v1 *handle,
                              const char *app_id) {
    ksp_toplevel_entry_t *t = data;
    g_free(t->pending_app_id);
    t->pending_app_id = g_strdup(app_id ? app_id : "");
}

static void ext_handle_identifier(void *data,
                                  struct ext_foreign_toplevel_handle_v1 *handle,
                                  const char *identifier) {
    ksp_toplevel_entry_t *t = data;
    g_free(t->identifier);
    t->identifier = g_strdup(identifier ? identifier : "");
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
    ksp_toplevel_entry_t *t = g_malloc0(sizeof(*t));
    t->handle = handle;
    g_toplevels = g_list_append(g_toplevels, t);
    ext_foreign_toplevel_handle_v1_add_listener(handle, &g_ext_handle_listener, t);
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

static int ksp_shm_format_rank(uint32_t fmt) {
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

static void ksp_session_free_shm(ksp_capture_session_t *session) {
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

static int ksp_session_ensure_shm(ksp_capture_session_t *session) {
    if (!g_shm || session->width == 0 || session->height == 0) {
        return 0;
    }
    if (session->wl_buf && session->buf_w == session->width &&
        session->buf_h == session->height && session->buf_fmt == session->shm_format) {
        return 1;
    }

    ksp_session_free_shm(session);

    size_t stride = (size_t)session->width * 4u;
    size_t size = stride * (size_t)session->height;
    if (size == 0 || size > (size_t)(160 * 1024 * 1024)) {
        return 0;
    }

    int fd = memfd_create("kanso-share-picker-thumb", MFD_CLOEXEC);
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
        ksp_session_free_shm(session);
        return 0;
    }

    session->wl_buf = wl_shm_pool_create_buffer(session->shm_pool,
                                                0,
                                                (int32_t)session->width,
                                                (int32_t)session->height,
                                                (int32_t)stride,
                                                session->shm_format);
    if (!session->wl_buf) {
        ksp_session_free_shm(session);
        return 0;
    }

    session->buf_w = session->width;
    session->buf_h = session->height;
    session->buf_fmt = session->shm_format;
    return 1;
}

/* Trim transparent CSD/shadow outer padding for window captures (e.g., Firefox/GTK CSD). */
static void ksp_find_opaque_bounds(const uint8_t *src,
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

    uint32_t x0 = (min_x >= step) ? (min_x - step) : 0;
    uint32_t y0 = (min_y >= step) ? (min_y - step) : 0;
    uint32_t x1 = (max_x + step < w) ? (max_x + step + 1) : w;
    uint32_t y1 = (max_y + step < h) ? (max_y + step + 1) : h;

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
    if (cw * 100 >= w * 35 && ch * 100 >= h * 35) {
        *out_x0 = x0;
        *out_y0 = y0;
        *out_x1 = x1;
        *out_y1 = y1;
    }
}

static cairo_surface_t *ksp_make_thumbnail(ksp_capture_session_t *session) {
    if (!session->shm_data || session->buf_w == 0 || session->buf_h == 0 ||
        session->max_w <= 0 || session->max_h <= 0) {
        return NULL;
    }

    const uint8_t *src = (const uint8_t *)session->shm_data;
    const uint32_t bw = session->buf_w;
    const uint32_t bh = session->buf_h;
    const int swap_rb = (session->buf_fmt == WL_SHM_FORMAT_ABGR8888 ||
                         session->buf_fmt == WL_SHM_FORMAT_XBGR8888);
    const int force_opaque = (session->is_monitor ||
                              session->buf_fmt == WL_SHM_FORMAT_XRGB8888 ||
                              session->buf_fmt == WL_SHM_FORMAT_XBGR8888);

    uint32_t crop_x0 = 0, crop_y0 = 0, crop_x1 = bw, crop_y1 = bh;
    if (!force_opaque) {
        ksp_find_opaque_bounds(src, bw, bh, &crop_x0, &crop_y0, &crop_x1, &crop_y1);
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
            /* Stride sampling on large monitor captures keeps 60/N FPS lightweight on 1080p/4K. */
            uint32_t step_y = (session->is_monitor && (sy1 - sy0) > 2u) ? ((sy1 - sy0) / 2u) : 1u;
            uint32_t step_x = (session->is_monitor && (sx1 - sx0) > 2u) ? ((sx1 - sx0) / 2u) : 1u;

            for (uint32_t py = sy0; py < sy1; py += step_y) {
                const uint8_t *srow = src + (size_t)py * (size_t)bw * 4u;
                for (uint32_t px = sx0; px < sx1; px += step_x) {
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

static gboolean ksp_next_frame_timer_cb(gpointer data) {
    ksp_capture_session_t *session = data;
    session->next_frame_timer = 0;
    if (!session->stopped) {
        ksp_session_request_next(session);
    }
    return G_SOURCE_REMOVE;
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
    ksp_capture_session_t *session = data;
    if (session->wl_frame == frame) {
        session->wl_frame = NULL;
    }
    ext_image_copy_capture_frame_v1_destroy(frame);

    if (session->stopped) {
        return;
    }

    cairo_surface_t *thumb = ksp_make_thumbnail(session);
    if (thumb) {
        if (session->is_monitor && session->output_owner) {
            if (session->output_owner->cached_thumb) {
                cairo_surface_destroy(session->output_owner->cached_thumb);
            }
            session->output_owner->cached_thumb = thumb;
        } else if (!session->is_monitor && session->toplevel_owner) {
            if (session->toplevel_owner->cached_thumb) {
                cairo_surface_destroy(session->toplevel_owner->cached_thumb);
            }
            session->toplevel_owner->cached_thumb = thumb;
        } else {
            cairo_surface_destroy(thumb);
            return;
        }

        uint64_t sid = session->source_id;
        if (g_frame_cb) {
            g_frame_cb(sid, g_user_data);
        }
    }

    if (g_list_find(g_sessions, session) && !session->stopped && !session->wl_frame &&
        !session->next_frame_timer) {
        uint32_t delay = session->interval_ms ? session->interval_ms : 140;
        session->next_frame_timer = g_timeout_add(delay, ksp_next_frame_timer_cb, session);
    }
}

static void frame_handle_failed(void *data,
                                struct ext_image_copy_capture_frame_v1 *frame,
                                uint32_t reason) {
    ksp_capture_session_t *session = data;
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
    if (!session->next_frame_timer) {
        session->next_frame_timer = g_timeout_add(180, ksp_next_frame_timer_cb, session);
    }
}

static const struct ext_image_copy_capture_frame_v1_listener g_frame_listener = {
    .transform = frame_handle_transform,
    .damage = frame_handle_damage,
    .presentation_time = frame_handle_presentation_time,
    .ready = frame_handle_ready,
    .failed = frame_handle_failed,
};

static void ksp_session_request_next(ksp_capture_session_t *session) {
    if (!session || session->stopped || !session->constraints_ready || !session->wl_session ||
        session->wl_frame) {
        return;
    }
    if (!ksp_session_ensure_shm(session)) {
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
    ksp_capture_session_t *session = data;
    session->pending_w = width;
    session->pending_h = height;
}

static void session_handle_shm_format(void *data,
                                      struct ext_image_copy_capture_session_v1 *wl_session,
                                      uint32_t format) {
    ksp_capture_session_t *session = data;
    int rank = ksp_shm_format_rank(format);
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
    ksp_capture_session_t *session = data;
    if (session->pending_w > 0 && session->pending_h > 0) {
        session->width = session->pending_w;
        session->height = session->pending_h;
    }
    if (session->pending_shm_rank > 0) {
        session->shm_format = session->pending_shm_fmt;
    }
    session->pending_shm_rank = 0;

    if (session->width > 0 && session->height > 0 && ksp_shm_format_rank(session->shm_format) > 0) {
        session->constraints_ready = 1;
    }

    if (!session->stopped && !session->wl_frame) {
        if (session->next_frame_timer) {
            g_source_remove(session->next_frame_timer);
            session->next_frame_timer = 0;
        }
        ksp_session_request_next(session);
    }
}

static void session_handle_stopped(void *data,
                                   struct ext_image_copy_capture_session_v1 *wl_session) {
    ksp_capture_session_t *session = data;
    session->stopped = 1;
    if (session->next_frame_timer) {
        g_source_remove(session->next_frame_timer);
        session->next_frame_timer = 0;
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

static void ksp_session_destroy(ksp_capture_session_t *session) {
    if (!session) {
        return;
    }
    g_sessions = g_list_remove(g_sessions, session);
    if (session->output_owner && session->output_owner->session == session) {
        session->output_owner->session = NULL;
    }
    if (session->toplevel_owner && session->toplevel_owner->session == session) {
        session->toplevel_owner->session = NULL;
    }
    if (session->next_frame_timer) {
        g_source_remove(session->next_frame_timer);
        session->next_frame_timer = 0;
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
    ksp_session_free_shm(session);
    g_free(session);
}

/* ---------------- wl_registry listener ---------------- */

static void registry_handle_global(void *data,
                                   struct wl_registry *registry,
                                   uint32_t name,
                                   const char *interface,
                                   uint32_t version) {
    if (strcmp(interface, wl_shm_interface.name) == 0 && !g_shm) {
        g_shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
    } else if (strcmp(interface, wl_output_interface.name) == 0) {
        uint32_t ver = (version < 4) ? version : 4;
        struct wl_output *wl_out = wl_registry_bind(registry, name, &wl_output_interface, ver);
        if (wl_out) {
            ksp_output_entry_t *o = g_malloc0(sizeof(*o));
            o->global_name = name;
            o->wl_output = wl_out;
            o->scale = 1;
            g_outputs = g_list_append(g_outputs, o);
            wl_output_add_listener(wl_out, &g_wl_output_listener, o);
            ksp_output_attach_xdg(o);
        }
    } else if (strcmp(interface, zxdg_output_manager_v1_interface.name) == 0 && !g_xdg_output_mgr) {
        uint32_t ver = (version < 3) ? version : 3;
        g_xdg_output_mgr =
            wl_registry_bind(registry, name, &zxdg_output_manager_v1_interface, ver);
        for (GList *iter = g_outputs; iter; iter = g_list_next(iter)) {
            ksp_output_attach_xdg(iter->data);
        }
    } else if (strcmp(interface, ext_foreign_toplevel_list_v1_interface.name) == 0 &&
               !g_toplevel_list) {
        g_toplevel_list =
            wl_registry_bind(registry, name, &ext_foreign_toplevel_list_v1_interface, 1);
        if (g_toplevel_list) {
            ext_foreign_toplevel_list_v1_add_listener(g_toplevel_list, &g_ext_list_listener, NULL);
        }
    } else if (strcmp(interface, ext_output_image_capture_source_manager_v1_interface.name) == 0 &&
               !g_output_source_mgr) {
        g_output_source_mgr = wl_registry_bind(
            registry, name, &ext_output_image_capture_source_manager_v1_interface, 1);
    } else if (strcmp(interface,
                      ext_foreign_toplevel_image_capture_source_manager_v1_interface.name) == 0 &&
               !g_toplevel_source_mgr) {
        g_toplevel_source_mgr = wl_registry_bind(
            registry, name, &ext_foreign_toplevel_image_capture_source_manager_v1_interface, 1);
    } else if (strcmp(interface, ext_image_copy_capture_manager_v1_interface.name) == 0 &&
               !g_copy_mgr) {
        g_copy_mgr = wl_registry_bind(
            registry, name, &ext_image_copy_capture_manager_v1_interface, 1);
    }
}

static void registry_handle_global_remove(void *data,
                                          struct wl_registry *registry,
                                          uint32_t name) {
    for (GList *iter = g_outputs; iter; iter = g_list_next(iter)) {
        ksp_output_entry_t *o = iter->data;
        if (o->global_name == name) {
            g_outputs = g_list_remove(g_outputs, o);
            ksp_output_free(o);
            break;
        }
    }
}

static const struct wl_registry_listener g_registry_listener = {
    .global = registry_handle_global,
    .global_remove = registry_handle_global_remove,
};

/* ---------------- Public C API ---------------- */

int ksp_wl_init(ksp_frame_ready_cb frame_cb, void *user_data) {
    g_frame_cb = frame_cb;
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
    /* 3 fast local roundtrips ensure registry -> outputs/xdg_output/toplevel handles ->
     * toplevel identifier/app_id/title events are fully populated before UI construction. */
    wl_display_roundtrip(g_wl_display);
    wl_display_roundtrip(g_wl_display);
    wl_display_roundtrip(g_wl_display);
    return 1;
}

int ksp_wl_output_capture_available(void) {
    return (g_shm != NULL && g_output_source_mgr != NULL && g_copy_mgr != NULL) ? 1 : 0;
}

int ksp_wl_toplevel_capture_available(void) {
    return (g_shm != NULL && g_toplevel_list != NULL && g_toplevel_source_mgr != NULL &&
            g_copy_mgr != NULL)
               ? 1
               : 0;
}

void ksp_wl_enum_outputs(ksp_output_enum_cb cb, void *user_data) {
    if (!cb) {
        return;
    }
    for (GList *iter = g_outputs; iter; iter = g_list_next(iter)) {
        ksp_output_entry_t *o = iter->data;
        if (!ksp_str_valid(o->name)) {
            continue;
        }
        cb(o->name,
           o->description ? o->description : "",
           o->logical_x,
           o->logical_y,
           o->logical_w,
           o->logical_h,
           o->physical_w,
           o->physical_h,
           o->refresh_mhz,
           o->scale,
           user_data);
    }
}

void ksp_wl_enum_toplevels(ksp_toplevel_enum_cb cb, void *user_data) {
    if (!cb) {
        return;
    }
    for (GList *iter = g_toplevels; iter; iter = g_list_next(iter)) {
        ksp_toplevel_entry_t *t = iter->data;
        cb(t->identifier ? t->identifier : "",
           t->app_id ? t->app_id : "",
           t->title ? t->title : "",
           user_data);
    }
}

int ksp_wl_start_monitor_capture(uint64_t source_id,
                                 const char *output_name,
                                 int max_w_px,
                                 int max_h_px,
                                 uint32_t interval_ms) {
    if (!ksp_wl_output_capture_available() || !ksp_str_valid(output_name) || max_w_px <= 0 ||
        max_h_px <= 0) {
        return 0;
    }

    ksp_output_entry_t *target = NULL;
    for (GList *iter = g_outputs; iter; iter = g_list_next(iter)) {
        ksp_output_entry_t *o = iter->data;
        if (ksp_str_valid(o->name) && strcmp(o->name, output_name) == 0) {
            target = o;
            break;
        }
    }
    if (!target || !target->wl_output) {
        return 0;
    }

    if (target->session) {
        ksp_session_destroy(target->session);
    }
    target->active_source_id = source_id;

    ksp_capture_session_t *session = g_malloc0(sizeof(*session));
    session->is_monitor = 1;
    session->output_owner = target;
    session->source_id = source_id;
    session->max_w = max_w_px;
    session->max_h = max_h_px;
    session->interval_ms = interval_ms ? interval_ms : 160;
    session->shm_fd = -1;

    session->source =
        ext_output_image_capture_source_manager_v1_create_source(g_output_source_mgr, target->wl_output);
    if (!session->source) {
        g_free(session);
        return 0;
    }

    session->wl_session =
        ext_image_copy_capture_manager_v1_create_session(g_copy_mgr, session->source, 0);
    if (!session->wl_session) {
        ext_image_capture_source_v1_destroy(session->source);
        g_free(session);
        return 0;
    }

    ext_image_copy_capture_session_v1_add_listener(
        session->wl_session, &g_session_listener, session);

    target->session = session;
    g_sessions = g_list_prepend(g_sessions, session);

    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
    return 1;
}

int ksp_wl_start_window_capture(uint64_t source_id,
                                const char *identifier,
                                const char *fallback_title,
                                int max_w_px,
                                int max_h_px,
                                uint32_t interval_ms) {
    if (!ksp_wl_toplevel_capture_available() || max_w_px <= 0 || max_h_px <= 0) {
        return 0;
    }

    ksp_toplevel_entry_t *target = NULL;
    if (ksp_str_valid(identifier)) {
        for (GList *iter = g_toplevels; iter; iter = g_list_next(iter)) {
            ksp_toplevel_entry_t *t = iter->data;
            if (ksp_str_valid(t->identifier) && strcmp(t->identifier, identifier) == 0) {
                target = t;
                break;
            }
        }
    }
    if (!target && ksp_str_valid(fallback_title)) {
        for (GList *iter = g_toplevels; iter; iter = g_list_next(iter)) {
            ksp_toplevel_entry_t *t = iter->data;
            if (t->active_source_id == 0 && ksp_str_valid(t->title) &&
                strcmp(t->title, fallback_title) == 0) {
                target = t;
                break;
            }
        }
    }
    if (!target || !target->handle) {
        return 0;
    }

    if (target->session) {
        ksp_session_destroy(target->session);
    }
    target->active_source_id = source_id;

    ksp_capture_session_t *session = g_malloc0(sizeof(*session));
    session->is_monitor = 0;
    session->toplevel_owner = target;
    session->source_id = source_id;
    session->max_w = max_w_px;
    session->max_h = max_h_px;
    session->interval_ms = interval_ms ? interval_ms : 140;
    session->shm_fd = -1;

    session->source = ext_foreign_toplevel_image_capture_source_manager_v1_create_source(
        g_toplevel_source_mgr, target->handle);
    if (!session->source) {
        g_free(session);
        return 0;
    }

    session->wl_session =
        ext_image_copy_capture_manager_v1_create_session(g_copy_mgr, session->source, 0);
    if (!session->wl_session) {
        ext_image_capture_source_v1_destroy(session->source);
        g_free(session);
        return 0;
    }

    ext_image_copy_capture_session_v1_add_listener(
        session->wl_session, &g_session_listener, session);

    target->session = session;
    g_sessions = g_list_prepend(g_sessions, session);

    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
    return 1;
}

cairo_surface_t *ksp_wl_get_cached_thumb(uint64_t source_id) {
    if (source_id == 0) {
        return NULL;
    }
    for (GList *iter = g_outputs; iter; iter = g_list_next(iter)) {
        ksp_output_entry_t *o = iter->data;
        if (o->active_source_id == source_id) {
            return o->cached_thumb;
        }
    }
    for (GList *iter = g_toplevels; iter; iter = g_list_next(iter)) {
        ksp_toplevel_entry_t *t = iter->data;
        if (t->active_source_id == source_id) {
            return t->cached_thumb;
        }
    }
    return NULL;
}

void ksp_wl_stop_all_captures(void) {
    while (g_sessions) {
        ksp_capture_session_t *session = g_sessions->data;
        ksp_session_destroy(session);
    }
    if (g_wl_display) {
        wl_display_flush(g_wl_display);
    }
}

void ksp_wl_shutdown(void) {
    ksp_wl_stop_all_captures();

    while (g_outputs) {
        ksp_output_entry_t *o = g_outputs->data;
        g_outputs = g_list_remove(g_outputs, o);
        ksp_output_free(o);
    }
    while (g_toplevels) {
        ksp_toplevel_entry_t *t = g_toplevels->data;
        g_toplevels = g_list_remove(g_toplevels, t);
        ksp_toplevel_free(t);
    }

    if (g_copy_mgr) {
        ext_image_copy_capture_manager_v1_destroy(g_copy_mgr);
        g_copy_mgr = NULL;
    }
    if (g_output_source_mgr) {
        ext_output_image_capture_source_manager_v1_destroy(g_output_source_mgr);
        g_output_source_mgr = NULL;
    }
    if (g_toplevel_source_mgr) {
        ext_foreign_toplevel_image_capture_source_manager_v1_destroy(g_toplevel_source_mgr);
        g_toplevel_source_mgr = NULL;
    }
    if (g_toplevel_list) {
        ext_foreign_toplevel_list_v1_destroy(g_toplevel_list);
        g_toplevel_list = NULL;
    }
    if (g_xdg_output_mgr) {
        zxdg_output_manager_v1_destroy(g_xdg_output_mgr);
        g_xdg_output_mgr = NULL;
    }
    if (g_shm) {
        wl_shm_destroy(g_shm);
        g_shm = NULL;
    }
    if (g_registry) {
        wl_registry_destroy(g_registry);
        g_registry = NULL;
    }
    g_wl_display = NULL;
    g_frame_cb = NULL;
    g_user_data = NULL;
}
