#ifndef KANSO_PW_ROUTER_BRIDGE_H
#define KANSO_PW_ROUTER_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct KansoPwDaemon KansoPwDaemon;

typedef struct KansoPwNodeInfo {
    uint32_t id;
    uint64_t serial;
    uint32_t device_id;
    uint32_t channels;
    int is_ucm_split;
    int kanso_managed;
    char node_name[256];
    char description[256];
    char media_class[64];
    char device_name[256];
    char device_bus_id[256];
    char device_serial[256];
    char alsa_components[128];
    char profile_name[128];
    char audio_position[512];
    char kanso_route_id[128];
    char kanso_parent_node[256];
} KansoPwNodeInfo;

typedef void (*kanso_pw_reconcile_cb)(void *user_data, KansoPwDaemon *daemon);
typedef void (*kanso_pw_ipc_cb)(void *user_data, KansoPwDaemon *daemon, int listen_fd);

/**
 * Runs the persistent PipeWire main loop, registry watcher, debounced reconciliation,
 * module manager, and Unix socket FD watch.
 *
 * Returns 0 on clean shutdown, negative errno-like code on fatal initialization/connection error.
 */
int kanso_pw_daemon_run(
    int listen_fd,
    kanso_pw_reconcile_cb on_reconcile,
    kanso_pw_ipc_cb on_ipc_ready,
    void *user_data,
    char *err_buf,
    size_t err_buf_len
);

/**
 * Snapshots all currently tracked PipeWire Audio/Sink and Audio/Source nodes joined
 * with their parent Audio/Device metadata. Caller frees `*out_nodes` with `kanso_pw_free_nodes`.
 */
int kanso_pw_daemon_get_nodes(
    KansoPwDaemon *daemon,
    KansoPwNodeInfo **out_nodes,
    size_t *out_count
);

/**
 * Loads (or replaces) a PipeWire module in the daemon's `pw_context`.
 * Returns 0 on success, -1 on failure (with human-readable error in `err_buf`).
 */
int kanso_pw_daemon_load_module(
    KansoPwDaemon *daemon,
    const char *key,
    const char *module_name,
    const char *args_spa_json,
    char *err_buf,
    size_t err_buf_len
);

/**
 * Unloads a previously loaded PipeWire module identified by `key`.
 * Returns 0 if unloaded, 1 if not found.
 */
int kanso_pw_daemon_unload_module(
    KansoPwDaemon *daemon,
    const char *key
);

/**
 * Requests graceful termination of the daemon's PipeWire main loop.
 */
void kanso_pw_daemon_quit(KansoPwDaemon *daemon);

/**
 * One-shot PipeWire registry query returning all live Audio/Sink and Audio/Source nodes.
 * Bounded by `timeout_ms`. Caller frees `*out_nodes` with `kanso_pw_free_nodes`.
 */
int kanso_pw_query_nodes(
    uint32_t timeout_ms,
    KansoPwNodeInfo **out_nodes,
    size_t *out_count,
    char *err_buf,
    size_t err_buf_len
);

/**
 * Frees node snapshot arrays allocated by `kanso_pw_daemon_get_nodes` or `kanso_pw_query_nodes`.
 */
void kanso_pw_free_nodes(KansoPwNodeInfo *nodes);

/**
 * Plays a pleasant 48 kHz sine/harmonic test chime directly to the specified 0-based channel
 * indices of `target_node_name` with `stream.dont-remix = true`.
 *
 * `side`: 0 = left, 1 = right, 2 = both.
 * Always exits cleanly within a bounded wall-clock timeout (~2.5s).
 */
int kanso_pw_test_channels(
    const char *target_node_name,
    const uint32_t *channel_indices,
    size_t channel_count,
    int side,
    char *err_buf,
    size_t err_buf_len
);

#ifdef __cplusplus
}
#endif

#endif /* KANSO_PW_ROUTER_BRIDGE_H */
