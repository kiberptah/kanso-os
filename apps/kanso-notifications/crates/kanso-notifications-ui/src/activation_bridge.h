#ifndef KANSO_NOTIFICATIONS_ACTIVATION_BRIDGE_H
#define KANSO_NOTIFICATIONS_ACTIVATION_BRIDGE_H

#include <gdk/gdk.h>

/*
 * Mints a Wayland xdg-activation-v1 token for the given mapped GdkWindow
 * using an isolated wl_event_queue wrapper so GDK's Wayland event queue is
 * never disturbed. Caller must free the returned string with free().
 * Returns NULL if not running on Wayland or if xdg_activation_v1 is unavailable.
 */
char *kanso_mint_activation_token(GdkWindow *gdk_window, const char *app_id);

#endif
