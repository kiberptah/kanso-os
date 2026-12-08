#ifndef KANSO_VOLUME_PULSE_BRIDGE_H
#define KANSO_VOLUME_PULSE_BRIDGE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct KansoPaBridge KansoPaBridge;

typedef struct {
    uint32_t index;
    uint8_t channels;
    uint32_t volume_percent;
    int32_t muted;
    int32_t is_default;
    int32_t kanso_managed;
    const char *name;
    const char *description;
    const char *icon_name;
    const char *form_factor;
    const char *kanso_parent_node;
    const char *kanso_parent_channels;
} KansoPaSinkInfo;

typedef struct {
    uint32_t index;
    uint32_t volume_percent;
    int32_t muted;
    int32_t corked;
    const char *app_name;
    const char *media_name;
    const char *icon_name;
    const char *binary;
} KansoPaAppInfo;

typedef struct {
    int32_t connected;
    int32_t has_master;
    uint32_t master_index;
    uint32_t master_volume_percent;
    int32_t master_muted;
    const char *master_name;
    const char *master_description;
    const KansoPaSinkInfo *sinks;
    uint32_t sink_count;
    int32_t has_mic;
    uint32_t mic_index;
    int32_t mic_muted;
    const char *mic_name;
    const char *mic_description;
    const KansoPaAppInfo *apps;
    uint32_t app_count;
} KansoPaSnapshot;

typedef void (*KansoPaSnapshotCb)(const KansoPaSnapshot *snapshot, void *user_data);

KansoPaBridge *kanso_pa_new(KansoPaSnapshotCb cb, void *user_data);
void kanso_pa_free(KansoPaBridge *bridge);
void kanso_pa_refresh(KansoPaBridge *bridge);
void kanso_pa_set_master_volume(KansoPaBridge *bridge, uint32_t percent);
void kanso_pa_set_master_mute(KansoPaBridge *bridge, int32_t muted);
void kanso_pa_set_default_sink(KansoPaBridge *bridge, const char *sink_name);
void kanso_pa_set_source_mute(KansoPaBridge *bridge, uint32_t index, int32_t muted);
void kanso_pa_set_sink_input_volume(KansoPaBridge *bridge, uint32_t index, uint32_t percent);
void kanso_pa_set_sink_input_mute(KansoPaBridge *bridge, uint32_t index, int32_t muted);

#ifdef __cplusplus
}
#endif

#endif
