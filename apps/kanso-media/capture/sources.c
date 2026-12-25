// Discover outputs and exact compositor-issued window ids. Titles are labels only.
#include "capture.h"
#include "kanso-output-v1.h"
#include "linux-dmabuf-v1.h"

#include <err.h>
#include <json-c/json.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct ext_foreign_toplevel_handle_v1 Handle;
typedef struct ext_foreign_toplevel_list_v1 Windows;

struct target {
    struct wl_list link;
    struct json_object *info;
    Handle *window;
    struct wl_output *output;
    uint32_t global;
};

static struct kanso_output_manager_v1 *clean;
static struct wl_list targets;
static struct target *selected;
static struct ext_output_image_capture_source_manager_v1 *outputs;
static struct ext_foreign_toplevel_image_capture_source_manager_v1 *windows;
static struct connection *server;
static bool scan_outputs, scan_windows;

static struct target *new_target(void) {
    struct target *t = calloc(1, sizeof(*t));
    if (!t) err(1, "allocate capture target");
    t->info = json_object_new_object();
    wl_list_insert(targets.prev, &t->link);
    return t;
}

static void forget(struct target *t) {
    if (t == selected) errx(1, "capture source closed");
    if (t->window) ext_foreign_toplevel_handle_v1_destroy(t->window);
    if (t->output) wl_output_release(t->output);
    wl_list_remove(&t->link);
    json_object_put(t->info);
    free(t);
}

static void set_label(void *data, const char *key, const char *value) {
    struct target *t = data;
    json_object_object_add(t->info, key, json_object_new_string(value));
}

static const char *target_id(const struct target *t) {
    return json_object_get_string(json_object_object_get(t->info, t->window ? "id" : "name"));
}

static void window_closed(void *data, Handle *h) { forget(data); }
static void window_done(void *data, Handle *h) {}
static void window_title(void *data, Handle *h, const char *s) { set_label(data, "title", s); }
static void window_app(void *data, Handle *h, const char *s) { set_label(data, "app_id", s); }
static void window_id(void *data, Handle *h, const char *s) { set_label(data, "id", s); }

static const struct ext_foreign_toplevel_handle_v1_listener window_listener = {
    .closed = window_closed, .done = window_done, .title = window_title,
    .app_id = window_app, .identifier = window_id,
};

static void new_window(void *data, Windows *list, Handle *h) {
    struct target *t = new_target();
    t->window = h;
    set_label(t, "title", "");
    set_label(t, "app_id", "");
    ext_foreign_toplevel_handle_v1_add_listener(h, &window_listener, t);
}

static void finished(void *data, Windows *list) { ext_foreign_toplevel_list_v1_destroy(list); }

static const struct ext_foreign_toplevel_list_v1_listener windows_listener = {
    .toplevel = new_window, .finished = finished,
};

static void output_geometry(void *data, struct wl_output *o, int x, int y, int w, int h,
                            int subpixel, const char *make, const char *model, int transform) {}
static void output_done(void *data, struct wl_output *o) {}
static void output_scale(void *data, struct wl_output *o, int scale) {}
static void output_name(void *data, struct wl_output *o, const char *s) { set_label(data, "name", s); }
static void output_description(void *data, struct wl_output *o, const char *s) {}

static void output_mode(void *data, struct wl_output *o, uint32_t flags, int w, int h, int rate) {
    struct target *t = data;
    if (!(flags & WL_OUTPUT_MODE_CURRENT)) return;
    json_object_object_add(t->info, "width", json_object_new_int(w));
    json_object_object_add(t->info, "height", json_object_new_int(h));
}

static const struct wl_output_listener output_listener = {
    .geometry = output_geometry, .mode = output_mode, .done = output_done,
    .scale = output_scale, .name = output_name, .description = output_description,
};

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t version) {
    if (selected) return; // Never switch to a replacement output or newly mapped window.
    if (!strcmp(interface, "zwp_linux_dmabuf_v1") && version >= 4)
        server->dmabuf = wl_registry_bind(registry, name, &zwp_linux_dmabuf_v1_interface, 4);
    if (!strcmp(interface, "wl_shm")) {
        server->shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
    } else if (!strcmp(interface, "ext_image_copy_capture_manager_v1")) {
        server->manager = wl_registry_bind(registry, name, &ext_image_copy_capture_manager_v1_interface, 1);
    } else if (scan_outputs && !strcmp(interface, "kanso_output_manager_v1")) {
        clean = wl_registry_bind(registry, name, &kanso_output_manager_v1_interface, version >= 3 ? 3 : 1);
    } else if (scan_outputs && !strcmp(interface, "wl_output") && version >= 4) {
        struct target *t = new_target();
        t->global = name;
        t->output = wl_registry_bind(registry, name, &wl_output_interface, 4);
        wl_output_add_listener(t->output, &output_listener, t);
    } else if (scan_windows && !strcmp(interface, "ext_foreign_toplevel_list_v1")) {
        Windows *list = wl_registry_bind(registry, name, &ext_foreign_toplevel_list_v1_interface, 1);
        ext_foreign_toplevel_list_v1_add_listener(list, &windows_listener, NULL);
        ext_foreign_toplevel_list_v1_stop(list);
    } else if (scan_outputs && !strcmp(interface, "ext_output_image_capture_source_manager_v1")) {
        outputs = wl_registry_bind(registry, name, &ext_output_image_capture_source_manager_v1_interface, 1);
    } else if (scan_windows && !strcmp(interface, "ext_foreign_toplevel_image_capture_source_manager_v1")) {
        windows = wl_registry_bind(registry, name, &ext_foreign_toplevel_image_capture_source_manager_v1_interface, 1);
    }
}

static void removed(void *data, struct wl_registry *registry, uint32_t name) {
    struct target *t;
    wl_list_for_each(t, &targets, link) {
        if (t->output && t->global == name) {
            forget(t);
            return;
        }
    }
}

static const struct wl_registry_listener registry_listener = {.global = global, .global_remove = removed};

void discover(struct connection *connection, const char *mode) {
    server = connection;
    scan_outputs = strcmp(mode, "window") != 0;
    scan_windows = strcmp(mode, "output") != 0;
    wl_list_init(&targets);
    server->display = wl_display_connect(NULL);
    if (!server->display) err(1, "connect to Wayland");
    server->registry = wl_display_get_registry(server->display);
    wl_registry_add_listener(server->registry, &registry_listener, NULL);
    if (wl_display_roundtrip(server->display) < 0 || wl_display_roundtrip(server->display) < 0)
        err(1, "enumerate capture sources");
    if (!server->shm || !server->manager)
        errx(1, "Wayland compositor does not support image copy capture");
}

void list_targets(void) {
    struct json_object *result = json_object_new_object();
    struct json_object *screens = json_object_new_array();
    struct json_object *apps = json_object_new_array();
    json_object_object_add(result, "clean_output", json_object_new_boolean(clean && outputs));
    json_object_object_add(result, "clean_overlay", json_object_new_boolean(clean && outputs && kanso_output_manager_v1_get_version(clean) >= 3));
    json_object_object_add(result, "outputs", screens);
    json_object_object_add(result, "windows", apps);
    struct target *t;
    wl_list_for_each(t, &targets, link) {
        if (!target_id(t) || (t->window ? !windows : !outputs)) continue;
        json_object_array_add(t->window ? apps : screens, json_object_get(t->info));
    }
    puts(json_object_to_json_string_ext(result, JSON_C_TO_STRING_PLAIN));
    json_object_put(result);
}

Session *start_session(bool window, const char *id, bool cursor) {
    struct target *t;
    wl_list_for_each(t, &targets, link) {
        if (!!t->window != window || !target_id(t) || strcmp(target_id(t), id)) continue;
        if (selected) errx(1, "ambiguous capture source");
        selected = t;
    }
    if (!selected) {
        release_targets();
        errx(1, "selected capture source no longer exists");
    }
    struct ext_image_capture_source_v1 *src;
    if (window) {
        if (!windows) errx(1, "window capture unavailable");
        src = ext_foreign_toplevel_image_capture_source_manager_v1_create_source(windows, selected->window);
    } else if (getenv("KANSO_MEDIA_CLEAN_OUTPUT")) {
        if (!clean || !outputs) errx(1, "recording overlay exclusion unavailable");
        if (!strcmp(getenv("KANSO_MEDIA_CLEAN_OUTPUT"), "overlay") && kanso_output_manager_v1_get_version(clean) < 3)
            errx(1, "Media overlay exclusion unavailable");
        src = kanso_output_manager_v1_create_source(clean, outputs, selected->output, cursor);
    } else {
        if (!outputs) errx(1, "display capture unavailable");
        src = ext_output_image_capture_source_manager_v1_create_source(outputs, selected->output);
    }
    uint32_t flags = cursor ? EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_OPTIONS_PAINT_CURSORS : 0;
    Session *session = ext_image_copy_capture_manager_v1_create_session(server->manager, src, flags);
    ext_image_capture_source_v1_destroy(src);
    return session;
}

void release_targets(void) {
    selected = NULL;
    struct target *t, *next;
    wl_list_for_each_safe(t, next, &targets, link) forget(t);
    if (clean) kanso_output_manager_v1_destroy(clean);
    if (outputs) ext_output_image_capture_source_manager_v1_destroy(outputs);
    if (windows) ext_foreign_toplevel_image_capture_source_manager_v1_destroy(windows);
    ext_image_copy_capture_manager_v1_destroy(server->manager);
    if (server->dmabuf) zwp_linux_dmabuf_v1_destroy(server->dmabuf);
    wl_shm_destroy(server->shm);
    wl_registry_destroy(server->registry);
    wl_display_disconnect(server->display);
}
