/* SPDX-License-Identifier: GPL-2.0-or-later */
#pragma once

#include <gtk/gtk.h>

/* Set once before GTK starts in the dedicated chooser process. */
extern gboolean kanso_chooser_mode;

int        kanso_portal_run  (void);

/* The window borrows the invocation until destroy. Reply once with a floating
 * a{sv} (or NULL), then destroy the window. Destroy alone means cancel. */
void       kanso_portal_reply (GDBusMethodInvocation *invocation,
                               guint                  response,
                               GVariant              *results);
GtkWidget *kanso_chooser_new  (const char            *method,
                               const char            *title,
                               GVariant              *options,
                               GDBusMethodInvocation *invocation);
