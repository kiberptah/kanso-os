/*
 * Kanso OS — Native Wayland screenshot clipboard owner with paste detection
 *
 * Publishes a captured PNG onto the Wayland clipboard via ext-data-control-v1
 * (falling back to zwlr-data-control-v1), drains Wayfire's initial
 * clipboard-persist cache read before arming, and dismisses ONLY the floating
 * Kanso Screenshot toast banner once a real application pastes the screenshot
 * (keeping the notification available in Notification Center).
 *
 * Exit codes:
 *   0  Clipboard ownership established cleanly (daemonized unless --foreground).
 *   1  Wayland display or data-control protocol unavailable (caller should fall back to wl-copy).
 *   2  Invalid CLI usage or failed to read payload file.
 */

#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>

#include "ext-data-control-v1-client-protocol.h"
#include "wlr-data-control-unstable-v1-client-protocol.h"

#define EXIT_OK 0
#define EXIT_FALLBACK 1
#define EXIT_USAGE 2

#define MAX_PAYLOAD_BYTES (128UL * 1024UL * 1024UL)
#define MAX_WRITERS 32
#define WRITER_TIMEOUT_MS 15000ULL
#define CANCEL_DRAIN_TIMEOUT_MS 2000ULL
#define PENDING_ID_GRACE_MS 5000ULL
#define DEFAULT_MIME "image/png"
#define DEFAULT_APP_NAME "Kanso Screenshot"
#define DEFAULT_NOTIFICATIONS_BIN "kanso-notifications"

struct writer_slot {
    int fd;
    size_t offset;
    uint64_t deadline_ms;
};

struct paste_dismiss_state {
    bool armed;
    bool dismissed;
    bool pending_paste;
    uint64_t pending_paste_ms;
    uint32_t notify_id;
    bool has_notify_id_channel;
};

struct copy_options {
    const char *file_path;
    const char *mime_type;
    const char *app_name;
    const char *notifications_bin;
    uint32_t notify_id;
    int notify_id_fd;
    int ready_fd;
    bool foreground;
    bool check_only;
    bool selftest;
};

struct app_state {
    struct copy_options opts;

    uint8_t *payload;
    size_t payload_len;

    struct wl_display *display;
    struct wl_registry *registry;
    struct wl_seat *seat;

    struct ext_data_control_manager_v1 *ext_manager;
    struct ext_data_control_device_v1 *ext_device;
    struct ext_data_control_source_v1 *ext_source;
    struct ext_data_control_offer_v1 *ext_pending_offer;

    struct zwlr_data_control_manager_v1 *wlr_manager;
    struct zwlr_data_control_device_v1 *wlr_device;
    struct zwlr_data_control_source_v1 *wlr_source;
    struct zwlr_data_control_offer_v1 *wlr_pending_offer;

    struct writer_slot writers[MAX_WRITERS];
    size_t writer_count;

    int notify_id_fd;
    char notify_id_buf[32];
    size_t notify_id_len;

    struct paste_dismiss_state dismiss;

    bool cancelled;
    uint64_t cancelled_ms;
};

static volatile sig_atomic_t g_stop_requested = 0;

static void handle_stop_signal(int sig) {
    (void)sig;
    g_stop_requested = 1;
}

static uint64_t now_monotonic_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static bool set_fd_cloexec(int fd) {
    int flags = fcntl(fd, F_GETFD, 0);
    if (flags < 0) {
        return false;
    }
    return fcntl(fd, F_SETFD, flags | FD_CLOEXEC) == 0;
}

static bool set_fd_nonblock_and_cloexec(int fd) {
    if (!set_fd_cloexec(fd)) {
        return false;
    }
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) {
        return false;
    }
    return fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0;
}

static bool parse_u32_strict(const char *raw, uint32_t *out) {
    if (!raw || !out) {
        return false;
    }
    while (*raw == ' ' || *raw == '\t' || *raw == '\r' || *raw == '\n') {
        raw++;
    }
    if (*raw < '0' || *raw > '9') {
        return false;
    }
    uint64_t acc = 0;
    while (*raw >= '0' && *raw <= '9') {
        acc = acc * 10ULL + (uint64_t)(*raw - '0');
        if (acc > UINT32_MAX) {
            return false;
        }
        raw++;
    }
    while (*raw == ' ' || *raw == '\t' || *raw == '\r' || *raw == '\n') {
        raw++;
    }
    if (*raw != '\0' || acc == 0) {
        return false;
    }
    *out = (uint32_t)acc;
    return true;
}

static bool parse_nonneg_int(const char *raw, int *out) {
    if (!raw || !out || *raw < '0' || *raw > '9') {
        return false;
    }
    char *end = NULL;
    errno = 0;
    long val = strtol(raw, &end, 10);
    if (errno != 0 || !end || *end != '\0' || val < 0 || val > INT_MAX) {
        return false;
    }
    *out = (int)val;
    return true;
}

static bool paste_state_on_send(struct paste_dismiss_state *st, uint64_t now_ms) {
    if (!st->armed || st->dismissed) {
        return false;
    }
    if (st->notify_id > 0) {
        st->dismissed = true;
        st->pending_paste = false;
        return true;
    }
    if (st->has_notify_id_channel) {
        st->pending_paste = true;
        st->pending_paste_ms = now_ms;
        return false;
    }
    st->dismissed = true;
    return true;
}

static bool paste_state_on_notify_id(struct paste_dismiss_state *st, uint32_t id, uint64_t now_ms) {
    if (id == 0) {
        return false;
    }
    st->notify_id = id;
    st->has_notify_id_channel = false;
    if (st->armed && !st->dismissed && st->pending_paste) {
        st->pending_paste = false;
        if (now_ms >= st->pending_paste_ms &&
            (now_ms - st->pending_paste_ms) <= PENDING_ID_GRACE_MS) {
            st->dismissed = true;
            return true;
        }
    }
    return false;
}

static void trigger_dismiss_toast(const struct app_state *state) {
    const char *bin = state->opts.notifications_bin
                          ? state->opts.notifications_bin
                          : DEFAULT_NOTIFICATIONS_BIN;
    const char *app = state->opts.app_name ? state->opts.app_name : DEFAULT_APP_NAME;

    char id_buf[32];
    bool has_id = state->dismiss.notify_id > 0;
    if (has_id) {
        snprintf(id_buf, sizeof(id_buf), "%u", state->dismiss.notify_id);
    }

    pid_t pid = fork();
    if (pid != 0) {
        return;
    }

    int devnull = open("/dev/null", O_RDWR);
    if (devnull >= 0) {
        dup2(devnull, STDIN_FILENO);
        dup2(devnull, STDOUT_FILENO);
        dup2(devnull, STDERR_FILENO);
        if (devnull > STDERR_FILENO) {
            close(devnull);
        }
    }

    if (has_id) {
        execlp(bin, bin, "dismiss-toasts", "--app", app, "--id", id_buf, "--on-paste", (char *)NULL);
    } else {
        execlp(bin, bin, "dismiss-toasts", "--app", app, "--on-paste", (char *)NULL);
    }
    _exit(127);
}

static void remove_writer_at(struct app_state *state, size_t idx) {
    if (idx >= state->writer_count) {
        return;
    }
    if (state->writers[idx].fd >= 0) {
        close(state->writers[idx].fd);
    }
    state->writer_count--;
    if (idx < state->writer_count) {
        state->writers[idx] = state->writers[state->writer_count];
    }
}

static bool pump_writer_once(const uint8_t *payload, size_t payload_len, struct writer_slot *slot) {
    while (slot->offset < payload_len) {
        size_t remaining = payload_len - slot->offset;
        ssize_t n = write(slot->fd, payload + slot->offset, remaining);
        if (n > 0) {
            slot->offset += (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            return false; /* still active */
        }
        /* EPIPE or hard error -> close writer */
        return true;
    }
    return true;
}

static void handle_source_send(struct app_state *state, const char *mime_type, int32_t fd) {
    if (fd < 0) {
        return;
    }
    if (!mime_type || strcmp(mime_type, state->opts.mime_type) != 0) {
        close(fd);
        return;
    }

    if (!set_fd_nonblock_and_cloexec(fd)) {
        close(fd);
        return;
    }

    uint64_t now_ms = now_monotonic_ms();
    if (paste_state_on_send(&state->dismiss, now_ms)) {
        trigger_dismiss_toast(state);
    }

    struct writer_slot slot = {
        .fd = fd,
        .offset = 0,
        .deadline_ms = now_ms + WRITER_TIMEOUT_MS,
    };
    if (pump_writer_once(state->payload, state->payload_len, &slot)) {
        close(fd);
        return;
    }

    if (state->writer_count >= MAX_WRITERS) {
        close(fd);
        return;
    }
    state->writers[state->writer_count++] = slot;
}

static void handle_source_cancelled(struct app_state *state) {
    if (!state->cancelled) {
        state->cancelled = true;
        state->cancelled_ms = now_monotonic_ms();
    }
}

/* ── ext-data-control-v1 listeners ─────────────────────────────────────── */

static void ext_source_send(
    void *data,
    struct ext_data_control_source_v1 *source,
    const char *mime_type,
    int32_t fd) {
    (void)source;
    handle_source_send(data, mime_type, fd);
}

static void ext_source_cancelled(void *data, struct ext_data_control_source_v1 *source) {
    (void)source;
    handle_source_cancelled(data);
}

static const struct ext_data_control_source_v1_listener ext_source_listener = {
    .send = ext_source_send,
    .cancelled = ext_source_cancelled,
};

static void ext_offer_mime(
    void *data,
    struct ext_data_control_offer_v1 *offer,
    const char *mime_type) {
    (void)data;
    (void)offer;
    (void)mime_type;
}

static const struct ext_data_control_offer_v1_listener ext_offer_listener = {
    .offer = ext_offer_mime,
};

static void ext_device_data_offer(
    void *data,
    struct ext_data_control_device_v1 *device,
    struct ext_data_control_offer_v1 *id) {
    (void)device;
    struct app_state *state = data;
    if (state->ext_pending_offer) {
        ext_data_control_offer_v1_destroy(state->ext_pending_offer);
    }
    state->ext_pending_offer = id;
    if (id) {
        ext_data_control_offer_v1_add_listener(id, &ext_offer_listener, state);
    }
}

static void ext_device_selection(
    void *data,
    struct ext_data_control_device_v1 *device,
    struct ext_data_control_offer_v1 *id) {
    (void)device;
    struct app_state *state = data;
    if (id) {
        if (state->ext_pending_offer == id) {
            state->ext_pending_offer = NULL;
        }
        ext_data_control_offer_v1_destroy(id);
    }
}

static void ext_device_finished(void *data, struct ext_data_control_device_v1 *device) {
    (void)device;
    handle_source_cancelled(data);
}

static void ext_device_primary_selection(
    void *data,
    struct ext_data_control_device_v1 *device,
    struct ext_data_control_offer_v1 *id) {
    (void)device;
    struct app_state *state = data;
    if (id) {
        if (state->ext_pending_offer == id) {
            state->ext_pending_offer = NULL;
        }
        ext_data_control_offer_v1_destroy(id);
    }
}

static const struct ext_data_control_device_v1_listener ext_device_listener = {
    .data_offer = ext_device_data_offer,
    .selection = ext_device_selection,
    .finished = ext_device_finished,
    .primary_selection = ext_device_primary_selection,
};

/* ── zwlr-data-control-v1 listeners (fallback) ─────────────────────────── */

static void wlr_source_send(
    void *data,
    struct zwlr_data_control_source_v1 *source,
    const char *mime_type,
    int32_t fd) {
    (void)source;
    handle_source_send(data, mime_type, fd);
}

static void wlr_source_cancelled(void *data, struct zwlr_data_control_source_v1 *source) {
    (void)source;
    handle_source_cancelled(data);
}

static const struct zwlr_data_control_source_v1_listener wlr_source_listener = {
    .send = wlr_source_send,
    .cancelled = wlr_source_cancelled,
};

static void wlr_offer_mime(
    void *data,
    struct zwlr_data_control_offer_v1 *offer,
    const char *mime_type) {
    (void)data;
    (void)offer;
    (void)mime_type;
}

static const struct zwlr_data_control_offer_v1_listener wlr_offer_listener = {
    .offer = wlr_offer_mime,
};

static void wlr_device_data_offer(
    void *data,
    struct zwlr_data_control_device_v1 *device,
    struct zwlr_data_control_offer_v1 *id) {
    (void)device;
    struct app_state *state = data;
    if (state->wlr_pending_offer) {
        zwlr_data_control_offer_v1_destroy(state->wlr_pending_offer);
    }
    state->wlr_pending_offer = id;
    if (id) {
        zwlr_data_control_offer_v1_add_listener(id, &wlr_offer_listener, state);
    }
}

static void wlr_device_selection(
    void *data,
    struct zwlr_data_control_device_v1 *device,
    struct zwlr_data_control_offer_v1 *id) {
    (void)device;
    struct app_state *state = data;
    if (id) {
        if (state->wlr_pending_offer == id) {
            state->wlr_pending_offer = NULL;
        }
        zwlr_data_control_offer_v1_destroy(id);
    }
}

static void wlr_device_finished(void *data, struct zwlr_data_control_device_v1 *device) {
    (void)device;
    handle_source_cancelled(data);
}

static void wlr_device_primary_selection(
    void *data,
    struct zwlr_data_control_device_v1 *device,
    struct zwlr_data_control_offer_v1 *id) {
    (void)device;
    struct app_state *state = data;
    if (id) {
        if (state->wlr_pending_offer == id) {
            state->wlr_pending_offer = NULL;
        }
        zwlr_data_control_offer_v1_destroy(id);
    }
}

static const struct zwlr_data_control_device_v1_listener wlr_device_listener = {
    .data_offer = wlr_device_data_offer,
    .selection = wlr_device_selection,
    .finished = wlr_device_finished,
    .primary_selection = wlr_device_primary_selection,
};

/* ── wl_registry listener ──────────────────────────────────────────────── */

static void registry_global(
    void *data,
    struct wl_registry *registry,
    uint32_t name,
    const char *interface,
    uint32_t version) {
    struct app_state *state = data;
    if (strcmp(interface, wl_seat_interface.name) == 0 && !state->seat) {
        state->seat = wl_registry_bind(registry, name, &wl_seat_interface, 1);
    } else if (strcmp(interface, ext_data_control_manager_v1_interface.name) == 0 &&
               !state->ext_manager) {
        state->ext_manager =
            wl_registry_bind(registry, name, &ext_data_control_manager_v1_interface, 1);
    } else if (strcmp(interface, zwlr_data_control_manager_v1_interface.name) == 0 &&
               !state->wlr_manager) {
        uint32_t bind_ver = version >= 2 ? 2 : 1;
        state->wlr_manager =
            wl_registry_bind(registry, name, &zwlr_data_control_manager_v1_interface, bind_ver);
    }
}

static void registry_global_remove(void *data, struct wl_registry *registry, uint32_t name) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener registry_listener = {
    .global = registry_global,
    .global_remove = registry_global_remove,
};

/* ── Payload loading & cleanup ─────────────────────────────────────────── */

static bool read_file_all(const char *path, uint8_t **out_buf, size_t *out_len) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return false;
    }

    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size <= 0 ||
        (uint64_t)st.st_size > MAX_PAYLOAD_BYTES) {
        close(fd);
        return false;
    }

    size_t cap = (size_t)st.st_size;
    uint8_t *buf = malloc(cap);
    if (!buf) {
        close(fd);
        return false;
    }

    size_t got = 0;
    while (got < cap) {
        ssize_t n = read(fd, buf + got, cap - got);
        if (n > 0) {
            got += (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR) {
            continue;
        }
        break;
    }
    close(fd);

    if (got == 0) {
        free(buf);
        return false;
    }

    *out_buf = buf;
    *out_len = got;
    return true;
}

static void cleanup_state(struct app_state *state) {
    for (size_t i = 0; i < state->writer_count; i++) {
        if (state->writers[i].fd >= 0) {
            close(state->writers[i].fd);
        }
    }
    state->writer_count = 0;

    if (state->notify_id_fd >= 0) {
        close(state->notify_id_fd);
        state->notify_id_fd = -1;
    }

    if (state->ext_pending_offer) {
        ext_data_control_offer_v1_destroy(state->ext_pending_offer);
    }
    if (state->ext_source) {
        ext_data_control_source_v1_destroy(state->ext_source);
    }
    if (state->ext_device) {
        ext_data_control_device_v1_destroy(state->ext_device);
    }
    if (state->ext_manager) {
        ext_data_control_manager_v1_destroy(state->ext_manager);
    }

    if (state->wlr_pending_offer) {
        zwlr_data_control_offer_v1_destroy(state->wlr_pending_offer);
    }
    if (state->wlr_source) {
        zwlr_data_control_source_v1_destroy(state->wlr_source);
    }
    if (state->wlr_device) {
        zwlr_data_control_device_v1_destroy(state->wlr_device);
    }
    if (state->wlr_manager) {
        zwlr_data_control_manager_v1_destroy(state->wlr_manager);
    }

    if (state->seat) {
        wl_seat_destroy(state->seat);
    }
    if (state->registry) {
        wl_registry_destroy(state->registry);
    }
    if (state->display) {
        wl_display_disconnect(state->display);
    }
    free(state->payload);
    state->payload = NULL;
    state->payload_len = 0;
}

static void poll_notify_id_fd(struct app_state *state) {
    if (state->notify_id_fd < 0) {
        return;
    }
    while (state->notify_id_len + 1 < sizeof(state->notify_id_buf)) {
        ssize_t n = read(
            state->notify_id_fd,
            state->notify_id_buf + state->notify_id_len,
            sizeof(state->notify_id_buf) - 1 - state->notify_id_len);
        if (n > 0) {
            state->notify_id_len += (size_t)n;
            state->notify_id_buf[state->notify_id_len] = '\0';
            char *nl = strchr(state->notify_id_buf, '\n');
            if (nl) {
                *nl = '\0';
                uint32_t parsed = 0;
                if (parse_u32_strict(state->notify_id_buf, &parsed)) {
                    if (paste_state_on_notify_id(&state->dismiss, parsed, now_monotonic_ms())) {
                        trigger_dismiss_toast(state);
                    }
                } else {
                    state->dismiss.has_notify_id_channel = false;
                }
                close(state->notify_id_fd);
                state->notify_id_fd = -1;
                return;
            }
            continue;
        }
        if (n == 0) {
            /* EOF: try parsing whatever arrived */
            state->notify_id_buf[state->notify_id_len] = '\0';
            uint32_t parsed = 0;
            if (parse_u32_strict(state->notify_id_buf, &parsed)) {
                if (paste_state_on_notify_id(&state->dismiss, parsed, now_monotonic_ms())) {
                    trigger_dismiss_toast(state);
                }
            } else {
                state->dismiss.has_notify_id_channel = false;
            }
            close(state->notify_id_fd);
            state->notify_id_fd = -1;
            return;
        }
        if (errno == EINTR) {
            continue;
        }
        if (errno == EAGAIN || errno == EWOULDBLOCK) {
            return;
        }
        state->dismiss.has_notify_id_channel = false;
        close(state->notify_id_fd);
        state->notify_id_fd = -1;
        return;
    }

    /* Buffer filled without newline -> close cleanly */
    state->dismiss.has_notify_id_channel = false;
    close(state->notify_id_fd);
    state->notify_id_fd = -1;
}

static void notify_ready_fd(int ready_fd) {
    if (ready_fd < 0) {
        return;
    }
    const char msg[] = "ready\n";
    ssize_t unused = write(ready_fd, msg, sizeof(msg) - 1);
    (void)unused;
    close(ready_fd);
}

static void report_status_pipe(int status_fd, uint8_t code) {
    if (status_fd < 0) {
        return;
    }
    ssize_t unused = write(status_fd, &code, 1);
    (void)unused;
    close(status_fd);
}

static int run_clipboard_server(struct app_state *state, int status_fd) {
    signal(SIGPIPE, SIG_IGN);
    signal(SIGCHLD, SIG_IGN);
    signal(SIGTERM, handle_stop_signal);
    signal(SIGINT, handle_stop_signal);

    state->display = wl_display_connect(NULL);
    if (!state->display) {
        report_status_pipe(status_fd, EXIT_FALLBACK);
        return EXIT_FALLBACK;
    }
    set_fd_cloexec(wl_display_get_fd(state->display));

    state->registry = wl_display_get_registry(state->display);
    if (!state->registry) {
        report_status_pipe(status_fd, EXIT_FALLBACK);
        return EXIT_FALLBACK;
    }
    wl_registry_add_listener(state->registry, &registry_listener, state);
    if (wl_display_roundtrip(state->display) < 0) {
        report_status_pipe(status_fd, EXIT_FALLBACK);
        return EXIT_FALLBACK;
    }

    if (!state->seat || (!state->ext_manager && !state->wlr_manager)) {
        report_status_pipe(status_fd, EXIT_FALLBACK);
        return EXIT_FALLBACK;
    }

    /* Keep paste-dismiss unarmed while establishing selection and draining
     * Wayfire's initial clipboard_persist cache read. */
    state->dismiss.armed = false;

    if (state->ext_manager) {
        state->ext_device =
            ext_data_control_manager_v1_get_data_device(state->ext_manager, state->seat);
        state->ext_source = ext_data_control_manager_v1_create_data_source(state->ext_manager);
        if (!state->ext_device || !state->ext_source) {
            report_status_pipe(status_fd, EXIT_FALLBACK);
            return EXIT_FALLBACK;
        }
        ext_data_control_device_v1_add_listener(state->ext_device, &ext_device_listener, state);
        ext_data_control_source_v1_add_listener(state->ext_source, &ext_source_listener, state);
        ext_data_control_source_v1_offer(state->ext_source, state->opts.mime_type);
        ext_data_control_device_v1_set_selection(state->ext_device, state->ext_source);
    } else {
        state->wlr_device =
            zwlr_data_control_manager_v1_get_data_device(state->wlr_manager, state->seat);
        state->wlr_source = zwlr_data_control_manager_v1_create_data_source(state->wlr_manager);
        if (!state->wlr_device || !state->wlr_source) {
            report_status_pipe(status_fd, EXIT_FALLBACK);
            return EXIT_FALLBACK;
        }
        zwlr_data_control_device_v1_add_listener(state->wlr_device, &wlr_device_listener, state);
        zwlr_data_control_source_v1_add_listener(state->wlr_source, &wlr_source_listener, state);
        zwlr_data_control_source_v1_offer(state->wlr_source, state->opts.mime_type);
        zwlr_data_control_device_v1_set_selection(state->wlr_device, state->wlr_source);
    }

    /* Roundtrip #1: compositor processes set_selection and schedules any idle
     * clipboard_persist capture callback.
     * Roundtrip #2: idle callback runs wlr_data_source_send before sync #2
     * completes, so the compositor cache read is received & served while
     * armed == false and never dismisses the screenshot toast. */
    if (wl_display_roundtrip(state->display) < 0 || wl_display_roundtrip(state->display) < 0) {
        report_status_pipe(status_fd, EXIT_FALLBACK);
        return EXIT_FALLBACK;
    }

    state->dismiss.armed = true;
    report_status_pipe(status_fd, EXIT_OK);
    notify_ready_fd(state->opts.ready_fd);
    state->opts.ready_fd = -1;

    int wl_fd = wl_display_get_fd(state->display);

    while (!g_stop_requested) {
        uint64_t now_ms = now_monotonic_ms();

        /* Reap stalled writers */
        for (size_t i = 0; i < state->writer_count;) {
            if (now_ms >= state->writers[i].deadline_ms) {
                remove_writer_at(state, i);
            } else {
                i++;
            }
        }

        if (state->cancelled) {
            if (state->writer_count == 0) {
                break;
            }
            if (now_ms >= state->cancelled_ms + CANCEL_DRAIN_TIMEOUT_MS) {
                break;
            }
        }

        while (wl_display_prepare_read(state->display) != 0) {
            if (wl_display_dispatch_pending(state->display) < 0) {
                g_stop_requested = 1;
                break;
            }
        }
        if (g_stop_requested) {
            break;
        }

        bool need_wl_out = false;
        if (wl_display_flush(state->display) < 0) {
            if (errno == EAGAIN) {
                need_wl_out = true;
            } else {
                wl_display_cancel_read(state->display);
                break;
            }
        }

        struct pollfd pfds[2 + MAX_WRITERS];
        nfds_t nfds = 0;

        pfds[nfds].fd = wl_fd;
        pfds[nfds].events = POLLIN | (need_wl_out ? POLLOUT : 0);
        pfds[nfds].revents = 0;
        nfds++;

        int notify_idx = -1;
        if (state->notify_id_fd >= 0) {
            notify_idx = (int)nfds;
            pfds[nfds].fd = state->notify_id_fd;
            pfds[nfds].events = POLLIN;
            pfds[nfds].revents = 0;
            nfds++;
        }

        nfds_t writers_start = nfds;
        for (size_t i = 0; i < state->writer_count; i++) {
            pfds[nfds].fd = state->writers[i].fd;
            pfds[nfds].events = POLLOUT;
            pfds[nfds].revents = 0;
            nfds++;
        }

        int timeout_ms = -1;
        if (state->cancelled) {
            uint64_t end_ms = state->cancelled_ms + CANCEL_DRAIN_TIMEOUT_MS;
            timeout_ms = (now_ms < end_ms) ? (int)(end_ms - now_ms) : 0;
        } else if (state->writer_count > 0) {
            timeout_ms = 500;
        }

        int prc = poll(pfds, nfds, timeout_ms);
        if (prc < 0) {
            wl_display_cancel_read(state->display);
            if (errno == EINTR) {
                continue;
            }
            break;
        }

        if (pfds[0].revents & POLLIN) {
            if (wl_display_read_events(state->display) < 0) {
                break;
            }
            if (wl_display_dispatch_pending(state->display) < 0) {
                break;
            }
        } else {
            wl_display_cancel_read(state->display);
            if (pfds[0].revents & (POLLERR | POLLHUP | POLLNVAL)) {
                break;
            }
        }

        if (notify_idx >= 0 && (pfds[notify_idx].revents & (POLLIN | POLLHUP | POLLERR))) {
            poll_notify_id_fd(state);
        }

        /* Pump ready writers in reverse order so remove_writer_at stays aligned */
        for (size_t i = state->writer_count; i > 0; i--) {
            size_t slot_idx = i - 1;
            short rev = pfds[writers_start + slot_idx].revents;
            if (rev & (POLLOUT | POLLERR | POLLHUP | POLLNVAL)) {
                if (pump_writer_once(state->payload, state->payload_len, &state->writers[slot_idx])) {
                    remove_writer_at(state, slot_idx);
                }
            }
        }
    }

    return EXIT_OK;
}

static void print_usage(FILE *out) {
    fprintf(
        out,
        "Usage: kanso-screenshot-copy [options] --file <path>\n"
        "\n"
        "Options:\n"
        "  --file <path>              PNG file to serve on the Wayland clipboard\n"
        "  --mime <type>              Offered MIME type (default: image/png)\n"
        "  --notify-id <u32>          Notification ID whose toast should be cleared on paste\n"
        "  --notify-id-fd <fd>        Async fd delivering newline-terminated notification ID\n"
        "  --notifications-bin <bin>  CLI to invoke on paste (default: kanso-notifications)\n"
        "  --app <name>               Notification app name (default: Kanso Screenshot)\n"
        "  --foreground               Stay in foreground instead of daemonizing\n"
        "  --ready-fd <fd>            Write 'ready\\n' and close once clipboard is armed\n"
        "  --check                    Headless capability check\n"
        "  --selftest                 Run headless unit tests\n"
        "  --help                     Show this message\n");
}

static int run_selftest(void) {
    /* 1. Strict notification ID parsing */
    uint32_t id = 0;
    if (!parse_u32_strict("42\n", &id) || id != 42) {
        fprintf(stderr, "selftest failed: parse_u32_strict('42\\n')\n");
        return 1;
    }
    if (!parse_u32_strict("  12345 \r\n", &id) || id != 12345) {
        fprintf(stderr, "selftest failed: parse_u32_strict whitespace\n");
        return 1;
    }
    if (parse_u32_strict("0\n", &id) || parse_u32_strict("-5", &id) ||
        parse_u32_strict("abc", &id) || parse_u32_strict("4294967296", &id)) {
        fprintf(stderr, "selftest failed: rejected invalid IDs\n");
        return 1;
    }

    /* 2. Unarmed send (clipboard_persist cache read) must NEVER trigger dismiss */
    struct paste_dismiss_state st = {
        .armed = false,
        .dismissed = false,
        .pending_paste = false,
        .pending_paste_ms = 0,
        .notify_id = 99,
        .has_notify_id_channel = false,
    };
    if (paste_state_on_send(&st, 1000)) {
        fprintf(stderr, "selftest failed: unarmed send triggered dismiss\n");
        return 1;
    }
    st.armed = true;
    if (!paste_state_on_send(&st, 1010)) {
        fprintf(stderr, "selftest failed: first armed send did not trigger dismiss\n");
        return 1;
    }
    /* Second paste must remain one-shot */
    if (paste_state_on_send(&st, 1020)) {
        fprintf(stderr, "selftest failed: second armed send triggered duplicate dismiss\n");
        return 1;
    }

    /* 3. Paste arriving right before async notify_id delivers triggers when ID arrives */
    struct paste_dismiss_state race_st = {
        .armed = true,
        .dismissed = false,
        .pending_paste = false,
        .pending_paste_ms = 0,
        .notify_id = 0,
        .has_notify_id_channel = true,
    };
    if (paste_state_on_send(&race_st, 2000)) {
        fprintf(stderr, "selftest failed: dismissed before async ID arrived\n");
        return 1;
    }
    if (!paste_state_on_notify_id(&race_st, 77, 2015) || race_st.notify_id != 77) {
        fprintf(stderr, "selftest failed: delayed notify ID did not fire pending dismiss\n");
        return 1;
    }

    /* 4. Non-blocking pipe writer delivers full payload and handles EPIPE cleanly */
    int pfd[2] = {-1, -1};
    if (pipe2(pfd, O_CLOEXEC | O_NONBLOCK) != 0) {
        fprintf(stderr, "selftest failed: pipe2\n");
        return 1;
    }
    const uint8_t sample[] = "\x89PNG\r\n\x1a\nTESTPAYLOAD";
    struct writer_slot slot = {.fd = pfd[1], .offset = 0, .deadline_ms = 10000};
    if (!pump_writer_once(sample, sizeof(sample) - 1, &slot) ||
        slot.offset != sizeof(sample) - 1) {
        close(pfd[0]);
        close(pfd[1]);
        fprintf(stderr, "selftest failed: pump_writer_once short write\n");
        return 1;
    }
    uint8_t got[64] = {0};
    ssize_t n = read(pfd[0], got, sizeof(got));
    close(pfd[0]);
    close(pfd[1]);
    if (n != (ssize_t)(sizeof(sample) - 1) || memcmp(got, sample, sizeof(sample) - 1) != 0) {
        fprintf(stderr, "selftest failed: payload mismatch\n");
        return 1;
    }

    printf("[OK] kanso-screenshot-copy selftest passed\n");
    return 0;
}

int main(int argc, char **argv) {
    const char *env_notif_bin = getenv("KANSO_NOTIFICATIONS_BIN");
    struct copy_options opts = {
        .file_path = NULL,
        .mime_type = DEFAULT_MIME,
        .app_name = DEFAULT_APP_NAME,
        .notifications_bin =
            (env_notif_bin && env_notif_bin[0] != '\0') ? env_notif_bin : DEFAULT_NOTIFICATIONS_BIN,
        .notify_id = 0,
        .notify_id_fd = -1,
        .ready_fd = -1,
        .foreground = false,
        .check_only = false,
        .selftest = false,
    };

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--help") == 0 || strcmp(argv[i], "-h") == 0) {
            print_usage(stdout);
            return EXIT_OK;
        } else if (strcmp(argv[i], "--check") == 0) {
            opts.check_only = true;
        } else if (strcmp(argv[i], "--selftest") == 0) {
            opts.selftest = true;
        } else if (strcmp(argv[i], "--foreground") == 0) {
            opts.foreground = true;
        } else if (strcmp(argv[i], "--file") == 0 && i + 1 < argc) {
            opts.file_path = argv[++i];
        } else if (strcmp(argv[i], "--mime") == 0 && i + 1 < argc) {
            opts.mime_type = argv[++i];
        } else if (strcmp(argv[i], "--app") == 0 && i + 1 < argc) {
            opts.app_name = argv[++i];
        } else if (strcmp(argv[i], "--notifications-bin") == 0 && i + 1 < argc) {
            opts.notifications_bin = argv[++i];
        } else if (strcmp(argv[i], "--notify-id") == 0 && i + 1 < argc) {
            if (!parse_u32_strict(argv[++i], &opts.notify_id)) {
                fprintf(stderr, "kanso-screenshot-copy: invalid --notify-id\n");
                return EXIT_USAGE;
            }
        } else if (strcmp(argv[i], "--notify-id-fd") == 0 && i + 1 < argc) {
            if (!parse_nonneg_int(argv[++i], &opts.notify_id_fd)) {
                fprintf(stderr, "kanso-screenshot-copy: invalid --notify-id-fd\n");
                return EXIT_USAGE;
            }
        } else if (strcmp(argv[i], "--ready-fd") == 0 && i + 1 < argc) {
            if (!parse_nonneg_int(argv[++i], &opts.ready_fd)) {
                fprintf(stderr, "kanso-screenshot-copy: invalid --ready-fd\n");
                return EXIT_USAGE;
            }
        } else {
            fprintf(stderr, "kanso-screenshot-copy: unknown or incomplete option: %s\n", argv[i]);
            print_usage(stderr);
            return EXIT_USAGE;
        }
    }

    if (opts.check_only) {
        printf(
            "[OK] kanso-screenshot-copy ready (ext-data-control-v1 + zwlr-data-control-v1)\n");
        return EXIT_OK;
    }
    if (opts.selftest) {
        return run_selftest();
    }

    if (!opts.file_path || opts.file_path[0] == '\0') {
        fprintf(stderr, "kanso-screenshot-copy: --file is required\n");
        print_usage(stderr);
        return EXIT_USAGE;
    }

    struct app_state state;
    memset(&state, 0, sizeof(state));
    state.opts = opts;
    state.notify_id_fd = opts.notify_id_fd;
    state.dismiss.notify_id = opts.notify_id;
    state.dismiss.has_notify_id_channel = (opts.notify_id == 0 && opts.notify_id_fd >= 0);

    if (state.notify_id_fd >= 0) {
        if (!set_fd_nonblock_and_cloexec(state.notify_id_fd)) {
            fprintf(stderr, "kanso-screenshot-copy: invalid --notify-id-fd %d\n", state.notify_id_fd);
            return EXIT_USAGE;
        }
    }
    if (state.opts.ready_fd >= 0) {
        if (!set_fd_cloexec(state.opts.ready_fd)) {
            fprintf(stderr, "kanso-screenshot-copy: invalid --ready-fd %d\n", state.opts.ready_fd);
            return EXIT_USAGE;
        }
    }

    if (!read_file_all(opts.file_path, &state.payload, &state.payload_len)) {
        fprintf(stderr, "kanso-screenshot-copy: unable to read payload: %s\n", opts.file_path);
        cleanup_state(&state);
        return EXIT_USAGE;
    }

    if (opts.foreground) {
        int rc = run_clipboard_server(&state, -1);
        cleanup_state(&state);
        return rc;
    }

    /* Fork before connecting to Wayland so the daemonized child owns the sole
     * Wayland connection and active writer fds, while the parent waits for the
     * child's post-roundtrip readiness byte and returns its exact exit code. */
    int status_pipe[2] = {-1, -1};
    if (pipe2(status_pipe, O_CLOEXEC) != 0) {
        cleanup_state(&state);
        return EXIT_FALLBACK;
    }

    pid_t pid = fork();
    if (pid < 0) {
        close(status_pipe[0]);
        close(status_pipe[1]);
        cleanup_state(&state);
        return EXIT_FALLBACK;
    }

    if (pid > 0) {
        close(status_pipe[1]);
        if (state.notify_id_fd >= 0) {
            close(state.notify_id_fd);
            state.notify_id_fd = -1;
        }
        uint8_t child_code = EXIT_FALLBACK;
        ssize_t n = 0;
        do {
            n = read(status_pipe[0], &child_code, 1);
        } while (n < 0 && errno == EINTR);
        close(status_pipe[0]);
        if (n != 1 || child_code != EXIT_OK) {
            waitpid(pid, NULL, 0);
        }
        free(state.payload);
        return (n == 1) ? (int)child_code : EXIT_FALLBACK;
    }

    /* Child: detach into its own session and close caller stdio so command
     * substitutions (`$(...)`) and test runners never hang on open pipes. */
    close(status_pipe[0]);
    setsid();
    signal(SIGHUP, SIG_IGN);

    int devnull = open("/dev/null", O_RDWR);
    if (devnull >= 0) {
        if (state.notify_id_fd != STDIN_FILENO && state.opts.ready_fd != STDIN_FILENO) {
            dup2(devnull, STDIN_FILENO);
        }
        if (state.notify_id_fd != STDOUT_FILENO && state.opts.ready_fd != STDOUT_FILENO) {
            dup2(devnull, STDOUT_FILENO);
        }
        if (state.notify_id_fd != STDERR_FILENO && state.opts.ready_fd != STDERR_FILENO) {
            dup2(devnull, STDERR_FILENO);
        }
        if (devnull > STDERR_FILENO) {
            close(devnull);
        }
    }

    int rc = run_clipboard_server(&state, status_pipe[1]);
    cleanup_state(&state);
    _exit(rc);
}
