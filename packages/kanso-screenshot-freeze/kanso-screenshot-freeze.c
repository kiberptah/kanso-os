/*
 * Kanso OS — Native zero-copy Wayland screen freeze & region cropper
 *
 * Captures every wl_output directly into wl_shm buffers via wlr-screencopy,
 * attaches those exact wl_buffers zero-copy onto fullscreen Layer::Overlay
 * wlr-layer-shell surfaces (scaled with wp_viewporter), runs slurp on top so
 * the user can select a region at their own pace without losing transient
 * tooltips/menus/frames, unfreezes immediately, and writes the cropped PNG
 * directly from the in-memory captured buffers via libpng.
 *
 * Exit codes:
 *   0  Region selected and cropped PNG written to --output.
 *   1  Freeze workflow unavailable or failed (caller may fall back to live slurp).
 *   2  Invalid CLI usage.
 *   10 Selection cancelled by user (Esc / right-click in slurp).
 */

#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <math.h>
#include <poll.h>
#include <png.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>

#include "viewporter-client-protocol.h"
#include "wlr-layer-shell-unstable-v1-client-protocol.h"
#include "wlr-screencopy-unstable-v1-client-protocol.h"
#include "xdg-output-unstable-v1-client-protocol.h"

#define APP_NAMESPACE "kanso-screenshot-freeze"
#define EXIT_OK 0
#define EXIT_FALLBACK 1
#define EXIT_USAGE 2
#define EXIT_CANCELLED 10

#define MAX_OUTPUTS 32
#define MAX_SHM_FORMATS 64

struct region_rect {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
};

struct output_state {
    struct app_state *app;
    uint32_t global_name;
    struct wl_output *wl_output;
    struct zxdg_output_v1 *xdg_output;

    /* Geometry & mode */
    int32_t logical_x;
    int32_t logical_y;
    int32_t logical_w;
    int32_t logical_h;
    bool has_xdg_pos;
    bool has_xdg_size;
    bool xdg_done;

    int32_t raw_x;
    int32_t raw_y;
    int32_t mode_w;
    int32_t mode_h;
    int32_t scale;
    int32_t transform;
    bool wl_done;

    /* Screencopy state */
    struct zwlr_screencopy_frame_v1 *frame;
    uint32_t shm_format;
    uint32_t buf_w;
    uint32_t buf_h;
    uint32_t buf_stride;
    uint32_t copy_flags;
    bool has_shm_info;
    bool copy_sent;
    bool capture_ready;
    bool capture_failed;

    int shm_fd;
    size_t shm_size;
    uint8_t *shm_data;
    struct wl_shm_pool *shm_pool;
    struct wl_buffer *wl_buffer;
    struct wl_buffer *display_buffer;
    uint32_t display_format;

    /* Layer-shell overlay state */
    struct wl_surface *surface;
    struct zwlr_layer_surface_v1 *layer_surface;
    struct wp_viewport *viewport;
    struct wl_callback *frame_cb;
    uint32_t configured_w;
    uint32_t configured_h;
    bool configured;
    bool frame_presented;
};

struct app_state {
    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_compositor *compositor;
    struct wl_shm *shm;
    struct zwlr_layer_shell_v1 *layer_shell;
    struct zwlr_screencopy_manager_v1 *screencopy_mgr;
    uint32_t screencopy_version;
    struct wp_viewporter *viewporter;
    struct zxdg_output_manager_v1 *xdg_output_mgr;

    uint32_t shm_formats[MAX_SHM_FORMATS];
    size_t shm_format_count;

    struct output_state outputs[MAX_OUTPUTS];
    size_t output_count;
};

static int g_sig_pipe[2] = { -1, -1 };

static void handle_term_signal(int signo) {
    (void)signo;
    if (g_sig_pipe[1] >= 0) {
        uint8_t b = 1;
        ssize_t ignored = write(g_sig_pipe[1], &b, 1);
        (void)ignored;
    }
}

static int64_t monotonic_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

static bool shm_supports_format(const struct app_state *app, uint32_t fmt) {
    for (size_t i = 0; i < app->shm_format_count; i++) {
        if (app->shm_formats[i] == fmt) {
            return true;
        }
    }
    return false;
}

/* Parse slurp's "X,Y WxH" logical region output. */
static bool parse_slurp_geometry(const char *text, struct region_rect *out) {
    if (!text || !out) {
        return false;
    }
    long x = 0, y = 0, w = 0, h = 0;
    const char *p = text;
    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') {
        p++;
    }
    char *end = NULL;
    errno = 0;
    x = strtol(p, &end, 10);
    if (errno != 0 || end == p) {
        return false;
    }
    p = end;
    while (*p == ' ' || *p == '\t') {
        p++;
    }
    if (*p != ',') {
        return false;
    }
    p++;
    errno = 0;
    y = strtol(p, &end, 10);
    if (errno != 0 || end == p) {
        return false;
    }
    p = end;
    if (*p != ' ' && *p != '\t') {
        return false;
    }
    while (*p == ' ' || *p == '\t') {
        p++;
    }
    errno = 0;
    w = strtol(p, &end, 10);
    if (errno != 0 || end == p) {
        return false;
    }
    p = end;
    if (*p != 'x' && *p != 'X') {
        return false;
    }
    p++;
    errno = 0;
    h = strtol(p, &end, 10);
    if (errno != 0 || end == p) {
        return false;
    }
    p = end;
    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') {
        p++;
    }
    if (*p != '\0' || w <= 0 || h <= 0 ||
        x < INT32_MIN || x > INT32_MAX ||
        y < INT32_MIN || y > INT32_MAX ||
        w > INT32_MAX || h > INT32_MAX) {
        return false;
    }
    out->x = (int32_t)x;
    out->y = (int32_t)y;
    out->width = (int32_t)w;
    out->height = (int32_t)h;
    return true;
}

static uint32_t format_bytes_per_pixel(uint32_t format) {
    switch (format) {
    case WL_SHM_FORMAT_RGB888:
    case WL_SHM_FORMAT_BGR888:
        return 3;
    case WL_SHM_FORMAT_XRGB8888:
    case WL_SHM_FORMAT_ARGB8888:
    case WL_SHM_FORMAT_XBGR8888:
    case WL_SHM_FORMAT_ABGR8888:
    case WL_SHM_FORMAT_BGRX8888:
    case WL_SHM_FORMAT_BGRA8888:
    case WL_SHM_FORMAT_RGBX8888:
    case WL_SHM_FORMAT_RGBA8888:
        return 4;
    default:
        return 0;
    }
}

static bool unpack_pixel_rgb(uint32_t format, const uint8_t *px, uint8_t rgb[3]) {
    switch (format) {
    case WL_SHM_FORMAT_BGR888:
        /* Little-endian [23:0] B:G:R -> memory bytes: R, G, B */
        rgb[0] = px[0];
        rgb[1] = px[1];
        rgb[2] = px[2];
        return true;
    case WL_SHM_FORMAT_RGB888:
        /* Little-endian [23:0] R:G:B -> memory bytes: B, G, R */
        rgb[0] = px[2];
        rgb[1] = px[1];
        rgb[2] = px[0];
        return true;
    case WL_SHM_FORMAT_XRGB8888:
    case WL_SHM_FORMAT_ARGB8888:
        /* Little-endian memory bytes: B, G, R, A/X */
        rgb[0] = px[2];
        rgb[1] = px[1];
        rgb[2] = px[0];
        return true;
    case WL_SHM_FORMAT_XBGR8888:
    case WL_SHM_FORMAT_ABGR8888:
        /* Little-endian memory bytes: R, G, B, A/X */
        rgb[0] = px[0];
        rgb[1] = px[1];
        rgb[2] = px[2];
        return true;
    case WL_SHM_FORMAT_BGRX8888:
    case WL_SHM_FORMAT_BGRA8888:
        /* Little-endian memory bytes: A/X, R, G, B */
        rgb[0] = px[1];
        rgb[1] = px[2];
        rgb[2] = px[3];
        return true;
    case WL_SHM_FORMAT_RGBX8888:
    case WL_SHM_FORMAT_RGBA8888:
        /* Little-endian memory bytes: A/X, B, G, R */
        rgb[0] = px[3];
        rgb[1] = px[2];
        rgb[2] = px[1];
        return true;
    default:
        return false;
    }
}

static void flip_buffer_rows_inplace(uint8_t *data, uint32_t height, uint32_t stride) {
    if (!data || height < 2 || stride == 0) {
        return;
    }
    uint8_t *tmp = malloc(stride);
    if (!tmp) {
        return;
    }
    for (uint32_t y = 0; y < height / 2; y++) {
        uint8_t *top = data + (size_t)y * stride;
        uint8_t *bot = data + (size_t)(height - 1 - y) * stride;
        memcpy(tmp, top, stride);
        memcpy(top, bot, stride);
        memcpy(bot, tmp, stride);
    }
    free(tmp);
}

static bool convert_buffer_to_xrgb8888_inplace(
    uint8_t *data,
    uint32_t width,
    uint32_t height,
    uint32_t stride,
    uint32_t src_format
) {
    if (format_bytes_per_pixel(src_format) != 4) {
        return false;
    }
    for (uint32_t y = 0; y < height; y++) {
        uint8_t *row = data + (size_t)y * stride;
        for (uint32_t x = 0; x < width; x++) {
            uint8_t *px = row + (size_t)x * 4;
            uint8_t rgb[3];
            if (!unpack_pixel_rgb(src_format, px, rgb)) {
                return false;
            }
            px[0] = rgb[2];
            px[1] = rgb[1];
            px[2] = rgb[0];
            px[3] = 0xFF;
        }
    }
    return true;
}

static void output_effective_logical_geometry(
    const struct output_state *out,
    int32_t *x,
    int32_t *y,
    int32_t *w,
    int32_t *h
) {
    if (out->has_xdg_pos && out->has_xdg_size && out->logical_w > 0 && out->logical_h > 0) {
        *x = out->logical_x;
        *y = out->logical_y;
        *w = out->logical_w;
        *h = out->logical_h;
        return;
    }
    int32_t s = out->scale > 0 ? out->scale : 1;
    int32_t mw = out->mode_w > 0 ? out->mode_w : (int32_t)out->buf_w;
    int32_t mh = out->mode_h > 0 ? out->mode_h : (int32_t)out->buf_h;
    bool rotated =
        out->transform == WL_OUTPUT_TRANSFORM_90 ||
        out->transform == WL_OUTPUT_TRANSFORM_270 ||
        out->transform == WL_OUTPUT_TRANSFORM_FLIPPED_90 ||
        out->transform == WL_OUTPUT_TRANSFORM_FLIPPED_270;
    *x = out->raw_x;
    *y = out->raw_y;
    *w = (rotated ? mh : mw) / s;
    *h = (rotated ? mw : mh) / s;
    if (*w <= 0) {
        *w = 1;
    }
    if (*h <= 0) {
        *h = 1;
    }
}

/*
 * Map normalized display coordinates (u, v) in [0, 1) x [0, 1) to buffer
 * coordinates (bu, bv) in [0, 1) x [0, 1) for a buffer captured with the given
 * wl_output transform.
 */
static void map_display_uv_to_buffer_uv(
    int32_t transform,
    double u,
    double v,
    double *bu,
    double *bv
) {
    switch (transform) {
    case WL_OUTPUT_TRANSFORM_90:
        *bu = 1.0 - v;
        *bv = u;
        break;
    case WL_OUTPUT_TRANSFORM_180:
        *bu = 1.0 - u;
        *bv = 1.0 - v;
        break;
    case WL_OUTPUT_TRANSFORM_270:
        *bu = v;
        *bv = 1.0 - u;
        break;
    case WL_OUTPUT_TRANSFORM_FLIPPED:
        *bu = 1.0 - u;
        *bv = v;
        break;
    case WL_OUTPUT_TRANSFORM_FLIPPED_90:
        *bu = v;
        *bv = u;
        break;
    case WL_OUTPUT_TRANSFORM_FLIPPED_180:
        *bu = u;
        *bv = 1.0 - v;
        break;
    case WL_OUTPUT_TRANSFORM_FLIPPED_270:
        *bu = 1.0 - v;
        *bv = 1.0 - u;
        break;
    case WL_OUTPUT_TRANSFORM_NORMAL:
    default:
        *bu = u;
        *bv = v;
        break;
    }
}

static bool write_cropped_png(
    const struct output_state *outputs,
    size_t output_count,
    const struct region_rect *region,
    const char *output_path
) {
    if (!outputs || output_count == 0 || !region || !output_path ||
        region->width <= 0 || region->height <= 0) {
        return false;
    }

    /* Determine effective scale across all outputs intersecting the region. */
    double max_scale = 0.0;
    const struct output_state *single_match = NULL;
    size_t intersecting_count = 0;

    for (size_t i = 0; i < output_count; i++) {
        const struct output_state *out = &outputs[i];
        if (!out->capture_ready || !out->shm_data || out->buf_w == 0 || out->buf_h == 0) {
            continue;
        }
        int32_t ox, oy, ow, oh;
        output_effective_logical_geometry(out, &ox, &oy, &ow, &oh);
        bool intersects =
            region->x < ox + ow &&
            region->x + region->width > ox &&
            region->y < oy + oh &&
            region->y + region->height > oy;
        if (!intersects) {
            continue;
        }
        intersecting_count++;
        bool rotated =
            out->transform == WL_OUTPUT_TRANSFORM_90 ||
            out->transform == WL_OUTPUT_TRANSFORM_270 ||
            out->transform == WL_OUTPUT_TRANSFORM_FLIPPED_90 ||
            out->transform == WL_OUTPUT_TRANSFORM_FLIPPED_270;
        double disp_w = rotated ? (double)out->buf_h : (double)out->buf_w;
        double disp_h = rotated ? (double)out->buf_w : (double)out->buf_h;
        double sx = disp_w / (double)ow;
        double sy = disp_h / (double)oh;
        double s = sx > sy ? sx : sy;
        if (s > max_scale) {
            max_scale = s;
        }
        if (region->x >= ox &&
            region->y >= oy &&
            region->x + region->width <= ox + ow &&
            region->y + region->height <= oy + oh) {
            single_match = out;
        }
    }

    if (intersecting_count == 0 || max_scale <= 0.0) {
        return false;
    }

    uint32_t dst_w = (uint32_t)llround((double)region->width * max_scale);
    uint32_t dst_h = (uint32_t)llround((double)region->height * max_scale);
    if (dst_w == 0) {
        dst_w = 1;
    }
    if (dst_h == 0) {
        dst_h = 1;
    }

    FILE *fp = fopen(output_path, "wb");
    if (!fp) {
        fprintf(stderr, "%s: failed to open %s: %s\n", APP_NAMESPACE, output_path, strerror(errno));
        return false;
    }

    png_structp png = png_create_write_struct(PNG_LIBPNG_VER_STRING, NULL, NULL, NULL);
    if (!png) {
        fclose(fp);
        return false;
    }
    png_infop info = png_create_info_struct(png);
    if (!info) {
        png_destroy_write_struct(&png, NULL);
        fclose(fp);
        return false;
    }

    uint8_t *row_rgb = malloc((size_t)dst_w * 3);
    if (!row_rgb) {
        png_destroy_write_struct(&png, &info);
        fclose(fp);
        return false;
    }

    if (setjmp(png_jmpbuf(png))) {
        free(row_rgb);
        png_destroy_write_struct(&png, &info);
        fclose(fp);
        return false;
    }

    png_init_io(png, fp);
    png_set_IHDR(
        png,
        info,
        dst_w,
        dst_h,
        8,
        PNG_COLOR_TYPE_RGB,
        PNG_INTERLACE_NONE,
        PNG_COMPRESSION_TYPE_DEFAULT,
        PNG_FILTER_TYPE_DEFAULT
    );
    png_write_info(png, info);

    /* Fast path: selection fully inside one untransformed output with matching scale. */
    bool used_fast_path = false;
    if (single_match && single_match->transform == WL_OUTPUT_TRANSFORM_NORMAL) {
        int32_t ox, oy, ow, oh;
        output_effective_logical_geometry(single_match, &ox, &oy, &ow, &oh);
        double sx = (double)single_match->buf_w / (double)ow;
        double sy = (double)single_match->buf_h / (double)oh;
        if (fabs(sx - max_scale) < 1e-3 && fabs(sy - max_scale) < 1e-3) {
            int64_t x0 = llround((double)(region->x - ox) * sx);
            int64_t y0 = llround((double)(region->y - oy) * sy);
            if (x0 < 0) {
                x0 = 0;
            }
            if (y0 < 0) {
                y0 = 0;
            }
            uint32_t src_w = single_match->buf_w;
            uint32_t src_h = single_match->buf_h;
            uint32_t fmt = single_match->display_format;
            uint32_t bpp = format_bytes_per_pixel(fmt);
            if (bpp > 0) {
                for (uint32_t y = 0; y < dst_h; y++) {
                    int64_t sy_raw = y0 + (int64_t)y;
                    uint32_t sy_px = (uint32_t)(sy_raw < (int64_t)src_h ? sy_raw : (int64_t)src_h - 1);
                    const uint8_t *src_row = single_match->shm_data + (size_t)sy_px * single_match->buf_stride;
                    if (fmt == WL_SHM_FORMAT_BGR888 && x0 + (int64_t)dst_w <= (int64_t)src_w) {
                        memcpy(row_rgb, src_row + (size_t)x0 * 3, (size_t)dst_w * 3);
                    } else {
                        for (uint32_t x = 0; x < dst_w; x++) {
                            int64_t sx_raw = x0 + (int64_t)x;
                            uint32_t sx_px = (uint32_t)(sx_raw < (int64_t)src_w ? sx_raw : (int64_t)src_w - 1);
                            unpack_pixel_rgb(fmt, src_row + (size_t)sx_px * bpp, row_rgb + (size_t)x * 3);
                        }
                    }
                    png_write_row(png, row_rgb);
                }
                used_fast_path = true;
            }
        }
    }

    /* General path: multi-monitor seams, mixed scales, or rotated outputs. */
    if (!used_fast_path) {
        int32_t oxs[MAX_OUTPUTS], oys[MAX_OUTPUTS], ows[MAX_OUTPUTS], ohs[MAX_OUTPUTS];
        for (size_t i = 0; i < output_count; i++) {
            output_effective_logical_geometry(&outputs[i], &oxs[i], &oys[i], &ows[i], &ohs[i]);
        }
        for (uint32_t y = 0; y < dst_h; y++) {
            double ly = (double)region->y + ((double)y + 0.5) / max_scale;
            for (uint32_t x = 0; x < dst_w; x++) {
                double lx = (double)region->x + ((double)x + 0.5) / max_scale;
                uint8_t *dst_px = row_rgb + (size_t)x * 3;
                dst_px[0] = 0;
                dst_px[1] = 0;
                dst_px[2] = 0;

                for (size_t i = 0; i < output_count; i++) {
                    const struct output_state *out = &outputs[i];
                    if (!out->capture_ready || !out->shm_data) {
                        continue;
                    }
                    if (lx >= (double)oxs[i] && lx < (double)(oxs[i] + ows[i]) &&
                        ly >= (double)oys[i] && ly < (double)(oys[i] + ohs[i])) {
                        double u = (lx - (double)oxs[i]) / (double)ows[i];
                        double v = (ly - (double)oys[i]) / (double)ohs[i];
                        double bu, bv;
                        map_display_uv_to_buffer_uv(out->transform, u, v, &bu, &bv);
                        int64_t bx = (int64_t)floor(bu * (double)out->buf_w);
                        int64_t by = (int64_t)floor(bv * (double)out->buf_h);
                        if (bx < 0) bx = 0;
                        if (by < 0) by = 0;
                        if (bx >= (int64_t)out->buf_w) bx = (int64_t)out->buf_w - 1;
                        if (by >= (int64_t)out->buf_h) by = (int64_t)out->buf_h - 1;
                        uint32_t bpp = format_bytes_per_pixel(out->display_format);
                        if (bpp > 0) {
                            const uint8_t *px =
                                out->shm_data + (size_t)by * out->buf_stride + (size_t)bx * bpp;
                            unpack_pixel_rgb(out->display_format, px, dst_px);
                        }
                        break;
                    }
                }
            }
            png_write_row(png, row_rgb);
        }
    }

    png_write_end(png, NULL);
    free(row_rgb);
    png_destroy_write_struct(&png, &info);
    if (fclose(fp) != 0) {
        return false;
    }
    return true;
}

/* ---------------- Wayland protocol listeners ---------------- */

static void shm_handle_format(void *data, struct wl_shm *shm, uint32_t format) {
    (void)shm;
    struct app_state *app = data;
    if (app->shm_format_count < MAX_SHM_FORMATS) {
        app->shm_formats[app->shm_format_count++] = format;
    }
}

static const struct wl_shm_listener shm_listener = {
    .format = shm_handle_format,
};

static void output_handle_geometry(
    void *data,
    struct wl_output *wl_output,
    int32_t x,
    int32_t y,
    int32_t physical_width,
    int32_t physical_height,
    int32_t subpixel,
    const char *make,
    const char *model,
    int32_t transform
) {
    (void)wl_output;
    (void)physical_width;
    (void)physical_height;
    (void)subpixel;
    (void)make;
    (void)model;
    struct output_state *out = data;
    out->raw_x = x;
    out->raw_y = y;
    out->transform = transform;
}

static void output_handle_mode(
    void *data,
    struct wl_output *wl_output,
    uint32_t flags,
    int32_t width,
    int32_t height,
    int32_t refresh
) {
    (void)wl_output;
    (void)refresh;
    struct output_state *out = data;
    if (flags & WL_OUTPUT_MODE_CURRENT) {
        out->mode_w = width;
        out->mode_h = height;
    }
}

static void output_handle_done(void *data, struct wl_output *wl_output) {
    (void)wl_output;
    struct output_state *out = data;
    out->wl_done = true;
}

static void output_handle_scale(void *data, struct wl_output *wl_output, int32_t factor) {
    (void)wl_output;
    struct output_state *out = data;
    out->scale = factor > 0 ? factor : 1;
}

static void output_handle_name(void *data, struct wl_output *wl_output, const char *name) {
    (void)data;
    (void)wl_output;
    (void)name;
}

static void output_handle_description(void *data, struct wl_output *wl_output, const char *desc) {
    (void)data;
    (void)wl_output;
    (void)desc;
}

static const struct wl_output_listener output_listener = {
    .geometry = output_handle_geometry,
    .mode = output_handle_mode,
    .done = output_handle_done,
    .scale = output_handle_scale,
    .name = output_handle_name,
    .description = output_handle_description,
};

static void xdg_output_handle_logical_position(
    void *data,
    struct zxdg_output_v1 *xdg_output,
    int32_t x,
    int32_t y
) {
    (void)xdg_output;
    struct output_state *out = data;
    out->logical_x = x;
    out->logical_y = y;
    out->has_xdg_pos = true;
}

static void xdg_output_handle_logical_size(
    void *data,
    struct zxdg_output_v1 *xdg_output,
    int32_t width,
    int32_t height
) {
    (void)xdg_output;
    struct output_state *out = data;
    out->logical_w = width;
    out->logical_h = height;
    out->has_xdg_size = true;
}

static void xdg_output_handle_done(void *data, struct zxdg_output_v1 *xdg_output) {
    (void)xdg_output;
    struct output_state *out = data;
    out->xdg_done = true;
}

static void xdg_output_handle_name(void *data, struct zxdg_output_v1 *xdg_output, const char *name) {
    (void)data;
    (void)xdg_output;
    (void)name;
}

static void xdg_output_handle_description(void *data, struct zxdg_output_v1 *xdg_output, const char *desc) {
    (void)data;
    (void)xdg_output;
    (void)desc;
}

static const struct zxdg_output_v1_listener xdg_output_listener = {
    .logical_position = xdg_output_handle_logical_position,
    .logical_size = xdg_output_handle_logical_size,
    .done = xdg_output_handle_done,
    .name = xdg_output_handle_name,
    .description = xdg_output_handle_description,
};

/*
 * Validates compositor-advertised wl_shm buffer geometry. Returns true and stores the
 * (non-zero, <= INT32_MAX) pool size in *out_size only if bpp/width/height are non-zero,
 * width * bpp does not overflow, stride >= width * bpp, and stride * height fits in the
 * int32_t size accepted by wl_shm_create_pool.
 */
static bool shm_geometry_ok(uint32_t bpp, uint32_t w, uint32_t h, uint32_t stride, size_t *out_size) {
    if (bpp == 0 || w == 0 || h == 0) {
        return false;
    }
    if (w > UINT32_MAX / bpp || stride < w * bpp) {
        return false;
    }
    if (w > (uint32_t)INT32_MAX || h > (uint32_t)INT32_MAX || stride > (uint32_t)INT32_MAX) {
        return false;
    }
    if ((size_t)stride > (size_t)INT32_MAX / (size_t)h) {
        return false;
    }
    if (out_size) {
        *out_size = (size_t)stride * (size_t)h;
    }
    return true;
}

static void screencopy_issue_copy(struct output_state *out) {
    if (out->copy_sent || !out->has_shm_info || !out->frame || !out->app->shm) {
        return;
    }
    out->copy_sent = true;

    size_t size = 0;
    if (!shm_geometry_ok(format_bytes_per_pixel(out->shm_format),
                         out->buf_w, out->buf_h, out->buf_stride, &size)) {
        out->capture_failed = true;
        return;
    }

    int fd = memfd_create("kanso-screenshot-freeze", MFD_CLOEXEC);
    if (fd < 0) {
        out->capture_failed = true;
        return;
    }
    if (ftruncate(fd, (off_t)size) < 0) {
        close(fd);
        out->capture_failed = true;
        return;
    }
    uint8_t *mapped = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (mapped == MAP_FAILED) {
        close(fd);
        out->capture_failed = true;
        return;
    }

    out->shm_fd = fd;
    out->shm_size = size;
    out->shm_data = mapped;
    out->shm_pool = wl_shm_create_pool(out->app->shm, fd, (int32_t)size);
    if (!out->shm_pool) {
        munmap(mapped, size);
        close(fd);
        out->shm_data = NULL;
        out->shm_size = 0;
        out->shm_fd = -1;
        out->capture_failed = true;
        return;
    }
    out->wl_buffer = wl_shm_pool_create_buffer(
        out->shm_pool,
        0,
        (int32_t)out->buf_w,
        (int32_t)out->buf_h,
        (int32_t)out->buf_stride,
        out->shm_format
    );
    if (!out->wl_buffer) {
        wl_shm_pool_destroy(out->shm_pool);
        out->shm_pool = NULL;
        munmap(mapped, size);
        close(fd);
        out->shm_data = NULL;
        out->shm_size = 0;
        out->shm_fd = -1;
        out->capture_failed = true;
        return;
    }

    zwlr_screencopy_frame_v1_copy(out->frame, out->wl_buffer);
}

static void screencopy_handle_buffer(
    void *data,
    struct zwlr_screencopy_frame_v1 *frame,
    uint32_t format,
    uint32_t width,
    uint32_t height,
    uint32_t stride
) {
    (void)frame;
    struct output_state *out = data;
    if (out->copy_sent) {
        return;
    }
    if (format_bytes_per_pixel(format) == 0) {
        return;
    }
    /* Prefer a format directly supported by wl_shm for zero-copy overlay display. */
    if (out->has_shm_info && shm_supports_format(out->app, out->shm_format)) {
        return;
    }
    out->shm_format = format;
    out->buf_w = width;
    out->buf_h = height;
    out->buf_stride = stride;
    out->has_shm_info = true;

    if (out->app->screencopy_version < 3) {
        screencopy_issue_copy(out);
    }
}

static void screencopy_handle_flags(
    void *data,
    struct zwlr_screencopy_frame_v1 *frame,
    uint32_t flags
) {
    (void)frame;
    struct output_state *out = data;
    out->copy_flags = flags;
}

static void screencopy_handle_ready(
    void *data,
    struct zwlr_screencopy_frame_v1 *frame,
    uint32_t tv_sec_hi,
    uint32_t tv_sec_lo,
    uint32_t tv_nsec
) {
    (void)frame;
    (void)tv_sec_hi;
    (void)tv_sec_lo;
    (void)tv_nsec;
    struct output_state *out = data;

    if (out->copy_flags & ZWLR_SCREENCOPY_FRAME_V1_FLAGS_Y_INVERT) {
        flip_buffer_rows_inplace(out->shm_data, out->buf_h, out->buf_stride);
    }

    if (shm_supports_format(out->app, out->shm_format)) {
        out->display_buffer = out->wl_buffer;
        out->display_format = out->shm_format;
    } else {
        if (!convert_buffer_to_xrgb8888_inplace(
                out->shm_data, out->buf_w, out->buf_h, out->buf_stride, out->shm_format)) {
            out->capture_failed = true;
            return;
        }
        out->display_format = WL_SHM_FORMAT_XRGB8888;
        if (!out->shm_pool) {
            out->capture_failed = true;
            return;
        }
        out->display_buffer = wl_shm_pool_create_buffer(
            out->shm_pool,
            0,
            (int32_t)out->buf_w,
            (int32_t)out->buf_h,
            (int32_t)out->buf_stride,
            WL_SHM_FORMAT_XRGB8888
        );
        if (!out->display_buffer) {
            out->capture_failed = true;
            return;
        }
    }

    out->capture_ready = true;
}

static void screencopy_handle_failed(void *data, struct zwlr_screencopy_frame_v1 *frame) {
    (void)frame;
    struct output_state *out = data;
    out->capture_failed = true;
}

static void screencopy_handle_damage(
    void *data,
    struct zwlr_screencopy_frame_v1 *frame,
    uint32_t x,
    uint32_t y,
    uint32_t width,
    uint32_t height
) {
    (void)data;
    (void)frame;
    (void)x;
    (void)y;
    (void)width;
    (void)height;
}

static void screencopy_handle_linux_dmabuf(
    void *data,
    struct zwlr_screencopy_frame_v1 *frame,
    uint32_t format,
    uint32_t width,
    uint32_t height
) {
    (void)data;
    (void)frame;
    (void)format;
    (void)width;
    (void)height;
}

static void screencopy_handle_buffer_done(void *data, struct zwlr_screencopy_frame_v1 *frame) {
    (void)frame;
    struct output_state *out = data;
    screencopy_issue_copy(out);
}

static const struct zwlr_screencopy_frame_v1_listener screencopy_listener = {
    .buffer = screencopy_handle_buffer,
    .flags = screencopy_handle_flags,
    .ready = screencopy_handle_ready,
    .failed = screencopy_handle_failed,
    .damage = screencopy_handle_damage,
    .linux_dmabuf = screencopy_handle_linux_dmabuf,
    .buffer_done = screencopy_handle_buffer_done,
};

static void frame_cb_handle_done(void *data, struct wl_callback *cb, uint32_t callback_data) {
    (void)callback_data;
    struct output_state *out = data;
    out->frame_presented = true;
    wl_callback_destroy(cb);
    if (out->frame_cb == cb) {
        out->frame_cb = NULL;
    }
}

static const struct wl_callback_listener frame_cb_listener = {
    .done = frame_cb_handle_done,
};

static void layer_surface_handle_configure(
    void *data,
    struct zwlr_layer_surface_v1 *layer_surface,
    uint32_t serial,
    uint32_t width,
    uint32_t height
) {
    struct output_state *out = data;
    zwlr_layer_surface_v1_ack_configure(layer_surface, serial);
    out->configured_w = width;
    out->configured_h = height;

    if (!out->display_buffer || !out->surface) {
        out->configured = true;
        return;
    }

    /* Mark the entire freeze surface opaque so the compositor skips blur/blending. */
    struct wl_region *opaque = wl_compositor_create_region(out->app->compositor);
    if (opaque) {
        wl_region_add(opaque, 0, 0, (int32_t)width, (int32_t)height);
        wl_surface_set_opaque_region(out->surface, opaque);
        wl_region_destroy(opaque);
    }

    if (out->transform != WL_OUTPUT_TRANSFORM_NORMAL) {
        wl_surface_set_buffer_transform(out->surface, out->transform);
    }

    if (out->app->viewporter) {
        if (!out->viewport) {
            out->viewport = wp_viewporter_get_viewport(out->app->viewporter, out->surface);
        }
        if (out->viewport && width > 0 && height > 0) {
            wp_viewport_set_destination(out->viewport, (int32_t)width, (int32_t)height);
        }
    } else if (out->scale > 1) {
        wl_surface_set_buffer_scale(out->surface, out->scale);
    }

    wl_surface_attach(out->surface, out->display_buffer, 0, 0);
    wl_surface_damage_buffer(out->surface, 0, 0, INT32_MAX, INT32_MAX);
    if (!out->configured && !out->frame_cb) {
        out->frame_cb = wl_surface_frame(out->surface);
        wl_callback_add_listener(out->frame_cb, &frame_cb_listener, out);
    }
    wl_surface_commit(out->surface);
    out->configured = true;
}

static void layer_surface_handle_closed(
    void *data,
    struct zwlr_layer_surface_v1 *layer_surface
) {
    (void)data;
    (void)layer_surface;
}

static const struct zwlr_layer_surface_v1_listener layer_surface_listener = {
    .configure = layer_surface_handle_configure,
    .closed = layer_surface_handle_closed,
};

static void registry_handle_global(
    void *data,
    struct wl_registry *registry,
    uint32_t name,
    const char *interface,
    uint32_t version
) {
    struct app_state *app = data;
    if (strcmp(interface, wl_compositor_interface.name) == 0) {
        uint32_t v = version < 4 ? version : 4;
        app->compositor = wl_registry_bind(registry, name, &wl_compositor_interface, v);
    } else if (strcmp(interface, wl_shm_interface.name) == 0) {
        app->shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
        wl_shm_add_listener(app->shm, &shm_listener, app);
    } else if (strcmp(interface, zwlr_layer_shell_v1_interface.name) == 0) {
        uint32_t v = version < 4 ? version : 4;
        app->layer_shell = wl_registry_bind(registry, name, &zwlr_layer_shell_v1_interface, v);
    } else if (strcmp(interface, zwlr_screencopy_manager_v1_interface.name) == 0) {
        uint32_t v = version < 3 ? version : 3;
        app->screencopy_version = v;
        app->screencopy_mgr = wl_registry_bind(registry, name, &zwlr_screencopy_manager_v1_interface, v);
    } else if (strcmp(interface, wp_viewporter_interface.name) == 0) {
        app->viewporter = wl_registry_bind(registry, name, &wp_viewporter_interface, 1);
    } else if (strcmp(interface, zxdg_output_manager_v1_interface.name) == 0) {
        uint32_t v = version < 3 ? version : 3;
        app->xdg_output_mgr = wl_registry_bind(registry, name, &zxdg_output_manager_v1_interface, v);
    } else if (strcmp(interface, wl_output_interface.name) == 0) {
        if (app->output_count < MAX_OUTPUTS) {
            struct output_state *out = &app->outputs[app->output_count++];
            memset(out, 0, sizeof(*out));
            out->app = app;
            out->global_name = name;
            out->scale = 1;
            out->transform = WL_OUTPUT_TRANSFORM_NORMAL;
            out->shm_fd = -1;
            uint32_t v = version < 3 ? version : 3;
            out->wl_output = wl_registry_bind(registry, name, &wl_output_interface, v);
            wl_output_add_listener(out->wl_output, &output_listener, out);
        }
    }
}

static void registry_handle_global_remove(
    void *data,
    struct wl_registry *registry,
    uint32_t name
) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener registry_listener = {
    .global = registry_handle_global,
    .global_remove = registry_handle_global_remove,
};

static void destroy_overlay_surfaces(struct app_state *app) {
    for (size_t i = 0; i < app->output_count; i++) {
        struct output_state *out = &app->outputs[i];
        if (out->frame_cb) {
            wl_callback_destroy(out->frame_cb);
            out->frame_cb = NULL;
        }
        if (out->viewport) {
            wp_viewport_destroy(out->viewport);
            out->viewport = NULL;
        }
        if (out->layer_surface) {
            zwlr_layer_surface_v1_destroy(out->layer_surface);
            out->layer_surface = NULL;
        }
        if (out->surface) {
            wl_surface_destroy(out->surface);
            out->surface = NULL;
        }
    }
    if (app->display) {
        wl_display_flush(app->display);
        wl_display_roundtrip(app->display);
    }
}

static void cleanup_app(struct app_state *app) {
    destroy_overlay_surfaces(app);
    for (size_t i = 0; i < app->output_count; i++) {
        struct output_state *out = &app->outputs[i];
        if (out->frame) {
            zwlr_screencopy_frame_v1_destroy(out->frame);
            out->frame = NULL;
        }
        if (out->display_buffer && out->display_buffer != out->wl_buffer) {
            wl_buffer_destroy(out->display_buffer);
            out->display_buffer = NULL;
        }
        if (out->wl_buffer) {
            wl_buffer_destroy(out->wl_buffer);
            out->wl_buffer = NULL;
        }
        if (out->shm_pool) {
            wl_shm_pool_destroy(out->shm_pool);
            out->shm_pool = NULL;
        }
        if (out->shm_data && out->shm_data != MAP_FAILED) {
            munmap(out->shm_data, out->shm_size);
            out->shm_data = NULL;
        }
        if (out->shm_fd >= 0) {
            close(out->shm_fd);
            out->shm_fd = -1;
        }
        if (out->xdg_output) {
            zxdg_output_v1_destroy(out->xdg_output);
            out->xdg_output = NULL;
        }
        if (out->wl_output) {
            wl_output_destroy(out->wl_output);
            out->wl_output = NULL;
        }
    }
    if (app->xdg_output_mgr) zxdg_output_manager_v1_destroy(app->xdg_output_mgr);
    if (app->viewporter) wp_viewporter_destroy(app->viewporter);
    if (app->screencopy_mgr) zwlr_screencopy_manager_v1_destroy(app->screencopy_mgr);
    if (app->layer_shell) zwlr_layer_shell_v1_destroy(app->layer_shell);
    if (app->shm) wl_shm_destroy(app->shm);
    if (app->compositor) wl_compositor_destroy(app->compositor);
    if (app->registry) wl_registry_destroy(app->registry);
    if (app->display) wl_display_disconnect(app->display);
}

static bool all_captures_finished(const struct app_state *app) {
    for (size_t i = 0; i < app->output_count; i++) {
        if (!app->outputs[i].capture_ready && !app->outputs[i].capture_failed) {
            return false;
        }
        if (app->xdg_output_mgr && !app->outputs[i].xdg_done && !app->outputs[i].wl_done) {
            return false;
        }
    }
    return true;
}

static bool all_overlays_presented(const struct app_state *app) {
    for (size_t i = 0; i < app->output_count; i++) {
        const struct output_state *out = &app->outputs[i];
        if (!out->capture_ready) {
            continue;
        }
        if (!out->configured || !out->frame_presented) {
            return false;
        }
    }
    return true;
}

static int dispatch_with_timeout(struct wl_display *display, int timeout_ms) {
    while (wl_display_prepare_read(display) != 0) {
        if (wl_display_dispatch_pending(display) < 0) {
            return -1;
        }
    }
    if (wl_display_flush(display) < 0 && errno != EAGAIN) {
        wl_display_cancel_read(display);
        return -1;
    }
    struct pollfd pfd = {
        .fd = wl_display_get_fd(display),
        .events = POLLIN,
    };
    int ret = poll(&pfd, 1, timeout_ms);
    if (ret > 0) {
        if (wl_display_read_events(display) < 0) {
            return -1;
        }
        return wl_display_dispatch_pending(display);
    }
    wl_display_cancel_read(display);
    return ret;
}

static int run_frozen_capture(const char *slurp_bin, const char *output_path) {
    if (!getenv("WAYLAND_DISPLAY")) {
        return EXIT_FALLBACK;
    }

    signal(SIGPIPE, SIG_IGN);
    if (pipe2(g_sig_pipe, O_NONBLOCK | O_CLOEXEC) != 0) {
        return EXIT_FALLBACK;
    }
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = handle_term_signal;
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);

    struct app_state app;
    memset(&app, 0, sizeof(app));

    app.display = wl_display_connect(NULL);
    if (!app.display) {
        goto fail_fallback;
    }
    app.registry = wl_display_get_registry(app.display);
    wl_registry_add_listener(app.registry, &registry_listener, &app);
    wl_display_roundtrip(app.display);

    if (!app.compositor || !app.shm || !app.layer_shell || !app.screencopy_mgr || app.output_count == 0) {
        goto fail_fallback;
    }

    /* Request xdg-output geometry AND capture every output simultaneously. */
    for (size_t i = 0; i < app.output_count; i++) {
        struct output_state *out = &app.outputs[i];
        if (app.xdg_output_mgr) {
            out->xdg_output = zxdg_output_manager_v1_get_xdg_output(app.xdg_output_mgr, out->wl_output);
            zxdg_output_v1_add_listener(out->xdg_output, &xdg_output_listener, out);
        }
        out->frame = zwlr_screencopy_manager_v1_capture_output(app.screencopy_mgr, 0, out->wl_output);
        zwlr_screencopy_frame_v1_add_listener(out->frame, &screencopy_listener, out);
    }

    /* Wait for all outputs to finish screencopy into wl_shm buffers. */
    int64_t cap_deadline = monotonic_ms() + 1500;
    while (!all_captures_finished(&app)) {
        int64_t rem = cap_deadline - monotonic_ms();
        if (rem <= 0) {
            break;
        }
        if (dispatch_with_timeout(app.display, (int)rem) < 0) {
            goto fail_fallback;
        }
    }

    size_t ready_count = 0;
    for (size_t i = 0; i < app.output_count; i++) {
        if (app.outputs[i].capture_ready) {
            ready_count++;
        }
    }
    if (ready_count == 0) {
        goto fail_fallback;
    }

    /* Immediately map opaque fullscreen Layer::Overlay freeze surfaces on every output. */
    for (size_t i = 0; i < app.output_count; i++) {
        struct output_state *out = &app.outputs[i];
        if (!out->capture_ready) {
            continue;
        }
        out->surface = wl_compositor_create_surface(app.compositor);
        if (!out->surface) {
            goto fail_fallback;
        }
        out->layer_surface = zwlr_layer_shell_v1_get_layer_surface(
            app.layer_shell,
            out->surface,
            out->wl_output,
            ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY,
            APP_NAMESPACE
        );
        if (!out->layer_surface) {
            goto fail_fallback;
        }
        zwlr_layer_surface_v1_set_anchor(
            out->layer_surface,
            ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP |
            ZWLR_LAYER_SURFACE_V1_ANCHOR_BOTTOM |
            ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT |
            ZWLR_LAYER_SURFACE_V1_ANCHOR_RIGHT
        );
        zwlr_layer_surface_v1_set_size(out->layer_surface, 0, 0);
        zwlr_layer_surface_v1_set_exclusive_zone(out->layer_surface, -1);
        zwlr_layer_surface_v1_set_keyboard_interactivity(
            out->layer_surface,
            ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE
        );
        zwlr_layer_surface_v1_add_listener(out->layer_surface, &layer_surface_listener, out);
        wl_surface_commit(out->surface);
    }

    /* Wait until Wayfire has composited our frozen frame (<= 150ms cap). */
    int64_t present_deadline = monotonic_ms() + 150;
    while (!all_overlays_presented(&app)) {
        int64_t rem = present_deadline - monotonic_ms();
        if (rem <= 0) {
            break;
        }
        if (dispatch_with_timeout(app.display, (int)rem) < 0) {
            goto fail_fallback;
        }
    }

    /* Spawn slurp on top of our frozen Layer::Overlay surfaces. */
    int slurp_pipe[2];
    if (pipe2(slurp_pipe, O_CLOEXEC) != 0) {
        goto fail_fallback;
    }

    pid_t slurp_pid = fork();
    if (slurp_pid < 0) {
        close(slurp_pipe[0]);
        close(slurp_pipe[1]);
        goto fail_fallback;
    }
    if (slurp_pid == 0) {
        close(slurp_pipe[0]);
        if (dup2(slurp_pipe[1], STDOUT_FILENO) < 0) {
            _exit(127);
        }
        close(slurp_pipe[1]);
        int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0) {
            dup2(devnull, STDERR_FILENO);
            close(devnull);
        }
        char *const argv[] = { (char *)slurp_bin, NULL };
        execvp(slurp_bin, argv);
        _exit(127);
    }
    close(slurp_pipe[1]);
    int flags = fcntl(slurp_pipe[0], F_GETFL, 0);
    if (flags >= 0) {
        fcntl(slurp_pipe[0], F_SETFL, flags | O_NONBLOCK);
    }

    char geom_buf[256];
    size_t geom_len = 0;
    bool slurp_eof = false;
    bool aborted = false;

    while (!slurp_eof && !aborted) {
        while (wl_display_prepare_read(app.display) != 0) {
            if (wl_display_dispatch_pending(app.display) < 0) {
                aborted = true;
                break;
            }
        }
        if (aborted) {
            break;
        }
        if (wl_display_flush(app.display) < 0 && errno != EAGAIN) {
            wl_display_cancel_read(app.display);
            aborted = true;
            break;
        }

        struct pollfd pfds[3] = {
            { .fd = wl_display_get_fd(app.display), .events = POLLIN },
            { .fd = slurp_pipe[0], .events = POLLIN },
            { .fd = g_sig_pipe[0], .events = POLLIN },
        };
        int ret = poll(pfds, 3, -1);
        if (ret < 0) {
            wl_display_cancel_read(app.display);
            if (errno == EINTR) {
                continue;
            }
            aborted = true;
            break;
        }

        if (pfds[0].revents & POLLIN) {
            if (wl_display_read_events(app.display) < 0 ||
                wl_display_dispatch_pending(app.display) < 0) {
                aborted = true;
            }
        } else {
            wl_display_cancel_read(app.display);
            if (pfds[0].revents & (POLLERR | POLLHUP)) {
                aborted = true;
            }
        }

        if (pfds[2].revents & POLLIN) {
            aborted = true;
        }

        if (pfds[1].revents & (POLLIN | POLLHUP | POLLERR)) {
            for (;;) {
                char chunk[128];
                ssize_t n = read(slurp_pipe[0], chunk, sizeof(chunk));
                if (n > 0) {
                    size_t copy_n = (size_t)n;
                    if (geom_len + copy_n >= sizeof(geom_buf)) {
                        copy_n = sizeof(geom_buf) - 1 - geom_len;
                    }
                    if (copy_n > 0) {
                        memcpy(geom_buf + geom_len, chunk, copy_n);
                        geom_len += copy_n;
                    }
                } else if (n == 0) {
                    slurp_eof = true;
                    break;
                } else {
                    if (errno == EAGAIN || errno == EWOULDBLOCK) {
                        break;
                    }
                    slurp_eof = true;
                    break;
                }
            }
        }
    }
    geom_buf[geom_len] = '\0';
    close(slurp_pipe[0]);

    if (aborted) {
        kill(slurp_pid, SIGTERM);
    }

    /* Unfreeze the screen IMMEDIATELY before waiting on slurp or encoding the cropped PNG. */
    destroy_overlay_surfaces(&app); /* flushes + roundtrips the display itself */

    int wstatus = 0;
    if (aborted) {
        int64_t kill_deadline = monotonic_ms() + 300;
        bool reaped = false;
        for (;;) {
            pid_t wp = waitpid(slurp_pid, &wstatus, WNOHANG);
            if (wp == slurp_pid) {
                reaped = true;
                break;
            }
            if (wp < 0) {
                if (errno == EINTR) {
                    continue;
                }
                reaped = true;
                break;
            }
            if (monotonic_ms() >= kill_deadline) {
                break;
            }
            struct timespec ts = { .tv_sec = 0, .tv_nsec = 10 * 1000 * 1000L };
            nanosleep(&ts, NULL);
        }
        if (!reaped) {
            kill(slurp_pid, SIGKILL);
            while (waitpid(slurp_pid, &wstatus, 0) < 0 && errno == EINTR) {
            }
        }
    } else {
        while (waitpid(slurp_pid, &wstatus, 0) < 0 && errno == EINTR) {
        }
    }

    int rc = EXIT_OK;
    if (aborted) {
        rc = EXIT_CANCELLED;
    } else if (WIFEXITED(wstatus) && WEXITSTATUS(wstatus) == 127) {
        fprintf(stderr, "%s: failed to execute %s\n", APP_NAMESPACE, slurp_bin);
        rc = EXIT_FALLBACK;
    } else if (!WIFEXITED(wstatus) || WEXITSTATUS(wstatus) != 0) {
        rc = EXIT_CANCELLED;
    } else {
        struct region_rect region;
        if (!parse_slurp_geometry(geom_buf, &region)) {
            rc = EXIT_CANCELLED;
        } else if (!write_cropped_png(app.outputs, app.output_count, &region, output_path)) {
            rc = EXIT_FALLBACK;
        }
    }

    cleanup_app(&app);
    close(g_sig_pipe[0]);
    close(g_sig_pipe[1]);
    g_sig_pipe[0] = g_sig_pipe[1] = -1;
    return rc;

fail_fallback:
    cleanup_app(&app);
    if (g_sig_pipe[0] >= 0) close(g_sig_pipe[0]);
    if (g_sig_pipe[1] >= 0) close(g_sig_pipe[1]);
    g_sig_pipe[0] = g_sig_pipe[1] = -1;
    return EXIT_FALLBACK;
}

/* ---------------- Headless built-in self-test ---------------- */

static int run_selftest(void) {
    struct region_rect r;
    if (!parse_slurp_geometry("10,20 300x200\n", &r) ||
        r.x != 10 || r.y != 20 || r.width != 300 || r.height != 200) {
        fprintf(stderr, "selftest: parse_slurp_geometry basic failed\n");
        return 1;
    }
    if (!parse_slurp_geometry("-400,-12 640x480", &r) ||
        r.x != -400 || r.y != -12 || r.width != 640 || r.height != 480) {
        fprintf(stderr, "selftest: parse_slurp_geometry negative failed\n");
        return 1;
    }
    if (parse_slurp_geometry("10,20 0x100", &r) || parse_slurp_geometry("garbage", &r)) {
        fprintf(stderr, "selftest: parse_slurp_geometry invalid accepted\n");
        return 1;
    }

    /* Pixel unpacking for 24-bit BGR888/RGB888 and 32-bit XRGB8888/XBGR8888 */
    uint8_t px_bgr24[3] = { 30, 20, 10 };     /* R=30, G=20, B=10 */
    uint8_t px_rgb24[3] = { 10, 20, 30 };     /* B=10, G=20, R=30 */
    uint8_t px_xrgb[4] = { 10, 20, 30, 255 }; /* B=10, G=20, R=30 */
    uint8_t px_xbgr[4] = { 30, 20, 10, 255 }; /* R=30, G=20, B=10 */
    uint8_t rgb1[3], rgb2[3], rgb3[3], rgb4[3];
    if (format_bytes_per_pixel(WL_SHM_FORMAT_BGR888) != 3 ||
        format_bytes_per_pixel(WL_SHM_FORMAT_XRGB8888) != 4 ||
        !unpack_pixel_rgb(WL_SHM_FORMAT_XRGB8888, px_xrgb, rgb1) ||
        !unpack_pixel_rgb(WL_SHM_FORMAT_XBGR8888, px_xbgr, rgb2) ||
        !unpack_pixel_rgb(WL_SHM_FORMAT_BGR888, px_bgr24, rgb3) ||
        !unpack_pixel_rgb(WL_SHM_FORMAT_RGB888, px_rgb24, rgb4) ||
        rgb1[0] != 30 || rgb1[1] != 20 || rgb1[2] != 10 ||
        memcmp(rgb1, rgb2, 3) != 0 ||
        memcmp(rgb1, rgb3, 3) != 0 ||
        memcmp(rgb1, rgb4, 3) != 0) {
        fprintf(stderr, "selftest: unpack_pixel_rgb failed\n");
        return 1;
    }

    /* Multi-monitor crop + PNG encoding test (left 4x4 @1x XRGB, right 8x8 @2x XBGR) */
    uint8_t left_buf[4 * 4 * 4];
    uint8_t right_buf[8 * 8 * 4];
    for (uint32_t y = 0; y < 4; y++) {
        for (uint32_t x = 0; x < 4; x++) {
            uint8_t *p = left_buf + (y * 4 + x) * 4;
            p[0] = 100;           /* B */
            p[1] = (uint8_t)(y * 50); /* G */
            p[2] = (uint8_t)(x * 50); /* R */
            p[3] = 255;
        }
    }
    for (uint32_t y = 0; y < 8; y++) {
        for (uint32_t x = 0; x < 8; x++) {
            uint8_t *p = right_buf + (y * 8 + x) * 4;
            p[0] = (uint8_t)(x * 30); /* R */
            p[1] = (uint8_t)(y * 30); /* G */
            p[2] = 200;               /* B */
            p[3] = 255;
        }
    }

    struct output_state outs[2];
    memset(outs, 0, sizeof(outs));
    outs[0].logical_x = -4;
    outs[0].logical_y = 0;
    outs[0].logical_w = 4;
    outs[0].logical_h = 4;
    outs[0].has_xdg_pos = outs[0].has_xdg_size = outs[0].capture_ready = true;
    outs[0].buf_w = 4;
    outs[0].buf_h = 4;
    outs[0].buf_stride = 16;
    outs[0].display_format = WL_SHM_FORMAT_XRGB8888;
    outs[0].shm_data = left_buf;

    outs[1].logical_x = 0;
    outs[1].logical_y = 0;
    outs[1].logical_w = 4;
    outs[1].logical_h = 4;
    outs[1].has_xdg_pos = outs[1].has_xdg_size = outs[1].capture_ready = true;
    outs[1].buf_w = 8;
    outs[1].buf_h = 8;
    outs[1].buf_stride = 32;
    outs[1].display_format = WL_SHM_FORMAT_XBGR8888;
    outs[1].shm_data = right_buf;

    char tmp_path[] = "/tmp/kanso-freeze-selftest-XXXXXX";
    int fd = mkstemp(tmp_path);
    if (fd < 0) {
        fprintf(stderr, "selftest: mkstemp failed\n");
        return 1;
    }
    close(fd);

    /* Region spanning seam [-1, 1) -> logical 2x2 at max_scale=2 -> 4x4 PNG */
    struct region_rect seam = { .x = -1, .y = 1, .width = 2, .height = 2 };
    bool ok = write_cropped_png(outs, 2, &seam, tmp_path);
    struct stat st;
    if (!ok || stat(tmp_path, &st) != 0 || st.st_size < 32) {
        unlink(tmp_path);
        fprintf(stderr, "selftest: write_cropped_png seam failed\n");
        return 1;
    }
    FILE *fp = fopen(tmp_path, "rb");
    uint8_t sig[8] = { 0 };
    if (!fp || fread(sig, 1, 8, fp) != 8 || png_sig_cmp(sig, 0, 8) != 0) {
        if (fp) fclose(fp);
        unlink(tmp_path);
        fprintf(stderr, "selftest: invalid PNG header\n");
        return 1;
    }
    fclose(fp);
    unlink(tmp_path);

    /* SHM buffer geometry validation (compositor-advertised screencopy buffers) */
    size_t shm_size = 0;
    if (!shm_geometry_ok(4, 1920, 1080, 7680, &shm_size) || shm_size != (size_t)7680 * 1080) {
        fprintf(stderr, "selftest: shm_geometry_ok rejected valid geometry\n");
        return 1;
    }
    if (!shm_geometry_ok(3, 5, 3, 16, &shm_size) || shm_size != 48) {
        fprintf(stderr, "selftest: shm_geometry_ok rejected padded 24-bit geometry\n");
        return 1;
    }
    if (!shm_geometry_ok(4, 1, 1, (uint32_t)INT32_MAX, &shm_size) || shm_size != (size_t)INT32_MAX) {
        fprintf(stderr, "selftest: shm_geometry_ok rejected INT32_MAX boundary\n");
        return 1;
    }
    if (shm_geometry_ok(0, 1920, 1080, 7680, &shm_size) ||
        shm_geometry_ok(4, 0, 1080, 7680, &shm_size) ||
        shm_geometry_ok(4, 1920, 0, 7680, &shm_size)) {
        fprintf(stderr, "selftest: shm_geometry_ok accepted zero bpp/width/height\n");
        return 1;
    }
    if (shm_geometry_ok(4, 100, 10, 399, &shm_size) || shm_geometry_ok(4, 1920, 1080, 0, &shm_size)) {
        fprintf(stderr, "selftest: shm_geometry_ok accepted stride < width * bpp\n");
        return 1;
    }
    if (shm_geometry_ok(4, 0x40000000u, 1, UINT32_MAX, &shm_size) ||
        shm_geometry_ok(4, UINT32_MAX, 1, UINT32_MAX, &shm_size)) {
        fprintf(stderr, "selftest: shm_geometry_ok accepted width * bpp overflow\n");
        return 1;
    }
    if (shm_geometry_ok(4, 16384, 32768, 65536, &shm_size) ||
        shm_geometry_ok(4, 1, 2, (uint32_t)INT32_MAX, &shm_size) ||
        shm_geometry_ok(4, 1, 1, (uint32_t)INT32_MAX + 1u, &shm_size)) {
        fprintf(stderr, "selftest: shm_geometry_ok accepted stride * height > INT32_MAX\n");
        return 1;
    }

    printf("[OK] %s: selftest passed\n", APP_NAMESPACE);
    return EXIT_OK;
}

static void print_usage(FILE *stream) {
    fprintf(
        stream,
        "Usage: %s [--output PATH] [--slurp BIN] [--grim BIN] [--check] [--dry-run] [--selftest]\n",
        APP_NAMESPACE
    );
}

int main(int argc, char **argv) {
    const char *output_path = NULL;
    const char *slurp_bin = getenv("KANSO_SLURP_BIN");
    if (!slurp_bin || !*slurp_bin) {
        slurp_bin = "slurp";
    }
    const char *grim_bin = getenv("KANSO_GRIM_BIN");
    if (!grim_bin || !*grim_bin) {
        grim_bin = "grim";
    }
    bool do_check = false;
    bool do_dry_run = false;
    bool do_selftest = false;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--check") == 0) {
            do_check = true;
        } else if (strcmp(argv[i], "--dry-run") == 0) {
            do_dry_run = true;
        } else if (strcmp(argv[i], "--selftest") == 0) {
            do_selftest = true;
        } else if (strcmp(argv[i], "-h") == 0 || strcmp(argv[i], "--help") == 0) {
            print_usage(stdout);
            return EXIT_OK;
        } else if (strcmp(argv[i], "--output") == 0 && i + 1 < argc) {
            output_path = argv[++i];
        } else if (strcmp(argv[i], "--slurp") == 0 && i + 1 < argc) {
            slurp_bin = argv[++i];
        } else if (strcmp(argv[i], "--grim") == 0 && i + 1 < argc) {
            grim_bin = argv[++i];
        } else {
            fprintf(stderr, "%s: unknown or incomplete option: %s\n", APP_NAMESPACE, argv[i]);
            print_usage(stderr);
            return EXIT_USAGE;
        }
    }

    if (do_selftest) {
        return run_selftest();
    }

    if (do_check) {
        printf("[OK] %s: namespace=%s (native zero-copy)\n", APP_NAMESPACE, APP_NAMESPACE);
        return EXIT_OK;
    }

    if (do_dry_run) {
        printf(
            "[DRY-RUN] %s: slurp=%s grim=%s output=%s namespace=%s\n",
            APP_NAMESPACE,
            slurp_bin,
            grim_bin,
            output_path ? output_path : "(unset)",
            APP_NAMESPACE
        );
        return EXIT_OK;
    }

    if (!output_path || !*output_path) {
        fprintf(stderr, "%s: --output is required\n", APP_NAMESPACE);
        return EXIT_USAGE;
    }

    return run_frozen_capture(slurp_bin, output_path);
}
