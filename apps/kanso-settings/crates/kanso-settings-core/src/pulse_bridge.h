#ifndef KANSO_SETTINGS_PULSE_BRIDGE_H
#define KANSO_SETTINGS_PULSE_BRIDGE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct KansoSoundBridge KansoSoundBridge;

/* Availability matches PA_PORT_AVAILABLE_* */
#define KANSO_PA_PORT_AVAIL_UNKNOWN 0
#define KANSO_PA_PORT_AVAIL_NO      1
#define KANSO_PA_PORT_AVAIL_YES     2

/* Sink / Source state */
#define KANSO_PA_STATE_RUNNING   0
#define KANSO_PA_STATE_IDLE      1
#define KANSO_PA_STATE_SUSPENDED 2

/* Card port direction */
#define KANSO_PA_DIR_OUTPUT 1
#define KANSO_PA_DIR_INPUT  2

/* Mic self-test state */
#define KANSO_MIC_TEST_IDLE      0
#define KANSO_MIC_TEST_RECORDING 1
#define KANSO_MIC_TEST_PLAYING   2

typedef struct {
    const char *name;
    const char *description;
    uint32_t priority;
    int32_t available; /* KANSO_PA_PORT_AVAIL_* */
    int32_t direction; /* KANSO_PA_DIR_* (for card ports) */
    int64_t latency_offset; /* microseconds */
} KansoPaPortInfo;

typedef struct {
    int32_t position; /* pa_channel_position_t */
    const char *label;
    uint32_t volume_percent; /* 0..=150 */
} KansoPaChannelInfo;

typedef struct {
    uint32_t index;
    uint32_t card_index; /* UINT32_MAX if none */
    const char *name;
    const char *description;
    const char *active_port;
    const char *monitor_source_name;
    const char *bus;
    const char *form_factor;
    const char *icon_name;
    const char *sample_spec;
    int32_t kanso_managed;
    const char *kanso_route_id;
    const char *kanso_parent_node;
    const char *kanso_parent_channels;
    const char *device_bus_id;
    const char *device_serial;
    const char *profile_name;
    uint32_t volume_percent; /* 0..=150 */
    double volume_db;
    double balance; /* -1.0 ..= 1.0 */
    int32_t supports_balance;
    int32_t muted;
    int32_t state; /* KANSO_PA_STATE_* */
    const KansoPaChannelInfo *channels;
    uint32_t channel_count;
    const KansoPaPortInfo *ports;
    uint32_t port_count;
} KansoPaSinkInfo;

typedef struct {
    uint32_t index;
    uint32_t card_index; /* UINT32_MAX if none */
    const char *name;
    const char *description;
    const char *active_port;
    const char *bus;
    const char *form_factor;
    const char *icon_name;
    const char *sample_spec;
    int32_t is_monitor;
    int32_t kanso_managed;
    const char *kanso_route_id;
    const char *kanso_parent_node;
    const char *kanso_parent_channels;
    const char *device_bus_id;
    const char *device_serial;
    const char *profile_name;
    uint32_t volume_percent; /* 0..=150 */
    double volume_db;
    double balance; /* -1.0 ..= 1.0 */
    int32_t supports_balance;
    int32_t muted;
    int32_t state; /* KANSO_PA_STATE_* */
    const KansoPaChannelInfo *channels;
    uint32_t channel_count;
    const KansoPaPortInfo *ports;
    uint32_t port_count;
} KansoPaSourceInfo;

typedef struct {
    const char *name;
    const char *description;
    uint32_t n_sinks;
    uint32_t n_sources;
    uint32_t priority;
    int32_t available;
} KansoPaCardProfileInfo;

typedef struct {
    uint32_t index;
    const char *name;
    const char *description;
    const char *driver;
    const char *bus;
    const char *icon_name;
    const char *active_profile;
    const char *device_bus_id;
    const char *device_serial;
    const char *alsa_components;
    int32_t is_bluetooth;
    int32_t has_pro_audio;
    const KansoPaCardProfileInfo *profiles;
    uint32_t profile_count;
    const KansoPaPortInfo *ports;
    uint32_t port_count;
} KansoPaCardInfo;

typedef struct {
    uint32_t index;
    uint32_t device_index; /* sink_index or source_index */
    uint32_t volume_percent; /* 0..=150 */
    int32_t muted;
    int32_t corked;
    int32_t has_volume;
    int32_t volume_writable;
    const char *app_name;
    const char *media_name;
    const char *icon_name;
    const char *binary;
    const char *media_role;
    const char *sample_spec;
} KansoPaStreamInfo;

typedef struct {
    int32_t connected;
    const char *server_name;
    const char *server_version;
    const char *default_sink_name;
    const char *default_source_name;
    const char *default_sample_spec;

    const KansoPaSinkInfo *sinks;
    uint32_t sink_count;

    const KansoPaSourceInfo *sources;
    uint32_t source_count;

    const KansoPaCardInfo *cards;
    uint32_t card_count;

    const KansoPaStreamInfo *sink_inputs;
    uint32_t sink_input_count;

    const KansoPaStreamInfo *source_outputs;
    uint32_t source_output_count;
} KansoSoundSnapshot;

typedef struct {
    uint32_t index;
    float peak;
} KansoPaStreamPeak;

typedef struct {
    float output_peak;
    float input_peak;
    int32_t mic_test_state;    /* KANSO_MIC_TEST_* */
    float mic_test_progress;   /* 0.0 ..= 1.0 */
    int32_t speaker_test_active;
    int32_t speaker_test_channel; /* pa_channel_position_t or -1 */
    const KansoPaStreamPeak *stream_peaks;
    uint32_t stream_peak_count;
} KansoSoundMeters;

typedef void (*KansoSoundSnapshotCb)(const KansoSoundSnapshot *snapshot, void *user_data);
typedef void (*KansoSoundMetersCb)(const KansoSoundMeters *meters, void *user_data);

/* Live threaded bridge lifecycle */
KansoSoundBridge *kanso_sound_new(KansoSoundSnapshotCb cb, void *user_data);
void kanso_sound_free(KansoSoundBridge *bridge);
void kanso_sound_refresh(KansoSoundBridge *bridge);
void kanso_sound_set_meters_active(KansoSoundBridge *bridge, int32_t active);
void kanso_sound_read_meters(KansoSoundBridge *bridge, KansoSoundMetersCb cb, void *user_data);

/* Output (sink) controls */
void kanso_sound_set_default_sink(KansoSoundBridge *bridge, const char *sink_name);
void kanso_sound_set_sink_volume(KansoSoundBridge *bridge, uint32_t index, uint32_t percent);
void kanso_sound_set_sink_balance(KansoSoundBridge *bridge, uint32_t index, double balance);
void kanso_sound_set_sink_channel_volume(
    KansoSoundBridge *bridge,
    uint32_t index,
    uint32_t channel_idx,
    uint32_t percent);
void kanso_sound_set_sink_mute(KansoSoundBridge *bridge, uint32_t index, int32_t muted);
void kanso_sound_set_sink_port(KansoSoundBridge *bridge, uint32_t index, const char *port_name);

/* Input (source) controls */
void kanso_sound_set_default_source(KansoSoundBridge *bridge, const char *source_name);
void kanso_sound_set_source_volume(KansoSoundBridge *bridge, uint32_t index, uint32_t percent);
void kanso_sound_set_source_balance(KansoSoundBridge *bridge, uint32_t index, double balance);
void kanso_sound_set_source_channel_volume(
    KansoSoundBridge *bridge,
    uint32_t index,
    uint32_t channel_idx,
    uint32_t percent);
void kanso_sound_set_source_mute(KansoSoundBridge *bridge, uint32_t index, int32_t muted);
void kanso_sound_set_source_port(KansoSoundBridge *bridge, uint32_t index, const char *port_name);

/* Per-app stream controls */
void kanso_sound_set_sink_input_volume(KansoSoundBridge *bridge, uint32_t index, uint32_t percent);
void kanso_sound_set_sink_input_mute(KansoSoundBridge *bridge, uint32_t index, int32_t muted);
void kanso_sound_move_sink_input(KansoSoundBridge *bridge, uint32_t index, uint32_t sink_index);

void kanso_sound_set_source_output_volume(KansoSoundBridge *bridge, uint32_t index, uint32_t percent);
void kanso_sound_set_source_output_mute(KansoSoundBridge *bridge, uint32_t index, int32_t muted);
void kanso_sound_move_source_output(KansoSoundBridge *bridge, uint32_t index, uint32_t source_index);

/* Card profile & port latency */
void kanso_sound_set_card_profile(
    KansoSoundBridge *bridge,
    uint32_t card_index,
    const char *profile_name);
void kanso_sound_set_card_port_latency(
    KansoSoundBridge *bridge,
    uint32_t card_index,
    const char *port_name,
    int64_t offset_usec);

/* Speaker channel test & alert chime */
void kanso_sound_test_channel(
    KansoSoundBridge *bridge,
    const char *sink_name,
    int32_t channel_position);
void kanso_sound_test_alert(KansoSoundBridge *bridge, const char *sink_name);
void kanso_sound_stop_speaker_test(KansoSoundBridge *bridge);

/* Feedback-free mic self-test (record up to 4s into RAM, then play back) */
void kanso_sound_start_mic_test(
    KansoSoundBridge *bridge,
    const char *source_name,
    const char *sink_name);
void kanso_sound_finish_mic_recording(KansoSoundBridge *bridge);
void kanso_sound_stop_mic_test(KansoSoundBridge *bridge);

/* Synchronous headless query (no GTK/GLib loop required; returns 1 on success, 0 on error) */
int32_t kanso_sound_query_sync(
    KansoSoundSnapshotCb cb,
    void *user_data,
    uint32_t timeout_ms);

/* Synchronous headless mutations (wait for server acknowledgement) */
int32_t kanso_sound_sync_set_default_sink(const char *sink_name, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_default_source(const char *source_name, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_sink_volume(uint32_t index, uint32_t percent, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_sink_mute(uint32_t index, int32_t muted, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_sink_balance(uint32_t index, double balance, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_source_volume(uint32_t index, uint32_t percent, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_source_mute(uint32_t index, int32_t muted, uint32_t timeout_ms);
int32_t kanso_sound_sync_set_card_profile(
    uint32_t card_index,
    const char *profile_name,
    uint32_t timeout_ms);
int32_t kanso_sound_sync_set_sink_port(
    uint32_t index,
    const char *port_name,
    uint32_t timeout_ms);
int32_t kanso_sound_sync_set_source_port(
    uint32_t index,
    const char *port_name,
    uint32_t timeout_ms);
int32_t kanso_sound_sync_move_sink_input(
    uint32_t index,
    uint32_t sink_index,
    uint32_t timeout_ms);
int32_t kanso_sound_sync_set_card_port_latency(
    uint32_t card_index,
    const char *port_name,
    int64_t offset_usec,
    uint32_t timeout_ms);

#ifdef __cplusplus
}
#endif

#endif
