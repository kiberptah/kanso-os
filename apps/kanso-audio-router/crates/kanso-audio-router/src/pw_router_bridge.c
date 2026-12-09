#include "pw_router_bridge.h"

#include <errno.h>
#include <math.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <pipewire/impl-module.h>
#include <pipewire/pipewire.h>
#include <spa/param/audio/format-utils.h>
#include <spa/param/audio/type-info.h>
#include <spa/pod/builder.h>
#include <spa/utils/list.h>
#include <spa/utils/result.h>

#ifndef M_PI
#define M_PI 3.14159265358979323846
#endif

static void set_err(char *buf, size_t len, const char *msg) {
    if (!buf || len == 0) {
        return;
    }
    if (!msg) {
        buf[0] = '\0';
        return;
    }
    snprintf(buf, len, "%s", msg);
}

static void copy_str(char *dst, size_t dst_len, const char *src) {
    if (!dst || dst_len == 0) {
        return;
    }
    if (!src) {
        dst[0] = '\0';
        return;
    }
    snprintf(dst, dst_len, "%s", src);
}

static void copy_prop_if_present(
    const struct spa_dict *props,
    const char *key,
    char *dst,
    size_t dst_len
) {
    if (!props) {
        return;
    }
    const char *val = spa_dict_lookup(props, key);
    if (val) {
        copy_str(dst, dst_len, val);
    }
}

static bool prop_is_true(const struct spa_dict *props, const char *key) {
    if (!props) {
        return false;
    }
    const char *val = spa_dict_lookup(props, key);
    if (!val) {
        return false;
    }
    return strcmp(val, "true") == 0 || strcmp(val, "1") == 0;
}

static uint32_t prop_u32(const struct spa_dict *props, const char *key, uint32_t fallback) {
    if (!props) {
        return fallback;
    }
    const char *val = spa_dict_lookup(props, key);
    if (!val || !val[0]) {
        return fallback;
    }
    char *end = NULL;
    unsigned long parsed = strtoul(val, &end, 10);
    if (end == val) {
        return fallback;
    }
    return (uint32_t)parsed;
}

static uint64_t prop_u64(const struct spa_dict *props, const char *key, uint64_t fallback) {
    if (!props) {
        return fallback;
    }
    const char *val = spa_dict_lookup(props, key);
    if (!val || !val[0]) {
        return fallback;
    }
    char *end = NULL;
    unsigned long long parsed = strtoull(val, &end, 10);
    if (end == val) {
        return fallback;
    }
    return (uint64_t)parsed;
}

/* ============================================================================
 * Shared Registry Tracker (used by both daemon and one-shot query)
 * ========================================================================== */

typedef struct RegistryTracker RegistryTracker;

typedef struct TrackedDevice {
    struct spa_list link;
    RegistryTracker *tracker;
    uint32_t id;
    struct pw_proxy *proxy;
    struct spa_hook proxy_listener;
    struct spa_hook device_listener;

    char device_name[256];
    char device_bus_id[256];
    char device_serial[256];
    char alsa_components[128];
    bool api_alsa_use_ucm;
} TrackedDevice;

typedef struct TrackedNode {
    struct spa_list link;
    RegistryTracker *tracker;
    uint32_t id;
    uint64_t serial;
    uint32_t device_id;
    uint32_t channels;
    struct pw_proxy *proxy;
    struct spa_hook proxy_listener;
    struct spa_hook node_listener;

    char node_name[256];
    char description[256];
    char media_class[64];
    char profile_name[128];
    char audio_position[512];
    char kanso_route_id[128];
    char kanso_parent_node[256];
    bool api_alsa_open_ucm;
    bool api_alsa_use_ucm;
    bool kanso_managed;
} TrackedNode;

typedef void (*tracker_changed_cb)(void *user_data);

struct RegistryTracker {
    struct pw_registry *registry;
    struct spa_hook registry_listener;
    struct spa_list devices;
    struct spa_list nodes;
    tracker_changed_cb on_change;
    void *on_change_data;
};

static TrackedDevice *tracker_find_device(RegistryTracker *t, uint32_t id) {
    TrackedDevice *d;
    spa_list_for_each(d, &t->devices, link) {
        if (d->id == id) {
            return d;
        }
    }
    return NULL;
}

static TrackedNode *tracker_find_node(RegistryTracker *t, uint32_t id) {
    TrackedNode *n;
    spa_list_for_each(n, &t->nodes, link) {
        if (n->id == id) {
            return n;
        }
    }
    return NULL;
}

static void tracker_notify_change(RegistryTracker *t) {
    if (t && t->on_change) {
        t->on_change(t->on_change_data);
    }
}

static void device_update_props(TrackedDevice *d, const struct spa_dict *props, bool *changed) {
    if (!props) {
        return;
    }
    char old_name[256], old_bus[256];
    copy_str(old_name, sizeof(old_name), d->device_name);
    copy_str(old_bus, sizeof(old_bus), d->device_bus_id);

    copy_prop_if_present(props, "device.name", d->device_name, sizeof(d->device_name));
    copy_prop_if_present(props, "device.bus-id", d->device_bus_id, sizeof(d->device_bus_id));
    copy_prop_if_present(props, "device.serial", d->device_serial, sizeof(d->device_serial));
    copy_prop_if_present(props, "alsa.components", d->alsa_components, sizeof(d->alsa_components));
    if (spa_dict_lookup(props, "api.alsa.use-ucm")) {
        d->api_alsa_use_ucm = prop_is_true(props, "api.alsa.use-ucm");
    }

    if (changed && (strcmp(old_name, d->device_name) != 0 || strcmp(old_bus, d->device_bus_id) != 0)) {
        *changed = true;
    }
}

static void node_update_props(TrackedNode *n, const struct spa_dict *props, bool *changed) {
    if (!props) {
        return;
    }
    char old_pos[512], old_prof[128], old_name[256];
    uint32_t old_ch = n->channels;
    uint32_t old_dev = n->device_id;
    copy_str(old_pos, sizeof(old_pos), n->audio_position);
    copy_str(old_prof, sizeof(old_prof), n->profile_name);
    copy_str(old_name, sizeof(old_name), n->node_name);

    copy_prop_if_present(props, "node.name", n->node_name, sizeof(n->node_name));
    copy_prop_if_present(props, "node.description", n->description, sizeof(n->description));
    copy_prop_if_present(props, "media.class", n->media_class, sizeof(n->media_class));
    copy_prop_if_present(props, "device.profile.name", n->profile_name, sizeof(n->profile_name));
    copy_prop_if_present(props, "audio.position", n->audio_position, sizeof(n->audio_position));
    copy_prop_if_present(props, "kanso.route_id", n->kanso_route_id, sizeof(n->kanso_route_id));
    copy_prop_if_present(props, "kanso.parent_node", n->kanso_parent_node, sizeof(n->kanso_parent_node));

    if (spa_dict_lookup(props, "object.serial")) {
        n->serial = prop_u64(props, "object.serial", n->serial);
    }
    if (spa_dict_lookup(props, "device.id")) {
        n->device_id = prop_u32(props, "device.id", n->device_id);
    }
    if (spa_dict_lookup(props, "audio.channels")) {
        n->channels = prop_u32(props, "audio.channels", n->channels);
    }
    if (spa_dict_lookup(props, "api.alsa.open.ucm")) {
        n->api_alsa_open_ucm = prop_is_true(props, "api.alsa.open.ucm");
    }
    if (spa_dict_lookup(props, "api.alsa.use-ucm")) {
        n->api_alsa_use_ucm = prop_is_true(props, "api.alsa.use-ucm");
    }
    if (spa_dict_lookup(props, "kanso.managed")) {
        n->kanso_managed = prop_is_true(props, "kanso.managed");
    }

    if (changed) {
        if (old_ch != n->channels || old_dev != n->device_id ||
            strcmp(old_pos, n->audio_position) != 0 ||
            strcmp(old_prof, n->profile_name) != 0 ||
            strcmp(old_name, n->node_name) != 0) {
            *changed = true;
        }
    }
}

static void on_device_info(void *data, const struct pw_device_info *info) {
    TrackedDevice *d = (TrackedDevice *)data;
    if (!info || !info->props) {
        return;
    }
    bool changed = false;
    device_update_props(d, info->props, &changed);
    if (changed) {
        tracker_notify_change(d->tracker);
    }
}

static const struct pw_device_events device_events = {
    PW_VERSION_DEVICE_EVENTS,
    .info = on_device_info,
};

static void on_device_proxy_destroy(void *data) {
    TrackedDevice *d = (TrackedDevice *)data;
    spa_hook_remove(&d->device_listener);
    spa_hook_remove(&d->proxy_listener);
    d->proxy = NULL;
}

static const struct pw_proxy_events device_proxy_events = {
    PW_VERSION_PROXY_EVENTS,
    .destroy = on_device_proxy_destroy,
};

static void on_node_info(void *data, const struct pw_node_info *info) {
    TrackedNode *n = (TrackedNode *)data;
    if (!info || !info->props) {
        return;
    }
    bool changed = false;
    node_update_props(n, info->props, &changed);
    if (changed && !n->kanso_managed) {
        tracker_notify_change(n->tracker);
    }
}

static const struct pw_node_events node_events = {
    PW_VERSION_NODE_EVENTS,
    .info = on_node_info,
};

static void on_node_proxy_destroy(void *data) {
    TrackedNode *n = (TrackedNode *)data;
    spa_hook_remove(&n->node_listener);
    spa_hook_remove(&n->proxy_listener);
    n->proxy = NULL;
}

static const struct pw_proxy_events node_proxy_events = {
    PW_VERSION_PROXY_EVENTS,
    .destroy = on_node_proxy_destroy,
};

static void tracked_device_free(TrackedDevice *d) {
    spa_list_remove(&d->link);
    if (d->proxy) {
        pw_proxy_destroy(d->proxy);
    }
    free(d);
}

static void tracked_node_free(TrackedNode *n) {
    spa_list_remove(&n->link);
    if (n->proxy) {
        pw_proxy_destroy(n->proxy);
    }
    free(n);
}

static void on_registry_global(
    void *data,
    uint32_t id,
    uint32_t permissions,
    const char *type,
    uint32_t version,
    const struct spa_dict *props
) {
    RegistryTracker *t = (RegistryTracker *)data;
    if (!props || !type) {
        return;
    }

    if (strcmp(type, PW_TYPE_INTERFACE_Device) == 0) {
        const char *mc = spa_dict_lookup(props, "media.class");
        const char *api = spa_dict_lookup(props, "device.api");
        bool is_audio_dev = (mc && strcmp(mc, "Audio/Device") == 0) ||
                            (api && (strcmp(api, "alsa") == 0 || strcmp(api, "bluez5") == 0));
        if (!is_audio_dev) {
            return;
        }
        if (tracker_find_device(t, id)) {
            return;
        }
        TrackedDevice *d = (TrackedDevice *)calloc(1, sizeof(TrackedDevice));
        if (!d) {
            return;
        }
        d->tracker = t;
        d->id = id;
        device_update_props(d, props, NULL);
        spa_list_append(&t->devices, &d->link);

        struct pw_proxy *proxy = (struct pw_proxy *)pw_registry_bind(
            t->registry, id, type, PW_VERSION_DEVICE, 0);
        if (proxy) {
            d->proxy = proxy;
            pw_proxy_add_listener(proxy, &d->proxy_listener, &device_proxy_events, d);
            pw_device_add_listener((struct pw_device *)proxy, &d->device_listener, &device_events, d);
        }
        tracker_notify_change(t);
    } else if (strcmp(type, PW_TYPE_INTERFACE_Node) == 0) {
        const char *mc = spa_dict_lookup(props, "media.class");
        if (!mc || (strcmp(mc, "Audio/Sink") != 0 && strcmp(mc, "Audio/Source") != 0)) {
            return;
        }
        if (tracker_find_node(t, id)) {
            return;
        }
        TrackedNode *n = (TrackedNode *)calloc(1, sizeof(TrackedNode));
        if (!n) {
            return;
        }
        n->tracker = t;
        n->id = id;
        n->serial = id;
        node_update_props(n, props, NULL);
        spa_list_append(&t->nodes, &n->link);

        struct pw_proxy *proxy = (struct pw_proxy *)pw_registry_bind(
            t->registry, id, type, PW_VERSION_NODE, 0);
        if (proxy) {
            n->proxy = proxy;
            pw_proxy_add_listener(proxy, &n->proxy_listener, &node_proxy_events, n);
            pw_node_add_listener((struct pw_node *)proxy, &n->node_listener, &node_events, n);
        }
        if (!n->kanso_managed) {
            tracker_notify_change(t);
        }
    }
}

static void on_registry_global_remove(void *data, uint32_t id) {
    RegistryTracker *t = (RegistryTracker *)data;
    TrackedDevice *d = tracker_find_device(t, id);
    if (d) {
        tracked_device_free(d);
        tracker_notify_change(t);
        return;
    }
    TrackedNode *n = tracker_find_node(t, id);
    if (n) {
        bool was_managed = n->kanso_managed;
        tracked_node_free(n);
        if (!was_managed) {
            tracker_notify_change(t);
        }
    }
}

static const struct pw_registry_events registry_events = {
    PW_VERSION_REGISTRY_EVENTS,
    .global = on_registry_global,
    .global_remove = on_registry_global_remove,
};

static void tracker_init(
    RegistryTracker *t,
    struct pw_core *core,
    tracker_changed_cb on_change,
    void *on_change_data
) {
    memset(t, 0, sizeof(*t));
    spa_list_init(&t->devices);
    spa_list_init(&t->nodes);
    t->on_change = on_change;
    t->on_change_data = on_change_data;
    t->registry = pw_core_get_registry(core, PW_VERSION_REGISTRY, 0);
    if (t->registry) {
        pw_registry_add_listener(t->registry, &t->registry_listener, &registry_events, t);
    }
}

static void tracker_destroy(RegistryTracker *t) {
    TrackedNode *n, *n_tmp;
    spa_list_for_each_safe(n, n_tmp, &t->nodes, link) {
        tracked_node_free(n);
    }
    TrackedDevice *d, *d_tmp;
    spa_list_for_each_safe(d, d_tmp, &t->devices, link) {
        tracked_device_free(d);
    }
    if (t->registry) {
        spa_hook_remove(&t->registry_listener);
        pw_proxy_destroy((struct pw_proxy *)t->registry);
        t->registry = NULL;
    }
}

static int tracker_snapshot_nodes(
    RegistryTracker *t,
    KansoPwNodeInfo **out_nodes,
    size_t *out_count
) {
    if (!out_nodes || !out_count) {
        return -EINVAL;
    }
    *out_nodes = NULL;
    *out_count = 0;

    size_t count = 0;
    TrackedNode *n;
    spa_list_for_each(n, &t->nodes, link) {
        count++;
    }
    if (count == 0) {
        return 0;
    }

    KansoPwNodeInfo *arr = (KansoPwNodeInfo *)calloc(count, sizeof(KansoPwNodeInfo));
    if (!arr) {
        return -ENOMEM;
    }

    size_t idx = 0;
    spa_list_for_each(n, &t->nodes, link) {
        KansoPwNodeInfo *dst = &arr[idx++];
        dst->id = n->id;
        dst->serial = n->serial;
        dst->device_id = n->device_id;
        dst->channels = n->channels;
        dst->kanso_managed = n->kanso_managed ? 1 : 0;

        copy_str(dst->node_name, sizeof(dst->node_name), n->node_name);
        copy_str(dst->description, sizeof(dst->description), n->description);
        copy_str(dst->media_class, sizeof(dst->media_class), n->media_class);
        copy_str(dst->profile_name, sizeof(dst->profile_name), n->profile_name);
        copy_str(dst->audio_position, sizeof(dst->audio_position), n->audio_position);
        copy_str(dst->kanso_route_id, sizeof(dst->kanso_route_id), n->kanso_route_id);
        copy_str(dst->kanso_parent_node, sizeof(dst->kanso_parent_node), n->kanso_parent_node);

        bool dev_ucm = false;
        if (n->device_id != 0) {
            TrackedDevice *dev = tracker_find_device(t, n->device_id);
            if (dev) {
                copy_str(dst->device_name, sizeof(dst->device_name), dev->device_name);
                copy_str(dst->device_bus_id, sizeof(dst->device_bus_id), dev->device_bus_id);
                copy_str(dst->device_serial, sizeof(dst->device_serial), dev->device_serial);
                copy_str(dst->alsa_components, sizeof(dst->alsa_components), dev->alsa_components);
                dev_ucm = dev->api_alsa_use_ucm;
            }
        }
        bool is_ucm = n->api_alsa_open_ucm || n->api_alsa_use_ucm || dev_ucm ||
                      strstr(n->node_name, ".HiFi__") != NULL ||
                      strncmp(n->profile_name, "HiFi:", 5) == 0;
        dst->is_ucm_split = is_ucm ? 1 : 0;
    }

    *out_nodes = arr;
    *out_count = count;
    return 0;
}

void kanso_pw_free_nodes(KansoPwNodeInfo *nodes) {
    free(nodes);
}

/* ============================================================================
 * Persistent Daemon Implementation
 * ========================================================================== */

typedef struct ManagedModule {
    struct spa_list link;
    KansoPwDaemon *daemon;
    char *key;
    struct pw_impl_module *mod;
    struct spa_hook listener;
    bool destroying;
} ManagedModule;

struct KansoPwDaemon {
    struct pw_main_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct spa_hook core_listener;
    RegistryTracker tracker;

    struct spa_list modules;

    struct spa_source *ipc_source;
    struct spa_source *debounce_timer;
    struct spa_source *sigint_source;
    struct spa_source *sigterm_source;

    int listen_fd;
    kanso_pw_reconcile_cb on_reconcile;
    kanso_pw_ipc_cb on_ipc_ready;
    void *user_data;

    int sync_stage;
    int sync_seq;
    bool initial_synced;
    bool quitting;
    int fatal_error;
    char err_msg[256];
};

static void daemon_arm_reconcile(KansoPwDaemon *d, long delay_ms) {
    if (!d || d->quitting || !d->debounce_timer || !d->initial_synced) {
        return;
    }
    struct timespec val = {
        .tv_sec = delay_ms / 1000,
        .tv_nsec = (delay_ms % 1000) * 1000000L,
    };
    struct timespec interval = {0, 0};
    pw_loop_update_timer(pw_main_loop_get_loop(d->loop), d->debounce_timer, &val, &interval, false);
}

static void on_daemon_tracker_change(void *data) {
    KansoPwDaemon *d = (KansoPwDaemon *)data;
    daemon_arm_reconcile(d, 150);
}

static void on_daemon_debounce_timer(void *data, uint64_t expirations) {
    KansoPwDaemon *d = (KansoPwDaemon *)data;
    if (!d || d->quitting) {
        return;
    }
    if (d->on_reconcile) {
        d->on_reconcile(d->user_data, d);
    }
}

static void on_daemon_ipc_io(void *data, int fd, uint32_t mask) {
    KansoPwDaemon *d = (KansoPwDaemon *)data;
    if (!d || d->quitting) {
        return;
    }
    if (d->on_ipc_ready) {
        d->on_ipc_ready(d->user_data, d, fd);
    }
}

static void on_daemon_signal(void *data, int signal_number) {
    KansoPwDaemon *d = (KansoPwDaemon *)data;
    if (d) {
        d->quitting = true;
        pw_main_loop_quit(d->loop);
    }
}

static void on_daemon_core_done(void *data, uint32_t id, int seq) {
    KansoPwDaemon *d = (KansoPwDaemon *)data;
    if (!d || id != PW_ID_CORE || seq != d->sync_seq) {
        return;
    }
    if (d->sync_stage == 1) {
        /* Second sync ensures all bound pw_node/pw_device info events have arrived. */
        d->sync_stage = 2;
        d->sync_seq = pw_core_sync(d->core, PW_ID_CORE, 0);
    } else if (d->sync_stage == 2) {
        d->sync_stage = 3;
        d->initial_synced = true;
        daemon_arm_reconcile(d, 30);
    }
}

static void on_daemon_core_error(
    void *data,
    uint32_t id,
    int seq,
    int res,
    const char *message
) {
    KansoPwDaemon *d = (KansoPwDaemon *)data;
    if (!d) {
        return;
    }
    if (id == PW_ID_CORE && (res == -EPIPE || res == -ECONNRESET || res == -ENOTCONN)) {
        d->fatal_error = res;
        snprintf(d->err_msg, sizeof(d->err_msg), "PipeWire core disconnected (%d): %s",
                 res, message ? message : spa_strerror(res));
        d->quitting = true;
        pw_main_loop_quit(d->loop);
    }
}

static const struct pw_core_events daemon_core_events = {
    PW_VERSION_CORE_EVENTS,
    .done = on_daemon_core_done,
    .error = on_daemon_core_error,
};

static void on_managed_module_destroy(void *data) {
    ManagedModule *m = (ManagedModule *)data;
    spa_hook_remove(&m->listener);
    m->mod = NULL;
    if (!m->destroying) {
        spa_list_remove(&m->link);
        free(m->key);
        free(m);
    }
}

static const struct pw_impl_module_events managed_module_events = {
    PW_VERSION_IMPL_MODULE_EVENTS,
    .destroy = on_managed_module_destroy,
};

static ManagedModule *daemon_find_module(KansoPwDaemon *d, const char *key) {
    ManagedModule *m;
    spa_list_for_each(m, &d->modules, link) {
        if (strcmp(m->key, key) == 0) {
            return m;
        }
    }
    return NULL;
}

int kanso_pw_daemon_unload_module(KansoPwDaemon *daemon, const char *key) {
    if (!daemon || !key) {
        return -EINVAL;
    }
    ManagedModule *m = daemon_find_module(daemon, key);
    if (!m) {
        return 1;
    }
    m->destroying = true;
    spa_list_remove(&m->link);
    if (m->mod) {
        spa_hook_remove(&m->listener);
        pw_impl_module_destroy(m->mod);
        m->mod = NULL;
    }
    free(m->key);
    free(m);
    return 0;
}

int kanso_pw_daemon_load_module(
    KansoPwDaemon *daemon,
    const char *key,
    const char *module_name,
    const char *args_spa_json,
    char *err_buf,
    size_t err_buf_len
) {
    if (!daemon || !daemon->context || !key || !module_name) {
        set_err(err_buf, err_buf_len, "invalid arguments to load_module");
        return -EINVAL;
    }

    /* Replace any previously loaded module with the same key */
    kanso_pw_daemon_unload_module(daemon, key);

    errno = 0;
    struct pw_impl_module *mod = pw_context_load_module(
        daemon->context, module_name, args_spa_json, NULL);
    if (!mod) {
        int err = errno ? errno : EIO;
        char msg[256];
        snprintf(msg, sizeof(msg), "pw_context_load_module(%s) failed: %s",
                 module_name, strerror(err));
        set_err(err_buf, err_buf_len, msg);
        return -err;
    }

    ManagedModule *entry = (ManagedModule *)calloc(1, sizeof(ManagedModule));
    if (!entry) {
        pw_impl_module_destroy(mod);
        set_err(err_buf, err_buf_len, "out of memory");
        return -ENOMEM;
    }
    entry->daemon = daemon;
    entry->key = strdup(key);
    if (!entry->key) {
        free(entry);
        pw_impl_module_destroy(mod);
        set_err(err_buf, err_buf_len, "out of memory");
        return -ENOMEM;
    }
    entry->mod = mod;
    pw_impl_module_add_listener(mod, &entry->listener, &managed_module_events, entry);
    spa_list_append(&daemon->modules, &entry->link);
    return 0;
}

int kanso_pw_daemon_get_nodes(
    KansoPwDaemon *daemon,
    KansoPwNodeInfo **out_nodes,
    size_t *out_count
) {
    if (!daemon) {
        return -EINVAL;
    }
    return tracker_snapshot_nodes(&daemon->tracker, out_nodes, out_count);
}

void kanso_pw_daemon_quit(KansoPwDaemon *daemon) {
    if (!daemon || !daemon->loop) {
        return;
    }
    daemon->quitting = true;
    pw_main_loop_quit(daemon->loop);
}

int kanso_pw_daemon_run(
    int listen_fd,
    kanso_pw_reconcile_cb on_reconcile,
    kanso_pw_ipc_cb on_ipc_ready,
    void *user_data,
    char *err_buf,
    size_t err_buf_len
) {
    pw_init(NULL, NULL);

    KansoPwDaemon *d = (KansoPwDaemon *)calloc(1, sizeof(KansoPwDaemon));
    if (!d) {
        set_err(err_buf, err_buf_len, "out of memory");
        pw_deinit();
        return -ENOMEM;
    }
    spa_list_init(&d->modules);
    d->listen_fd = listen_fd;
    d->on_reconcile = on_reconcile;
    d->on_ipc_ready = on_ipc_ready;
    d->user_data = user_data;

    d->loop = pw_main_loop_new(NULL);
    if (!d->loop) {
        set_err(err_buf, err_buf_len, "failed to create pw_main_loop");
        free(d);
        pw_deinit();
        return -EIO;
    }

    struct pw_properties *ctx_props = pw_properties_new(
        PW_KEY_APP_NAME, "kanso-audio-router",
        NULL
    );
    d->context = pw_context_new(pw_main_loop_get_loop(d->loop), ctx_props, 0);
    if (!d->context) {
        set_err(err_buf, err_buf_len, "failed to create pw_context");
        pw_main_loop_destroy(d->loop);
        free(d);
        pw_deinit();
        return -EIO;
    }

    d->core = pw_context_connect(d->context, NULL, 0);
    if (!d->core) {
        char msg[256];
        snprintf(msg, sizeof(msg), "failed to connect to PipeWire daemon: %s", strerror(errno));
        set_err(err_buf, err_buf_len, msg);
        pw_context_destroy(d->context);
        pw_main_loop_destroy(d->loop);
        free(d);
        pw_deinit();
        return -ECONNREFUSED;
    }

    pw_core_add_listener(d->core, &d->core_listener, &daemon_core_events, d);
    tracker_init(&d->tracker, d->core, on_daemon_tracker_change, d);

    struct pw_loop *pwloop = pw_main_loop_get_loop(d->loop);
    d->debounce_timer = pw_loop_add_timer(pwloop, on_daemon_debounce_timer, d);
    d->sigint_source = pw_loop_add_signal(pwloop, SIGINT, on_daemon_signal, d);
    d->sigterm_source = pw_loop_add_signal(pwloop, SIGTERM, on_daemon_signal, d);
    if (listen_fd >= 0) {
        d->ipc_source = pw_loop_add_io(pwloop, listen_fd, SPA_IO_IN, false, on_daemon_ipc_io, d);
    }

    d->sync_stage = 1;
    d->sync_seq = pw_core_sync(d->core, PW_ID_CORE, 0);

    pw_main_loop_run(d->loop);

    /* Teardown: unload all managed modules cleanly before closing PipeWire */
    ManagedModule *m, *m_tmp;
    spa_list_for_each_safe(m, m_tmp, &d->modules, link) {
        m->destroying = true;
        spa_list_remove(&m->link);
        if (m->mod) {
            spa_hook_remove(&m->listener);
            pw_impl_module_destroy(m->mod);
            m->mod = NULL;
        }
        free(m->key);
        free(m);
    }

    if (d->ipc_source) {
        pw_loop_destroy_source(pwloop, d->ipc_source);
    }
    if (d->debounce_timer) {
        pw_loop_destroy_source(pwloop, d->debounce_timer);
    }
    if (d->sigint_source) {
        pw_loop_destroy_source(pwloop, d->sigint_source);
    }
    if (d->sigterm_source) {
        pw_loop_destroy_source(pwloop, d->sigterm_source);
    }

    tracker_destroy(&d->tracker);
    spa_hook_remove(&d->core_listener);
    pw_core_disconnect(d->core);
    pw_context_destroy(d->context);
    pw_main_loop_destroy(d->loop);

    int rc = d->fatal_error;
    if (rc != 0 && d->err_msg[0]) {
        set_err(err_buf, err_buf_len, d->err_msg);
    }
    free(d);
    pw_deinit();
    return rc;
}

/* ============================================================================
 * One-Shot PipeWire Registry Query
 * ========================================================================== */

typedef struct QueryCtx {
    struct pw_main_loop *loop;
    struct pw_core *core;
    int sync_stage;
    int sync_seq;
} QueryCtx;

static void on_query_core_done(void *data, uint32_t id, int seq) {
    QueryCtx *q = (QueryCtx *)data;
    if (!q || id != PW_ID_CORE || seq != q->sync_seq) {
        return;
    }
    if (q->sync_stage == 1) {
        q->sync_stage = 2;
        q->sync_seq = pw_core_sync(q->core, PW_ID_CORE, 0);
    } else {
        pw_main_loop_quit(q->loop);
    }
}

static void on_query_timeout(void *data, uint64_t expirations) {
    QueryCtx *q = (QueryCtx *)data;
    if (q && q->loop) {
        pw_main_loop_quit(q->loop);
    }
}

static const struct pw_core_events query_core_events = {
    PW_VERSION_CORE_EVENTS,
    .done = on_query_core_done,
};

int kanso_pw_query_nodes(
    uint32_t timeout_ms,
    KansoPwNodeInfo **out_nodes,
    size_t *out_count,
    char *err_buf,
    size_t err_buf_len
) {
    if (!out_nodes || !out_count) {
        set_err(err_buf, err_buf_len, "invalid arguments");
        return -EINVAL;
    }
    *out_nodes = NULL;
    *out_count = 0;

    pw_init(NULL, NULL);

    struct pw_main_loop *loop = pw_main_loop_new(NULL);
    if (!loop) {
        set_err(err_buf, err_buf_len, "failed to create pw_main_loop");
        pw_deinit();
        return -EIO;
    }
    struct pw_properties *ctx_props = pw_properties_new(
        PW_KEY_APP_NAME, "Kanso Audio Router",
        NULL
    );
    struct pw_context *ctx = pw_context_new(pw_main_loop_get_loop(loop), ctx_props, 0);
    if (!ctx) {
        set_err(err_buf, err_buf_len, "failed to create pw_context");
        pw_main_loop_destroy(loop);
        pw_deinit();
        return -EIO;
    }
    struct pw_core *core = pw_context_connect(ctx, NULL, 0);
    if (!core) {
        set_err(err_buf, err_buf_len, "failed to connect to PipeWire daemon");
        pw_context_destroy(ctx);
        pw_main_loop_destroy(loop);
        pw_deinit();
        return -ECONNREFUSED;
    }

    QueryCtx q = {
        .loop = loop,
        .core = core,
        .sync_stage = 1,
        .sync_seq = 0,
    };
    struct spa_hook core_listener;
    memset(&core_listener, 0, sizeof(core_listener));
    pw_core_add_listener(core, &core_listener, &query_core_events, &q);

    RegistryTracker tracker;
    tracker_init(&tracker, core, NULL, NULL);

    struct pw_loop *pwloop = pw_main_loop_get_loop(loop);
    struct spa_source *timer = pw_loop_add_timer(pwloop, on_query_timeout, &q);
    uint32_t effective_ms = timeout_ms > 0 ? timeout_ms : 600;
    struct timespec val = {
        .tv_sec = effective_ms / 1000,
        .tv_nsec = (long)(effective_ms % 1000) * 1000000L,
    };
    struct timespec interval = {0, 0};
    pw_loop_update_timer(pwloop, timer, &val, &interval, false);

    q.sync_seq = pw_core_sync(core, PW_ID_CORE, 0);
    pw_main_loop_run(loop);

    int rc = tracker_snapshot_nodes(&tracker, out_nodes, out_count);

    pw_loop_destroy_source(pwloop, timer);
    tracker_destroy(&tracker);
    spa_hook_remove(&core_listener);
    pw_core_disconnect(core);
    pw_context_destroy(ctx);
    pw_main_loop_destroy(loop);
    pw_deinit();
    return rc;
}

/* ============================================================================
 * Direct Per-Channel Test Chime (`pw_stream` with `stream.dont-remix = true`)
 * ========================================================================== */

static uint32_t parse_spa_channel_name(const char *name) {
    if (!name || !name[0]) {
        return SPA_AUDIO_CHANNEL_UNKNOWN;
    }
    /* Match AUX0..AUX63 explicitly first */
    if ((name[0] == 'A' || name[0] == 'a') &&
        (name[1] == 'U' || name[1] == 'u') &&
        (name[2] == 'X' || name[2] == 'x') &&
        name[3] >= '0' && name[3] <= '9') {
        unsigned long idx = strtoul(name + 3, NULL, 10);
        if (idx < 64) {
            return (uint32_t)(SPA_AUDIO_CHANNEL_AUX0 + idx);
        }
    }
    /* Search spa_type_audio_channel table by short name (e.g. "FL", "FR", "RL", "RR", "MONO") */
    for (const struct spa_type_info *ti = spa_type_audio_channel; ti && ti->name; ti++) {
        const char *short_name = strrchr(ti->name, ':');
        short_name = short_name ? short_name + 1 : ti->name;
        if (strcmp(short_name, name) == 0) {
            return ti->type;
        }
    }
    return SPA_AUDIO_CHANNEL_UNKNOWN;
}

static size_t split_position_tokens(const char *raw, char tokens[][32], size_t max_tokens) {
    if (!raw || max_tokens == 0) {
        return 0;
    }
    size_t count = 0;
    const char *p = raw;
    while (*p && count < max_tokens) {
        while (*p == ' ' || *p == '\t' || *p == ',' || *p == '[' || *p == ']' || *p == '"' || *p == '\'') {
            p++;
        }
        if (!*p) {
            break;
        }
        size_t len = 0;
        while (*p && *p != ' ' && *p != '\t' && *p != ',' && *p != '[' && *p != ']' && *p != '"' && *p != '\'') {
            if (len + 1 < 32) {
                char c = *p;
                if (c >= 'a' && c <= 'z') {
                    c = (char)(c - 'a' + 'A');
                }
                tokens[count][len++] = c;
            }
            p++;
        }
        if (len > 0) {
            tokens[count][len] = '\0';
            count++;
        }
    }
    return count;
}

typedef struct ChimeCtx {
    struct pw_main_loop *loop;
    struct pw_stream *stream;
    struct spa_source *done_event;
    uint32_t channels;
    uint32_t sample_rate;
    int side; /* 0 = left, 1 = right, 2 = both */
    uint64_t frame_cursor;
    uint64_t total_frames;
    atomic_bool finished;
    char error_msg[256];
    int error_code;
} ChimeCtx;

static float chime_sample(uint64_t frame, uint64_t dur_frames, double freq_hz, double sr) {
    if (frame >= dur_frames) {
        return 0.0f;
    }
    double t = (double)frame / sr;
    double progress = (double)frame / (double)dur_frames;
    /* Smooth 25ms attack / 60ms release raised-cosine envelope */
    double attack = 0.06;
    double release = 0.15;
    double env = 1.0;
    if (progress < attack) {
        env = 0.5 * (1.0 - cos(M_PI * (progress / attack)));
    } else if (progress > 1.0 - release) {
        double r = (progress - (1.0 - release)) / release;
        env = 0.5 * (1.0 + cos(M_PI * r));
    }
    double sig = 0.78 * sin(2.0 * M_PI * freq_hz * t) +
                 0.22 * sin(2.0 * M_PI * (freq_hz * 2.0) * t);
    return (float)(0.26 * env * sig);
}

static void on_chime_process(void *data) {
    ChimeCtx *c = (ChimeCtx *)data;
    if (!c || !c->stream || atomic_load(&c->finished)) {
        return;
    }
    struct pw_buffer *b = pw_stream_dequeue_buffer(c->stream);
    if (!b) {
        return;
    }
    struct spa_buffer *buf = b->buffer;
    float *dst = (float *)buf->datas[0].data;
    if (!dst) {
        pw_stream_queue_buffer(c->stream, b);
        return;
    }

    uint32_t stride = sizeof(float) * c->channels;
    uint32_t n_frames = buf->datas[0].maxsize / stride;
    if (b->requested > 0 && b->requested < n_frames) {
        n_frames = (uint32_t)b->requested;
    }
    if (n_frames > 1024) {
        n_frames = 1024;
    }

    uint64_t tone_frames = (uint64_t)c->sample_rate * 450 / 1000; /* 450ms */
    uint64_t gap_frames = (uint64_t)c->sample_rate * 120 / 1000;  /* 120ms */
    double sr = (double)c->sample_rate;

    for (uint32_t i = 0; i < n_frames; i++) {
        uint64_t f = c->frame_cursor + i;
        for (uint32_t ch = 0; ch < c->channels; ch++) {
            dst[i * c->channels + ch] = 0.0f;
        }
        if (c->channels == 1) {
            if (f < tone_frames) {
                double freq = (c->side == 1) ? 523.25 : 440.0;
                dst[i] = chime_sample(f, tone_frames, freq, sr);
            }
        } else if (c->side == 0) {
            if (f < tone_frames) {
                dst[i * c->channels + 0] = chime_sample(f, tone_frames, 440.0, sr);
            }
        } else if (c->side == 1) {
            if (f < tone_frames) {
                dst[i * c->channels + 1] = chime_sample(f, tone_frames, 523.25, sr);
            }
        } else {
            /* Both: Left then gap then Right */
            if (f < tone_frames) {
                dst[i * c->channels + 0] = chime_sample(f, tone_frames, 440.0, sr);
            } else if (f >= tone_frames + gap_frames && f < 2 * tone_frames + gap_frames) {
                uint64_t rf = f - (tone_frames + gap_frames);
                dst[i * c->channels + 1] = chime_sample(rf, tone_frames, 523.25, sr);
            }
        }
    }

    c->frame_cursor += n_frames;
    buf->datas[0].chunk->offset = 0;
    buf->datas[0].chunk->stride = stride;
    buf->datas[0].chunk->size = n_frames * stride;
    pw_stream_queue_buffer(c->stream, b);

    if (c->frame_cursor >= c->total_frames) {
        bool expected = false;
        if (atomic_compare_exchange_strong(&c->finished, &expected, true)) {
            pw_loop_signal_event(pw_main_loop_get_loop(c->loop), c->done_event);
        }
    }
}

static void on_chime_state_changed(
    void *data,
    enum pw_stream_state old,
    enum pw_stream_state state,
    const char *error
) {
    (void)old;
    ChimeCtx *c = (ChimeCtx *)data;
    if (!c) {
        return;
    }
    if (state == PW_STREAM_STATE_ERROR) {
        c->error_code = -EIO;
        snprintf(c->error_msg, sizeof(c->error_msg), "PipeWire stream error: %s",
                 error ? error : "unknown");
        bool expected = false;
        if (atomic_compare_exchange_strong(&c->finished, &expected, true)) {
            if (c->loop && c->done_event) {
                pw_loop_signal_event(pw_main_loop_get_loop(c->loop), c->done_event);
            }
        }
    }
}

static const struct pw_stream_events chime_stream_events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = on_chime_state_changed,
    .process = on_chime_process,
};

static void on_chime_done_event(void *data, uint64_t count) {
    ChimeCtx *c = (ChimeCtx *)data;
    if (c && c->loop) {
        pw_main_loop_quit(c->loop);
    }
}

static void on_chime_timeout(void *data, uint64_t expirations) {
    (void)expirations;
    ChimeCtx *c = (ChimeCtx *)data;
    if (c) {
        atomic_store(&c->finished, true);
        if (c->loop) {
            pw_main_loop_quit(c->loop);
        }
    }
}

int kanso_pw_test_channels(
    const char *target_node_name,
    const uint32_t *channel_indices,
    size_t channel_count,
    int side,
    char *err_buf,
    size_t err_buf_len
) {
    if (!target_node_name || !target_node_name[0] || !channel_indices || channel_count == 0) {
        set_err(err_buf, err_buf_len, "target_node_name and at least one channel index are required");
        return -EINVAL;
    }
    if (channel_count > SPA_AUDIO_MAX_CHANNELS) {
        set_err(err_buf, err_buf_len, "too many channels requested");
        return -EINVAL;
    }

    /* Phase 1: Query live node audio.position so 0-based channel indices resolve dynamically */
    char hw_tokens[SPA_AUDIO_MAX_CHANNELS][32];
    size_t hw_token_count = 0;

    KansoPwNodeInfo *nodes = NULL;
    size_t node_count = 0;
    if (kanso_pw_query_nodes(500, &nodes, &node_count, NULL, 0) == 0 && nodes) {
        for (size_t i = 0; i < node_count; i++) {
            if (strcmp(nodes[i].node_name, target_node_name) == 0) {
                hw_token_count = split_position_tokens(
                    nodes[i].audio_position, hw_tokens, SPA_AUDIO_MAX_CHANNELS);
                break;
            }
        }
        kanso_pw_free_nodes(nodes);
    }

    /* Resolve requested channel indices to position strings and SPA channel enum values */
    char pos_prop[512];
    size_t pos_off = 0;
    pos_off += (size_t)snprintf(pos_prop + pos_off, sizeof(pos_prop) - pos_off, "[");

    struct spa_audio_info_raw raw_info;
    memset(&raw_info, 0, sizeof(raw_info));
    raw_info.format = SPA_AUDIO_FORMAT_F32;
    raw_info.rate = 48000;
    raw_info.channels = (uint32_t)channel_count;

    for (size_t i = 0; i < channel_count; i++) {
        uint32_t idx = channel_indices[i];
        char pos_name[32];
        if (idx < hw_token_count && hw_tokens[idx][0]) {
            copy_str(pos_name, sizeof(pos_name), hw_tokens[idx]);
        } else {
            snprintf(pos_name, sizeof(pos_name), "AUX%u", idx);
        }
        uint32_t spa_ch = parse_spa_channel_name(pos_name);
        if (spa_ch == SPA_AUDIO_CHANNEL_UNKNOWN) {
            spa_ch = (uint32_t)(SPA_AUDIO_CHANNEL_AUX0 + (idx % 64));
        }
        raw_info.position[i] = spa_ch;
        if (pos_off + 2 < sizeof(pos_prop)) {
            pos_off += (size_t)snprintf(pos_prop + pos_off, sizeof(pos_prop) - pos_off, " %s", pos_name);
        }
    }
    if (pos_off + 3 < sizeof(pos_prop)) {
        snprintf(pos_prop + pos_off, sizeof(pos_prop) - pos_off, " ]");
    }

    /* Phase 2: Play bounded test chime directly to resolved positions */
    pw_init(NULL, NULL);

    struct pw_main_loop *loop = pw_main_loop_new(NULL);
    if (!loop) {
        set_err(err_buf, err_buf_len, "failed to create pw_main_loop");
        pw_deinit();
        return -EIO;
    }
    struct pw_properties *ctx_props = pw_properties_new(
        PW_KEY_APP_NAME, "Kanso Audio Router",
        NULL
    );
    struct pw_context *ctx = pw_context_new(pw_main_loop_get_loop(loop), ctx_props, 0);
    if (!ctx) {
        set_err(err_buf, err_buf_len, "failed to create pw_context");
        pw_main_loop_destroy(loop);
        pw_deinit();
        return -EIO;
    }
    struct pw_core *core = pw_context_connect(ctx, NULL, 0);
    if (!core) {
        set_err(err_buf, err_buf_len, "failed to connect to PipeWire daemon");
        pw_context_destroy(ctx);
        pw_main_loop_destroy(loop);
        pw_deinit();
        return -ECONNREFUSED;
    }

    ChimeCtx chime;
    memset(&chime, 0, sizeof(chime));
    chime.loop = loop;
    chime.channels = (uint32_t)channel_count;
    chime.sample_rate = 48000;
    chime.side = side;
    atomic_init(&chime.finished, false);

    uint64_t tone_frames = 48000ULL * 450 / 1000;
    uint64_t gap_frames = 48000ULL * 120 / 1000;
    uint64_t tail_frames = 48000ULL * 140 / 1000;
    if (channel_count == 1 || side == 0 || side == 1) {
        chime.total_frames = tone_frames + tail_frames;
    } else {
        chime.total_frames = 2 * tone_frames + gap_frames + tail_frames;
    }

    struct pw_loop *pwloop = pw_main_loop_get_loop(loop);
    chime.done_event = pw_loop_add_event(pwloop, on_chime_done_event, &chime);
    struct spa_source *timeout_timer = pw_loop_add_timer(pwloop, on_chime_timeout, &chime);
    struct timespec val = { .tv_sec = 2, .tv_nsec = 500000000L }; /* 2.5s hard bound */
    struct timespec interval = {0, 0};
    pw_loop_update_timer(pwloop, timeout_timer, &val, &interval, false);

    struct pw_properties *props = pw_properties_new(
        PW_KEY_MEDIA_TYPE, "Audio",
        PW_KEY_MEDIA_CATEGORY, "Playback",
        PW_KEY_MEDIA_ROLE, "Test",
        PW_KEY_MEDIA_CLASS, "Stream/Output/Audio/Internal",
        PW_KEY_APP_NAME, "Kanso Audio Router",
        PW_KEY_NODE_NAME, "kanso_audio_router_test",
        PW_KEY_NODE_DESCRIPTION, "Kanso Channel Test",
        PW_KEY_TARGET_OBJECT, target_node_name,
        "stream.dont-remix", "true",
        "node.dont-fallback", "true",
        "node.dont-move", "true",
        "state.restore-props", "false",
        "kanso.internal", "1",
        "audio.position", pos_prop,
        NULL
    );

    chime.stream = pw_stream_new(core, "Kanso Channel Test", props);
    if (!chime.stream) {
        set_err(err_buf, err_buf_len, "failed to create pw_stream");
        pw_loop_destroy_source(pwloop, timeout_timer);
        pw_loop_destroy_source(pwloop, chime.done_event);
        pw_core_disconnect(core);
        pw_context_destroy(ctx);
        pw_main_loop_destroy(loop);
        pw_deinit();
        return -EIO;
    }

    struct spa_hook stream_listener;
    memset(&stream_listener, 0, sizeof(stream_listener));
    pw_stream_add_listener(chime.stream, &stream_listener, &chime_stream_events, &chime);

    uint8_t pod_buf[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(pod_buf, sizeof(pod_buf));
    const struct spa_pod *params[1];
    params[0] = spa_format_audio_raw_build(&b, SPA_PARAM_EnumFormat, &raw_info);

    int rc = pw_stream_connect(
        chime.stream,
        PW_DIRECTION_OUTPUT,
        PW_ID_ANY,
        PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS,
        params,
        1
    );
    if (rc < 0) {
        char msg[256];
        snprintf(msg, sizeof(msg), "pw_stream_connect failed: %s", spa_strerror(rc));
        set_err(err_buf, err_buf_len, msg);
    } else {
        pw_main_loop_run(loop);
        if (chime.error_code != 0) {
            rc = chime.error_code;
            set_err(err_buf, err_buf_len, chime.error_msg);
        }
    }

    atomic_store(&chime.finished, true);
    if (chime.stream) {
        if (pw_stream_get_state(chime.stream, NULL) != PW_STREAM_STATE_UNCONNECTED) {
            pw_stream_disconnect(chime.stream);
        }
        spa_hook_remove(&stream_listener);
        pw_stream_destroy(chime.stream);
        chime.stream = NULL;
    } else {
        spa_hook_remove(&stream_listener);
    }
    pw_loop_destroy_source(pwloop, timeout_timer);
    pw_loop_destroy_source(pwloop, chime.done_event);
    pw_core_disconnect(core);
    pw_context_destroy(ctx);
    pw_main_loop_destroy(loop);
    pw_deinit();
    return rc;
}
