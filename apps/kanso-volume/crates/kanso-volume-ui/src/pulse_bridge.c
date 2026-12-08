#include "pulse_bridge.h"

#include <glib.h>
#include <math.h>
#include <pulse/glib-mainloop.h>
#include <pulse/pulseaudio.h>
#include <stdlib.h>
#include <string.h>

#define KANSO_MAX_VOLUME_PERCENT 150u

typedef struct {
    uint32_t index;
    uint8_t channels;
    pa_cvolume raw_volume;
    uint32_t volume_percent;
    int32_t muted;
    int32_t is_default;
    int32_t kanso_managed;
    char *name;
    char *description;
    char *icon_name;
    char *form_factor;
    char *kanso_parent_node;
    char *kanso_parent_channels;
} StoredSink;

typedef struct {
    uint32_t index;
    uint8_t channels;
    pa_cvolume raw_volume;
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

    char *default_sink_name;
    char *default_source_name;

    int has_master;
    uint32_t master_index;
    uint8_t master_channels;
    pa_cvolume master_cvol;
    uint32_t master_volume_percent;
    int32_t master_muted;
    char *master_name;
    char *master_description;

    GArray *sinks;

    int has_mic;
    int mic_matched_default;
    uint32_t mic_index;
    int32_t mic_muted;
    char *mic_name;
    char *mic_description;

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
    pa_cvolume master_cvol;
    uint32_t master_volume_percent;
    int32_t master_muted;
    char *master_name;
    char *master_description;

    GArray *sinks;

    int has_mic;
    uint32_t mic_index;
    int32_t mic_muted;
    char *mic_name;
    char *mic_description;

    GArray *apps;
};

static uint32_t pa_cvolume_to_percent(const pa_cvolume *cv) {
    if (!cv || cv->channels == 0) {
        return 0;
    }
    pa_volume_t peak = pa_cvolume_max(cv);
    double pct = ((double)peak * 100.0) / (double)PA_VOLUME_NORM;
    long rounded = lround(pct);
    if (rounded < 0) {
        return 0;
    }
    if ((uint64_t)rounded > KANSO_MAX_VOLUME_PERCENT) {
        return KANSO_MAX_VOLUME_PERCENT;
    }
    return (uint32_t)rounded;
}

static pa_volume_t percent_to_pa_volume(uint32_t percent) {
    if (percent > KANSO_MAX_VOLUME_PERCENT) {
        percent = KANSO_MAX_VOLUME_PERCENT;
    }
    double raw = ((double)percent * (double)PA_VOLUME_NORM) / 100.0;
    long rounded = lround(raw);
    if (rounded <= 0) {
        return PA_VOLUME_MUTED;
    }
    return (pa_volume_t)rounded;
}

static void scale_cvolume_preserve_balance(pa_cvolume *cv, uint8_t fallback_channels, uint32_t percent) {
    pa_volume_t target = percent_to_pa_volume(percent);
    uint8_t ch = cv->channels > 0 ? cv->channels : (fallback_channels > 0 ? fallback_channels : 2);
    if (cv->channels == 0 || pa_cvolume_max(cv) == 0) {
        pa_cvolume_set(cv, ch, target);
    } else {
        pa_cvolume_scale(cv, target);
    }
}

static int parse_prop_bool(const char *raw) {
    if (!raw || raw[0] == '\0') {
        return 0;
    }
    return (g_strcmp0(raw, "1") == 0 ||
            g_ascii_strcasecmp(raw, "true") == 0 ||
            g_ascii_strcasecmp(raw, "yes") == 0 ||
            g_ascii_strcasecmp(raw, "on") == 0)
               ? 1
               : 0;
}

static void stored_sink_clear(gpointer data) {
    StoredSink *s = (StoredSink *)data;
    g_free(s->name);
    g_free(s->description);
    g_free(s->icon_name);
    g_free(s->form_factor);
    g_free(s->kanso_parent_node);
    g_free(s->kanso_parent_channels);
    memset(s, 0, sizeof(*s));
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
    g_free(batch->default_sink_name);
    g_free(batch->default_source_name);
    g_free(batch->master_name);
    g_free(batch->master_description);
    g_free(batch->mic_name);
    g_free(batch->mic_description);
    if (batch->sinks) {
        g_array_unref(batch->sinks);
    }
    if (batch->apps) {
        g_array_unref(batch->apps);
    }
    g_free(batch);
}

static void emit_snapshot(KansoPaBridge *b) {
    if (!b || b->destroyed || !b->cb) {
        return;
    }

    uint32_t sink_count = b->sinks ? (uint32_t)b->sinks->len : 0;
    KansoPaSinkInfo *ffi_sinks = NULL;
    if (sink_count > 0) {
        ffi_sinks = g_new0(KansoPaSinkInfo, sink_count);
        for (uint32_t i = 0; i < sink_count; i++) {
            const StoredSink *src = &g_array_index(b->sinks, StoredSink, i);
            ffi_sinks[i].index = src->index;
            ffi_sinks[i].channels = src->channels;
            ffi_sinks[i].volume_percent = src->volume_percent;
            ffi_sinks[i].muted = src->muted;
            ffi_sinks[i].is_default = src->is_default;
            ffi_sinks[i].kanso_managed = src->kanso_managed;
            ffi_sinks[i].name = src->name;
            ffi_sinks[i].description = src->description;
            ffi_sinks[i].icon_name = src->icon_name;
            ffi_sinks[i].form_factor = src->form_factor;
            ffi_sinks[i].kanso_parent_node = src->kanso_parent_node;
            ffi_sinks[i].kanso_parent_channels = src->kanso_parent_channels;
        }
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
    memset(&snap, 0, sizeof(snap));
    snap.connected = b->connected;
    snap.has_master = b->has_master;
    snap.master_index = b->master_index;
    snap.master_volume_percent = b->master_volume_percent;
    snap.master_muted = b->master_muted;
    snap.master_name = b->master_name;
    snap.master_description = b->master_description;
    snap.sinks = ffi_sinks;
    snap.sink_count = sink_count;
    snap.has_mic = b->has_mic;
    snap.mic_index = b->mic_index;
    snap.mic_muted = b->mic_muted;
    snap.mic_name = b->mic_name;
    snap.mic_description = b->mic_description;
    snap.apps = ffi_apps;
    snap.app_count = count;

    b->cb(&snap, b->user_data);
    g_free(ffi_sinks);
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
        b->master_cvol = batch->master_cvol;
        b->master_volume_percent = batch->master_volume_percent;
        b->master_muted = batch->master_muted;
        g_free(b->master_name);
        b->master_name = batch->master_name;
        batch->master_name = NULL;
        g_free(b->master_description);
        b->master_description = batch->master_description;
        batch->master_description = NULL;

        if (b->sinks) {
            g_array_unref(b->sinks);
        }
        b->sinks = batch->sinks;
        batch->sinks = NULL;

        b->has_mic = batch->has_mic;
        b->mic_index = batch->mic_index;
        b->mic_muted = batch->mic_muted;
        g_free(b->mic_name);
        b->mic_name = batch->mic_name;
        batch->mic_name = NULL;
        g_free(b->mic_description);
        b->mic_description = batch->mic_description;
        batch->mic_description = NULL;

        if (b->apps) {
            g_array_unref(b->apps);
        }
        b->apps = batch->apps;
        batch->apps = NULL;

        emit_snapshot(b);
    }

    batch_free(batch);
}

static void assign_batch_master_from_sink(RefreshBatch *batch, const StoredSink *s) {
    batch->has_master = 1;
    batch->master_index = s->index;
    batch->master_channels = s->channels > 0 ? s->channels : 2;
    batch->master_cvol = s->raw_volume;
    batch->master_volume_percent = s->volume_percent;
    batch->master_muted = s->muted;
    g_free(batch->master_name);
    batch->master_name = g_strdup(s->name ? s->name : "");
    g_free(batch->master_description);
    batch->master_description = g_strdup(
        (s->description && s->description[0] != '\0')
            ? s->description
            : (s->name ? s->name : "Output Device"));
}

static void on_sink_info_list(pa_context *c, const pa_sink_info *i, int eol, void *userdata) {
    (void)c;
    RefreshBatch *batch = (RefreshBatch *)userdata;
    if (eol != 0) {
        if (!batch->has_master && batch->sinks && batch->sinks->len > 0) {
            StoredSink *first = &g_array_index(batch->sinks, StoredSink, 0);
            first->is_default = 1;
            assign_batch_master_from_sink(batch, first);
        }
        batch_op_done(batch);
        return;
    }
    if (!i) {
        return;
    }

    const char *icon_name =
        i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_DEVICE_ICON_NAME) : NULL;
    const char *form_factor =
        i->proplist ? pa_proplist_gets(i->proplist, PA_PROP_DEVICE_FORM_FACTOR) : NULL;
    const char *k_managed =
        i->proplist ? pa_proplist_gets(i->proplist, "kanso.managed") : NULL;
    const char *k_parent =
        i->proplist ? pa_proplist_gets(i->proplist, "kanso.parent_node") : NULL;
    const char *k_channels =
        i->proplist ? pa_proplist_gets(i->proplist, "kanso.parent_channels") : NULL;

    int is_default = (batch->default_sink_name && batch->default_sink_name[0] != '\0' && i->name &&
                      g_strcmp0(i->name, batch->default_sink_name) == 0)
                         ? 1
                         : 0;

    StoredSink sink;
    memset(&sink, 0, sizeof(sink));
    sink.index = i->index;
    sink.channels = i->volume.channels > 0 ? i->volume.channels : 2;
    sink.raw_volume = i->volume;
    sink.volume_percent = pa_cvolume_to_percent(&i->volume);
    sink.muted = i->mute ? 1 : 0;
    sink.is_default = is_default;
    sink.kanso_managed = parse_prop_bool(k_managed);
    sink.name = g_strdup(i->name ? i->name : "");
    sink.description = g_strdup(
        (i->description && i->description[0] != '\0')
            ? i->description
            : (i->name ? i->name : "Output Device"));
    sink.icon_name = g_strdup(icon_name ? icon_name : "");
    sink.form_factor = g_strdup(form_factor ? form_factor : "");
    sink.kanso_parent_node = g_strdup(k_parent ? k_parent : "");
    sink.kanso_parent_channels = g_strdup(k_channels ? k_channels : "");

    if (is_default) {
        assign_batch_master_from_sink(batch, &sink);
    }

    g_array_append_val(batch->sinks, sink);
}

static void on_source_info_list(pa_context *c, const pa_source_info *i, int eol, void *userdata) {
    (void)c;
    RefreshBatch *batch = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(batch);
        return;
    }
    if (!i) {
        return;
    }
    /* Ignore monitor sources so mic mute always controls a real capture device. */
    if (i->monitor_of_sink != PA_INVALID_INDEX) {
        return;
    }

    int is_default = (batch->default_source_name && batch->default_source_name[0] != '\0' &&
                      i->name && g_strcmp0(i->name, batch->default_source_name) == 0)
                         ? 1
                         : 0;

    if (is_default || !batch->has_mic) {
        if (!is_default && batch->mic_matched_default) {
            return;
        }
        batch->has_mic = 1;
        if (is_default) {
            batch->mic_matched_default = 1;
        }
        batch->mic_index = i->index;
        batch->mic_muted = i->mute ? 1 : 0;
        g_free(batch->mic_name);
        batch->mic_name = g_strdup(i->name ? i->name : "");
        g_free(batch->mic_description);
        batch->mic_description = g_strdup(
            (i->description && i->description[0] != '\0')
                ? i->description
                : (i->name ? i->name : "Microphone"));
    }
}

static void on_server_info(pa_context *c, const pa_server_info *i, void *userdata) {
    RefreshBatch *batch = (RefreshBatch *)userdata;
    if (i) {
        g_free(batch->default_sink_name);
        batch->default_sink_name =
            (i->default_sink_name && i->default_sink_name[0] != '\0')
                ? g_strdup(i->default_sink_name)
                : NULL;
        g_free(batch->default_source_name);
        batch->default_source_name =
            (i->default_source_name && i->default_source_name[0] != '\0')
                ? g_strdup(i->default_source_name)
                : NULL;
    }

    if (c && pa_context_get_state(c) == PA_CONTEXT_READY) {
        pa_operation *op_sinks = pa_context_get_sink_info_list(c, on_sink_info_list, batch);
        if (op_sinks) {
            batch->pending_ops++;
            pa_operation_unref(op_sinks);
        }

        pa_operation *op_sources = pa_context_get_source_info_list(c, on_source_info_list, batch);
        if (op_sources) {
            batch->pending_ops++;
            pa_operation_unref(op_sources);
        }
    }

    batch_op_done(batch);
}

static void on_sink_input_info(pa_context *c, const pa_sink_input_info *i, int eol, void *userdata) {
    (void)c;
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
    app.raw_volume = i->volume;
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
    batch->sinks = g_array_new(FALSE, TRUE, sizeof(StoredSink));
    g_array_set_clear_func(batch->sinks, stored_sink_clear);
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
    (void)c;
    (void)idx;
    KansoPaBridge *b = (KansoPaBridge *)userdata;
    pa_subscription_event_type_t fac = t & PA_SUBSCRIPTION_EVENT_FACILITY_MASK;
    if (fac == PA_SUBSCRIPTION_EVENT_SINK ||
        fac == PA_SUBSCRIPTION_EVENT_SOURCE ||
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
                    PA_SUBSCRIPTION_MASK_SOURCE |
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
            b->has_mic = 0;
            if (b->sinks) {
                g_array_set_size(b->sinks, 0);
            }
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
    b->sinks = g_array_new(FALSE, TRUE, sizeof(StoredSink));
    g_array_set_clear_func(b->sinks, stored_sink_clear);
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
    g_free(b->mic_name);
    g_free(b->mic_description);
    if (b->sinks) {
        g_array_unref(b->sinks);
    }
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
    if (percent > KANSO_MAX_VOLUME_PERCENT) {
        percent = KANSO_MAX_VOLUME_PERCENT;
    }
    pa_cvolume cv = b->master_cvol;
    scale_cvolume_preserve_balance(&cv, b->master_channels, percent);
    pa_operation *op =
        pa_context_set_sink_volume_by_index(b->ctx, b->master_index, &cv, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
    b->master_cvol = cv;
    b->master_volume_percent = pa_cvolume_to_percent(&cv);
    if (b->sinks) {
        for (guint i = 0; i < b->sinks->len; i++) {
            StoredSink *s = &g_array_index(b->sinks, StoredSink, i);
            if (s->index == b->master_index) {
                s->raw_volume = cv;
                s->volume_percent = b->master_volume_percent;
                break;
            }
        }
    }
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

void kanso_pa_set_default_sink(KansoPaBridge *b, const char *sink_name) {
    if (!b || b->destroyed || !b->ctx || !b->connected || !sink_name || sink_name[0] == '\0') {
        return;
    }
    pa_operation *op = pa_context_set_default_sink(b->ctx, sink_name, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
}

void kanso_pa_set_source_mute(KansoPaBridge *b, uint32_t index, int32_t muted) {
    if (!b || b->destroyed || !b->ctx || !b->connected) {
        return;
    }
    pa_operation *op =
        pa_context_set_source_mute_by_index(b->ctx, index, muted ? 1 : 0, NULL, NULL);
    if (op) {
        pa_operation_unref(op);
    }
    if (b->has_mic && b->mic_index == index) {
        b->mic_muted = muted ? 1 : 0;
    }
}

void kanso_pa_set_sink_input_volume(KansoPaBridge *b, uint32_t index, uint32_t percent) {
    if (!b || b->destroyed || !b->ctx || !b->connected || !b->apps) {
        return;
    }
    if (percent > KANSO_MAX_VOLUME_PERCENT) {
        percent = KANSO_MAX_VOLUME_PERCENT;
    }
    pa_cvolume cv;
    memset(&cv, 0, sizeof(cv));
    uint8_t channels = 2;
    StoredApp *found = NULL;
    for (guint i = 0; i < b->apps->len; i++) {
        StoredApp *a = &g_array_index(b->apps, StoredApp, i);
        if (a->index == index) {
            found = a;
            channels = a->channels > 0 ? a->channels : 2;
            cv = a->raw_volume;
            break;
        }
    }
    scale_cvolume_preserve_balance(&cv, channels, percent);
    if (found) {
        found->raw_volume = cv;
        found->volume_percent = pa_cvolume_to_percent(&cv);
    }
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
