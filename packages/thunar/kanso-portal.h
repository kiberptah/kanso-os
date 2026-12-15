/* SPDX-License-Identifier: GPL-2.0-or-later */
#pragma once

#include <gtk/gtk.h>

/* Set once before GTK starts in the dedicated chooser process. */
extern gboolean kanso_chooser_mode;

typedef struct _ThunarFile ThunarFile;

/* The window owns the native browser. The portal owns the footer and
 * constrains the files its views offer for selection. */
void       kanso_window_setup         (GtkWidget *window, GtkWidget *footer);
GtkWidget *kanso_window_view          (GtkWidget *window);
const char *kanso_window_folder_view  (const char *uri);
GType      kanso_chooser_open_view    (GtkWidget *window, ThunarFile *directory);
void       kanso_chooser_prepare_view (GtkWidget *window, GtkWidget *view);
void       kanso_chooser_switch_view  (GtkWidget *window, GtkWidget *view);
void       kanso_chooser_append_save_here (GtkWidget *origin, GtkMenuShell *menu, ThunarFile *folder);
gboolean   kanso_chooser_activate     (GtkWidget *window);
gboolean   kanso_chooser_reveal       (GtkWidget *origin, ThunarFile *file, GError **error);
gboolean   kanso_chooser_matches      (GObject *model, ThunarFile *file);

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
