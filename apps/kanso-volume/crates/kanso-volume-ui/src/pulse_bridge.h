#ifndef KANSO_VOLUME_PULSE_BRIDGE_H
#define KANSO_VOLUME_PULSE_BRIDGE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct KansoPaBridge KansoPaBridge;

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
    const KansoPaAppInfo *apps;
    uint32_t app_count;
} KansoPaSnapshot;

typedef void (*KansoPaSnapshotCb)(const KansoPaSnapshot *snapshot, void *user_data);

KansoPaBridge *kanso_pa_new(KansoPaSnapshotCb cb, void *user_data);
void kanso_pa_free(KansoPaBridge *bridge);
void kanso_pa_refresh(KansoPaBridge *bridge);
void kanso_pa_set_master_volume(KansoPaBridge *bridge, uint32_t percent);
void kanso_pa_set_master_mute(KansoPaBridge *bridge, int32_t muted);
void kanso_pa_set_sink_input_volume(KansoPaBridge *bridge, uint32_t index, uint32_t percent);
void kanso_pa_set_sink_input_mute(KansoPaBridge *bridge, uint32_t index, int32_t muted);

#ifdef __cplusplus
}
#endif

#endif
