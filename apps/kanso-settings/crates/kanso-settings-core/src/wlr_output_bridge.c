#include "wlr_output_bridge.h"
#include "wlr-output-management-unstable-v1.h"

#include <dirent.h>
#include <fcntl.h>
#include <math.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xf86drmMode.h>

static void set_err(char *buf, size_t len, const char *msg) {
    if (!buf || len == 0) {
        return;
    }
    snprintf(buf, len, "%s", msg ? msg : "unknown error");
}

static char *dup_str(const char *s) {
    if (!s) {
        return NULL;
    }
    size_t n = strlen(s) + 1;
    char *copy = (char *)malloc(n);
    if (copy) {
        memcpy(copy, s, n);
    }
    return copy;
}

typedef struct internal_mode {
    struct zwlr_output_mode_v1 *proxy;
    int32_t width;
    int32_t height;
    int32_t refresh_mhz;
    int32_t preferred;
    bool finished;
    struct internal_mode *next;
} internal_mode_t;

typedef struct internal_head {
    struct zwlr_output_head_v1 *proxy;
    char *name;
    char *description;
    char *make;
    char *model;
    char *serial_number;
    int32_t physical_width_mm;
    int32_t physical_height_mm;
    int32_t enabled;
    int32_t x;
    int32_t y;
    int32_t transform;
    double scale;
    int32_t adaptive_sync;
    struct zwlr_output_mode_v1 *current_mode_proxy;
    internal_mode_t *modes;
    bool finished;
    struct internal_head *next;
} internal_head_t;

typedef struct bridge_ctx {
    struct wl_display *display;
    struct wl_registry *registry;
    struct zwlr_output_manager_v1 *manager;
    uint32_t manager_version;
    uint32_t serial;
    bool has_done;
    bool manager_finished;
    internal_head_t *heads;
} bridge_ctx_t;

typedef enum apply_result {
    APPLY_PENDING = 0,
    APPLY_SUCCEEDED = 1,
    APPLY_FAILED = 2,
    APPLY_CANCELLED = 3,
} apply_result_t;

static void mode_handle_size(
    void *data,
    struct zwlr_output_mode_v1 *mode,
    int32_t width,
    int32_t height
) {
    internal_mode_t *m = (internal_mode_t *)data;
    m->width = width;
    m->height = height;
}

static void mode_handle_refresh(
    void *data,
    struct zwlr_output_mode_v1 *mode,
    int32_t refresh
) {
    internal_mode_t *m = (internal_mode_t *)data;
    m->refresh_mhz = refresh;
}

static void mode_handle_preferred(void *data, struct zwlr_output_mode_v1 *mode) {
    internal_mode_t *m = (internal_mode_t *)data;
    m->preferred = 1;
}

static void mode_handle_finished(void *data, struct zwlr_output_mode_v1 *mode) {
    internal_mode_t *m = (internal_mode_t *)data;
    m->finished = true;
}

static const struct zwlr_output_mode_v1_listener mode_listener = {
    .size = mode_handle_size,
    .refresh = mode_handle_refresh,
    .preferred = mode_handle_preferred,
    .finished = mode_handle_finished,
};

static void head_handle_name(
    void *data,
    struct zwlr_output_head_v1 *head,
    const char *name
) {
    internal_head_t *h = (internal_head_t *)data;
    free(h->name);
    h->name = dup_str(name);
}

static void head_handle_description(
    void *data,
    struct zwlr_output_head_v1 *head,
    const char *description
) {
    internal_head_t *h = (internal_head_t *)data;
    free(h->description);
    h->description = dup_str(description);
}

static void head_handle_physical_size(
    void *data,
    struct zwlr_output_head_v1 *head,
    int32_t width,
    int32_t height
) {
    internal_head_t *h = (internal_head_t *)data;
    h->physical_width_mm = width;
    h->physical_height_mm = height;
}

static void head_handle_mode(
    void *data,
    struct zwlr_output_head_v1 *head,
    struct zwlr_output_mode_v1 *mode_proxy
) {
    internal_head_t *h = (internal_head_t *)data;
    internal_mode_t *m = (internal_mode_t *)calloc(1, sizeof(*m));
    if (!m) {
        return;
    }
    m->proxy = mode_proxy;
    zwlr_output_mode_v1_add_listener(mode_proxy, &mode_listener, m);

    /* Append at tail to preserve compositor mode order. */
    if (!h->modes) {
        h->modes = m;
    } else {
        internal_mode_t *cur = h->modes;
        while (cur->next) {
            cur = cur->next;
        }
        cur->next = m;
    }
}

static void head_handle_enabled(
    void *data,
    struct zwlr_output_head_v1 *head,
    int32_t enabled
) {
    internal_head_t *h = (internal_head_t *)data;
    h->enabled = enabled ? 1 : 0;
}

static void head_handle_current_mode(
    void *data,
    struct zwlr_output_head_v1 *head,
    struct zwlr_output_mode_v1 *mode_proxy
) {
    internal_head_t *h = (internal_head_t *)data;
    h->current_mode_proxy = mode_proxy;
}

static void head_handle_position(
    void *data,
    struct zwlr_output_head_v1 *head,
    int32_t x,
    int32_t y
) {
    internal_head_t *h = (internal_head_t *)data;
    h->x = x;
    h->y = y;
}

static void head_handle_transform(
    void *data,
    struct zwlr_output_head_v1 *head,
    int32_t transform
) {
    internal_head_t *h = (internal_head_t *)data;
    h->transform = transform;
}

static void head_handle_scale(
    void *data,
    struct zwlr_output_head_v1 *head,
    wl_fixed_t scale
) {
    internal_head_t *h = (internal_head_t *)data;
    h->scale = wl_fixed_to_double(scale);
}

static void head_handle_finished(void *data, struct zwlr_output_head_v1 *head) {
    internal_head_t *h = (internal_head_t *)data;
    h->finished = true;
}

static void head_handle_make(
    void *data,
    struct zwlr_output_head_v1 *head,
    const char *make
) {
    internal_head_t *h = (internal_head_t *)data;
    free(h->make);
    h->make = dup_str(make);
}

static void head_handle_model(
    void *data,
    struct zwlr_output_head_v1 *head,
    const char *model
) {
    internal_head_t *h = (internal_head_t *)data;
    free(h->model);
    h->model = dup_str(model);
}

static void head_handle_serial_number(
    void *data,
    struct zwlr_output_head_v1 *head,
    const char *serial_number
) {
    internal_head_t *h = (internal_head_t *)data;
    free(h->serial_number);
    h->serial_number = dup_str(serial_number);
}

static void head_handle_adaptive_sync(
    void *data,
    struct zwlr_output_head_v1 *head,
    uint32_t state
) {
    internal_head_t *h = (internal_head_t *)data;
    h->adaptive_sync = (state == ZWLR_OUTPUT_HEAD_V1_ADAPTIVE_SYNC_STATE_ENABLED) ? 1 : 0;
}

static const struct zwlr_output_head_v1_listener head_listener = {
    .name = head_handle_name,
    .description = head_handle_description,
    .physical_size = head_handle_physical_size,
    .mode = head_handle_mode,
    .enabled = head_handle_enabled,
    .current_mode = head_handle_current_mode,
    .position = head_handle_position,
    .transform = head_handle_transform,
    .scale = head_handle_scale,
    .finished = head_handle_finished,
    .make = head_handle_make,
    .model = head_handle_model,
    .serial_number = head_handle_serial_number,
    .adaptive_sync = head_handle_adaptive_sync,
};

static void manager_handle_head(
    void *data,
    struct zwlr_output_manager_v1 *manager,
    struct zwlr_output_head_v1 *head_proxy
) {
    bridge_ctx_t *ctx = (bridge_ctx_t *)data;
    internal_head_t *h = (internal_head_t *)calloc(1, sizeof(*h));
    if (!h) {
        return;
    }
    h->proxy = head_proxy;
    h->scale = 1.0;
    zwlr_output_head_v1_add_listener(head_proxy, &head_listener, h);

    if (!ctx->heads) {
        ctx->heads = h;
    } else {
        internal_head_t *cur = ctx->heads;
        while (cur->next) {
            cur = cur->next;
        }
        cur->next = h;
    }
}

static void manager_handle_done(
    void *data,
    struct zwlr_output_manager_v1 *manager,
    uint32_t serial
) {
    bridge_ctx_t *ctx = (bridge_ctx_t *)data;
    ctx->serial = serial;
    ctx->has_done = true;
}

static void manager_handle_finished(
    void *data,
    struct zwlr_output_manager_v1 *manager
) {
    bridge_ctx_t *ctx = (bridge_ctx_t *)data;
    ctx->manager_finished = true;
}

static const struct zwlr_output_manager_v1_listener manager_listener = {
    .head = manager_handle_head,
    .done = manager_handle_done,
    .finished = manager_handle_finished,
};

static void registry_handle_global(
    void *data,
    struct wl_registry *registry,
    uint32_t name,
    const char *interface,
    uint32_t version
) {
    bridge_ctx_t *ctx = (bridge_ctx_t *)data;
    if (strcmp(interface, zwlr_output_manager_v1_interface.name) == 0 && !ctx->manager) {
        uint32_t bind_ver = version < 4 ? version : 4;
        ctx->manager_version = bind_ver;
        ctx->manager = (struct zwlr_output_manager_v1 *)wl_registry_bind(
            registry, name, &zwlr_output_manager_v1_interface, bind_ver
        );
        if (ctx->manager) {
            zwlr_output_manager_v1_add_listener(ctx->manager, &manager_listener, ctx);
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

static void config_handle_succeeded(
    void *data,
    struct zwlr_output_configuration_v1 *config
) {
    apply_result_t *res = (apply_result_t *)data;
    *res = APPLY_SUCCEEDED;
}

static void config_handle_failed(
    void *data,
    struct zwlr_output_configuration_v1 *config
) {
    apply_result_t *res = (apply_result_t *)data;
    *res = APPLY_FAILED;
}

static void config_handle_cancelled(
    void *data,
    struct zwlr_output_configuration_v1 *config
) {
    apply_result_t *res = (apply_result_t *)data;
    *res = APPLY_CANCELLED;
}

static const struct zwlr_output_configuration_v1_listener config_listener = {
    .succeeded = config_handle_succeeded,
    .failed = config_handle_failed,
    .cancelled = config_handle_cancelled,
};

static void cleanup_ctx(bridge_ctx_t *ctx) {
    if (ctx->manager && !ctx->manager_finished) {
        zwlr_output_manager_v1_stop(ctx->manager);
        if (ctx->display) {
            wl_display_roundtrip(ctx->display);
        }
    }

    internal_head_t *h = ctx->heads;
    while (h) {
        internal_head_t *next_h = h->next;
        internal_mode_t *m = h->modes;
        while (m) {
            internal_mode_t *next_m = m->next;
            if (m->proxy) {
                if (ctx->manager_version >= 3) {
                    zwlr_output_mode_v1_release(m->proxy);
                } else {
                    zwlr_output_mode_v1_destroy(m->proxy);
                }
            }
            free(m);
            m = next_m;
        }
        if (h->proxy) {
            if (ctx->manager_version >= 3) {
                zwlr_output_head_v1_release(h->proxy);
            } else {
                zwlr_output_head_v1_destroy(h->proxy);
            }
        }
        free(h->name);
        free(h->description);
        free(h->make);
        free(h->model);
        free(h->serial_number);
        free(h);
        h = next_h;
    }
    ctx->heads = NULL;

    if (ctx->manager) {
        zwlr_output_manager_v1_destroy(ctx->manager);
        ctx->manager = NULL;
    }
    if (ctx->registry) {
        wl_registry_destroy(ctx->registry);
        ctx->registry = NULL;
    }
    if (ctx->display) {
        wl_display_disconnect(ctx->display);
        ctx->display = NULL;
    }
}

static int connect_and_sync(bridge_ctx_t *ctx, char *err_buf, size_t err_len) {
    memset(ctx, 0, sizeof(*ctx));
    ctx->display = wl_display_connect(NULL);
    if (!ctx->display) {
        set_err(err_buf, err_len, "No active Wayland display session (WAYLAND_DISPLAY unavailable)");
        return -1;
    }
    ctx->registry = wl_display_get_registry(ctx->display);
    if (!ctx->registry) {
        set_err(err_buf, err_len, "Failed to obtain Wayland global registry");
        cleanup_ctx(ctx);
        return -2;
    }
    wl_registry_add_listener(ctx->registry, &registry_listener, ctx);

    if (wl_display_roundtrip(ctx->display) < 0) {
        set_err(err_buf, err_len, "Wayland registry roundtrip failed");
        cleanup_ctx(ctx);
        return -3;
    }
    if (!ctx->manager) {
        set_err(
            err_buf,
            err_len,
            "Compositor does not expose zwlr_output_manager_v1 (wlr-output-management-unstable-v1)"
        );
        cleanup_ctx(ctx);
        return -4;
    }

    for (int i = 0; i < 16 && !ctx->has_done && !ctx->manager_finished; ++i) {
        if (wl_display_roundtrip(ctx->display) < 0) {
            set_err(err_buf, err_len, "Wayland roundtrip failed while querying outputs");
            cleanup_ctx(ctx);
            return -5;
        }
    }

    if (!ctx->has_done) {
        set_err(err_buf, err_len, "Timed out waiting for compositor output snapshot");
        cleanup_ctx(ctx);
        return -6;
    }
    return 0;
}

/*
 * Query the Linux DRM KMS `vrr_capable` connector property directly (read-only,
 * zero flicker, no root needed). Returns:
 *   1  -> connector reports vrr_capable == 1
 *   0  -> connector matched and reports vrr_capable == 0 (or lacks the property)
 *  -1  -> no matching hardware DRM connector found (e.g. virtual/nested output)
 */
static int32_t probe_drm_vrr_capable(const char *connector_name) {
    if (!connector_name || !connector_name[0]) {
        return -1;
    }
    DIR *dir = opendir("/dev/dri");
    if (!dir) {
        return -1;
    }

    int32_t found = -1;
    struct dirent *ent;
    while ((ent = readdir(dir)) != NULL && found < 0) {
        if (strncmp(ent->d_name, "card", 4) != 0) {
            continue;
        }
        char path[280];
        snprintf(path, sizeof(path), "/dev/dri/%s", ent->d_name);
        int fd = open(path, O_RDONLY | O_CLOEXEC);
        if (fd < 0) {
            continue;
        }
        drmModeRes *res = drmModeGetResources(fd);
        if (!res) {
            close(fd);
            continue;
        }
        for (int i = 0; i < res->count_connectors && found < 0; ++i) {
            drmModeConnector *conn = drmModeGetConnectorCurrent(fd, res->connectors[i]);
            if (!conn) {
                continue;
            }
            const char *type_name = drmModeGetConnectorTypeName(conn->connector_type);
            if (type_name) {
                char full_name[64];
                snprintf(full_name, sizeof(full_name), "%s-%u", type_name, conn->connector_type_id);
                if (strcmp(full_name, connector_name) == 0) {
                    found = 0;
                    for (int p = 0; p < conn->count_props; ++p) {
                        drmModePropertyRes *prop = drmModeGetProperty(fd, conn->props[p]);
                        if (prop) {
                            if (strcmp(prop->name, "vrr_capable") == 0) {
                                found = (conn->prop_values[p] != 0) ? 1 : 0;
                            }
                            drmModeFreeProperty(prop);
                        }
                    }
                }
            }
            drmModeFreeConnector(conn);
        }
        drmModeFreeResources(res);
        close(fd);
    }

    closedir(dir);
    return found;
}

static int32_t probe_head_adaptive_sync_support(bridge_ctx_t *ctx, internal_head_t *target) {
    if (!ctx || !ctx->manager || !target || !target->enabled || ctx->manager_version < 4) {
        return 0;
    }
    if (target->adaptive_sync != 0) {
        return 1;
    }
    int32_t drm_vrr = probe_drm_vrr_capable(target->name);
    if (drm_vrr == 0) {
        return 0;
    }

    struct zwlr_output_configuration_v1 *cfg =
        zwlr_output_manager_v1_create_configuration(ctx->manager, ctx->serial);
    if (!cfg) {
        return 0;
    }

    apply_result_t res = APPLY_PENDING;
    zwlr_output_configuration_v1_add_listener(cfg, &config_listener, &res);

    size_t live_count = 0;
    for (internal_head_t *h = ctx->heads; h; h = h->next) {
        if (!h->finished && h->name) {
            live_count++;
        }
    }
    struct zwlr_output_configuration_head_v1 **cfg_heads = NULL;
    size_t cfg_head_count = 0;
    if (live_count > 0) {
        cfg_heads = (struct zwlr_output_configuration_head_v1 **)calloc(
            live_count, sizeof(*cfg_heads)
        );
    }

    for (internal_head_t *h = ctx->heads; h; h = h->next) {
        if (h->finished || !h->name) {
            continue;
        }
        if (!h->enabled) {
            zwlr_output_configuration_v1_disable_head(cfg, h->proxy);
            continue;
        }
        struct zwlr_output_configuration_head_v1 *ch =
            zwlr_output_configuration_v1_enable_head(cfg, h->proxy);
        if (cfg_heads && cfg_head_count < live_count) {
            cfg_heads[cfg_head_count++] = ch;
        }
        if (h->current_mode_proxy) {
            zwlr_output_configuration_head_v1_set_mode(ch, h->current_mode_proxy);
        }
        zwlr_output_configuration_head_v1_set_position(ch, h->x, h->y);
        zwlr_output_configuration_head_v1_set_transform(ch, h->transform);
        zwlr_output_configuration_head_v1_set_scale(
            ch, wl_fixed_from_double(h->scale > 0.0 ? h->scale : 1.0)
        );
        if (h == target) {
            zwlr_output_configuration_head_v1_set_adaptive_sync(
                ch, ZWLR_OUTPUT_HEAD_V1_ADAPTIVE_SYNC_STATE_ENABLED
            );
        } else if (h->adaptive_sync != 0) {
            zwlr_output_configuration_head_v1_set_adaptive_sync(
                ch, ZWLR_OUTPUT_HEAD_V1_ADAPTIVE_SYNC_STATE_ENABLED
            );
        }
    }

    zwlr_output_configuration_v1_test(cfg);
    for (int i = 0; i < 32 && res == APPLY_PENDING; ++i) {
        if (wl_display_roundtrip(ctx->display) < 0) {
            res = APPLY_FAILED;
            break;
        }
    }

    for (size_t i = 0; i < cfg_head_count; ++i) {
        if (cfg_heads[i]) {
            zwlr_output_configuration_head_v1_destroy(cfg_heads[i]);
        }
    }
    free(cfg_heads);
    zwlr_output_configuration_v1_destroy(cfg);

    return (res == APPLY_SUCCEEDED) ? 1 : 0;
}

int ks_wlr_query_outputs(ks_wlr_snapshot_t *out, char *err_buf, size_t err_len) {
    if (!out) {
        set_err(err_buf, err_len, "Null snapshot pointer");
        return -1;
    }
    memset(out, 0, sizeof(*out));

    bridge_ctx_t ctx;
    int rc = connect_and_sync(&ctx, err_buf, err_len);
    if (rc != 0) {
        return rc;
    }

    size_t count = 0;
    for (internal_head_t *h = ctx.heads; h; h = h->next) {
        if (!h->finished && h->name) {
            count++;
        }
    }

    out->serial = ctx.serial;
    out->manager_version = ctx.manager_version;
    out->head_count = count;
    if (count > 0) {
        out->heads = (ks_wlr_head_t *)calloc(count, sizeof(ks_wlr_head_t));
        if (!out->heads) {
            cleanup_ctx(&ctx);
            set_err(err_buf, err_len, "Out of memory allocating output snapshot");
            return -7;
        }

        size_t idx = 0;
        for (internal_head_t *h = ctx.heads; h; h = h->next) {
            if (h->finished || !h->name) {
                continue;
            }
            ks_wlr_head_t *dst = &out->heads[idx++];
            dst->name = dup_str(h->name);
            dst->description = dup_str(h->description ? h->description : "");
            dst->make = dup_str(h->make ? h->make : "");
            dst->model = dup_str(h->model ? h->model : "");
            dst->serial_number = dup_str(h->serial_number ? h->serial_number : "");
            dst->physical_width_mm = h->physical_width_mm;
            dst->physical_height_mm = h->physical_height_mm;
            dst->enabled = h->enabled;
            dst->x = h->x;
            dst->y = h->y;
            dst->transform = h->transform;
            dst->scale = h->scale > 0.0 ? h->scale : 1.0;
            dst->adaptive_sync = h->adaptive_sync;
            dst->adaptive_sync_supported = probe_head_adaptive_sync_support(&ctx, h);
            dst->current_mode_index = -1;

            size_t mcount = 0;
            for (internal_mode_t *m = h->modes; m; m = m->next) {
                if (!m->finished && m->width > 0 && m->height > 0) {
                    mcount++;
                }
            }
            dst->mode_count = mcount;
            if (mcount > 0) {
                dst->modes = (ks_wlr_mode_t *)calloc(mcount, sizeof(ks_wlr_mode_t));
                if (dst->modes) {
                    size_t midx = 0;
                    for (internal_mode_t *m = h->modes; m; m = m->next) {
                        if (m->finished || m->width <= 0 || m->height <= 0) {
                            continue;
                        }
                        if (m->proxy == h->current_mode_proxy) {
                            dst->current_mode_index = (int32_t)midx;
                        }
                        dst->modes[midx].width = m->width;
                        dst->modes[midx].height = m->height;
                        dst->modes[midx].refresh_mhz = m->refresh_mhz;
                        dst->modes[midx].preferred = m->preferred;
                        midx++;
                    }
                }
            }
        }
    }

    cleanup_ctx(&ctx);
    return 0;
}

void ks_wlr_free_snapshot(ks_wlr_snapshot_t *snap) {
    if (!snap) {
        return;
    }
    for (size_t i = 0; i < snap->head_count; ++i) {
        free(snap->heads[i].name);
        free(snap->heads[i].description);
        free(snap->heads[i].make);
        free(snap->heads[i].model);
        free(snap->heads[i].serial_number);
        free(snap->heads[i].modes);
    }
    free(snap->heads);
    memset(snap, 0, sizeof(*snap));
}

static struct zwlr_output_mode_v1 *find_matching_mode(
    internal_head_t *h,
    int32_t width,
    int32_t height,
    int32_t refresh_mhz
) {
    struct zwlr_output_mode_v1 *best = NULL;
    int32_t best_diff = 0x7fffffff;
    for (internal_mode_t *m = h->modes; m; m = m->next) {
        if (m->finished) {
            continue;
        }
        if (m->width == width && m->height == height) {
            if (refresh_mhz > 0 && m->refresh_mhz == refresh_mhz) {
                return m->proxy;
            }
            if (refresh_mhz > 0) {
                int32_t diff = abs(m->refresh_mhz - refresh_mhz);
                if (diff <= 50 && diff < best_diff) {
                    best_diff = diff;
                    best = m->proxy;
                }
            } else if (!best || m->preferred) {
                best = m->proxy;
            }
        }
    }
    return best;
}

int ks_wlr_apply_outputs(
    const ks_wlr_apply_head_t *heads,
    size_t head_count,
    int32_t test_only,
    char *err_buf,
    size_t err_len
) {
    if (!heads || head_count == 0) {
        set_err(err_buf, err_len, "No displays provided to apply");
        return -1;
    }

    bridge_ctx_t ctx;
    int rc = connect_and_sync(&ctx, err_buf, err_len);
    if (rc != 0) {
        return rc;
    }

    int final_rc = -1;
    for (int attempt = 0; attempt < 3; ++attempt) {
        /* Validate every requested head is still present. */
        bool all_present = true;
        for (size_t i = 0; i < head_count; ++i) {
            bool found = false;
            for (internal_head_t *h = ctx.heads; h; h = h->next) {
                if (!h->finished && h->name && heads[i].name &&
                    strcmp(h->name, heads[i].name) == 0) {
                    found = true;
                    break;
                }
            }
            if (!found) {
                char msg[256];
                snprintf(
                    msg,
                    sizeof(msg),
                    "Display '%s' is no longer connected",
                    heads[i].name ? heads[i].name : "(unknown)"
                );
                set_err(err_buf, err_len, msg);
                all_present = false;
                break;
            }
        }
        if (!all_present) {
            final_rc = -10;
            break;
        }

        struct zwlr_output_configuration_v1 *cfg =
            zwlr_output_manager_v1_create_configuration(ctx.manager, ctx.serial);
        if (!cfg) {
            set_err(err_buf, err_len, "Failed to create wlr output configuration");
            final_rc = -11;
            break;
        }

        apply_result_t res = APPLY_PENDING;
        zwlr_output_configuration_v1_add_listener(cfg, &config_listener, &res);

        /* Track created configuration heads so we destroy them cleanly afterward. */
        size_t live_count = 0;
        for (internal_head_t *h = ctx.heads; h; h = h->next) {
            if (!h->finished && h->name) {
                live_count++;
            }
        }
        struct zwlr_output_configuration_head_v1 **cfg_heads = NULL;
        size_t cfg_head_count = 0;
        if (live_count > 0) {
            cfg_heads = (struct zwlr_output_configuration_head_v1 **)calloc(
                live_count, sizeof(*cfg_heads)
            );
        }

        for (internal_head_t *h = ctx.heads; h; h = h->next) {
            if (h->finished || !h->name) {
                continue;
            }
            const ks_wlr_apply_head_t *req = NULL;
            for (size_t i = 0; i < head_count; ++i) {
                if (heads[i].name && strcmp(h->name, heads[i].name) == 0) {
                    req = &heads[i];
                    break;
                }
            }

            if (req) {
                if (!req->enabled) {
                    zwlr_output_configuration_v1_disable_head(cfg, h->proxy);
                } else {
                    struct zwlr_output_configuration_head_v1 *ch =
                        zwlr_output_configuration_v1_enable_head(cfg, h->proxy);
                    if (cfg_heads && cfg_head_count < live_count) {
                        cfg_heads[cfg_head_count++] = ch;
                    }
                    if (req->width > 0 && req->height > 0) {
                        struct zwlr_output_mode_v1 *mode_proxy =
                            find_matching_mode(h, req->width, req->height, req->refresh_mhz);
                        if (mode_proxy) {
                            zwlr_output_configuration_head_v1_set_mode(ch, mode_proxy);
                        } else {
                            zwlr_output_configuration_head_v1_set_custom_mode(
                                ch, req->width, req->height, req->refresh_mhz
                            );
                        }
                    } else if (h->current_mode_proxy) {
                        zwlr_output_configuration_head_v1_set_mode(ch, h->current_mode_proxy);
                    }
                    zwlr_output_configuration_head_v1_set_position(ch, req->x, req->y);
                    zwlr_output_configuration_head_v1_set_transform(ch, req->transform);
                    double clamped_scale = req->scale;
                    if (clamped_scale < 0.5) {
                        clamped_scale = 0.5;
                    } else if (clamped_scale > 4.0) {
                        clamped_scale = 4.0;
                    }
                    zwlr_output_configuration_head_v1_set_scale(
                        ch, wl_fixed_from_double(clamped_scale)
                    );
                    if (ctx.manager_version >= 4 &&
                        (req->adaptive_sync != 0 || h->adaptive_sync != 0)) {
                        uint32_t vrr_state = req->adaptive_sync
                            ? ZWLR_OUTPUT_HEAD_V1_ADAPTIVE_SYNC_STATE_ENABLED
                            : ZWLR_OUTPUT_HEAD_V1_ADAPTIVE_SYNC_STATE_DISABLED;
                        zwlr_output_configuration_head_v1_set_adaptive_sync(ch, vrr_state);
                    }
                }
            } else {
                /* Preserve any concurrently hotplugged head untouched. */
                if (!h->enabled) {
                    zwlr_output_configuration_v1_disable_head(cfg, h->proxy);
                } else {
                    struct zwlr_output_configuration_head_v1 *ch =
                        zwlr_output_configuration_v1_enable_head(cfg, h->proxy);
                    if (cfg_heads && cfg_head_count < live_count) {
                        cfg_heads[cfg_head_count++] = ch;
                    }
                    if (h->current_mode_proxy) {
                        zwlr_output_configuration_head_v1_set_mode(ch, h->current_mode_proxy);
                    }
                    zwlr_output_configuration_head_v1_set_position(ch, h->x, h->y);
                    zwlr_output_configuration_head_v1_set_transform(ch, h->transform);
                    zwlr_output_configuration_head_v1_set_scale(
                        ch, wl_fixed_from_double(h->scale > 0.0 ? h->scale : 1.0)
                    );
                }
            }
        }

        if (test_only) {
            zwlr_output_configuration_v1_test(cfg);
        } else {
            zwlr_output_configuration_v1_apply(cfg);
        }

        for (int i = 0; i < 32 && res == APPLY_PENDING; ++i) {
            if (wl_display_roundtrip(ctx.display) < 0) {
                set_err(err_buf, err_len, "Wayland connection error during display configuration");
                res = APPLY_FAILED;
                break;
            }
        }

        for (size_t i = 0; i < cfg_head_count; ++i) {
            if (cfg_heads[i]) {
                zwlr_output_configuration_head_v1_destroy(cfg_heads[i]);
            }
        }
        free(cfg_heads);
        zwlr_output_configuration_v1_destroy(cfg);

        if (res == APPLY_SUCCEEDED) {
            final_rc = 0;
            break;
        } else if (res == APPLY_CANCELLED) {
            /* Compositor serial advanced due to hotplug; refresh snapshot and retry. */
            ctx.has_done = false;
            for (int i = 0; i < 16 && !ctx.has_done; ++i) {
                if (wl_display_roundtrip(ctx.display) < 0) {
                    break;
                }
            }
            if (attempt == 2) {
                set_err(
                    err_buf,
                    err_len,
                    "Display configuration cancelled because connected outputs changed"
                );
                final_rc = -12;
            }
            continue;
        } else {
            if (err_buf && err_len > 0 && err_buf[0] == '\0') {
                set_err(
                    err_buf,
                    err_len,
                    test_only
                        ? "Compositor rejected this display configuration (unsupported mode, scale, or VRR)"
                        : "Compositor failed to apply display configuration"
                );
            }
            final_rc = -13;
            break;
        }
    }

    cleanup_ctx(&ctx);
    return final_rc;
}
