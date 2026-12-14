#include "pulse_bridge.h"

#include <math.h>
#include <pulse/pulseaudio.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifndef M_PI
#define M_PI 3.14159265358979323846
#endif

#define KANSO_MAX_VOLUME_PERCENT 150u
#define KANSO_MAX_STREAM_MONITORS 16u
#define KANSO_TEST_SAMPLE_RATE 48000u
#define KANSO_MIC_TEST_MAX_SECONDS 4u
#define KANSO_MIC_TEST_MAX_FRAMES (KANSO_TEST_SAMPLE_RATE * KANSO_MIC_TEST_MAX_SECONDS)

/* ── Small dynamic string/array helpers (zero GLib dependency) ────────────── */

static char *xstrdup(const char *s) {
    if (!s) {
        s = "";
    }
    size_t len = strlen(s);
    char *out = (char *)malloc(len + 1);
    if (out) {
        memcpy(out, s, len + 1);
    }
    return out;
}

static uint32_t pa_vol_to_percent(pa_volume_t v) {
    double pct = ((double)v * 100.0) / (double)PA_VOLUME_NORM;
    long rounded = lround(pct);
    if (rounded < 0) {
        return 0;
    }
    if ((uint64_t)rounded > KANSO_MAX_VOLUME_PERCENT) {
        return KANSO_MAX_VOLUME_PERCENT;
    }
    return (uint32_t)rounded;
}

static pa_volume_t percent_to_pa_vol(uint32_t percent) {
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

static uint32_t pa_cvolume_to_percent(const pa_cvolume *cv) {
    if (!cv || cv->channels == 0) {
        return 0;
    }
    return pa_vol_to_percent(pa_cvolume_max(cv));
}

static double pa_cvolume_to_db(const pa_cvolume *cv) {
    if (!cv || cv->channels == 0) {
        return -INFINITY;
    }
    pa_volume_t v = pa_cvolume_max(cv);
    if (v == PA_VOLUME_MUTED) {
        return -INFINITY;
    }
    double db = pa_sw_volume_to_dB(v);
    if (db <= PA_DECIBEL_MININFTY) {
        return -INFINITY;
    }
    return db;
}

static int32_t map_port_avail(int avail) {
    switch (avail) {
        case PA_PORT_AVAILABLE_NO:
            return KANSO_PA_PORT_AVAIL_NO;
        case PA_PORT_AVAILABLE_YES:
            return KANSO_PA_PORT_AVAIL_YES;
        default:
            return KANSO_PA_PORT_AVAIL_UNKNOWN;
    }
}

static int32_t map_sink_state(pa_sink_state_t st) {
    switch (st) {
        case PA_SINK_RUNNING:
            return KANSO_PA_STATE_RUNNING;
        case PA_SINK_IDLE:
            return KANSO_PA_STATE_IDLE;
        default:
            return KANSO_PA_STATE_SUSPENDED;
    }
}

static int32_t map_source_state(pa_source_state_t st) {
    switch (st) {
        case PA_SOURCE_RUNNING:
            return KANSO_PA_STATE_RUNNING;
        case PA_SOURCE_IDLE:
            return KANSO_PA_STATE_IDLE;
        default:
            return KANSO_PA_STATE_SUSPENDED;
    }
}

static void format_sample_spec(const pa_sample_spec *ss, char *buf, size_t len) {
    if (!ss || !pa_sample_spec_valid(ss)) {
        snprintf(buf, len, "");
        return;
    }
    const char *fmt = pa_sample_format_to_string(ss->format);
    if (!fmt) {
        fmt = "pcm";
    }
    snprintf(buf, len, "%s %uch %uHz", fmt, (unsigned)ss->channels, (unsigned)ss->rate);
}

static const char *proplist_get_nonempty(const pa_proplist *p, const char *key) {
    if (!p || !key) {
        return NULL;
    }
    const char *v = pa_proplist_gets(p, key);
    return (v && v[0] != '\0') ? v : NULL;
}

static const char *proplist_get_first(const pa_proplist *p, const char *k1, const char *k2) {
    const char *v = proplist_get_nonempty(p, k1);
    return v ? v : proplist_get_nonempty(p, k2);
}

static int is_truthy_str(const char *v) {
    if (!v) {
        return 0;
    }
    return strcmp(v, "1") == 0 || strcmp(v, "true") == 0 || strcmp(v, "yes") == 0;
}

static int has_prefix(const char *s, const char *prefix) {
    if (!s || !prefix) {
        return 0;
    }
    size_t plen = strlen(prefix);
    return strncmp(s, prefix, plen) == 0;
}

static int detect_kanso_managed(const pa_proplist *p, const char *node_name) {
    if (p) {
        if (is_truthy_str(proplist_get_nonempty(p, "kanso.managed"))) {
            return 1;
        }
        if (proplist_get_first(p, "kanso.route_id", "kanso.route-id") != NULL) {
            return 1;
        }
    }
    if (node_name && (has_prefix(node_name, "kanso_split_") ||
                      has_prefix(node_name, "kanso_mic_") ||
                      has_prefix(node_name, "kanso_mirror_") ||
                      has_prefix(node_name, "kanso_vchan_") ||
                      has_prefix(node_name, "kanso_voice_"))) {
        return 1;
    }
    return 0;
}

static int is_internal_monitor_stream(const pa_proplist *p, const char *stream_name) {
    if (p) {
        const char *internal = pa_proplist_gets(p, "kanso.internal");
        if (is_truthy_str(internal)) {
            return 1;
        }
        const char *media_class = pa_proplist_gets(p, "media.class");
        if (media_class && (strcmp(media_class, "Stream/Output/Audio/Internal") == 0 ||
                            strcmp(media_class, "Stream/Input/Audio/Internal") == 0)) {
            return 1;
        }
        const char *node_name = pa_proplist_gets(p, "node.name");
        if (node_name && (has_prefix(node_name, "kanso_internal_") ||
                          has_prefix(node_name, "kanso_router_internal"))) {
            return 1;
        }
        const char *app_id = pa_proplist_gets(p, PA_PROP_APPLICATION_ID);
        if (app_id && (strcmp(app_id, "org.kansoos.Settings") == 0 ||
                       strcmp(app_id, "org.kansoos.AudioRouter") == 0 ||
                       strcmp(app_id, "org.pulseaudio.pavucontrol") == 0)) {
            return 1;
        }
        const char *media_name = pa_proplist_gets(p, PA_PROP_MEDIA_NAME);
        if (media_name && strcmp(media_name, "Peak detect") == 0) {
            return 1;
        }
    }
    if (stream_name && strcmp(stream_name, "Peak detect") == 0) {
        return 1;
    }
    return 0;
}

static pa_proplist *make_internal_proplist(const char *media_name, const char *role) {
    pa_proplist *pl = pa_proplist_new();
    if (!pl) {
        return NULL;
    }
    pa_proplist_sets(pl, PA_PROP_APPLICATION_ID, "org.kansoos.Settings");
    pa_proplist_sets(pl, PA_PROP_APPLICATION_NAME, "Kanso Settings");
    pa_proplist_sets(pl, "kanso.internal", "1");
    if (media_name) {
        pa_proplist_sets(pl, PA_PROP_MEDIA_NAME, media_name);
    }
    if (role) {
        pa_proplist_sets(pl, PA_PROP_MEDIA_ROLE, role);
    }
    return pl;
}

/* ── Owned snapshot data structures ───────────────────────────────────────── */

typedef struct {
    char *name;
    char *description;
    uint32_t priority;
    int32_t available;
    int32_t direction;
    int64_t latency_offset;
} StoredPort;

typedef struct {
    int32_t position;
    char *label;
    uint32_t volume_percent;
} StoredChannel;

typedef struct {
    uint32_t index;
    uint32_t card_index;
    char *name;
    char *description;
    char *active_port;
    char *monitor_source_name;
    char *bus;
    char *form_factor;
    char *icon_name;
    char *sample_spec;
    int32_t kanso_managed;
    char *kanso_route_id;
    char *kanso_parent_node;
    char *kanso_parent_channels;
    char *device_bus_id;
    char *device_serial;
    char *profile_name;
    pa_cvolume raw_volume;
    pa_channel_map channel_map;
    uint32_t volume_percent;
    double volume_db;
    double balance;
    int32_t supports_balance;
    int32_t muted;
    int32_t state;
    StoredChannel *channels;
    uint32_t channel_count;
    StoredPort *ports;
    uint32_t port_count;
} StoredSink;

typedef struct {
    uint32_t index;
    uint32_t card_index;
    char *name;
    char *description;
    char *active_port;
    char *bus;
    char *form_factor;
    char *icon_name;
    char *sample_spec;
    int32_t is_monitor;
    int32_t kanso_managed;
    char *kanso_route_id;
    char *kanso_parent_node;
    char *kanso_parent_channels;
    char *device_bus_id;
    char *device_serial;
    char *profile_name;
    pa_cvolume raw_volume;
    pa_channel_map channel_map;
    uint32_t volume_percent;
    double volume_db;
    double balance;
    int32_t supports_balance;
    int32_t muted;
    int32_t state;
    StoredChannel *channels;
    uint32_t channel_count;
    StoredPort *ports;
    uint32_t port_count;
} StoredSource;

typedef struct {
    char *name;
    char *description;
    uint32_t n_sinks;
    uint32_t n_sources;
    uint32_t priority;
    int32_t available;
} StoredProfile;

typedef struct {
    uint32_t index;
    char *name;
    char *description;
    char *driver;
    char *bus;
    char *icon_name;
    char *active_profile;
    char *device_bus_id;
    char *device_serial;
    char *alsa_components;
    int32_t is_bluetooth;
    int32_t has_pro_audio;
    StoredProfile *profiles;
    uint32_t profile_count;
    StoredPort *ports;
    uint32_t port_count;
} StoredCard;

typedef struct {
    uint32_t index;
    uint32_t device_index;
    pa_cvolume raw_volume;
    uint32_t volume_percent;
    int32_t muted;
    int32_t corked;
    int32_t has_volume;
    int32_t volume_writable;
    char *app_name;
    char *media_name;
    char *icon_name;
    char *binary;
    char *media_role;
    char *sample_spec;
} StoredStream;

typedef struct {
    char *server_name;
    char *server_version;
    char *default_sink_name;
    char *default_source_name;
    char *default_sample_spec;

    StoredSink *sinks;
    uint32_t sink_count;
    uint32_t sink_cap;

    StoredSource *sources;
    uint32_t source_count;
    uint32_t source_cap;

    StoredCard *cards;
    uint32_t card_count;
    uint32_t card_cap;

    StoredStream *sink_inputs;
    uint32_t sink_input_count;
    uint32_t sink_input_cap;

    StoredStream *source_outputs;
    uint32_t source_output_count;
    uint32_t source_output_cap;
} StoredSnapshot;

static void stored_ports_free(StoredPort *ports, uint32_t count) {
    if (!ports) {
        return;
    }
    for (uint32_t i = 0; i < count; i++) {
        free(ports[i].name);
        free(ports[i].description);
    }
    free(ports);
}

static void stored_channels_free(StoredChannel *ch, uint32_t count) {
    if (!ch) {
        return;
    }
    for (uint32_t i = 0; i < count; i++) {
        free(ch[i].label);
    }
    free(ch);
}

static void stored_snapshot_clear(StoredSnapshot *s) {
    if (!s) {
        return;
    }
    free(s->server_name);
    free(s->server_version);
    free(s->default_sink_name);
    free(s->default_source_name);
    free(s->default_sample_spec);

    for (uint32_t i = 0; i < s->sink_count; i++) {
        free(s->sinks[i].name);
        free(s->sinks[i].description);
        free(s->sinks[i].active_port);
        free(s->sinks[i].monitor_source_name);
        free(s->sinks[i].bus);
        free(s->sinks[i].form_factor);
        free(s->sinks[i].icon_name);
        free(s->sinks[i].sample_spec);
        free(s->sinks[i].kanso_route_id);
        free(s->sinks[i].kanso_parent_node);
        free(s->sinks[i].kanso_parent_channels);
        free(s->sinks[i].device_bus_id);
        free(s->sinks[i].device_serial);
        free(s->sinks[i].profile_name);
        stored_channels_free(s->sinks[i].channels, s->sinks[i].channel_count);
        stored_ports_free(s->sinks[i].ports, s->sinks[i].port_count);
    }
    free(s->sinks);

    for (uint32_t i = 0; i < s->source_count; i++) {
        free(s->sources[i].name);
        free(s->sources[i].description);
        free(s->sources[i].active_port);
        free(s->sources[i].bus);
        free(s->sources[i].form_factor);
        free(s->sources[i].icon_name);
        free(s->sources[i].sample_spec);
        free(s->sources[i].kanso_route_id);
        free(s->sources[i].kanso_parent_node);
        free(s->sources[i].kanso_parent_channels);
        free(s->sources[i].device_bus_id);
        free(s->sources[i].device_serial);
        free(s->sources[i].profile_name);
        stored_channels_free(s->sources[i].channels, s->sources[i].channel_count);
        stored_ports_free(s->sources[i].ports, s->sources[i].port_count);
    }
    free(s->sources);

    for (uint32_t i = 0; i < s->card_count; i++) {
        free(s->cards[i].name);
        free(s->cards[i].description);
        free(s->cards[i].driver);
        free(s->cards[i].bus);
        free(s->cards[i].icon_name);
        free(s->cards[i].active_profile);
        free(s->cards[i].device_bus_id);
        free(s->cards[i].device_serial);
        free(s->cards[i].alsa_components);
        for (uint32_t j = 0; j < s->cards[i].profile_count; j++) {
            free(s->cards[i].profiles[j].name);
            free(s->cards[i].profiles[j].description);
        }
        free(s->cards[i].profiles);
        stored_ports_free(s->cards[i].ports, s->cards[i].port_count);
    }
    free(s->cards);

    for (uint32_t i = 0; i < s->sink_input_count; i++) {
        free(s->sink_inputs[i].app_name);
        free(s->sink_inputs[i].media_name);
        free(s->sink_inputs[i].icon_name);
        free(s->sink_inputs[i].binary);
        free(s->sink_inputs[i].media_role);
        free(s->sink_inputs[i].sample_spec);
    }
    free(s->sink_inputs);

    for (uint32_t i = 0; i < s->source_output_count; i++) {
        free(s->source_outputs[i].app_name);
        free(s->source_outputs[i].media_name);
        free(s->source_outputs[i].icon_name);
        free(s->source_outputs[i].binary);
        free(s->source_outputs[i].media_role);
        free(s->source_outputs[i].sample_spec);
    }
    free(s->source_outputs);

    memset(s, 0, sizeof(*s));
}

static void emit_stored_snapshot(
    const StoredSnapshot *s,
    int32_t connected,
    KansoSoundSnapshotCb cb,
    void *user_data) {
    if (!cb) {
        return;
    }

    KansoPaSinkInfo *ffi_sinks = NULL;
    KansoPaChannelInfo **sink_ch_bufs = NULL;
    KansoPaPortInfo **sink_port_bufs = NULL;
    if (s->sink_count > 0) {
        ffi_sinks = (KansoPaSinkInfo *)calloc(s->sink_count, sizeof(KansoPaSinkInfo));
        sink_ch_bufs = (KansoPaChannelInfo **)calloc(s->sink_count, sizeof(KansoPaChannelInfo *));
        sink_port_bufs = (KansoPaPortInfo **)calloc(s->sink_count, sizeof(KansoPaPortInfo *));
        for (uint32_t i = 0; i < s->sink_count; i++) {
            const StoredSink *src = &s->sinks[i];
            if (src->channel_count > 0) {
                sink_ch_bufs[i] =
                    (KansoPaChannelInfo *)calloc(src->channel_count, sizeof(KansoPaChannelInfo));
                for (uint32_t c = 0; c < src->channel_count; c++) {
                    sink_ch_bufs[i][c].position = src->channels[c].position;
                    sink_ch_bufs[i][c].label = src->channels[c].label;
                    sink_ch_bufs[i][c].volume_percent = src->channels[c].volume_percent;
                }
            }
            if (src->port_count > 0) {
                sink_port_bufs[i] =
                    (KansoPaPortInfo *)calloc(src->port_count, sizeof(KansoPaPortInfo));
                for (uint32_t p = 0; p < src->port_count; p++) {
                    sink_port_bufs[i][p].name = src->ports[p].name;
                    sink_port_bufs[i][p].description = src->ports[p].description;
                    sink_port_bufs[i][p].priority = src->ports[p].priority;
                    sink_port_bufs[i][p].available = src->ports[p].available;
                    sink_port_bufs[i][p].direction = src->ports[p].direction;
                    sink_port_bufs[i][p].latency_offset = src->ports[p].latency_offset;
                }
            }
            ffi_sinks[i].index = src->index;
            ffi_sinks[i].card_index = src->card_index;
            ffi_sinks[i].name = src->name;
            ffi_sinks[i].description = src->description;
            ffi_sinks[i].active_port = src->active_port;
            ffi_sinks[i].monitor_source_name = src->monitor_source_name;
            ffi_sinks[i].bus = src->bus;
            ffi_sinks[i].form_factor = src->form_factor;
            ffi_sinks[i].icon_name = src->icon_name;
            ffi_sinks[i].sample_spec = src->sample_spec;
            ffi_sinks[i].kanso_managed = src->kanso_managed;
            ffi_sinks[i].kanso_route_id = src->kanso_route_id;
            ffi_sinks[i].kanso_parent_node = src->kanso_parent_node;
            ffi_sinks[i].kanso_parent_channels = src->kanso_parent_channels;
            ffi_sinks[i].device_bus_id = src->device_bus_id;
            ffi_sinks[i].device_serial = src->device_serial;
            ffi_sinks[i].profile_name = src->profile_name;
            ffi_sinks[i].volume_percent = src->volume_percent;
            ffi_sinks[i].volume_db = src->volume_db;
            ffi_sinks[i].balance = src->balance;
            ffi_sinks[i].supports_balance = src->supports_balance;
            ffi_sinks[i].muted = src->muted;
            ffi_sinks[i].state = src->state;
            ffi_sinks[i].channels = sink_ch_bufs[i];
            ffi_sinks[i].channel_count = src->channel_count;
            ffi_sinks[i].ports = sink_port_bufs[i];
            ffi_sinks[i].port_count = src->port_count;
        }
    }

    KansoPaSourceInfo *ffi_sources = NULL;
    KansoPaChannelInfo **src_ch_bufs = NULL;
    KansoPaPortInfo **src_port_bufs = NULL;
    if (s->source_count > 0) {
        ffi_sources = (KansoPaSourceInfo *)calloc(s->source_count, sizeof(KansoPaSourceInfo));
        src_ch_bufs = (KansoPaChannelInfo **)calloc(s->source_count, sizeof(KansoPaChannelInfo *));
        src_port_bufs = (KansoPaPortInfo **)calloc(s->source_count, sizeof(KansoPaPortInfo *));
        for (uint32_t i = 0; i < s->source_count; i++) {
            const StoredSource *src = &s->sources[i];
            if (src->channel_count > 0) {
                src_ch_bufs[i] =
                    (KansoPaChannelInfo *)calloc(src->channel_count, sizeof(KansoPaChannelInfo));
                for (uint32_t c = 0; c < src->channel_count; c++) {
                    src_ch_bufs[i][c].position = src->channels[c].position;
                    src_ch_bufs[i][c].label = src->channels[c].label;
                    src_ch_bufs[i][c].volume_percent = src->channels[c].volume_percent;
                }
            }
            if (src->port_count > 0) {
                src_port_bufs[i] =
                    (KansoPaPortInfo *)calloc(src->port_count, sizeof(KansoPaPortInfo));
                for (uint32_t p = 0; p < src->port_count; p++) {
                    src_port_bufs[i][p].name = src->ports[p].name;
                    src_port_bufs[i][p].description = src->ports[p].description;
                    src_port_bufs[i][p].priority = src->ports[p].priority;
                    src_port_bufs[i][p].available = src->ports[p].available;
                    src_port_bufs[i][p].direction = src->ports[p].direction;
                    src_port_bufs[i][p].latency_offset = src->ports[p].latency_offset;
                }
            }
            ffi_sources[i].index = src->index;
            ffi_sources[i].card_index = src->card_index;
            ffi_sources[i].name = src->name;
            ffi_sources[i].description = src->description;
            ffi_sources[i].active_port = src->active_port;
            ffi_sources[i].bus = src->bus;
            ffi_sources[i].form_factor = src->form_factor;
            ffi_sources[i].icon_name = src->icon_name;
            ffi_sources[i].sample_spec = src->sample_spec;
            ffi_sources[i].is_monitor = src->is_monitor;
            ffi_sources[i].kanso_managed = src->kanso_managed;
            ffi_sources[i].kanso_route_id = src->kanso_route_id;
            ffi_sources[i].kanso_parent_node = src->kanso_parent_node;
            ffi_sources[i].kanso_parent_channels = src->kanso_parent_channels;
            ffi_sources[i].device_bus_id = src->device_bus_id;
            ffi_sources[i].device_serial = src->device_serial;
            ffi_sources[i].profile_name = src->profile_name;
            ffi_sources[i].volume_percent = src->volume_percent;
            ffi_sources[i].volume_db = src->volume_db;
            ffi_sources[i].balance = src->balance;
            ffi_sources[i].supports_balance = src->supports_balance;
            ffi_sources[i].muted = src->muted;
            ffi_sources[i].state = src->state;
            ffi_sources[i].channels = src_ch_bufs[i];
            ffi_sources[i].channel_count = src->channel_count;
            ffi_sources[i].ports = src_port_bufs[i];
            ffi_sources[i].port_count = src->port_count;
        }
    }

    KansoPaCardInfo *ffi_cards = NULL;
    KansoPaCardProfileInfo **card_prof_bufs = NULL;
    KansoPaPortInfo **card_port_bufs = NULL;
    if (s->card_count > 0) {
        ffi_cards = (KansoPaCardInfo *)calloc(s->card_count, sizeof(KansoPaCardInfo));
        card_prof_bufs =
            (KansoPaCardProfileInfo **)calloc(s->card_count, sizeof(KansoPaCardProfileInfo *));
        card_port_bufs = (KansoPaPortInfo **)calloc(s->card_count, sizeof(KansoPaPortInfo *));
        for (uint32_t i = 0; i < s->card_count; i++) {
            const StoredCard *c = &s->cards[i];
            if (c->profile_count > 0) {
                card_prof_bufs[i] = (KansoPaCardProfileInfo *)calloc(
                    c->profile_count, sizeof(KansoPaCardProfileInfo));
                for (uint32_t j = 0; j < c->profile_count; j++) {
                    card_prof_bufs[i][j].name = c->profiles[j].name;
                    card_prof_bufs[i][j].description = c->profiles[j].description;
                    card_prof_bufs[i][j].n_sinks = c->profiles[j].n_sinks;
                    card_prof_bufs[i][j].n_sources = c->profiles[j].n_sources;
                    card_prof_bufs[i][j].priority = c->profiles[j].priority;
                    card_prof_bufs[i][j].available = c->profiles[j].available;
                }
            }
            if (c->port_count > 0) {
                card_port_bufs[i] =
                    (KansoPaPortInfo *)calloc(c->port_count, sizeof(KansoPaPortInfo));
                for (uint32_t p = 0; p < c->port_count; p++) {
                    card_port_bufs[i][p].name = c->ports[p].name;
                    card_port_bufs[i][p].description = c->ports[p].description;
                    card_port_bufs[i][p].priority = c->ports[p].priority;
                    card_port_bufs[i][p].available = c->ports[p].available;
                    card_port_bufs[i][p].direction = c->ports[p].direction;
                    card_port_bufs[i][p].latency_offset = c->ports[p].latency_offset;
                }
            }
            ffi_cards[i].index = c->index;
            ffi_cards[i].name = c->name;
            ffi_cards[i].description = c->description;
            ffi_cards[i].driver = c->driver;
            ffi_cards[i].bus = c->bus;
            ffi_cards[i].icon_name = c->icon_name;
            ffi_cards[i].active_profile = c->active_profile;
            ffi_cards[i].device_bus_id = c->device_bus_id;
            ffi_cards[i].device_serial = c->device_serial;
            ffi_cards[i].alsa_components = c->alsa_components;
            ffi_cards[i].is_bluetooth = c->is_bluetooth;
            ffi_cards[i].has_pro_audio = c->has_pro_audio;
            ffi_cards[i].profiles = card_prof_bufs[i];
            ffi_cards[i].profile_count = c->profile_count;
            ffi_cards[i].ports = card_port_bufs[i];
            ffi_cards[i].port_count = c->port_count;
        }
    }

    KansoPaStreamInfo *ffi_si = NULL;
    if (s->sink_input_count > 0) {
        ffi_si = (KansoPaStreamInfo *)calloc(s->sink_input_count, sizeof(KansoPaStreamInfo));
        for (uint32_t i = 0; i < s->sink_input_count; i++) {
            const StoredStream *st = &s->sink_inputs[i];
            ffi_si[i].index = st->index;
            ffi_si[i].device_index = st->device_index;
            ffi_si[i].volume_percent = st->volume_percent;
            ffi_si[i].muted = st->muted;
            ffi_si[i].corked = st->corked;
            ffi_si[i].has_volume = st->has_volume;
            ffi_si[i].volume_writable = st->volume_writable;
            ffi_si[i].app_name = st->app_name;
            ffi_si[i].media_name = st->media_name;
            ffi_si[i].icon_name = st->icon_name;
            ffi_si[i].binary = st->binary;
            ffi_si[i].media_role = st->media_role;
            ffi_si[i].sample_spec = st->sample_spec;
        }
    }

    KansoPaStreamInfo *ffi_so = NULL;
    if (s->source_output_count > 0) {
        ffi_so = (KansoPaStreamInfo *)calloc(s->source_output_count, sizeof(KansoPaStreamInfo));
        for (uint32_t i = 0; i < s->source_output_count; i++) {
            const StoredStream *st = &s->source_outputs[i];
            ffi_so[i].index = st->index;
            ffi_so[i].device_index = st->device_index;
            ffi_so[i].volume_percent = st->volume_percent;
            ffi_so[i].muted = st->muted;
            ffi_so[i].corked = st->corked;
            ffi_so[i].has_volume = st->has_volume;
            ffi_so[i].volume_writable = st->volume_writable;
            ffi_so[i].app_name = st->app_name;
            ffi_so[i].media_name = st->media_name;
            ffi_so[i].icon_name = st->icon_name;
            ffi_so[i].binary = st->binary;
            ffi_so[i].media_role = st->media_role;
            ffi_so[i].sample_spec = st->sample_spec;
        }
    }

    KansoSoundSnapshot snap;
    memset(&snap, 0, sizeof(snap));
    snap.connected = connected;
    snap.server_name = s->server_name;
    snap.server_version = s->server_version;
    snap.default_sink_name = s->default_sink_name;
    snap.default_source_name = s->default_source_name;
    snap.default_sample_spec = s->default_sample_spec;
    snap.sinks = ffi_sinks;
    snap.sink_count = s->sink_count;
    snap.sources = ffi_sources;
    snap.source_count = s->source_count;
    snap.cards = ffi_cards;
    snap.card_count = s->card_count;
    snap.sink_inputs = ffi_si;
    snap.sink_input_count = s->sink_input_count;
    snap.source_outputs = ffi_so;
    snap.source_output_count = s->source_output_count;

    cb(&snap, user_data);

    if (sink_ch_bufs) {
        for (uint32_t i = 0; i < s->sink_count; i++) {
            free(sink_ch_bufs[i]);
            free(sink_port_bufs[i]);
        }
        free(sink_ch_bufs);
        free(sink_port_bufs);
    }
    free(ffi_sinks);

    if (src_ch_bufs) {
        for (uint32_t i = 0; i < s->source_count; i++) {
            free(src_ch_bufs[i]);
            free(src_port_bufs[i]);
        }
        free(src_ch_bufs);
        free(src_port_bufs);
    }
    free(ffi_sources);

    if (card_prof_bufs) {
        for (uint32_t i = 0; i < s->card_count; i++) {
            free(card_prof_bufs[i]);
            free(card_port_bufs[i]);
        }
        free(card_prof_bufs);
        free(card_port_bufs);
    }
    free(ffi_cards);
    free(ffi_si);
    free(ffi_so);
}

/* ── Snapshot collection callbacks (shared by live & sync modes) ──────────── */

typedef struct RefreshBatch RefreshBatch;
typedef void (*BatchDoneFn)(RefreshBatch *batch);

struct RefreshBatch {
    void *owner;
    uint64_t gen;
    int pending_ops;
    BatchDoneFn on_done;
    StoredSnapshot snap;
};

static void batch_free(RefreshBatch *batch) {
    if (!batch) {
        return;
    }
    stored_snapshot_clear(&batch->snap);
    free(batch);
}

static void batch_op_done(RefreshBatch *batch) {
    batch->pending_ops--;
    if (batch->pending_ops > 0) {
        return;
    }
    if (batch->on_done) {
        batch->on_done(batch);
    }
    batch_free(batch);
}

static void on_server_info(pa_context *c, const pa_server_info *i, void *userdata) {
    RefreshBatch *b = (RefreshBatch *)userdata;
    if (i) {
        free(b->snap.server_name);
        free(b->snap.server_version);
        free(b->snap.default_sink_name);
        free(b->snap.default_source_name);
        free(b->snap.default_sample_spec);

        b->snap.server_name = xstrdup(i->server_name);
        b->snap.server_version = xstrdup(i->server_version);
        b->snap.default_sink_name = xstrdup(i->default_sink_name);
        b->snap.default_source_name = xstrdup(i->default_source_name);
        char ss[64];
        format_sample_spec(&i->sample_spec, ss, sizeof(ss));
        b->snap.default_sample_spec = xstrdup(ss);
    }
    batch_op_done(b);
}

static StoredChannel *copy_channels(const pa_cvolume *cv, const pa_channel_map *cm, uint32_t *out_n) {
    *out_n = 0;
    if (!cv || cv->channels == 0) {
        return NULL;
    }
    uint32_t n = cv->channels;
    StoredChannel *arr = (StoredChannel *)calloc(n, sizeof(StoredChannel));
    if (!arr) {
        return NULL;
    }
    for (uint32_t i = 0; i < n; i++) {
        pa_channel_position_t pos =
            (cm && i < cm->channels) ? cm->map[i] : PA_CHANNEL_POSITION_MONO;
        const char *lbl = pa_channel_position_to_pretty_string(pos);
        if (!lbl || lbl[0] == '\0') {
            lbl = pa_channel_position_to_string(pos);
        }
        arr[i].position = (int32_t)pos;
        arr[i].label = xstrdup(lbl ? lbl : "Channel");
        arr[i].volume_percent = pa_vol_to_percent(cv->values[i]);
    }
    *out_n = n;
    return arr;
}

static void on_sink_info(pa_context *c, const pa_sink_info *i, int eol, void *userdata) {
    RefreshBatch *b = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(b);
        return;
    }
    if (!i) {
        return;
    }
    if (b->snap.sink_count >= b->snap.sink_cap) {
        uint32_t ncap = b->snap.sink_cap ? b->snap.sink_cap * 2 : 8;
        StoredSink *grown = (StoredSink *)realloc(b->snap.sinks, ncap * sizeof(StoredSink));
        if (!grown) {
            return;
        }
        b->snap.sinks = grown;
        b->snap.sink_cap = ncap;
    }
    StoredSink *dst = &b->snap.sinks[b->snap.sink_count++];
    memset(dst, 0, sizeof(*dst));
    dst->index = i->index;
    dst->card_index = i->card == PA_INVALID_INDEX ? UINT32_MAX : i->card;
    dst->name = xstrdup(i->name);
    dst->description = xstrdup(
        (i->description && i->description[0] != '\0') ? i->description : i->name);
    dst->active_port = xstrdup(i->active_port ? i->active_port->name : "");
    dst->monitor_source_name = xstrdup(i->monitor_source_name);
    dst->bus = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_BUS));
    dst->form_factor = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_FORM_FACTOR));
    dst->icon_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_ICON_NAME));
    char ss[64];
    format_sample_spec(&i->sample_spec, ss, sizeof(ss));
    dst->sample_spec = xstrdup(ss);
    dst->kanso_managed = detect_kanso_managed(i->proplist, i->name);
    dst->kanso_route_id = xstrdup(proplist_get_first(i->proplist, "kanso.route_id", "kanso.route-id"));
    dst->kanso_parent_node = xstrdup(proplist_get_first(i->proplist, "kanso.parent_node", "kanso.parent-node"));
    dst->kanso_parent_channels = xstrdup(proplist_get_first(i->proplist, "kanso.parent_channels", "kanso.parent-channels"));
    dst->device_bus_id = xstrdup(proplist_get_first(i->proplist, "device.bus-id", "device.name"));
    dst->device_serial = xstrdup(proplist_get_nonempty(i->proplist, "device.serial"));
    dst->profile_name = xstrdup(proplist_get_nonempty(i->proplist, "device.profile.name"));
    dst->raw_volume = i->volume;
    dst->channel_map = i->channel_map;
    dst->volume_percent = pa_cvolume_to_percent(&i->volume);
    dst->volume_db = pa_cvolume_to_db(&i->volume);
    dst->supports_balance = pa_channel_map_can_balance(&i->channel_map) ? 1 : 0;
    dst->balance = dst->supports_balance
                       ? (double)pa_cvolume_get_balance(&i->volume, &i->channel_map)
                       : 0.0;
    dst->muted = i->mute ? 1 : 0;
    dst->state = map_sink_state(i->state);
    dst->channels = copy_channels(&i->volume, &i->channel_map, &dst->channel_count);

    if (i->n_ports > 0 && i->ports) {
        dst->ports = (StoredPort *)calloc(i->n_ports, sizeof(StoredPort));
        if (dst->ports) {
            dst->port_count = i->n_ports;
            for (uint32_t p = 0; p < i->n_ports; p++) {
                dst->ports[p].name = xstrdup(i->ports[p]->name);
                dst->ports[p].description = xstrdup(i->ports[p]->description);
                dst->ports[p].priority = i->ports[p]->priority;
                dst->ports[p].available = map_port_avail(i->ports[p]->available);
                dst->ports[p].direction = KANSO_PA_DIR_OUTPUT;
                dst->ports[p].latency_offset = 0;
            }
        }
    }
}

static void on_source_info(pa_context *c, const pa_source_info *i, int eol, void *userdata) {
    RefreshBatch *b = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(b);
        return;
    }
    if (!i) {
        return;
    }
    if (b->snap.source_count >= b->snap.source_cap) {
        uint32_t ncap = b->snap.source_cap ? b->snap.source_cap * 2 : 8;
        StoredSource *grown =
            (StoredSource *)realloc(b->snap.sources, ncap * sizeof(StoredSource));
        if (!grown) {
            return;
        }
        b->snap.sources = grown;
        b->snap.source_cap = ncap;
    }
    StoredSource *dst = &b->snap.sources[b->snap.source_count++];
    memset(dst, 0, sizeof(*dst));
    dst->index = i->index;
    dst->card_index = i->card == PA_INVALID_INDEX ? UINT32_MAX : i->card;
    dst->name = xstrdup(i->name);
    dst->description = xstrdup(
        (i->description && i->description[0] != '\0') ? i->description : i->name);
    dst->active_port = xstrdup(i->active_port ? i->active_port->name : "");
    dst->bus = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_BUS));
    dst->form_factor = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_FORM_FACTOR));
    dst->icon_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_ICON_NAME));
    char ss[64];
    format_sample_spec(&i->sample_spec, ss, sizeof(ss));
    dst->sample_spec = xstrdup(ss);
    dst->is_monitor = (i->monitor_of_sink != PA_INVALID_INDEX) ? 1 : 0;
    dst->kanso_managed = detect_kanso_managed(i->proplist, i->name);
    dst->kanso_route_id = xstrdup(proplist_get_first(i->proplist, "kanso.route_id", "kanso.route-id"));
    dst->kanso_parent_node = xstrdup(proplist_get_first(i->proplist, "kanso.parent_node", "kanso.parent-node"));
    dst->kanso_parent_channels = xstrdup(proplist_get_first(i->proplist, "kanso.parent_channels", "kanso.parent-channels"));
    dst->device_bus_id = xstrdup(proplist_get_first(i->proplist, "device.bus-id", "device.name"));
    dst->device_serial = xstrdup(proplist_get_nonempty(i->proplist, "device.serial"));
    dst->profile_name = xstrdup(proplist_get_nonempty(i->proplist, "device.profile.name"));
    dst->raw_volume = i->volume;
    dst->channel_map = i->channel_map;
    dst->volume_percent = pa_cvolume_to_percent(&i->volume);
    dst->volume_db = pa_cvolume_to_db(&i->volume);
    dst->supports_balance = pa_channel_map_can_balance(&i->channel_map) ? 1 : 0;
    dst->balance = dst->supports_balance
                       ? (double)pa_cvolume_get_balance(&i->volume, &i->channel_map)
                       : 0.0;
    dst->muted = i->mute ? 1 : 0;
    dst->state = map_source_state(i->state);
    dst->channels = copy_channels(&i->volume, &i->channel_map, &dst->channel_count);

    if (i->n_ports > 0 && i->ports) {
        dst->ports = (StoredPort *)calloc(i->n_ports, sizeof(StoredPort));
        if (dst->ports) {
            dst->port_count = i->n_ports;
            for (uint32_t p = 0; p < i->n_ports; p++) {
                dst->ports[p].name = xstrdup(i->ports[p]->name);
                dst->ports[p].description = xstrdup(i->ports[p]->description);
                dst->ports[p].priority = i->ports[p]->priority;
                dst->ports[p].available = map_port_avail(i->ports[p]->available);
                dst->ports[p].direction = KANSO_PA_DIR_INPUT;
                dst->ports[p].latency_offset = 0;
            }
        }
    }
}

static void on_card_info(pa_context *c, const pa_card_info *i, int eol, void *userdata) {
    RefreshBatch *b = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(b);
        return;
    }
    if (!i) {
        return;
    }
    if (b->snap.card_count >= b->snap.card_cap) {
        uint32_t ncap = b->snap.card_cap ? b->snap.card_cap * 2 : 8;
        StoredCard *grown = (StoredCard *)realloc(b->snap.cards, ncap * sizeof(StoredCard));
        if (!grown) {
            return;
        }
        b->snap.cards = grown;
        b->snap.card_cap = ncap;
    }
    StoredCard *dst = &b->snap.cards[b->snap.card_count++];
    memset(dst, 0, sizeof(*dst));
    dst->index = i->index;
    dst->name = xstrdup(i->name);
    const char *desc = proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_DESCRIPTION);
    if (!desc) {
        desc = proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_PRODUCT_NAME);
    }
    dst->description = xstrdup(desc ? desc : i->name);
    dst->driver = xstrdup(i->driver);
    dst->bus = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_BUS));
    dst->icon_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_DEVICE_ICON_NAME));
    dst->active_profile = xstrdup(i->active_profile2 ? i->active_profile2->name : "");
    dst->device_bus_id = xstrdup(proplist_get_first(i->proplist, "device.bus-id", "device.name"));
    dst->device_serial = xstrdup(proplist_get_nonempty(i->proplist, "device.serial"));
    dst->alsa_components = xstrdup(proplist_get_nonempty(i->proplist, "alsa.components"));
    dst->is_bluetooth = ((dst->bus && strcmp(dst->bus, "bluetooth") == 0) ||
                         has_prefix(i->name, "bluez_card."))
                            ? 1
                            : 0;
    dst->has_pro_audio = 0;

    if (i->n_profiles > 0 && i->profiles2) {
        dst->profiles = (StoredProfile *)calloc(i->n_profiles, sizeof(StoredProfile));
        if (dst->profiles) {
            dst->profile_count = i->n_profiles;
            for (uint32_t j = 0; j < i->n_profiles; j++) {
                dst->profiles[j].name = xstrdup(i->profiles2[j]->name);
                dst->profiles[j].description = xstrdup(i->profiles2[j]->description);
                dst->profiles[j].n_sinks = i->profiles2[j]->n_sinks;
                dst->profiles[j].n_sources = i->profiles2[j]->n_sources;
                dst->profiles[j].priority = i->profiles2[j]->priority;
                dst->profiles[j].available = i->profiles2[j]->available ? 1 : 0;
                if (i->profiles2[j]->name && strcmp(i->profiles2[j]->name, "pro-audio") == 0) {
                    dst->has_pro_audio = 1;
                }
            }
        }
    }

    if (i->n_ports > 0 && i->ports) {
        dst->ports = (StoredPort *)calloc(i->n_ports, sizeof(StoredPort));
        if (dst->ports) {
            dst->port_count = i->n_ports;
            for (uint32_t p = 0; p < i->n_ports; p++) {
                dst->ports[p].name = xstrdup(i->ports[p]->name);
                dst->ports[p].description = xstrdup(i->ports[p]->description);
                dst->ports[p].priority = i->ports[p]->priority;
                dst->ports[p].available = map_port_avail(i->ports[p]->available);
                dst->ports[p].direction =
                    (i->ports[p]->direction == PA_DIRECTION_INPUT)
                        ? KANSO_PA_DIR_INPUT
                        : KANSO_PA_DIR_OUTPUT;
                dst->ports[p].latency_offset = i->ports[p]->latency_offset;
            }
        }
    }
}

static void on_sink_input_info(
    pa_context *c,
    const pa_sink_input_info *i,
    int eol,
    void *userdata) {
    RefreshBatch *b = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(b);
        return;
    }
    if (!i || is_internal_monitor_stream(i->proplist, i->name)) {
        return;
    }
    const char *role = proplist_get_nonempty(i->proplist, PA_PROP_MEDIA_ROLE);
    if (role && strcmp(role, "event") == 0) {
        return;
    }

    if (b->snap.sink_input_count >= b->snap.sink_input_cap) {
        uint32_t ncap = b->snap.sink_input_cap ? b->snap.sink_input_cap * 2 : 8;
        StoredStream *grown =
            (StoredStream *)realloc(b->snap.sink_inputs, ncap * sizeof(StoredStream));
        if (!grown) {
            return;
        }
        b->snap.sink_inputs = grown;
        b->snap.sink_input_cap = ncap;
    }
    StoredStream *dst = &b->snap.sink_inputs[b->snap.sink_input_count++];
    memset(dst, 0, sizeof(*dst));
    dst->index = i->index;
    dst->device_index = i->sink;
    dst->raw_volume = i->volume;
    dst->volume_percent = pa_cvolume_to_percent(&i->volume);
    dst->muted = i->mute ? 1 : 0;
    dst->corked = i->corked ? 1 : 0;
    dst->has_volume = i->has_volume ? 1 : 0;
    dst->volume_writable = i->volume_writable ? 1 : 0;
    dst->app_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_APPLICATION_NAME));
    const char *media = proplist_get_nonempty(i->proplist, PA_PROP_MEDIA_NAME);
    dst->media_name = xstrdup(media ? media : i->name);
    dst->icon_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_APPLICATION_ICON_NAME));
    dst->binary = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_APPLICATION_PROCESS_BINARY));
    dst->media_role = xstrdup(role);
    char ss[64];
    format_sample_spec(&i->sample_spec, ss, sizeof(ss));
    dst->sample_spec = xstrdup(ss);
}

static void on_source_output_info(
    pa_context *c,
    const pa_source_output_info *i,
    int eol,
    void *userdata) {
    RefreshBatch *b = (RefreshBatch *)userdata;
    if (eol != 0) {
        batch_op_done(b);
        return;
    }
    if (!i || is_internal_monitor_stream(i->proplist, i->name)) {
        return;
    }

    if (b->snap.source_output_count >= b->snap.source_output_cap) {
        uint32_t ncap = b->snap.source_output_cap ? b->snap.source_output_cap * 2 : 8;
        StoredStream *grown =
            (StoredStream *)realloc(b->snap.source_outputs, ncap * sizeof(StoredStream));
        if (!grown) {
            return;
        }
        b->snap.source_outputs = grown;
        b->snap.source_output_cap = ncap;
    }
    StoredStream *dst = &b->snap.source_outputs[b->snap.source_output_count++];
    memset(dst, 0, sizeof(*dst));
    dst->index = i->index;
    dst->device_index = i->source;
    dst->raw_volume = i->volume;
    dst->volume_percent = pa_cvolume_to_percent(&i->volume);
    dst->muted = i->mute ? 1 : 0;
    dst->corked = i->corked ? 1 : 0;
    dst->has_volume = i->has_volume ? 1 : 0;
    dst->volume_writable = i->volume_writable ? 1 : 0;
    dst->app_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_APPLICATION_NAME));
    const char *media = proplist_get_nonempty(i->proplist, PA_PROP_MEDIA_NAME);
    dst->media_name = xstrdup(media ? media : i->name);
    dst->icon_name = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_APPLICATION_ICON_NAME));
    dst->binary = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_APPLICATION_PROCESS_BINARY));
    dst->media_role = xstrdup(proplist_get_nonempty(i->proplist, PA_PROP_MEDIA_ROLE));
    char ss[64];
    format_sample_spec(&i->sample_spec, ss, sizeof(ss));
    dst->sample_spec = xstrdup(ss);
}

static void start_batch_queries(pa_context *ctx, RefreshBatch *batch) {
    pa_operation *op;
    op = pa_context_get_server_info(ctx, on_server_info, batch);
    if (op) {
        batch->pending_ops++;
        pa_operation_unref(op);
    }
    op = pa_context_get_sink_info_list(ctx, on_sink_info, batch);
    if (op) {
        batch->pending_ops++;
        pa_operation_unref(op);
    }
    op = pa_context_get_source_info_list(ctx, on_source_info, batch);
    if (op) {
        batch->pending_ops++;
        pa_operation_unref(op);
    }
    op = pa_context_get_card_info_list(ctx, on_card_info, batch);
    if (op) {
        batch->pending_ops++;
        pa_operation_unref(op);
    }
    op = pa_context_get_sink_input_info_list(ctx, on_sink_input_info, batch);
    if (op) {
        batch->pending_ops++;
        pa_operation_unref(op);
    }
    op = pa_context_get_source_output_info_list(ctx, on_source_output_info, batch);
    if (op) {
        batch->pending_ops++;
        pa_operation_unref(op);
    }
}

/* ── Live threaded bridge (meters, speaker test, mic self-test) ───────────── */

typedef struct {
    KansoSoundBridge *bridge;
    pa_stream *stream;
    uint32_t sink_input_index;
    char *source_name;
    float peak;
} StreamPeakMonitor;

struct KansoSoundBridge {
    pa_threaded_mainloop *ml;
    pa_context *ctx;
    KansoSoundSnapshotCb cb;
    void *user_data;

    int connected;
    int destroyed;
    int meters_active;
    uint64_t refresh_gen;

    pa_time_event *refresh_timer;
    pa_time_event *reconnect_timer;

    StoredSnapshot snap;

    /* Live peak level monitors */
    pa_stream *output_meter_stream;
    char *output_meter_source;
    float output_peak;

    pa_stream *input_meter_stream;
    char *input_meter_source;
    float input_peak;

    StreamPeakMonitor stream_monitors[KANSO_MAX_STREAM_MONITORS];
    uint32_t stream_monitor_count;

    /* Speaker / alert test tone stream */
    pa_stream *test_stream;
    int32_t test_active;
    int32_t test_channel;
    int32_t test_is_alert;
    uint32_t test_channels;
    uint32_t test_total_frames;
    uint32_t test_pos_frames;
    int test_draining;

    /* Feedback-free mic test (record up to 4s, then play back) */
    int32_t mic_test_state;
    pa_stream *mic_rec_stream;
    pa_stream *mic_play_stream;
    char *mic_play_sink_name;
    float *mic_buf;
    uint32_t mic_recorded_frames;
    uint32_t mic_played_frames;
    int mic_play_draining;
};

static void destroy_pa_stream(pa_stream **slot) {
    if (!slot || !*slot) {
        return;
    }
    pa_stream *s = *slot;
    *slot = NULL;
    pa_stream_set_read_callback(s, NULL, NULL);
    pa_stream_set_write_callback(s, NULL, NULL);
    pa_stream_set_state_callback(s, NULL, NULL);
    pa_stream_disconnect(s);
    pa_stream_unref(s);
}

static void stop_speaker_test_locked(KansoSoundBridge *b) {
    destroy_pa_stream(&b->test_stream);
    b->test_active = 0;
    b->test_channel = -1;
    b->test_is_alert = 0;
    b->test_total_frames = 0;
    b->test_pos_frames = 0;
    b->test_draining = 0;
}

static void stop_mic_test_locked(KansoSoundBridge *b) {
    destroy_pa_stream(&b->mic_rec_stream);
    destroy_pa_stream(&b->mic_play_stream);
    free(b->mic_play_sink_name);
    b->mic_play_sink_name = NULL;
    free(b->mic_buf);
    b->mic_buf = NULL;
    b->mic_recorded_frames = 0;
    b->mic_played_frames = 0;
    b->mic_play_draining = 0;
    b->mic_test_state = KANSO_MIC_TEST_IDLE;
}

static void stop_all_meters_locked(KansoSoundBridge *b) {
    destroy_pa_stream(&b->output_meter_stream);
    free(b->output_meter_source);
    b->output_meter_source = NULL;
    b->output_peak = 0.0f;

    destroy_pa_stream(&b->input_meter_stream);
    free(b->input_meter_source);
    b->input_meter_source = NULL;
    b->input_peak = 0.0f;

    for (uint32_t i = 0; i < b->stream_monitor_count; i++) {
        destroy_pa_stream(&b->stream_monitors[i].stream);
        free(b->stream_monitors[i].source_name);
        b->stream_monitors[i].source_name = NULL;
        b->stream_monitors[i].peak = 0.0f;
    }
    b->stream_monitor_count = 0;
}

static float extract_peak_from_stream(pa_stream *s) {
    const void *data = NULL;
    size_t length = 0;
    float peak = -1.0f;
    while (pa_stream_peek(s, &data, &length) >= 0 && length > 0) {
        if (data && length >= sizeof(float)) {
            size_t count = length / sizeof(float);
            const float *samples = (const float *)data;
            for (size_t i = 0; i < count; i++) {
                float v = fabsf(samples[i]);
                if (v > peak) {
                    peak = v;
                }
            }
        }
        pa_stream_drop(s);
    }
    if (peak < 0.0f) {
        return -1.0f;
    }
    if (peak > 1.0f) {
        peak = 1.0f;
    }
    return peak;
}

static void on_output_meter_read(pa_stream *s, size_t nbytes, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    float p = extract_peak_from_stream(s);
    if (b && !b->destroyed && p >= 0.0f) {
        b->output_peak = p;
    }
}

static void on_input_meter_read(pa_stream *s, size_t nbytes, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    float p = extract_peak_from_stream(s);
    if (b && !b->destroyed && p >= 0.0f) {
        b->input_peak = p;
    }
}

static void on_stream_meter_read(pa_stream *s, size_t nbytes, void *userdata) {
    StreamPeakMonitor *m = (StreamPeakMonitor *)userdata;
    float p = extract_peak_from_stream(s);
    if (m && m->bridge && !m->bridge->destroyed && p >= 0.0f) {
        m->peak = p;
    }
}

static pa_stream *open_peak_stream(
    pa_context *ctx,
    const char *source_name,
    uint32_t monitor_sink_input,
    pa_stream_request_cb_t read_cb,
    void *userdata) {
    if (!ctx || pa_context_get_state(ctx) != PA_CONTEXT_READY || !source_name ||
        source_name[0] == '\0') {
        return NULL;
    }

    pa_sample_spec ss;
    ss.format = PA_SAMPLE_FLOAT32NE;
    ss.rate = 25;
    ss.channels = 1;

    pa_proplist *pl = make_internal_proplist("Peak detect", "event");
    pa_stream *s = pa_stream_new_with_proplist(ctx, "Peak detect", &ss, NULL, pl);
    if (pl) {
        pa_proplist_free(pl);
    }
    if (!s) {
        return NULL;
    }

    if (monitor_sink_input != PA_INVALID_INDEX) {
        pa_stream_set_monitor_stream(s, monitor_sink_input);
    }

    pa_stream_set_read_callback(s, read_cb, userdata);

    pa_buffer_attr attr;
    memset(&attr, 0, sizeof(attr));
    attr.fragsize = sizeof(float);
    attr.maxlength = (uint32_t)-1;

    pa_stream_flags_t flags = (pa_stream_flags_t)(
        PA_STREAM_DONT_MOVE |
        PA_STREAM_PEAK_DETECT |
        PA_STREAM_ADJUST_LATENCY |
        PA_STREAM_DONT_INHIBIT_AUTO_SUSPEND);

    if (pa_stream_connect_record(s, source_name, &attr, flags) < 0) {
        pa_stream_set_read_callback(s, NULL, NULL);
        pa_stream_unref(s);
        return NULL;
    }
    return s;
}

static const StoredSink *find_sink_by_name(const StoredSnapshot *snap, const char *name) {
    if (!name || name[0] == '\0') {
        return NULL;
    }
    for (uint32_t i = 0; i < snap->sink_count; i++) {
        if (snap->sinks[i].name && strcmp(snap->sinks[i].name, name) == 0) {
            return &snap->sinks[i];
        }
    }
    return NULL;
}

static const StoredSink *find_sink_by_index(const StoredSnapshot *snap, uint32_t idx) {
    for (uint32_t i = 0; i < snap->sink_count; i++) {
        if (snap->sinks[i].index == idx) {
            return &snap->sinks[i];
        }
    }
    return NULL;
}

static const StoredSource *find_source_by_name(const StoredSnapshot *snap, const char *name) {
    if (!name || name[0] == '\0') {
        return NULL;
    }
    for (uint32_t i = 0; i < snap->source_count; i++) {
        if (snap->sources[i].name && strcmp(snap->sources[i].name, name) == 0) {
            return &snap->sources[i];
        }
    }
    return NULL;
}

static void sync_peak_streams_locked(KansoSoundBridge *b) {
    if (!b || b->destroyed || !b->connected || !b->ctx ||
        pa_context_get_state(b->ctx) != PA_CONTEXT_READY || !b->meters_active) {
        stop_all_meters_locked(b);
        return;
    }

    /* 1. Default output monitor stream */
    const StoredSink *def_sink = find_sink_by_name(&b->snap, b->snap.default_sink_name);
    if (!def_sink && b->snap.sink_count > 0) {
        def_sink = &b->snap.sinks[0];
    }
    const char *want_out_src = (def_sink && def_sink->monitor_source_name &&
                                def_sink->monitor_source_name[0] != '\0')
                                   ? def_sink->monitor_source_name
                                   : NULL;
    if (!want_out_src) {
        destroy_pa_stream(&b->output_meter_stream);
        free(b->output_meter_source);
        b->output_meter_source = NULL;
        b->output_peak = 0.0f;
    } else if (!b->output_meter_stream || !b->output_meter_source ||
               strcmp(b->output_meter_source, want_out_src) != 0) {
        destroy_pa_stream(&b->output_meter_stream);
        free(b->output_meter_source);
        b->output_meter_source = xstrdup(want_out_src);
        b->output_peak = 0.0f;
        b->output_meter_stream = open_peak_stream(
            b->ctx, want_out_src, PA_INVALID_INDEX, on_output_meter_read, b);
    }

    /* 2. Default input monitor stream */
    const StoredSource *def_src = find_source_by_name(&b->snap, b->snap.default_source_name);
    if (def_src && def_src->is_monitor) {
        def_src = NULL;
    }
    if (!def_src) {
        for (uint32_t i = 0; i < b->snap.source_count; i++) {
            if (!b->snap.sources[i].is_monitor) {
                def_src = &b->snap.sources[i];
                break;
            }
        }
    }
    const char *want_in_src =
        (def_src && def_src->name && def_src->name[0] != '\0') ? def_src->name : NULL;
    if (!want_in_src) {
        destroy_pa_stream(&b->input_meter_stream);
        free(b->input_meter_source);
        b->input_meter_source = NULL;
        b->input_peak = 0.0f;
    } else if (!b->input_meter_stream || !b->input_meter_source ||
               strcmp(b->input_meter_source, want_in_src) != 0) {
        destroy_pa_stream(&b->input_meter_stream);
        free(b->input_meter_source);
        b->input_meter_source = xstrdup(want_in_src);
        b->input_peak = 0.0f;
        b->input_meter_stream = open_peak_stream(
            b->ctx, want_in_src, PA_INVALID_INDEX, on_input_meter_read, b);
    }

    /* 3. Per-app playback stream peak monitors (remove stale, add new) */
    uint32_t kept = 0;
    for (uint32_t i = 0; i < b->stream_monitor_count; i++) {
        StreamPeakMonitor *m = &b->stream_monitors[i];
        int still_exists = 0;
        const char *expected_src = NULL;
        for (uint32_t j = 0; j < b->snap.sink_input_count; j++) {
            if (b->snap.sink_inputs[j].index == m->sink_input_index) {
                const StoredSink *sk =
                    find_sink_by_index(&b->snap, b->snap.sink_inputs[j].device_index);
                if (sk && sk->monitor_source_name && sk->monitor_source_name[0] != '\0') {
                    expected_src = sk->monitor_source_name;
                    if (m->source_name && strcmp(m->source_name, expected_src) == 0 && m->stream) {
                        still_exists = 1;
                    }
                }
                break;
            }
        }
        if (still_exists) {
            if (kept != i) {
                b->stream_monitors[kept] = *m;
                pa_stream_set_read_callback(
                    b->stream_monitors[kept].stream,
                    on_stream_meter_read,
                    &b->stream_monitors[kept]);
                memset(m, 0, sizeof(*m));
            }
            kept++;
        } else {
            destroy_pa_stream(&m->stream);
            free(m->source_name);
            memset(m, 0, sizeof(*m));
        }
    }
    b->stream_monitor_count = kept;

    for (uint32_t j = 0;
         j < b->snap.sink_input_count && b->stream_monitor_count < KANSO_MAX_STREAM_MONITORS;
         j++) {
        uint32_t si_idx = b->snap.sink_inputs[j].index;
        int already = 0;
        for (uint32_t i = 0; i < b->stream_monitor_count; i++) {
            if (b->stream_monitors[i].sink_input_index == si_idx) {
                already = 1;
                break;
            }
        }
        if (already) {
            continue;
        }
        const StoredSink *sk = find_sink_by_index(&b->snap, b->snap.sink_inputs[j].device_index);
        if (!sk || !sk->monitor_source_name || sk->monitor_source_name[0] == '\0') {
            continue;
        }
        StreamPeakMonitor *slot = &b->stream_monitors[b->stream_monitor_count];
        memset(slot, 0, sizeof(*slot));
        slot->bridge = b;
        slot->sink_input_index = si_idx;
        slot->source_name = xstrdup(sk->monitor_source_name);
        slot->peak = 0.0f;
        slot->stream = open_peak_stream(
            b->ctx, slot->source_name, si_idx, on_stream_meter_read, slot);
        if (slot->stream) {
            b->stream_monitor_count++;
        } else {
            free(slot->source_name);
            memset(slot, 0, sizeof(*slot));
        }
    }
}

/* ── Live refresh & connection management ─────────────────────────────────── */

static void live_batch_done(RefreshBatch *batch) {
    KansoSoundBridge *b = (KansoSoundBridge *)batch->owner;
    if (!b || b->destroyed || batch->gen != b->refresh_gen) {
        return;
    }
    stored_snapshot_clear(&b->snap);
    b->snap = batch->snap;
    memset(&batch->snap, 0, sizeof(batch->snap));

    sync_peak_streams_locked(b);
    emit_stored_snapshot(&b->snap, b->connected, b->cb, b->user_data);
}

static void start_live_refresh_locked(KansoSoundBridge *b) {
    if (!b || b->destroyed || !b->ctx || pa_context_get_state(b->ctx) != PA_CONTEXT_READY) {
        return;
    }
    b->refresh_gen++;
    RefreshBatch *batch = (RefreshBatch *)calloc(1, sizeof(RefreshBatch));
    if (!batch) {
        return;
    }
    batch->owner = b;
    batch->gen = b->refresh_gen;
    batch->on_done = live_batch_done;
    start_batch_queries(b->ctx, batch);
    if (batch->pending_ops == 0) {
        batch_free(batch);
    }
}

static void on_refresh_timer(
    pa_mainloop_api *api,
    pa_time_event *e,
    const struct timeval *tv,
    void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (b && b->refresh_timer == e) {
        api->time_free(e);
        b->refresh_timer = NULL;
    }
    if (b && !b->destroyed && b->connected) {
        start_live_refresh_locked(b);
    }
}

static void schedule_live_refresh_locked(KansoSoundBridge *b) {
    if (!b || b->destroyed || !b->connected || !b->ml) {
        return;
    }
    if (b->refresh_timer) {
        return;
    }
    struct timeval tv;
    pa_gettimeofday(&tv);
    pa_timeval_add(&tv, (pa_usec_t)20000); /* 20ms debounce */
    pa_mainloop_api *api = pa_threaded_mainloop_get_api(b->ml);
    b->refresh_timer = api->time_new(api, &tv, on_refresh_timer, b);
}

static void connect_live_context_locked(KansoSoundBridge *b);

static void on_reconnect_timer(
    pa_mainloop_api *api,
    pa_time_event *e,
    const struct timeval *tv,
    void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (b && b->reconnect_timer == e) {
        api->time_free(e);
        b->reconnect_timer = NULL;
    }
    if (b && !b->destroyed) {
        connect_live_context_locked(b);
    }
}

static void schedule_reconnect_locked(KansoSoundBridge *b) {
    if (!b || b->destroyed || !b->ml || b->reconnect_timer) {
        return;
    }
    struct timeval tv;
    pa_gettimeofday(&tv);
    pa_timeval_add(&tv, (pa_usec_t)2000000); /* 2s retry */
    pa_mainloop_api *api = pa_threaded_mainloop_get_api(b->ml);
    b->reconnect_timer = api->time_new(api, &tv, on_reconnect_timer, b);
}

static void on_subscribe_event(
    pa_context *c,
    pa_subscription_event_type_t t,
    uint32_t idx,
    void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    pa_subscription_event_type_t fac = t & PA_SUBSCRIPTION_EVENT_FACILITY_MASK;
    if (fac == PA_SUBSCRIPTION_EVENT_SINK ||
        fac == PA_SUBSCRIPTION_EVENT_SOURCE ||
        fac == PA_SUBSCRIPTION_EVENT_SINK_INPUT ||
        fac == PA_SUBSCRIPTION_EVENT_SOURCE_OUTPUT ||
        fac == PA_SUBSCRIPTION_EVENT_CARD ||
        fac == PA_SUBSCRIPTION_EVENT_SERVER) {
        schedule_live_refresh_locked(b);
    }
}

static void on_live_context_state(pa_context *c, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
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
                    PA_SUBSCRIPTION_MASK_SOURCE_OUTPUT |
                    PA_SUBSCRIPTION_MASK_CARD |
                    PA_SUBSCRIPTION_MASK_SERVER),
                NULL,
                NULL);
            if (op) {
                pa_operation_unref(op);
            }
            start_live_refresh_locked(b);
            break;
        }
        case PA_CONTEXT_FAILED:
        case PA_CONTEXT_TERMINATED: {
            b->connected = 0;
            stop_all_meters_locked(b);
            stop_speaker_test_locked(b);
            stop_mic_test_locked(b);
            stored_snapshot_clear(&b->snap);
            emit_stored_snapshot(&b->snap, 0, b->cb, b->user_data);

            pa_context_set_state_callback(c, NULL, NULL);
            pa_context_set_subscribe_callback(c, NULL, NULL);
            pa_context_unref(c);
            b->ctx = NULL;
            schedule_reconnect_locked(b);
            break;
        }
        default:
            break;
    }
}

static void connect_live_context_locked(KansoSoundBridge *b) {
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
    pa_mainloop_api *api = pa_threaded_mainloop_get_api(b->ml);
    pa_proplist *pl = make_internal_proplist(NULL, NULL);
    b->ctx = pa_context_new_with_proplist(api, "Kanso Settings", pl);
    if (pl) {
        pa_proplist_free(pl);
    }
    if (!b->ctx) {
        schedule_reconnect_locked(b);
        return;
    }
    pa_context_set_state_callback(b->ctx, on_live_context_state, b);
    /* The state callback can report PA_CONTEXT_FAILED synchronously, release
     * the context and schedule the reconnect before connect() returns. */
    if (pa_context_connect(b->ctx, NULL, PA_CONTEXT_NOFLAGS, NULL) < 0 && b->ctx) {
        pa_context_set_state_callback(b->ctx, NULL, NULL);
        pa_context_unref(b->ctx);
        b->ctx = NULL;
        schedule_reconnect_locked(b);
    }
}

KansoSoundBridge *kanso_sound_new(KansoSoundSnapshotCb cb, void *user_data) {
    KansoSoundBridge *b = (KansoSoundBridge *)calloc(1, sizeof(KansoSoundBridge));
    if (!b) {
        return NULL;
    }
    b->cb = cb;
    b->user_data = user_data;
    b->test_channel = -1;

    b->ml = pa_threaded_mainloop_new();
    if (!b->ml) {
        free(b);
        return NULL;
    }
    if (pa_threaded_mainloop_start(b->ml) < 0) {
        pa_threaded_mainloop_free(b->ml);
        free(b);
        return NULL;
    }

    pa_threaded_mainloop_lock(b->ml);
    connect_live_context_locked(b);
    pa_threaded_mainloop_unlock(b->ml);
    return b;
}

void kanso_sound_free(KansoSoundBridge *b) {
    if (!b) {
        return;
    }
    if (b->ml) {
        pa_threaded_mainloop_lock(b->ml);
        b->destroyed = 1;
        b->cb = NULL;
        pa_mainloop_api *api = pa_threaded_mainloop_get_api(b->ml);
        if (b->refresh_timer) {
            api->time_free(b->refresh_timer);
            b->refresh_timer = NULL;
        }
        if (b->reconnect_timer) {
            api->time_free(b->reconnect_timer);
            b->reconnect_timer = NULL;
        }
        stop_all_meters_locked(b);
        stop_speaker_test_locked(b);
        stop_mic_test_locked(b);
        if (b->ctx) {
            pa_context_set_state_callback(b->ctx, NULL, NULL);
            pa_context_set_subscribe_callback(b->ctx, NULL, NULL);
            pa_context_disconnect(b->ctx);
            pa_context_unref(b->ctx);
            b->ctx = NULL;
        }
        pa_threaded_mainloop_unlock(b->ml);
        pa_threaded_mainloop_stop(b->ml);
        pa_threaded_mainloop_free(b->ml);
        b->ml = NULL;
    }
    stored_snapshot_clear(&b->snap);
    free(b);
}

void kanso_sound_refresh(KansoSoundBridge *b) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed) {
        if (b->connected) {
            start_live_refresh_locked(b);
        } else if (!b->ctx) {
            connect_live_context_locked(b);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_meters_active(KansoSoundBridge *b, int32_t active) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed) {
        int next = active ? 1 : 0;
        if (b->meters_active != next) {
            b->meters_active = next;
            if (next) {
                sync_peak_streams_locked(b);
            } else {
                stop_all_meters_locked(b);
                stop_speaker_test_locked(b);
                stop_mic_test_locked(b);
            }
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_read_meters(KansoSoundBridge *b, KansoSoundMetersCb cb, void *user_data) {
    if (!b || !b->ml || !cb) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    KansoPaStreamPeak peaks[KANSO_MAX_STREAM_MONITORS];
    uint32_t n_peaks = b->stream_monitor_count;
    if (n_peaks > KANSO_MAX_STREAM_MONITORS) {
        n_peaks = KANSO_MAX_STREAM_MONITORS;
    }
    for (uint32_t i = 0; i < n_peaks; i++) {
        peaks[i].index = b->stream_monitors[i].sink_input_index;
        peaks[i].peak = b->stream_monitors[i].peak;
    }

    float mic_progress = 0.0f;
    if (b->mic_test_state == KANSO_MIC_TEST_RECORDING) {
        mic_progress = (float)b->mic_recorded_frames / (float)KANSO_MIC_TEST_MAX_FRAMES;
    } else if (b->mic_test_state == KANSO_MIC_TEST_PLAYING && b->mic_recorded_frames > 0) {
        mic_progress = (float)b->mic_played_frames / (float)b->mic_recorded_frames;
    }
    if (mic_progress > 1.0f) {
        mic_progress = 1.0f;
    }

    KansoSoundMeters m;
    m.output_peak = b->output_peak;
    m.input_peak = b->input_peak;
    m.mic_test_state = b->mic_test_state;
    m.mic_test_progress = mic_progress;
    m.speaker_test_active = b->test_active;
    m.speaker_test_channel = b->test_channel;
    m.stream_peaks = n_peaks > 0 ? peaks : NULL;
    m.stream_peak_count = n_peaks;

    /* Snapshot small value struct before invoking callback unlocked to avoid re-entrancy */
    pa_threaded_mainloop_unlock(b->ml);
    cb(&m, user_data);
}

/* ── Live audio mutations ─────────────────────────────────────────────────── */

static void scale_cvolume_preserve_balance(pa_cvolume *cv, uint32_t percent) {
    pa_volume_t target = percent_to_pa_vol(percent);
    uint8_t ch = cv->channels > 0 ? cv->channels : 2;
    if (cv->channels == 0 || pa_cvolume_max(cv) == 0) {
        pa_cvolume_set(cv, ch, target);
    } else {
        pa_cvolume_scale(cv, target);
    }
}

void kanso_sound_set_default_sink(KansoSoundBridge *b, const char *sink_name) {
    if (!b || !b->ml || !sink_name || sink_name[0] == '\0') {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op = pa_context_set_default_sink(b->ctx, sink_name, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_volume(KansoSoundBridge *b, uint32_t index, uint32_t percent) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_cvolume cv;
        pa_cvolume_set(&cv, 2, percent_to_pa_vol(percent));
        for (uint32_t i = 0; i < b->snap.sink_count; i++) {
            if (b->snap.sinks[i].index == index) {
                cv = b->snap.sinks[i].raw_volume;
                scale_cvolume_preserve_balance(&cv, percent);
                b->snap.sinks[i].raw_volume = cv;
                b->snap.sinks[i].volume_percent = pa_cvolume_to_percent(&cv);
                break;
            }
        }
        pa_operation *op =
            pa_context_set_sink_volume_by_index(b->ctx, index, &cv, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_balance(KansoSoundBridge *b, uint32_t index, double balance) {
    if (!b || !b->ml) {
        return;
    }
    if (balance < -1.0) {
        balance = -1.0;
    } else if (balance > 1.0) {
        balance = 1.0;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        for (uint32_t i = 0; i < b->snap.sink_count; i++) {
            StoredSink *s = &b->snap.sinks[i];
            if (s->index == index && s->supports_balance) {
                pa_cvolume cv = s->raw_volume;
                pa_cvolume_set_balance(&cv, &s->channel_map, (float)balance);
                s->raw_volume = cv;
                s->balance = balance;
                pa_operation *op =
                    pa_context_set_sink_volume_by_index(b->ctx, index, &cv, NULL, NULL);
                if (op) {
                    pa_operation_unref(op);
                }
                break;
            }
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_channel_volume(
    KansoSoundBridge *b,
    uint32_t index,
    uint32_t channel_idx,
    uint32_t percent) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        for (uint32_t i = 0; i < b->snap.sink_count; i++) {
            StoredSink *s = &b->snap.sinks[i];
            if (s->index == index && channel_idx < s->raw_volume.channels) {
                pa_cvolume cv = s->raw_volume;
                cv.values[channel_idx] = percent_to_pa_vol(percent);
                s->raw_volume = cv;
                s->volume_percent = pa_cvolume_to_percent(&cv);
                pa_operation *op =
                    pa_context_set_sink_volume_by_index(b->ctx, index, &cv, NULL, NULL);
                if (op) {
                    pa_operation_unref(op);
                }
                break;
            }
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_mute(KansoSoundBridge *b, uint32_t index, int32_t muted) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_sink_mute_by_index(b->ctx, index, muted ? 1 : 0, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_port(KansoSoundBridge *b, uint32_t index, const char *port_name) {
    if (!b || !b->ml || !port_name || port_name[0] == '\0') {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_sink_port_by_index(b->ctx, index, port_name, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_default_source(KansoSoundBridge *b, const char *source_name) {
    if (!b || !b->ml || !source_name || source_name[0] == '\0') {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op = pa_context_set_default_source(b->ctx, source_name, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_volume(KansoSoundBridge *b, uint32_t index, uint32_t percent) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_cvolume cv;
        pa_cvolume_set(&cv, 1, percent_to_pa_vol(percent));
        for (uint32_t i = 0; i < b->snap.source_count; i++) {
            if (b->snap.sources[i].index == index) {
                cv = b->snap.sources[i].raw_volume;
                scale_cvolume_preserve_balance(&cv, percent);
                b->snap.sources[i].raw_volume = cv;
                b->snap.sources[i].volume_percent = pa_cvolume_to_percent(&cv);
                break;
            }
        }
        pa_operation *op =
            pa_context_set_source_volume_by_index(b->ctx, index, &cv, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_balance(KansoSoundBridge *b, uint32_t index, double balance) {
    if (!b || !b->ml) {
        return;
    }
    if (balance < -1.0) {
        balance = -1.0;
    } else if (balance > 1.0) {
        balance = 1.0;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        for (uint32_t i = 0; i < b->snap.source_count; i++) {
            StoredSource *s = &b->snap.sources[i];
            if (s->index == index && s->supports_balance) {
                pa_cvolume cv = s->raw_volume;
                pa_cvolume_set_balance(&cv, &s->channel_map, (float)balance);
                s->raw_volume = cv;
                s->balance = balance;
                pa_operation *op =
                    pa_context_set_source_volume_by_index(b->ctx, index, &cv, NULL, NULL);
                if (op) {
                    pa_operation_unref(op);
                }
                break;
            }
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_channel_volume(
    KansoSoundBridge *b,
    uint32_t index,
    uint32_t channel_idx,
    uint32_t percent) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        for (uint32_t i = 0; i < b->snap.source_count; i++) {
            StoredSource *s = &b->snap.sources[i];
            if (s->index == index && channel_idx < s->raw_volume.channels) {
                pa_cvolume cv = s->raw_volume;
                cv.values[channel_idx] = percent_to_pa_vol(percent);
                s->raw_volume = cv;
                s->volume_percent = pa_cvolume_to_percent(&cv);
                pa_operation *op =
                    pa_context_set_source_volume_by_index(b->ctx, index, &cv, NULL, NULL);
                if (op) {
                    pa_operation_unref(op);
                }
                break;
            }
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_mute(KansoSoundBridge *b, uint32_t index, int32_t muted) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_source_mute_by_index(b->ctx, index, muted ? 1 : 0, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_port(KansoSoundBridge *b, uint32_t index, const char *port_name) {
    if (!b || !b->ml || !port_name || port_name[0] == '\0') {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_source_port_by_index(b->ctx, index, port_name, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_input_volume(KansoSoundBridge *b, uint32_t index, uint32_t percent) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_cvolume cv;
        pa_cvolume_set(&cv, 2, percent_to_pa_vol(percent));
        for (uint32_t i = 0; i < b->snap.sink_input_count; i++) {
            if (b->snap.sink_inputs[i].index == index) {
                cv = b->snap.sink_inputs[i].raw_volume;
                scale_cvolume_preserve_balance(&cv, percent);
                b->snap.sink_inputs[i].raw_volume = cv;
                b->snap.sink_inputs[i].volume_percent = pa_cvolume_to_percent(&cv);
                break;
            }
        }
        pa_operation *op = pa_context_set_sink_input_volume(b->ctx, index, &cv, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_sink_input_mute(KansoSoundBridge *b, uint32_t index, int32_t muted) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_sink_input_mute(b->ctx, index, muted ? 1 : 0, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_move_sink_input(KansoSoundBridge *b, uint32_t index, uint32_t sink_index) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_move_sink_input_by_index(b->ctx, index, sink_index, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_output_volume(
    KansoSoundBridge *b,
    uint32_t index,
    uint32_t percent) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_cvolume cv;
        pa_cvolume_set(&cv, 1, percent_to_pa_vol(percent));
        for (uint32_t i = 0; i < b->snap.source_output_count; i++) {
            if (b->snap.source_outputs[i].index == index) {
                cv = b->snap.source_outputs[i].raw_volume;
                scale_cvolume_preserve_balance(&cv, percent);
                b->snap.source_outputs[i].raw_volume = cv;
                b->snap.source_outputs[i].volume_percent = pa_cvolume_to_percent(&cv);
                break;
            }
        }
        pa_operation *op = pa_context_set_source_output_volume(b->ctx, index, &cv, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_source_output_mute(KansoSoundBridge *b, uint32_t index, int32_t muted) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_source_output_mute(b->ctx, index, muted ? 1 : 0, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_move_source_output(
    KansoSoundBridge *b,
    uint32_t index,
    uint32_t source_index) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_move_source_output_by_index(b->ctx, index, source_index, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_card_profile(
    KansoSoundBridge *b,
    uint32_t card_index,
    const char *profile_name) {
    if (!b || !b->ml || !profile_name || profile_name[0] == '\0') {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        pa_operation *op =
            pa_context_set_card_profile_by_index(b->ctx, card_index, profile_name, NULL, NULL);
        if (op) {
            pa_operation_unref(op);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_set_card_port_latency(
    KansoSoundBridge *b,
    uint32_t card_index,
    const char *port_name,
    int64_t offset_usec) {
    if (!b || !b->ml || !port_name || port_name[0] == '\0') {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        const char *card_name = NULL;
        for (uint32_t i = 0; i < b->snap.card_count; i++) {
            if (b->snap.cards[i].index == card_index) {
                card_name = b->snap.cards[i].name;
                break;
            }
        }
        if (card_name && card_name[0] != '\0') {
            pa_operation *op = pa_context_set_port_latency_offset(
                b->ctx, card_name, port_name, offset_usec, NULL, NULL);
            if (op) {
                pa_operation_unref(op);
            }
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

/* ── Studio-grade speaker channel test & alert chime synthesizer ──────────── */

static void on_test_drain_done(pa_stream *s, int success, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (b && b->test_stream == s) {
        stop_speaker_test_locked(b);
    }
}

static float synth_test_sample(const KansoSoundBridge *b, uint32_t frame) {
    double t = (double)frame / (double)KANSO_TEST_SAMPLE_RATE;
    double dur = (double)b->test_total_frames / (double)KANSO_TEST_SAMPLE_RATE;

    if (b->test_is_alert) {
        /* Crisp two-note Kanso chime (D5 587.33 Hz -> A5 880.0 Hz) */
        double s = 0.0;
        if (t < 0.24) {
            double env = sin(M_PI * (t / 0.012) * 0.5);
            if (t > 0.012) {
                env = exp(-(t - 0.012) * 10.5);
            }
            s += env * (0.78 * sin(2.0 * M_PI * 587.33 * t) +
                        0.22 * sin(2.0 * M_PI * 1174.66 * t));
        }
        if (t >= 0.11) {
            double t2 = t - 0.11;
            double env = (t2 < 0.012) ? sin(M_PI * (t2 / 0.012) * 0.5)
                                      : exp(-(t2 - 0.012) * 8.5);
            s += env * (0.78 * sin(2.0 * M_PI * 880.0 * t2) +
                        0.22 * sin(2.0 * M_PI * 1760.0 * t2));
        }
        if (t > dur - 0.02) {
            double fade = (dur - t) / 0.02;
            if (fade < 0.0) fade = 0.0;
            s *= fade;
        }
        return (float)(s * 0.22);
    }

    if (b->test_channel == (int32_t)PA_CHANNEL_POSITION_LFE) {
        /* Warm subwoofer pulse (65 Hz + subtle 130 Hz) */
        double env = 1.0;
        if (t < 0.04) {
            env = 0.5 * (1.0 - cos(M_PI * t / 0.04));
        } else if (t > dur - 0.12) {
            double r = (dur - t) / 0.12;
            env = r > 0.0 ? 0.5 * (1.0 - cos(M_PI * r)) : 0.0;
        }
        double wave = 0.85 * sin(2.0 * M_PI * 65.0 * t) + 0.15 * sin(2.0 * M_PI * 130.0 * t);
        return (float)(wave * env * 0.34);
    }

    /* Warm harmonic channel identification chime (slightly distinct pitch for L/R/Center/Rear) */
    double base_freq = 523.25; /* C5 */
    switch ((pa_channel_position_t)b->test_channel) {
        case PA_CHANNEL_POSITION_FRONT_LEFT:
            base_freq = 440.0; /* A4 */
            break;
        case PA_CHANNEL_POSITION_FRONT_RIGHT:
            base_freq = 554.37; /* C#5 */
            break;
        case PA_CHANNEL_POSITION_FRONT_CENTER:
            base_freq = 493.88; /* B4 */
            break;
        case PA_CHANNEL_POSITION_REAR_LEFT:
        case PA_CHANNEL_POSITION_SIDE_LEFT:
            base_freq = 392.0; /* G4 */
            break;
        case PA_CHANNEL_POSITION_REAR_RIGHT:
        case PA_CHANNEL_POSITION_SIDE_RIGHT:
            base_freq = 659.25; /* E5 */
            break;
        default:
            base_freq = 523.25;
            break;
    }

    double env;
    if (t < 0.014) {
        env = 0.5 * (1.0 - cos(M_PI * t / 0.014));
    } else {
        env = exp(-(t - 0.014) * 5.2);
    }
    if (t > dur - 0.025) {
        double r = (dur - t) / 0.025;
        if (r < 0.0) r = 0.0;
        env *= r;
    }
    double wave = 0.72 * sin(2.0 * M_PI * base_freq * t) +
                  0.20 * sin(2.0 * M_PI * base_freq * 1.5 * t) +
                  0.08 * sin(2.0 * M_PI * base_freq * 2.0 * t);
    return (float)(wave * env * 0.26);
}

static void on_test_stream_write(pa_stream *s, size_t nbytes, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (!b || b->destroyed || s != b->test_stream) {
        return;
    }
    if (b->test_pos_frames >= b->test_total_frames) {
        if (!b->test_draining) {
            b->test_draining = 1;
            pa_operation *op = pa_stream_drain(s, on_test_drain_done, b);
            if (op) {
                pa_operation_unref(op);
            }
        }
        return;
    }

    size_t frame_bytes = sizeof(float) * b->test_channels;
    uint32_t max_frames = (uint32_t)(nbytes / frame_bytes);
    uint32_t remain = b->test_total_frames - b->test_pos_frames;
    uint32_t to_write = max_frames < remain ? max_frames : remain;
    if (to_write == 0) {
        return;
    }

    size_t bytes = (size_t)to_write * frame_bytes;
    void *ptr = NULL;
    if (pa_stream_begin_write(s, &ptr, &bytes) < 0 || !ptr) {
        return;
    }
    to_write = (uint32_t)(bytes / frame_bytes);
    if (to_write > remain) {
        to_write = remain;
    }
    float *out = (float *)ptr;
    for (uint32_t f = 0; f < to_write; f++) {
        float sample = synth_test_sample(b, b->test_pos_frames + f);
        for (uint32_t ch = 0; ch < b->test_channels; ch++) {
            out[f * b->test_channels + ch] = sample;
        }
    }
    b->test_pos_frames += to_write;
    pa_stream_write(s, ptr, (size_t)to_write * frame_bytes, NULL, 0, PA_SEEK_RELATIVE);

    if (b->test_pos_frames >= b->test_total_frames && !b->test_draining) {
        b->test_draining = 1;
        pa_operation *op = pa_stream_drain(s, on_test_drain_done, b);
        if (op) {
            pa_operation_unref(op);
        }
    }
}

static void start_tone_locked(
    KansoSoundBridge *b,
    const char *sink_name,
    int32_t channel_position,
    int32_t is_alert) {
    if (!b || b->destroyed || !b->ctx || !b->connected) {
        return;
    }
    stop_speaker_test_locked(b);

    pa_sample_spec ss;
    ss.format = PA_SAMPLE_FLOAT32NE;
    ss.rate = KANSO_TEST_SAMPLE_RATE;

    pa_channel_map cm;
    if (is_alert) {
        ss.channels = 2;
        pa_channel_map_init_stereo(&cm);
        b->test_total_frames = (KANSO_TEST_SAMPLE_RATE * 460) / 1000;
    } else {
        ss.channels = 1;
        cm.channels = 1;
        if (channel_position >= 0 && channel_position < PA_CHANNEL_POSITION_MAX) {
            cm.map[0] = (pa_channel_position_t)channel_position;
        } else {
            cm.map[0] = PA_CHANNEL_POSITION_MONO;
        }
        b->test_total_frames = (KANSO_TEST_SAMPLE_RATE * 620) / 1000;
    }

    pa_proplist *pl = make_internal_proplist(
        is_alert ? "Alert Sound Preview" : "Speaker Test",
        "event");
    pa_stream *s = pa_stream_new_with_proplist(
        b->ctx, is_alert ? "Alert Preview" : "Speaker Test", &ss, &cm, pl);
    if (pl) {
        pa_proplist_free(pl);
    }
    if (!s) {
        return;
    }

    b->test_stream = s;
    b->test_active = 1;
    b->test_channel = is_alert ? -1 : channel_position;
    b->test_is_alert = is_alert;
    b->test_channels = ss.channels;
    b->test_pos_frames = 0;
    b->test_draining = 0;

    pa_stream_set_write_callback(s, on_test_stream_write, b);
    const char *dev = (sink_name && sink_name[0] != '\0') ? sink_name : NULL;
    if (pa_stream_connect_playback(s, dev, NULL, PA_STREAM_NOFLAGS, NULL, NULL) < 0) {
        stop_speaker_test_locked(b);
    }
}

void kanso_sound_test_channel(
    KansoSoundBridge *b,
    const char *sink_name,
    int32_t channel_position) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    start_tone_locked(b, sink_name, channel_position, 0);
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_test_alert(KansoSoundBridge *b, const char *sink_name) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    start_tone_locked(b, sink_name, -1, 1);
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_stop_speaker_test(KansoSoundBridge *b) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    stop_speaker_test_locked(b);
    pa_threaded_mainloop_unlock(b->ml);
}

/* ── Feedback-free mic test (record to RAM -> play back) ──────────────────── */

static void on_mic_play_drain(pa_stream *s, int success, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (b && b->mic_play_stream == s) {
        stop_mic_test_locked(b);
    }
}

static void on_mic_play_write(pa_stream *s, size_t nbytes, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (!b || b->destroyed || s != b->mic_play_stream || !b->mic_buf) {
        return;
    }
    if (b->mic_played_frames >= b->mic_recorded_frames) {
        if (!b->mic_play_draining) {
            b->mic_play_draining = 1;
            pa_operation *op = pa_stream_drain(s, on_mic_play_drain, b);
            if (op) {
                pa_operation_unref(op);
            }
        }
        return;
    }

    uint32_t max_frames = (uint32_t)(nbytes / sizeof(float));
    uint32_t remain = b->mic_recorded_frames - b->mic_played_frames;
    uint32_t to_write = max_frames < remain ? max_frames : remain;
    if (to_write == 0) {
        return;
    }

    size_t bytes = (size_t)to_write * sizeof(float);
    void *ptr = NULL;
    if (pa_stream_begin_write(s, &ptr, &bytes) < 0 || !ptr) {
        return;
    }
    to_write = (uint32_t)(bytes / sizeof(float));
    if (to_write > remain) {
        to_write = remain;
    }
    float *out = (float *)ptr;
    uint32_t total = b->mic_recorded_frames;
    uint32_t fade_len = 480; /* 10ms fade-in/out */
    for (uint32_t i = 0; i < to_write; i++) {
        uint32_t idx = b->mic_played_frames + i;
        float sample = b->mic_buf[idx];
        if (idx < fade_len) {
            sample *= (float)idx / (float)fade_len;
        } else if (total > fade_len && idx > total - fade_len) {
            sample *= (float)(total - idx) / (float)fade_len;
        }
        out[i] = sample;
    }
    b->mic_played_frames += to_write;
    pa_stream_write(s, ptr, (size_t)to_write * sizeof(float), NULL, 0, PA_SEEK_RELATIVE);

    if (b->mic_played_frames >= b->mic_recorded_frames && !b->mic_play_draining) {
        b->mic_play_draining = 1;
        pa_operation *op = pa_stream_drain(s, on_mic_play_drain, b);
        if (op) {
            pa_operation_unref(op);
        }
    }
}

static void start_mic_playback_locked(KansoSoundBridge *b) {
    destroy_pa_stream(&b->mic_rec_stream);
    if (!b->ctx || !b->connected || !b->mic_buf || b->mic_recorded_frames < 1200) {
        stop_mic_test_locked(b);
        return;
    }

    pa_sample_spec ss;
    ss.format = PA_SAMPLE_FLOAT32NE;
    ss.rate = KANSO_TEST_SAMPLE_RATE;
    ss.channels = 1;

    pa_proplist *pl = make_internal_proplist("Microphone Test Playback", "event");
    pa_stream *s = pa_stream_new_with_proplist(b->ctx, "Mic Test Playback", &ss, NULL, pl);
    if (pl) {
        pa_proplist_free(pl);
    }
    if (!s) {
        stop_mic_test_locked(b);
        return;
    }

    b->mic_test_state = KANSO_MIC_TEST_PLAYING;
    b->mic_play_stream = s;
    b->mic_played_frames = 0;
    b->mic_play_draining = 0;

    pa_stream_set_write_callback(s, on_mic_play_write, b);
    const char *dev =
        (b->mic_play_sink_name && b->mic_play_sink_name[0] != '\0') ? b->mic_play_sink_name : NULL;
    if (pa_stream_connect_playback(s, dev, NULL, PA_STREAM_NOFLAGS, NULL, NULL) < 0) {
        stop_mic_test_locked(b);
    }
}

static void on_mic_rec_read(pa_stream *s, size_t nbytes, void *userdata) {
    KansoSoundBridge *b = (KansoSoundBridge *)userdata;
    if (!b || b->destroyed || s != b->mic_rec_stream || !b->mic_buf) {
        return;
    }
    const void *data = NULL;
    size_t length = 0;
    while (pa_stream_peek(s, &data, &length) >= 0 && length > 0) {
        if (data && length >= sizeof(float) && b->mic_recorded_frames < KANSO_MIC_TEST_MAX_FRAMES) {
            uint32_t samples = (uint32_t)(length / sizeof(float));
            uint32_t space = KANSO_MIC_TEST_MAX_FRAMES - b->mic_recorded_frames;
            uint32_t take = samples < space ? samples : space;
            memcpy(b->mic_buf + b->mic_recorded_frames, data, (size_t)take * sizeof(float));
            b->mic_recorded_frames += take;
        }
        pa_stream_drop(s);
    }

    if (b->mic_recorded_frames >= KANSO_MIC_TEST_MAX_FRAMES) {
        start_mic_playback_locked(b);
    }
}

void kanso_sound_start_mic_test(
    KansoSoundBridge *b,
    const char *source_name,
    const char *sink_name) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->ctx && b->connected) {
        stop_mic_test_locked(b);

        b->mic_buf = (float *)calloc(KANSO_MIC_TEST_MAX_FRAMES, sizeof(float));
        if (!b->mic_buf) {
            pa_threaded_mainloop_unlock(b->ml);
            return;
        }
        b->mic_play_sink_name = xstrdup(sink_name);
        b->mic_recorded_frames = 0;
        b->mic_played_frames = 0;

        pa_sample_spec ss;
        ss.format = PA_SAMPLE_FLOAT32NE;
        ss.rate = KANSO_TEST_SAMPLE_RATE;
        ss.channels = 1;

        pa_proplist *pl = make_internal_proplist("Microphone Test", "test");
        pa_stream *s = pa_stream_new_with_proplist(b->ctx, "Mic Test", &ss, NULL, pl);
        if (pl) {
            pa_proplist_free(pl);
        }
        if (!s) {
            stop_mic_test_locked(b);
            pa_threaded_mainloop_unlock(b->ml);
            return;
        }

        b->mic_rec_stream = s;
        b->mic_test_state = KANSO_MIC_TEST_RECORDING;
        pa_stream_set_read_callback(s, on_mic_rec_read, b);

        const char *dev = (source_name && source_name[0] != '\0') ? source_name : NULL;
        if (pa_stream_connect_record(s, dev, NULL, PA_STREAM_ADJUST_LATENCY) < 0) {
            stop_mic_test_locked(b);
        }
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_finish_mic_recording(KansoSoundBridge *b) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    if (!b->destroyed && b->mic_test_state == KANSO_MIC_TEST_RECORDING) {
        start_mic_playback_locked(b);
    }
    pa_threaded_mainloop_unlock(b->ml);
}

void kanso_sound_stop_mic_test(KansoSoundBridge *b) {
    if (!b || !b->ml) {
        return;
    }
    pa_threaded_mainloop_lock(b->ml);
    stop_mic_test_locked(b);
    pa_threaded_mainloop_unlock(b->ml);
}

/* ── Synchronous headless CLI query & mutations (no GTK/GLib needed) ──────── */

static uint64_t monotonic_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000u + (uint64_t)(ts.tv_nsec / 1000000L);
}

typedef struct {
    int ready;
    int failed;
    int done;
    int ok;
    StoredSnapshot snap;
} SyncState;

static void on_sync_ctx_state(pa_context *c, void *userdata) {
    SyncState *st = (SyncState *)userdata;
    switch (pa_context_get_state(c)) {
        case PA_CONTEXT_READY:
            st->ready = 1;
            break;
        case PA_CONTEXT_FAILED:
        case PA_CONTEXT_TERMINATED:
            st->failed = 1;
            break;
        default:
            break;
    }
}

static void sync_batch_done(RefreshBatch *batch) {
    SyncState *st = (SyncState *)batch->owner;
    if (st) {
        stored_snapshot_clear(&st->snap);
        st->snap = batch->snap;
        memset(&batch->snap, 0, sizeof(batch->snap));
        st->done = 1;
        st->ok = 1;
    }
}

static void on_sync_op_success(pa_context *c, int success, void *userdata) {
    SyncState *st = (SyncState *)userdata;
    if (st) {
        st->ok = success ? 1 : 0;
        st->done = 1;
    }
}

static int run_sync_loop_until(pa_mainloop *ml, int *flag, int *fail_flag, uint64_t deadline_ms) {
    while (!(*flag) && !(*fail_flag)) {
        uint64_t now = monotonic_ms();
        if (now >= deadline_ms) {
            return 0;
        }
        uint64_t rem = deadline_ms - now;
        int wait_us = (int)((rem > 100 ? 100 : rem) * 1000u);
        if (pa_mainloop_prepare(ml, wait_us) < 0) {
            return 0;
        }
        if (pa_mainloop_poll(ml) < 0) {
            return 0;
        }
        if (pa_mainloop_dispatch(ml) < 0) {
            return 0;
        }
    }
    return (*flag) && !(*fail_flag);
}

static int open_sync_context(
    pa_mainloop **out_ml,
    pa_context **out_ctx,
    SyncState *st,
    uint64_t deadline_ms) {
    memset(st, 0, sizeof(*st));
    pa_mainloop *ml = pa_mainloop_new();
    if (!ml) {
        return 0;
    }
    pa_mainloop_api *api = pa_mainloop_get_api(ml);
    pa_proplist *pl = make_internal_proplist(NULL, NULL);
    pa_context *ctx = pa_context_new_with_proplist(api, "Kanso Settings CLI", pl);
    if (pl) {
        pa_proplist_free(pl);
    }
    if (!ctx) {
        pa_mainloop_free(ml);
        return 0;
    }
    pa_context_set_state_callback(ctx, on_sync_ctx_state, st);
    if (pa_context_connect(ctx, NULL, PA_CONTEXT_NOFAIL, NULL) < 0) {
        pa_context_set_state_callback(ctx, NULL, NULL);
        pa_context_unref(ctx);
        pa_mainloop_free(ml);
        return 0;
    }

    if (!run_sync_loop_until(ml, &st->ready, &st->failed, deadline_ms)) {
        pa_context_set_state_callback(ctx, NULL, NULL);
        pa_context_disconnect(ctx);
        pa_context_unref(ctx);
        pa_mainloop_free(ml);
        return 0;
    }
    *out_ml = ml;
    *out_ctx = ctx;
    return 1;
}

static void close_sync_context(pa_mainloop *ml, pa_context *ctx, SyncState *st) {
    if (ctx) {
        pa_context_set_state_callback(ctx, NULL, NULL);
        pa_context_disconnect(ctx);
        pa_context_unref(ctx);
    }
    if (ml) {
        pa_mainloop_free(ml);
    }
    if (st) {
        stored_snapshot_clear(&st->snap);
    }
}

int32_t kanso_sound_query_sync(
    KansoSoundSnapshotCb cb,
    void *user_data,
    uint32_t timeout_ms) {
    if (!cb) {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }

    RefreshBatch *batch = (RefreshBatch *)calloc(1, sizeof(RefreshBatch));
    if (!batch) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    batch->owner = &st;
    batch->on_done = sync_batch_done;
    start_batch_queries(ctx, batch);
    if (batch->pending_ops == 0) {
        batch_free(batch);
        close_sync_context(ml, ctx, &st);
        return 0;
    }

    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    if (ok) {
        emit_stored_snapshot(&st.snap, 1, cb, user_data);
    }
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_default_sink(const char *sink_name, uint32_t timeout_ms) {
    if (!sink_name || sink_name[0] == '\0') {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op = pa_context_set_default_sink(ctx, sink_name, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_default_source(const char *source_name, uint32_t timeout_ms) {
    if (!source_name || source_name[0] == '\0') {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op = pa_context_set_default_source(ctx, source_name, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

typedef struct {
    int done;
    int found;
    pa_cvolume cv;
    pa_channel_map cm;
} SyncDevVol;

static void on_sync_get_sink(pa_context *c, const pa_sink_info *i, int eol, void *userdata) {
    SyncDevVol *v = (SyncDevVol *)userdata;
    if (eol != 0) {
        v->done = 1;
        return;
    }
    if (i) {
        v->found = 1;
        v->cv = i->volume;
        v->cm = i->channel_map;
    }
}

static void on_sync_get_source(pa_context *c, const pa_source_info *i, int eol, void *userdata) {
    SyncDevVol *v = (SyncDevVol *)userdata;
    if (eol != 0) {
        v->done = 1;
        return;
    }
    if (i) {
        v->found = 1;
        v->cv = i->volume;
        v->cm = i->channel_map;
    }
}

int32_t kanso_sound_sync_set_sink_volume(uint32_t index, uint32_t percent, uint32_t timeout_ms) {
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    SyncDevVol cur;
    memset(&cur, 0, sizeof(cur));
    pa_operation *q = pa_context_get_sink_info_by_index(ctx, index, on_sync_get_sink, &cur);
    if (q) {
        pa_operation_unref(q);
        run_sync_loop_until(ml, &cur.done, &st.failed, deadline);
    }
    pa_cvolume cv;
    if (cur.found) {
        cv = cur.cv;
        scale_cvolume_preserve_balance(&cv, percent);
    } else {
        pa_cvolume_set(&cv, 2, percent_to_pa_vol(percent));
    }
    pa_operation *op =
        pa_context_set_sink_volume_by_index(ctx, index, &cv, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_sink_mute(uint32_t index, int32_t muted, uint32_t timeout_ms) {
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op =
        pa_context_set_sink_mute_by_index(ctx, index, muted ? 1 : 0, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_sink_balance(uint32_t index, double balance, uint32_t timeout_ms) {
    if (balance < -1.0) balance = -1.0;
    if (balance > 1.0) balance = 1.0;
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    SyncDevVol cur;
    memset(&cur, 0, sizeof(cur));
    pa_operation *q = pa_context_get_sink_info_by_index(ctx, index, on_sync_get_sink, &cur);
    if (!q) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(q);
    if (!run_sync_loop_until(ml, &cur.done, &st.failed, deadline) || !cur.found ||
        !pa_channel_map_can_balance(&cur.cm)) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_cvolume_set_balance(&cur.cv, &cur.cm, (float)balance);
    pa_operation *op =
        pa_context_set_sink_volume_by_index(ctx, index, &cur.cv, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_source_volume(uint32_t index, uint32_t percent, uint32_t timeout_ms) {
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    SyncDevVol cur;
    memset(&cur, 0, sizeof(cur));
    pa_operation *q = pa_context_get_source_info_by_index(ctx, index, on_sync_get_source, &cur);
    if (q) {
        pa_operation_unref(q);
        run_sync_loop_until(ml, &cur.done, &st.failed, deadline);
    }
    pa_cvolume cv;
    if (cur.found) {
        cv = cur.cv;
        scale_cvolume_preserve_balance(&cv, percent);
    } else {
        pa_cvolume_set(&cv, 1, percent_to_pa_vol(percent));
    }
    pa_operation *op =
        pa_context_set_source_volume_by_index(ctx, index, &cv, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_source_mute(uint32_t index, int32_t muted, uint32_t timeout_ms) {
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op =
        pa_context_set_source_mute_by_index(ctx, index, muted ? 1 : 0, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_card_profile(
    uint32_t card_index,
    const char *profile_name,
    uint32_t timeout_ms) {
    if (!profile_name || profile_name[0] == '\0') {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op = pa_context_set_card_profile_by_index(
        ctx, card_index, profile_name, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_sink_port(
    uint32_t index,
    const char *port_name,
    uint32_t timeout_ms) {
    if (!port_name || port_name[0] == '\0') {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op =
        pa_context_set_sink_port_by_index(ctx, index, port_name, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_set_source_port(
    uint32_t index,
    const char *port_name,
    uint32_t timeout_ms) {
    if (!port_name || port_name[0] == '\0') {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op =
        pa_context_set_source_port_by_index(ctx, index, port_name, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

int32_t kanso_sound_sync_move_sink_input(
    uint32_t index,
    uint32_t sink_index,
    uint32_t timeout_ms) {
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    pa_operation *op =
        pa_context_move_sink_input_by_index(ctx, index, sink_index, on_sync_op_success, &st);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}

typedef struct {
    int done;
    char *card_name;
} SyncCardLookup;

static void on_sync_get_card(pa_context *c, const pa_card_info *i, int eol, void *userdata) {
    SyncCardLookup *lk = (SyncCardLookup *)userdata;
    if (eol != 0) {
        lk->done = 1;
        return;
    }
    if (i && i->name && !lk->card_name) {
        lk->card_name = xstrdup(i->name);
    }
}

int32_t kanso_sound_sync_set_card_port_latency(
    uint32_t card_index,
    const char *port_name,
    int64_t offset_usec,
    uint32_t timeout_ms) {
    if (!port_name || port_name[0] == '\0') {
        return 0;
    }
    uint64_t deadline = monotonic_ms() + (timeout_ms ? timeout_ms : 2000u);
    pa_mainloop *ml = NULL;
    pa_context *ctx = NULL;
    SyncState st;
    if (!open_sync_context(&ml, &ctx, &st, deadline)) {
        return 0;
    }
    SyncCardLookup lk;
    memset(&lk, 0, sizeof(lk));
    pa_operation *q = pa_context_get_card_info_by_index(ctx, card_index, on_sync_get_card, &lk);
    if (q) {
        pa_operation_unref(q);
        run_sync_loop_until(ml, &lk.done, &st.failed, deadline);
    }
    if (!lk.card_name || lk.card_name[0] == '\0') {
        free(lk.card_name);
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation *op = pa_context_set_port_latency_offset(
        ctx, lk.card_name, port_name, offset_usec, on_sync_op_success, &st);
    free(lk.card_name);
    if (!op) {
        close_sync_context(ml, ctx, &st);
        return 0;
    }
    pa_operation_unref(op);
    int ok = run_sync_loop_until(ml, &st.done, &st.failed, deadline) && st.ok;
    close_sync_context(ml, ctx, &st);
    return ok ? 1 : 0;
}
