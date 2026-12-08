#include "activation_bridge.h"

#include <gdk/gdkwayland.h>
#include <stdlib.h>
#include <string.h>
#include <wayland-client.h>

#include "xdg-activation-v1-client-protocol.h"

struct activation_bind_ctx {
    struct xdg_activation_v1 *activation;
};

static void registry_handle_global(void *data, struct wl_registry *registry,
                                   uint32_t name, const char *interface,
                                   uint32_t version) {
    struct activation_bind_ctx *ctx = data;
    if (strcmp(interface, xdg_activation_v1_interface.name) == 0 &&
        ctx->activation == NULL) {
        uint32_t bind_ver = version < 1 ? version : 1;
        ctx->activation = wl_registry_bind(registry, name,
                                           &xdg_activation_v1_interface, bind_ver);
    }
}

static void registry_handle_global_remove(void *data,
                                          struct wl_registry *registry,
                                          uint32_t name) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener registry_listener = {
    .global = registry_handle_global,
    .global_remove = registry_handle_global_remove,
};

struct token_wait_ctx {
    char *token_str;
    int done;
};

static void token_handle_done(void *data, struct xdg_activation_token_v1 *token,
                              const char *token_str) {
    (void)token;
    struct token_wait_ctx *ctx = data;
    if (token_str && token_str[0] != '\0') {
        size_t len = strlen(token_str);
        ctx->token_str = malloc(len + 1);
        if (ctx->token_str) {
            memcpy(ctx->token_str, token_str, len + 1);
        }
    }
    ctx->done = 1;
}

static const struct xdg_activation_token_v1_listener token_listener = {
    .done = token_handle_done,
};

char *kanso_mint_activation_token(GdkWindow *gdk_window, const char *app_id) {
    if (!gdk_window || !GDK_IS_WAYLAND_WINDOW(gdk_window)) {
        return NULL;
    }

    GdkDisplay *gdk_display = gdk_window_get_display(gdk_window);
    if (!gdk_display || !GDK_IS_WAYLAND_DISPLAY(gdk_display)) {
        return NULL;
    }

    struct wl_display *display = gdk_wayland_display_get_wl_display(gdk_display);
    struct wl_surface *surface = gdk_wayland_window_get_wl_surface(gdk_window);
    if (!display || !surface) {
        return NULL;
    }

    struct wl_event_queue *queue = wl_display_create_queue(display);
    if (!queue) {
        return NULL;
    }

    struct wl_display *wrapped_display = wl_proxy_create_wrapper(display);
    if (!wrapped_display) {
        wl_event_queue_destroy(queue);
        return NULL;
    }
    wl_proxy_set_queue((struct wl_proxy *)wrapped_display, queue);

    struct wl_registry *registry = wl_display_get_registry(wrapped_display);
    if (!registry) {
        wl_proxy_wrapper_destroy(wrapped_display);
        wl_event_queue_destroy(queue);
        return NULL;
    }

    struct activation_bind_ctx bind_ctx = { .activation = NULL };
    wl_registry_add_listener(registry, &registry_listener, &bind_ctx);
    wl_display_roundtrip_queue(display, queue);

    char *result = NULL;
    if (bind_ctx.activation) {
        struct xdg_activation_token_v1 *token =
            xdg_activation_v1_get_activation_token(bind_ctx.activation);
        if (token) {
            struct token_wait_ctx wait_ctx = { .token_str = NULL, .done = 0 };
            xdg_activation_token_v1_add_listener(token, &token_listener, &wait_ctx);
            xdg_activation_token_v1_set_surface(token, surface);
            if (app_id && app_id[0] != '\0') {
                xdg_activation_token_v1_set_app_id(token, app_id);
            }
            xdg_activation_token_v1_commit(token);
            wl_display_roundtrip_queue(display, queue);
            result = wait_ctx.token_str;
            xdg_activation_token_v1_destroy(token);
        }
        xdg_activation_v1_destroy(bind_ctx.activation);
    }

    wl_registry_destroy(registry);
    wl_proxy_wrapper_destroy(wrapped_display);
    wl_event_queue_destroy(queue);
    return result;
}
