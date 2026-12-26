// One private Wayland connection and one source per encoder process.
#define _GNU_SOURCE
#include "video.h"
#include <drm_fourcc.h>

#include <err.h>
#include <errno.h>
#include <libswscale/swscale.h>
#include <png.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

struct constraints {
    struct dma_caps dma;
    int width, height, stride;
    uint32_t format;
    enum AVPixelFormat pixels;
};

static struct connection server;
static struct constraints pending = {.pixels = AV_PIX_FMT_NONE}, current, active;
static struct wl_buffer *buffer;
static uint8_t *mapping;
static Frame *in_flight;
static int width, height, fps;
static struct { unsigned x, y, w, h, screen_w, screen_h; } crop;
static uint32_t transform;
static uint32_t *canvas, *scratch;
static bool have_image, still, encoded, changed, damaged, fresh, disable_dma;
static SwsContext *scaler;
static volatile sig_atomic_t stopping;

static void stop_after_frame(int signal_number) {
    stopping = 1;
}

static int dimension(const char *s, int max) {
    char *end;
    long n = strtol(s, &end, 10);
    if (*end || n < 1 || n > max) errx(2, "expected a number from 1 to %d", max);
    return n;
}

static void size(void *data, Session *session, uint32_t w, uint32_t h) {
    if (!w || !h || w > 16384 || h > 16384) errx(1, "invalid source size %ux%u", w, h);
    pending.width = w;
    pending.height = h;
}

static void shm_format(void *data, Session *session, uint32_t format) {
    if (pending.pixels != AV_PIX_FMT_NONE) return;
    switch (format) {
    // wl_shm formats are specified as little-endian packed integers.
    case WL_SHM_FORMAT_BGR888:
        pending.pixels = AV_PIX_FMT_RGB24;
        break;
    case WL_SHM_FORMAT_RGB888:
        pending.pixels = AV_PIX_FMT_BGR24;
        break;
    case WL_SHM_FORMAT_ARGB8888:
    case WL_SHM_FORMAT_XRGB8888:
        pending.pixels = AV_PIX_FMT_BGRA;
        break;
    case WL_SHM_FORMAT_ABGR8888:
    case WL_SHM_FORMAT_XBGR8888:
        pending.pixels = AV_PIX_FMT_RGBA;
        break;
    case WL_SHM_FORMAT_ARGB2101010:
    case WL_SHM_FORMAT_XRGB2101010:
        pending.pixels = AV_PIX_FMT_X2RGB10LE;
        break;
    case WL_SHM_FORMAT_ABGR2101010:
    case WL_SHM_FORMAT_XBGR2101010:
        pending.pixels = AV_PIX_FMT_X2BGR10LE;
        break;
    default:
        return;
    }
    pending.format = format;
}

static void dmabuf_device(void *data, Session *session, struct wl_array *device) {
    if (device->size == sizeof(dev_t)) memcpy(&pending.dma.device, device->data, sizeof(dev_t));
}
static void dmabuf_format(void *data, Session *session, uint32_t format, struct wl_array *modifiers) {
    if (format != DRM_FORMAT_XRGB8888 && format != DRM_FORMAT_ARGB8888) return;
    if (pending.dma.count || modifiers->size > sizeof(pending.dma.modifiers)) return;
    pending.dma.format = format;
    pending.dma.count = modifiers->size / sizeof(uint64_t);
    if (modifiers->size) memcpy(pending.dma.modifiers, modifiers->data, modifiers->size);
}

static void constraints_done(void *data, Session *session) {
    if (pending.pixels == AV_PIX_FMT_NONE || !pending.width || !pending.height)
        errx(1, "capture source did not offer a supported shared memory format");
    bool packed24 = pending.pixels == AV_PIX_FMT_RGB24 || pending.pixels == AV_PIX_FMT_BGR24;
    pending.stride = pending.width * (packed24 ? 3 : 4);
    current = pending;
    pending = (struct constraints){.pixels = AV_PIX_FMT_NONE};
}

static void stopped(void *data, Session *session) { errx(1, "capture session stopped"); }

static const struct ext_image_copy_capture_session_v1_listener session_events = {
    .buffer_size = size, .shm_format = shm_format, .dmabuf_device = dmabuf_device,
    .dmabuf_format = dmabuf_format, .done = constraints_done, .stopped = stopped,
};

static size_t allocation(struct constraints c) {
    // Leave padding for vectorized scaler reads on the final row.
    return (size_t)c.width * c.height * 4 + 64;
}

// A resize can be announced while a frame is still using the previous size.
// Replace the buffer only when requesting the next frame.
static void drop_buffer(void) {
    if (mapping) {
        wl_buffer_destroy(buffer);
        munmap(mapping, allocation(active));
    } else video_release_buffer();
    buffer = NULL;
    mapping = NULL;
}
static void ensure_buffer(void) {
    if (buffer) {
        if (active.width == current.width && active.height == current.height &&
            active.format == current.format && !memcmp(&active.dma, &current.dma, sizeof(active.dma))) return;
        drop_buffer();
    }
    active = current;
    fresh = true;
    if (encoded && crop.w) video_prepare_shm(&width, &height, &fps);
    if (encoded && !disable_dma) {
        buffer = video_buffer(&server, &active.dma, active.width, active.height);
        if (buffer) return;
    }
    if (encoded) video_prepare_shm(&width, &height, &fps);
    size_t bytes = allocation(active);
    int fd = memfd_create("kanso-media-frame", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, bytes) < 0) err(1, "allocate frame buffer");
    mapping = mmap(NULL, bytes, PROT_READ, MAP_SHARED, fd, 0);
    if (mapping == MAP_FAILED) err(1, "map frame buffer");
    struct wl_shm_pool *pool = wl_shm_create_pool(server.shm, fd, bytes);
    close(fd);
    buffer = wl_shm_pool_create_buffer(pool, 0, active.width, active.height,
                                       active.stride, active.format);
    wl_shm_pool_destroy(pool);
}

static void frame_transform(void *data, Frame *frame, uint32_t value) {
    if (value > WL_OUTPUT_TRANSFORM_FLIPPED_270) errx(1, "unsupported display transform");
    if (value != transform) damaged = true;
    transform = value;
}

static void damage(void *d, Frame *frame, int x, int y, int w, int h) { damaged = true; }
static void presented(void *d, Frame *frame, uint32_t hi, uint32_t lo, uint32_t ns) {}

static void compose(void) {
    // Scale in buffer orientation first, then restore the display orientation.
    int w = transform % 2 ? height : width;
    int h = transform % 2 ? width : height;
    if (w * active.height > h * active.width)
        w = (h * active.width + active.height / 2) / active.height;
    else
        h = (w * active.height + active.width / 2) / active.width;
    if (!w) w = 1;
    if (!h) h = 1;

    bool direct = !transform && w == width && h == height;
    if (!direct && !scratch) {
        scratch = malloc((size_t)width * height * 4 + 64);
        if (!scratch) err(1, "allocate scaled image");
    }
    const uint8_t *in[4] = {mapping};
    uint8_t *out[4] = {(uint8_t *)(direct ? canvas : scratch)};
    int strides_in[4] = {active.stride};
    int strides_out[4] = {w * 4};
    scaler = sws_getCachedContext(scaler, active.width, active.height, active.pixels,
                                  w, h, AV_PIX_FMT_BGRA, SWS_FAST_BILINEAR, NULL, NULL, NULL);
    if (!scaler || sws_scale(scaler, in, strides_in, 0, active.height, out, strides_out) != h)
        errx(1, "could not scale frame");

    if (!direct) {
        int dw = transform % 2 ? h : w;
        int dh = transform % 2 ? w : h;
        int x0 = (width - dw) / 2;
        int y0 = (height - dh) / 2;
        memset(canvas, 0, (size_t)width * height * 4);
        // The transformed top left, horizontal increment and vertical increment.
        int start[] = {0, w-1, w*h-1, w*(h-1), w-1, 0, w*(h-1), w*h-1};
        int dx[] = {1, w, -1, -w, -1, w, 1, -w};
        int dy[] = {w, -1, -w, 1, w, 1, -w, -1};
        for (int y = 0; y < dh; ++y) {
            int row = start[transform] + y * dy[transform];
            uint32_t *dest = canvas + (y0+y) * width + x0;
            for (int x = 0; x < dw; ++x)
                dest[x] = scratch[row + x * dx[transform]];
        }
    }
    // Composite premultiplied window pixels on black. XRGB padding is undefined.
    for (int i = 0; i < width * height; ++i) canvas[i] |= 0xff000000u;
}

static void ready(void *data, Frame *frame) {
    ext_image_copy_capture_frame_v1_destroy(frame);
    in_flight = NULL;
    if (still) {
        width = active.width;
        height = active.height;
        canvas = malloc(allocation(active));
        if (!canvas) err(1, "allocate screenshot");
    }
    if (fresh || damaged || !encoded) {
        if (crop.w && (transform || active.width != (int)crop.screen_w || active.height != (int)crop.screen_h))
            errx(1, "display changed or rotated during region capture");
        if (mapping) {
            if (crop.w) {
                const uint8_t *in[4] = {mapping + crop.y * active.stride +
                                        crop.x * (active.stride / active.width)};
                int strides[4] = {active.stride};
                uint8_t *out[4] = {(uint8_t *)canvas};
                int pitch[4] = {width * 4};
                scaler = sws_getCachedContext(scaler, crop.w, crop.h, active.pixels, width, height,
                                              AV_PIX_FMT_BGRA, SWS_BILINEAR, NULL, NULL, NULL);
                if (!scaler || sws_scale(scaler, in, strides, 0, crop.h, out, pitch) != height)
                    errx(1, "could not crop frame");
            } else if (!encoded || transform || !video_convert(mapping, active.width, active.height,
                                                         active.stride, active.pixels))
                compose();
        } else if (crop.w ? !video_crop(crop.x, crop.y, crop.w, crop.h, canvas)
                          : transform || !video_import()) {
            disable_dma = true;
            drop_buffer();
            return;
        }
        changed = true;
    }
    fresh = false;
    have_image = true;
}

static void failed(void *data, Frame *frame, uint32_t reason) {
    ext_image_copy_capture_frame_v1_destroy(frame);
    in_flight = NULL;
    if (!mapping) {
        disable_dma = true;
        drop_buffer();
        return;
    }
    if (reason != EXT_IMAGE_COPY_CAPTURE_FRAME_V1_FAILURE_REASON_BUFFER_CONSTRAINTS)
        errx(1, "capture failed (reason %u)", reason);
}

static const struct ext_image_copy_capture_frame_v1_listener frame_events = {
    .transform = frame_transform, .damage = damage, .presentation_time = presented,
    .ready = ready, .failed = failed,
};

static void request_frame(Session *session) {
    if (in_flight || !current.width) return;
    ensure_buffer();
    struct wl_buffer *previous = buffer;
    if (!mapping) buffer = video_current_buffer();
    in_flight = ext_image_copy_capture_session_v1_create_frame(session);
    ext_image_copy_capture_frame_v1_add_listener(in_flight, &frame_events, NULL);
    ext_image_copy_capture_frame_v1_attach_buffer(in_flight, buffer);
    damaged = false;
    if (fresh || buffer != previous)
        ext_image_copy_capture_frame_v1_damage_buffer(in_flight, 0, 0, active.width, active.height);
    ext_image_copy_capture_frame_v1_capture(in_flight);
}

static int64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static void stream(Session *session) {
    int64_t deadline = 0, tick = 0, last = -1;
    struct pollfd fd = {.fd = wl_display_get_fd(server.display)};
    ext_image_copy_capture_session_v1_add_listener(session, &session_events, NULL);
    while (!stopping) {
        // Compositors may wait indefinitely for damage. Repeat the last
        // completed image on the output clock without reading a busy buffer.
        if (!deadline && have_image) {
            alarm(0);
            if (still) {
                png_image image = {.version = PNG_IMAGE_VERSION, .format = PNG_FORMAT_BGRA,
                                   .width = width, .height = height};
                if (!png_image_write_to_stdio(&image, stdout, 0, canvas, 0, NULL))
                    errx(1, "encode screenshot: %s", image.message);
                return;
            }
            deadline = now_ns();
        }
        if (deadline && now_ns() >= deadline) {
            if (encoded) {
                // Keep a keyframe and the last tick of each second. Interior
                // duplicates need only their timestamps, not another encode.
                if (changed || tick % fps == 0 || tick % fps == fps - 1) {
                    video_submit(canvas, tick, changed);
                    last = tick;
                    changed = false;
                }
                tick++;
            } else if (fwrite(canvas, 4, width * height, stdout) != (size_t)width * height)
                err(1, "write video frame");
            if (stopping) break;
            deadline += 1000000000 / fps;
            request_frame(session);
        } else if (!have_image) {
            request_frame(session);
        }

        fd.events = POLLIN;
        if (wl_display_flush(server.display) < 0) {
            if (errno != EAGAIN) err(1, "flush Wayland requests");
            fd.events |= POLLOUT;
        }
        video_progress();
        int64_t wait = deadline ? deadline - now_ns() : 0;
        struct timespec timeout = {0, wait > 0 ? wait : 0};
        int rc = ppoll(&fd, 1, deadline ? &timeout : NULL, NULL);
        if (stopping) break;
        if (rc < 0) err(1, "poll compositor");
        if (fd.revents & (POLLERR | POLLHUP | POLLNVAL)) errx(1, "Wayland connection closed");
        if ((fd.revents & POLLIN) && wl_display_dispatch(server.display) < 0)
            err(1, "dispatch Wayland events");
    }
    if (encoded && last >= 0 && last < tick - 1) video_submit(canvas, tick - 1, false);
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "probe")) {
        alarm(5);
        return video_probe(argv[2]) ? 0 : 1;
    }
    bool list = argc == 2 && !strcmp(argv[1], "list");
    still = argc == 3 && !strcmp(argv[1], "still") && argv[2][0];
    if (!list && !still) {
        if ((argc != 6 && argc != 7) || (strcmp(argv[1], "window") && strcmp(argv[1], "output")) ||
            !argv[2][0] || (argc == 7 && strcmp(argv[6], "cursor")))
            errx(2, "usage: %s list | still ID | (window ID | output NAME) WIDTH HEIGHT FPS [cursor]", argv[0]);
        // A partial raw frame corrupts FFmpeg's final packet. Let an in-flight
        // write finish before closing stdout. The parent bounds the grace time.
        struct sigaction action = {.sa_handler = stop_after_frame, .sa_flags = SA_RESTART};
        sigemptyset(&action.sa_mask);
        if (sigaction(SIGTERM, &action, NULL) < 0) err(1, "install stop handler");
        width = dimension(argv[3], 8192);
        height = dimension(argv[4], 8192);
        fps = dimension(argv[5], 240);
    }
    alarm(5);
    discover(&server, still ? "window" : argv[1]);
    if (list) {
        list_targets();
        release_targets();
        return fflush(stdout) == 0 ? 0 : 1;
    }
    if (!still) {
        canvas = malloc((size_t)width * height * 4 + 64);
        if (!canvas) err(1, "allocate video frame");
        setvbuf(stdout, NULL, _IONBF, 0);
    }
    const char *mode = getenv("KANSO_MEDIA_ENCODE");
    encoded = !still && mode && (!strcmp(mode, "replay") || !strcmp(mode, "record"));
    const char *area = getenv("KANSO_MEDIA_CROP");
    if (area) {
        if (sscanf(area, "%u,%u,%u,%u,%u,%u", &crop.x, &crop.y, &crop.w, &crop.h,
                   &crop.screen_w, &crop.screen_h) != 6 || !crop.w || !crop.h ||
            crop.screen_w > 16384 || crop.screen_h > 16384 ||
            crop.w > crop.screen_w || crop.h > crop.screen_h ||
            crop.x > crop.screen_w - crop.w || crop.y > crop.screen_h - crop.h)
            errx(2, "invalid capture region");
    }
    if (encoded) video_init(width, height, fps);
    Session *session = start_session(still || !strcmp(argv[1], "window"), argv[2], argc == 7);
    stream(session);
    if (in_flight) ext_image_copy_capture_frame_v1_destroy(in_flight);
    ext_image_copy_capture_session_v1_destroy(session);
    if (buffer) drop_buffer();
    if (encoded) video_close();
    sws_free_context(&scaler);
    free(scratch);
    free(canvas);
    release_targets();
    return fflush(stdout) == 0 ? 0 : 1;
}
