/* SPDX-License-Identifier: GPL-2.0-or-later
 * FileChooser backend for Kanso OS. This process never owns Thunar's usual
 * application name. The desktop portal handles access grants and file export.
 */
#include "kanso-portal.h"

#ifdef GDK_WINDOWING_WAYLAND
#include <gdk/gdkwayland.h>
#endif
#ifdef GDK_WINDOWING_X11
#include <gdk/gdkx.h>
#endif

#define BACKEND_NAME "org.freedesktop.impl.portal.desktop.kanso"
#define DESKTOP_PATH "/org/freedesktop/portal/desktop"
#define CHOOSER_METHOD(name)                                   \
  "<method name='" name "'>"                                  \
    "<arg type='o' name='handle' direction='in'/>"            \
    "<arg type='s' name='app_id' direction='in'/>"            \
    "<arg type='s' name='parent_window' direction='in'/>"     \
    "<arg type='s' name='title' direction='in'/>"             \
    "<arg type='a{sv}' name='options' direction='in'/>"       \
    "<arg type='u' name='response' direction='out'/>"         \
    "<arg type='a{sv}' name='results' direction='out'/>"      \
  "</method>"

static const char interfaces_xml[] =
  "<node>"
    "<interface name='org.freedesktop.impl.portal.FileChooser'>"
      CHOOSER_METHOD ("OpenFile")
      CHOOSER_METHOD ("SaveFile")
      CHOOSER_METHOD ("SaveFiles")
    "</interface>"
    "<interface name='org.freedesktop.impl.portal.Request'>"
      "<method name='Close'/>"
    "</interface>"
  "</node>";

typedef struct
{
  GMainLoop          *loop;
  GDBusProxy         *broker;
  GDBusInterfaceInfo *request_iface;
  GHashTable         *windows;
  guint               idle_timer;
  int                 status;
} KansoPortal;

static gboolean
idle_exit (gpointer data)
{
  KansoPortal *portal = data;

  /* A copy, rename or properties dialog can outlive the requesting app. */
  GApplication *app = g_application_get_default ();
  if (app && gtk_application_get_windows (GTK_APPLICATION (app)))
    return G_SOURCE_CONTINUE;

  portal->idle_timer = 0;
  g_main_loop_quit (portal->loop);
  return G_SOURCE_REMOVE;
}

void
kanso_portal_reply (GDBusMethodInvocation *invocation,
                    guint                  response,
                    GVariant              *results)
{
  KansoPortal *portal = g_dbus_method_invocation_get_user_data (invocation);
  guint        registration;
  const char  *handle;

  /* The UI may complete the call before the destroy handler runs. Only
   * the first path takes the registration and sends a response. */
  registration = GPOINTER_TO_UINT (g_object_steal_data (G_OBJECT (invocation), "kanso-registration"));
  if (registration == 0)
    {
      g_clear_pointer (&results, g_variant_unref);
      return;
    }

  g_variant_get_child (g_dbus_method_invocation_get_parameters (invocation), 0, "&o", &handle);
  g_dbus_connection_unregister_object (g_dbus_method_invocation_get_connection (invocation), registration);
  g_hash_table_remove (portal->windows, handle);
  if (g_hash_table_size (portal->windows) == 0)
    portal->idle_timer = g_timeout_add_seconds (60, idle_exit, portal);

  if (results == NULL)
    results = g_variant_new_array (G_VARIANT_TYPE ("{sv}"), NULL, 0);
  g_dbus_method_invocation_return_value (g_object_ref (invocation),
                                         g_variant_new ("(u@a{sv})", response, results));
}

static void
window_destroyed (GtkWidget             *window G_GNUC_UNUSED,
                  GDBusMethodInvocation *invocation)
{
  kanso_portal_reply (invocation, 1, NULL);
  g_object_unref (invocation);
}

static void
present_window (GtkWidget  *window,
                const char *parent,
                GVariant   *options)
{
  g_autoptr (GtkWindowGroup) group = gtk_window_group_new ();
  GdkWindow                 *child;
  gboolean                   modal = TRUE;

  /* Keep a modal dialog in one application from blocking another's. */
  gtk_window_group_add_window (group, GTK_WINDOW (window));
  g_variant_lookup (options, "modal", "b", &modal);
  gtk_window_set_modal (GTK_WINDOW (window), modal);
  gtk_widget_realize (window);
  child = gtk_widget_get_window (window);

#ifdef GDK_WINDOWING_WAYLAND
  if (GDK_IS_WAYLAND_WINDOW (child) && g_str_has_prefix (parent, "wayland:") && parent[8])
    {
      g_autofree char *handle = g_strdup (parent + 8);
      gdk_wayland_window_set_transient_for_exported (child, handle);
    }
#endif
#ifdef GDK_WINDOWING_X11
  if (GDK_IS_X11_WINDOW (child) && g_str_has_prefix (parent, "x11:"))
    {
      GdkDisplay *display = gdk_window_get_display (child);
      char       *end;
      guint64     xid = g_ascii_strtoull (parent + 4, &end, 16);

      if (*end == '\0' && xid > 0 && xid <= G_MAXUINT32)
        {
          GdkWindow *foreign;

          gdk_x11_display_error_trap_push (display);
          foreign = gdk_x11_window_foreign_new_for_display (display, xid);
          if (foreign != NULL)
            {
              gdk_window_set_transient_for (child, foreign);
              g_object_unref (foreign);
            }
          gdk_x11_display_error_trap_pop_ignored (display);
        }
    }
#endif

  gtk_widget_show (window);
}

static const GDBusInterfaceVTable portal_vtable;

static void
method_call (GDBusConnection       *connection,
             const char            *sender,
             const char            *path,
             const char            *interface G_GNUC_UNUSED,
             const char            *method,
             GVariant              *parameters,
             GDBusMethodInvocation *invocation,
             gpointer               data)
{
  KansoPortal         *portal = data;
  g_autofree char     *owner = g_dbus_proxy_get_name_owner (portal->broker);
  g_autoptr (GVariant) options = NULL;
  g_autoptr (GError)   error = NULL;
  const char          *handle, *parent, *title;
  GtkWidget           *window;
  guint                registration;

  if (owner == NULL || g_strcmp0 (sender, owner) != 0)
    {
      g_dbus_method_invocation_return_error_literal (invocation, G_DBUS_ERROR, G_DBUS_ERROR_ACCESS_DENIED,
                                                     "Only the desktop portal may request or close a chooser");
      return;
    }

  if (g_str_equal (method, "Close"))
    {
      window = g_hash_table_lookup (portal->windows, path);
      if (window != NULL)
        gtk_widget_destroy (window);
      g_dbus_method_invocation_return_value (invocation, NULL);
      return;
    }

  g_variant_get (parameters, "(&o&s&s&s@a{sv})", &handle, NULL, &parent, &title, &options);
  registration = g_dbus_connection_register_object (connection, handle, portal->request_iface,
                                                    &portal_vtable, portal, NULL, &error);
  if (registration == 0)
    {
      g_dbus_method_invocation_return_gerror (invocation, error);
      return;
    }

  g_clear_handle_id (&portal->idle_timer, g_source_remove);
  g_object_set_data (G_OBJECT (invocation), "kanso-registration", GUINT_TO_POINTER (registration));
  window = kanso_chooser_new (method, title, options, invocation);
  if (window == NULL)
    {
      kanso_portal_reply (invocation, 2, NULL);
      g_object_unref (invocation);
      return;
    }

  /* The method handler owns the invocation (and thus the handle string)
   * until the window is destroyed, even when cancellation is external. */
  g_hash_table_insert (portal->windows, (gpointer) handle, window);
  g_signal_connect (window, "destroy", G_CALLBACK (window_destroyed), invocation);
  present_window (window, parent, options);
}

static const GDBusInterfaceVTable portal_vtable = { .method_call = method_call };

static void
cancel_all (KansoPortal *portal)
{
  GHashTableIter iter;
  gpointer       window;

  /* The destroy handler removes the corresponding entry. */
  while (g_hash_table_size (portal->windows) != 0)
    {
      g_hash_table_iter_init (&iter, portal->windows);
      g_hash_table_iter_next (&iter, NULL, &window);
      gtk_widget_destroy (window);
    }
}

static void
name_lost (GDBusConnection *connection G_GNUC_UNUSED,
           const char      *name,
           gpointer         data)
{
  KansoPortal *portal = data;

  g_printerr ("Cannot own %s on the session bus\n", name);
  portal->status = EXIT_FAILURE;
  g_main_loop_quit (portal->loop);
}

int
kanso_portal_run (void)
{
  g_autoptr (GError)          error = NULL;
  g_autoptr (GDBusNodeInfo)   info = g_dbus_node_info_new_for_xml (interfaces_xml, &error);
  g_autoptr (GDBusConnection) connection = NULL;
  g_autoptr (GDBusProxy)      broker = NULL;
  g_autoptr (GMainLoop)       loop = g_main_loop_new (NULL, FALSE);
  g_autoptr (GHashTable)      windows = g_hash_table_new (g_str_hash, g_str_equal);
  KansoPortal                 portal = { .loop = loop, .windows = windows };
  guint                       registration, name;

  if (info == NULL)
    goto failed;
  connection = g_bus_get_sync (G_BUS_TYPE_SESSION, NULL, &error);
  if (connection == NULL)
    goto failed;

  /* The broker can activate us while it is still acquiring its own name.
   * Track its owner without starting it or calling back into it at startup. */
  broker = g_dbus_proxy_new_sync (connection, G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START
                                  | G_DBUS_PROXY_FLAGS_DO_NOT_LOAD_PROPERTIES
                                  | G_DBUS_PROXY_FLAGS_DO_NOT_CONNECT_SIGNALS,
                                  NULL, "org.freedesktop.portal.Desktop", DESKTOP_PATH,
                                  "org.freedesktop.portal.FileChooser", NULL, &error);
  if (broker == NULL)
    goto failed;
  portal.broker = broker;
  portal.request_iface = info->interfaces[1];
  g_signal_connect_swapped (broker, "notify::g-name-owner", G_CALLBACK (cancel_all), &portal);
  registration = g_dbus_connection_register_object (connection, DESKTOP_PATH, info->interfaces[0],
                                                    &portal_vtable, &portal, NULL, &error);
  if (registration == 0)
    goto failed;

  name = g_bus_own_name_on_connection (connection, BACKEND_NAME, G_BUS_NAME_OWNER_FLAGS_DO_NOT_QUEUE,
                                       NULL, name_lost, &portal, NULL);
  portal.idle_timer = g_timeout_add_seconds (60, idle_exit, &portal);
  g_main_loop_run (loop);
  cancel_all (&portal);
  g_clear_handle_id (&portal.idle_timer, g_source_remove);
  g_bus_unown_name (name);
  g_dbus_connection_unregister_object (connection, registration);
  return portal.status;

failed:
  g_printerr ("Cannot start the Kanso file chooser: %s\n", error->message);
  return EXIT_FAILURE;
}
