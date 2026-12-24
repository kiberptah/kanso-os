#pragma once

#include <stdbool.h>
#include <wayland-client.h>
#include "ext-foreign-toplevel-list-v1.h"
#include "ext-image-capture-source-v1.h"
#include "ext-image-copy-capture-v1.h"

typedef struct ext_image_copy_capture_session_v1 Session;
typedef struct ext_image_copy_capture_frame_v1 Frame;

struct connection {
    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_shm *shm;
    struct zwp_linux_dmabuf_v1 *dmabuf;
    struct ext_image_copy_capture_manager_v1 *manager;
};

void discover(struct connection *connection, const char *mode);
void list_targets(void);
void release_targets(void);
Session *start_session(bool window, const char *id, bool cursor);
