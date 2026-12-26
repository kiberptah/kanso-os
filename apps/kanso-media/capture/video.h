#pragma once
#include "capture.h"
#include <sys/types.h>
#include <libavutil/pixfmt.h>

// Capture formats are advertised per session and may change after a resize.
struct dma_caps {
    dev_t device;
    uint32_t format;
    uint64_t modifiers[64];
    unsigned count;
};

void video_init(int width, int height, int fps);
struct wl_buffer *video_buffer(struct connection *server, const struct dma_caps *caps, int w, int h);
void video_release_buffer(void);
bool video_import(void);
bool video_crop(unsigned x, unsigned y, unsigned w, unsigned h, uint32_t *canvas);
bool video_convert(const uint8_t *pixels, int w, int h, int stride, enum AVPixelFormat format);
void video_submit(uint32_t *pixels, int64_t tick, bool changed);
void video_close(void);
struct wl_buffer *video_current_buffer(void);
void video_progress(void);
bool video_probe(const char *node);
void video_prepare_shm(int *width, int *height, int *fps);
