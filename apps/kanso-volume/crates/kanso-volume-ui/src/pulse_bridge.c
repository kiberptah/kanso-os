#include "pulse_bridge.h"

#include <glib.h>
#include <math.h>
#include <pulse/glib-mainloop.h>
#include <pulse/pulseaudio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint32_t index;
    uint8_t channels;
    uint32_t volume_percent;
    int32_t muted;
    int32_t corked;
    char *app_name;
    char *media_name;
    char *icon_name;
    char *binary;
} StoredApp;

typedef struct {
    KansoPaBridge *bridge;
    uint64_t gen;
    int pending_ops;
    int has_master;
    uint32_t master_index;
    uint8_t master_channels;
    uint32_t master_volume_percent;
    int32_t master_muted;
    char *master_name;
    char *master_description;
    GArray *apps;
} RefreshBatch;

struct KansoPaBridge {
    pa_glib_mainloop *ml;
    pa_context *ctx;
    KansoPaSnapshotCb cb;
    void *user_data;

    int connected;
    int destroyed;
    uint64_t refresh_gen;
    guint refresh_source_id;
    guint reconnect_source_id;

    int has_master;
    uint32_t master_index;
    uint8_t master_channels;
    uint32_t master_volume_percent;
    int32_t master_muted;
    char *master_name;
    char *master_description;
    GArray *apps;
};

static uint32_t pa_cvolume_to_percent(const pa_cvolume *cv) {
    if (!cv || cv->channels == 0) {
        return 0;
    }
    pa_volume_t avg = pa_cvolume_avg(cv);
    double pct = ((double)avg * 100.0) / (double)PA_VOLUME_NORM;
    long rounded = lround(pct);
    if (rounded < 0) {
        return 0;
    }
    if (rounded > 100) {
        return 100;
    }
    return (uint32_t)rounded;
}

static pa_volume_t percent_to_pa_volume(uint32_t percent) {
    if (percent > 100) {
        percent = 100;
    }
    double raw = ((double)percent * (double)PA_VOLUME_NORM) / 100.0;
    long rounded = lround(raw);
    if (rounded < 0) {
        return PA_VOLUME_MUTED;
    }
    if ((uint64_t)rounded > (uint64_t)PA_VOLUME_NORM) {
        return PA_VOLUME_NORM;
    }
    return (pa_volume_t)rounded;
}

static void stored_app_clear(gpointer data) {
    StoredApp *a = (StoredApp *)data;
    g_free(a->app_name);
    g_free(a->media_name);
    g_free(a->icon_name);
    g_free(a->binary);
    memset(a, 0, sizeof(*a));
}

static void batch_free(RefreshBatch *batch) {
    if (!batch) {
        return;
    }
    g_free(batch->master_name);
    g_free(batch->master_description);
    if (batch->apps) {
        g_array_unref(batch->apps);
    }
    g_free(batch);
}

static void emit_snapshot(KansoPaBridge *b) {
    if (!b || b->destroyed || !b->cb) {
        return;
    }
    uint32_t count = b->apps ? (uint32_t)b->apps->len : 0;
    KansoPaAppInfo *ffi_apps = NULL;
    if (count > 0) {
        ffi_apps = g_new0(KansoPaAppInfo, count);
        for (uint32_t i = 0; i < count; i++) {
            const StoredApp *src = &g_array_index(b->apps, StoredApp, i);
            ffi_apps[i].index = src->index;
            ffi_apps[i].volume_percent = src->volume_percent;
            ffi_apps[i].muted = src->muted;
            ffi_apps[i].corked = src->corked;
            ffi_apps[i].app_name = src->app_name;
            ffi_apps[i].media_name = src->media_name;
            ffi_apps[i].icon_name = src->icon_name;
            ffi_apps[i].binary = src->binary;
        }
    }

    KansoPaSnapshot snap;
    snap.connected = b->connected;
    snap.has_master = b->has_master;
    snap.master_index = b->master_index;
    snap.master_volume_percent = b->master_volume_percent;
    snap.master_muted = b->master_muted;
    snap.master_name = b->master_name;
    snap.master_description = b->master_description;
    snap.apps = ffi_apps;
    snap.app_count = count;

    b->cb(&snap, b->user_data);
    g_free(ffi_apps);
}

static void batch_op_done(RefreshBatch *batch) {
    batch->pending_ops--;
    if (batch->pending_ops > 0) {
        return;
    }

    KansoPaBridge *b = batch->bridge;
    if (b && !b->destroyed && batch->gen == b->refresh_gen) {
        b->has_master = batch->has_master;
        b->master_index = batch->master_index;
        b->master_channels = batch->master_channels;
        b->master_volume_percent = batch->master_volume_percent;
        b->master_muted = batch->master_muted;
        g_free(b->master_name);
        b->master_name = batch->master_name;
        batch->master_name = NULL;
        g_free(b->master_description);
        b->master_description = batch->master_description;
        batch->master_description = NULL;

        if (b->apps) {
            g_array_unref(b->apps);
        }
        b->apps = batch->apps;
        batch->apps = NULL;

        emit_snapshot(b);
    }

    batch_free(batch);
}

static void on_sink_info(pa_context *c, const pa_sink_info *i, int eol, void *userdata) {
    RefreshBatch *batch = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(batch);
        return;
    }
    if (!i || batch->has_master) {
        return;
    }
    batch->has_master = 1;
    batch->master_index = i->index;
    batch->master_channels = i->volume.channels > 0 ? i->volume.channels : 2;
    batch->master_volume_percent = pa_cvolume_to_percent(&i->volume);
    batch->master_muted = i->mute ? 1 : 0;
    g_free(batch->master_name);
    batch->master_name = g_strdup(i->name ? i->name : "");
    g_free(batch->master_description);
    batch->master_description = g_strdup(
        (i->description && i->description[0] != '\0')
            ? i->description
            : (i->name ? i->name : "Output Device"));
}

static void on_server_info(pa_context *c, const pa_server_info *i, void *userdata) {
    RefreshBatch *batch = (RefreshBatch *)userdata;
    if (i && i->default_sink_name && i->default_sink_name[0] != '\0') {
        pa_operation *op = pa_context_get_sink_info_by_name(
            c, i->default_sink_name, on_sink_info, batch);
        if (op) {
            batch->pending_ops++;
            pa_operation_unref(op);
        }
    } else if (c && pa_context_get_state(c) == PA_CONTEXT_READY) {
        pa_operation *op = pa_context_get_sink_info_list(c, on_sink_info, batch);
        if (op) {
            batch->pending_ops++;
            pa_operation_unref(op);
        }
    }
    batch_op_done(batch);
}

static void on_sink_input_info(pa_context *c, const pa_sink_input_info *i, int eol, void *userdata) {
    RefreshBatch *batch = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(batch);
        return;
    }
    if (!i || !i->has_volume || !i->volume_writable) {
        return;
    }

    const char *role = i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_MEDIA_ROLE) : NULL;
    if (role && g_strcmp0(role, "event") == 0) {
        return;
    }

    const char *app_name =
        i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_APPLICATION_NAME) : NULL;
    const char *media_name =
        i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_MEDIA_NAME) : NULL;
    const char *icon_name =
        i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_APPLICATION_ICON_NAME) : NULL;
    const char *binary =
        i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_APPLICATION_PROCESS_BINARY) : NULL;
    if (!media_name || media_name[0] == '\0') {
        media_name = i->name;
    }

    StoredApp app;
    memset(&app, 0, sizeof(app));
    app.index = i->index;
    app.channels = i->volume.channels > 0 ? i->volume.channels : 2;
    app.volume_percent = pa_cvolume_to_percent(&i->volume);
    app.muted = i->mute ? 1 : 0;
    app.corked = i->corked ? 1 : 0;
    app.app_name = g_strdup(app_name ? app_name : "");
    app.media_name = g_strdup(media_name ? media_name : "");
    app.icon_name = g_strdup(icon_name ? icon_name : "");
    app.binary = g_strdup(binary ? binary : "");

    g_array_append_val(batch->apps, app);
}

static void start_refresh_now(KansoPaBridge *b) {
    if (!b || b->destroyed || !b->ctx || pa_context_get_state(b->ctx) != PA_CONTEXT_READY) {
        return;
    }

    b->refresh_gen++;
    RefreshBatch *batch = g_new0(RefreshBatch, 1);
    batch->bridge = b;
    batch->gen = b->refresh_gen;
    batch->apps = g_array_new(FALSE, TRUE, sizeof(StoredApp));
    g_array_set_clear_func(batch->apps, stored_app_clear);

    pa_operation *op_server = pa_context_get_server_info(b->ctx, on_server_info, batch);
    if (op_server) {
        batch->pending_ops++;
        pa_operation_unref(op_server);
    }

    pa_operation *op_inputs = pa_context_get_sink_input_info_list(b->ctx, on_sink_input_info, batch);
    if (op_inputs) {
        batch->pending_ops++;
        pa_operation_unref(op_inputs);
    }

    if (batch->pending_ops == 0) {
        batch_free(batch);
    }
}

static gboolean on_refresh_timeout(gpointer userdata) {
    KansoPaBridge *b = (KansoPaBridge *)userdata;
    b->refresh_source_id = 0;
    start_refresh_now(b);
    return G_SOURCE_REMOVE;
}

static void schedule_refresh(KansoPaBridge *b) {
    if (!b || b->destroyed || !b->connected) {
        return;
    }
    if (b->refresh_source_id == 0) {
        b->refresh_source_id = g_timeout_add(15, on_refresh_timeout, b);
    }
}

static void on_subscribe_event(
    pa_context *c,
    pa_subscription_event_type_t t,
    uint32_t idx,
    void *userdata) {
    KansoPaBridge *b = (KansoPaBridge *)userdata;
    pa_subscription_event_type_t fac = t & PA_SUBSCRIPTION_EVENT_FACILITY_MASK;
    if (fac == PA_SUBSCRIPTION_EVENT_SINK ||
        fac == PA_SUBSCRIPTION_EVENT_SINK_INPUT ||
        fac == PA_SUBSCRIPTION_EVENT_SERVER) {
        schedule_refresh(b);
    }
}

static void connect_context(KansoPaBridge *b);

static gboolean on_reconnect_timeout(gpointer userdata) {
    KansoPaBridge *b = (KansoPaBridge *)userdata;
    b->reconnect_source_id = 0;
    if (!b->destroyed) {
        connect_context(b);
    }
    return G_SOURCE_REMOVE;
}

static void schedule_reconnect(KansoPaBridge *b) {
    if (!b || b->destroyed) {
        return;
    }
    if (b->reconnect_source_id == 0) {
        b->reconnect_source_id = g_timeout_add_seconds(2, on_reconnect_timeout, b);
    }
}

static void on_context_state(pa_context *c, void *userdata) {
    KansoPaBridge *b = (KansoPaBridge *)userdata;
    if (!b || b->destroyed || c != b->ctx) {
        return;
    }

    switch (pa_context_get_state(c)) {
        case PA_CONTEXT_READY: {
            b->connected = 1;
            pa_context_set_subscribe_callback(c, on_subscribe_event, b);
            pa_operation *op = pa_context_subscribe(
                c,
                (pa_subscription_mask_t)(
                    PA_SUBSCRIPTION_MASK_SINK |
                    PA_SUBSCRIPTION_MASK_SINK_INPUT |
                    PA_SUBSCRIPTION_MASK_SERVER),
                NULL,
                NULL);
            if (op) {
                pa_operation_unref(op);
            }
            start_refresh_now(b);
            break;
        }
        case PA_CONTEXT_FAILED:
        case PA_CONTEXT_TERMINATED: {
            b->connected = 0;
            b->has_master = 0;
            if (b->apps) {
                g_array_set_size(b->apps, 0);
            }
            emit_snapshot(b);

            pa_context_set_state_callback(c, NULL, NULL);
            pa_context_set_subscribe_callback(c, NULL, NULL);
            pa_context_unref(c);
            b->ctx = NULL;
            schedule_reconnect(b);
            break;
        }
        default:
            break;
    }
}

static void connect_context(KansoPaBridge *b) {
    if (!b || b->destroyed || !b->ml) {
        return;
    }
    if (b->ctx) {
        pa_context_set_state_callback(b->ctx, NULL, NULL);
        pa_context_set_subscribe_callback(b->ctx, NULL, NULL);
        pa_context_disconnect(b->ctx);
        pa_context_unref(b->ctx);
        b->ctx = NULL;
    }

    pa_mainloop_api *api = pa_glib_mainloop_get_api(b->ml);
    b->ctx = pa_context_new(api, "kanso-volume");
    if (!b->ctx) {
        schedule_reconnect(b);
        return;
    }
    pa_context_set_state_callback(b->ctx, on_context_state, b);
    if (pa_context_connect(b->ctx, NULL, PA_CONTEXT_NOFLAGS, NULL) < 0) {
        pa_context_set_state_callback(b->ctx, NULL, NULL);
        pa_context_unref(b->ctx);
        b->ctx = NULL;
        schedule_reconnect(b);
    }
}

KansoPaBridge *kanso_pa_new(KansoPaSnapshotCb cb, void *user_data) {
    KansoPaBridge *b = g_new0(KansoPaBridge, 1);
    b->cb = cb;
    b->user_data = user_data;
    b->apps = g_array_new(FALSE, TRUE, sizeof(StoredApp));
    g_array_set_clear_func(b->apps, stored_app_clear);
    b->ml = pa_glib_mainloop_new(g_main_context_default());
    if (b->ml) {
        connect_context(b);
    }
    return b;
}

void kanso_pa_free(KansoPaBridge *b) {
    if (!b) {
        return;
    }
    b->destroyed = 1;
    b->cb = NULL;
    if (b->refresh_source_id != 0) {
        g_source_remove(b->refresh_source_id);
        b->refresh_source_id = 0;
    }
    if (b->reconnect_source_id != 0) {
        g_source_remove(b->reconnect_source_id);
        b->reconnect_source_id = 0;
    }
    if (b->ctx) {
        pa_context_set_state_callback(b->ctx, NULL, NULL);
        pa_context_set_subscribe_callback(b->ctx, NULL, NULL);
        pa_context_disconnect(b->ctx);
        pa_context_unref(b->ctx);
        b->ctx = NULL;
    }
    if (b->ml) {
        pa_glib_mainloop_free(b->ml);
        b->ml = NULL;
    }
    g_free(b->master_name);
    g_free(b->master_description);
    if (b->apps) {
        g_array_unref(b->apps);
    }
    g_free(b);
}

void kanso_pa_refresh(KansoPaBridge *b) {
    if (!b || b->destroyed) {
        return;
    }
    if (b->connected) {
        start_refresh_now(b);
    } else if (!b->ctx) {
        connect_context(b);
    }
}

void kanso_pa_set_master_volume(KansoPaBridge *b, uint32_t percent) {
    if (!b || b->destroyed || !b->ctx || !b->connected || !b->has_master) {
        return;
    }
    if (percent > 100) {
        percent = 100;
    }
    uint8_t channels = b->master_channels > 0 ? b->master_channels : 2;
    pa_cvolume cv;
    pa_cvolume_set(&cv, channels, percent_to_pa_volume(percent));
    pa_operation *op =
        pa_context_set_sink_volume_by_index(b->ctx, b->master_index, &cv, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
    b->master_volume_percent = percent;
}

void kanso_pa_set_master_mute(KansoPaBridge *b, int32_t muted) {
    if (!b || b->destroyed || !b->ctx || !b->connected || !b->has_master) {
        return;
    }
    pa_operation *op =
        pa_context_set_sink_mute_by_index(b->ctx, b->master_index, muted ? 1 : 0, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
    b->master_muted = muted ? 1 : 0;
}

void kanso_pa_set_sink_input_volume(KansoPaBridge *b, uint32_t index, uint32_t percent) {
    if (!b || b->destroyed || !b->ctx || !b->connected || !b->apps) {
        return;
    }
    if (percent > 100) {
        percent = 100;
    }
    uint8_t channels = 2;
    for (guint i = 0; i < b->apps->len; i++) {
        StoredApp *a = &g_array_index(b->apps, StoredApp, i);
        if (a->index == index) {
            channels = a->channels > 0 ? a->channels : 2;
            a->volume_percent = percent;
            break;
        }
    }
    pa_cvolume cv;
    pa_cvolume_set(&cv, channels, percent_to_pa_volume(percent));
    pa_operation *op = pa_context_set_sink_input_volume(b->ctx, index, &cv, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
}

void kanso_pa_set_sink_input_mute(KansoPaBridge *b, uint32_t index, int32_t muted) {
    if (!b || b->destroyed || !b->ctx || !b->connected) {
        return;
    }
    if (b->apps) {
        for (guint i = 0; i < b->apps->len; i++) {
            StoredApp *a = &g_array_index(b->apps, StoredApp, i);
            if (a->index == index) {
                a->muted = muted ? 1 : 0;
                break;
            }
        }
    }
    pa_operation *op =
        pa_context_set_sink_input_mute(b->ctx, index, muted ? 1 : 0, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
}
