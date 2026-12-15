/* SPDX-License-Identifier: GPL-2.0-or-later
 * A selection-only Thunar window for org.freedesktop.impl.portal.FileChooser.
 * Share Thunar's live models and renderers, but never install file-manager
 * accelerators, launch handlers, or bindings that persist dialog geometry.
 */
#include "config.h"
#include "kanso-portal.h"
#include "thunar/thunar-column-model.h"
#include "thunar/thunar-icon-renderer.h"
#include "thunar/thunar-location-buttons.h"
#include "thunar/thunar-shortcuts-pane.h"
#include "thunar/thunar-standard-view.h"
#include "thunar/thunar-text-renderer.h"
#include "thunar/thunar-util.h"

#include <exo/exo.h>
#include <libxfce4util/libxfce4util.h>
#include <glib/gstdio.h>
#include <errno.h>

typedef struct
{
  GDBusMethodInvocation *invocation; /* borrowed until destroy */
  GVariant *options;
  gboolean save, batch, directory, multiple, highlighting;
  ThunarPreferences *prefs;
  ThunarHistory *history;
  ThunarStandardViewModel *model;
  GtkTreeModel *filtered;
  GtkFileFilter *filter;
  char *save_query;
  GtkCssProvider *css;
  GtkWidget *window, *places, *crumbs, *address, *location, *search;
  GtkWidget *back, *forward, *scroll, *view, *views, *preview, *preview_toggle;
  GtkWidget *name, *filters, *accept, *message, *allow_edit;
  GPtrArray *choices;
  ThunarFile *preview_file;
  GDBusConnection *bus;
  guint metadata_subscription;
} Chooser;

static void change_folder (Chooser *c, ThunarFile *file);
static void selection_changed (Chooser *c);
static void accept_selection (Chooser *c);

static void
message (Chooser *c, const char *text)
{
  gtk_label_set_text (GTK_LABEL (c->message), text);
  gtk_widget_set_visible (c->message, text != NULL && *text != '\0');
}

static ThunarFile *
current (Chooser *c)
{
  return thunar_navigator_get_current_directory (THUNAR_NAVIGATOR (c->history));
}

static gboolean
valid_name (const char *name)
{
  return name != NULL && *name != '\0' && strchr (name, '/') == NULL
         && !g_str_equal (name, ".") && !g_str_equal (name, "..");
}

/* Only return local file URIs, including GVfs mounts with a FUSE path.
 * Never grant access to the virtual recent:// entry itself. */
static char *
local_path (ThunarFile *file)
{
  if (thunar_file_is_in_recent (file))
    {
      g_autoptr (GFile) target = thunar_file_get_target_location (file);
      return target != NULL ? g_file_get_path (target) : NULL;
    }
  if (thunar_file_is_trashed (file))
    return NULL;
  return g_file_get_path (thunar_file_get_file (file));
}

static GList *
selection (Chooser *c)
{
  GList *rows, *files = NULL;
  GtkTreeIter iter;

  if (GTK_IS_TREE_VIEW (c->view))
    rows = gtk_tree_selection_get_selected_rows (gtk_tree_view_get_selection (GTK_TREE_VIEW (c->view)), NULL);
  else
    rows = exo_icon_view_get_selected_items (EXO_ICON_VIEW (c->view));
  for (GList *row = rows; row != NULL; row = row->next)
    if (gtk_tree_model_get_iter (c->filtered, &iter, row->data))
      {
        ThunarFile *file = NULL;
        gtk_tree_model_get (c->filtered, &iter, THUNAR_COLUMN_FILE, &file, -1);
        if (file != NULL)
          files = g_list_prepend (files, file);
      }
  g_list_free_full (rows, (GDestroyNotify) gtk_tree_path_free);
  return g_list_reverse (files);
}

/* Filters and choices are the portal's serialized GTK controls. Preserve the
 * caller's original filter (including pattern order) in the result. */
static void
filter_changed (Chooser *c)
{
  int index = gtk_combo_box_get_active (GTK_COMBO_BOX (c->filters));
  g_clear_object (&c->filter);
  if (index >= 0)
    {
      g_autoptr (GVariant) filters = g_variant_lookup_value (c->options, "filters", G_VARIANT_TYPE ("a(sa(us))"));
      g_autoptr (GVariant) value = g_variant_get_child_value (filters, index);
      c->filter = g_object_ref_sink (gtk_file_filter_new_from_gvariant (value));
    }
  gtk_tree_model_filter_refilter (GTK_TREE_MODEL_FILTER (c->filtered));
}

static gboolean
visible (GtkTreeModel *model, GtkTreeIter *iter, gpointer data)
{
  Chooser *c = data;
  ThunarFile *file = thunar_standard_view_model_get_file (THUNAR_STANDARD_VIEW_MODEL (model), iter);
  if (file == NULL)
    return FALSE;
  gboolean show = thunar_file_is_directory (file) || thunar_file_is_mountable (file)
                  || (thunar_file_is_shortcut (file) && !thunar_file_is_in_recent (file));
  if (!show && !c->directory)
    {
      show = TRUE;
      if (c->filter != NULL)
        {
          GtkFileFilterInfo info = { .contains = GTK_FILE_FILTER_DISPLAY_NAME,
                                     .display_name = thunar_file_get_display_name (file) };
          if (gtk_file_filter_get_needed (c->filter) & GTK_FILE_FILTER_MIME_TYPE)
            {
              info.mime_type = thunar_file_get_content_type (file);
              if (info.mime_type != NULL)
                info.contains |= GTK_FILE_FILTER_MIME_TYPE;
            }
          show = gtk_file_filter_filter (c->filter, &info);
        }
    }
  if (show && c->save_query)
    {
      g_autofree char *name = g_utf8_casefold (thunar_file_get_display_name (file), -1);
      show = strstr (name, c->save_query) != NULL;
    }
  g_object_unref (file);
  return show;
}

static void
add_filters (Chooser *c, GtkBox *row)
{
  g_autoptr (GVariant) filters = g_variant_lookup_value (c->options, "filters", G_VARIANT_TYPE ("a(sa(us))"));
  g_autoptr (GVariant) active = g_variant_lookup_value (c->options, "current_filter", G_VARIANT_TYPE ("(sa(us))"));
  int selected = 0;
  if (filters == NULL || g_variant_n_children (filters) == 0)
    {
      if (active)
        c->filter = g_object_ref_sink (gtk_file_filter_new_from_gvariant (active));
      return;
    }
  c->filters = gtk_combo_box_text_new ();
  g_autoptr (GList) cells = gtk_cell_layout_get_cells (GTK_CELL_LAYOUT (c->filters));
  if (cells)
    g_object_set (cells->data, "ellipsize", PANGO_ELLIPSIZE_END, "max-width-chars", 30, NULL);
  for (gsize i = 0; i < g_variant_n_children (filters); ++i)
    {
      const char *label;
      g_autoptr (GVariant) filter = g_variant_get_child_value (filters, i);
      g_variant_get_child (filter, 0, "&s", &label);
      gtk_combo_box_text_append_text (GTK_COMBO_BOX_TEXT (c->filters), label);
      if (active && g_variant_equal (active, filter))
        selected = i;
    }
  gtk_box_pack_start (row, c->filters, FALSE, FALSE, 0);
  g_signal_connect_swapped (c->filters, "changed", G_CALLBACK (filter_changed), c);
  gtk_combo_box_set_active (GTK_COMBO_BOX (c->filters), selected);
}

static void
add_choices (Chooser *c, GtkBox *box)
{
  g_autoptr (GVariant) choices = g_variant_lookup_value (c->options, "choices", G_VARIANT_TYPE ("a(ssa(ss)s)"));
  c->choices = g_ptr_array_new ();
  if (choices == NULL)
    return;
  for (gsize i = 0; i < g_variant_n_children (choices); ++i)
    {
      const char *id, *label, *value;
      g_autoptr (GVariant) items = NULL;
      GtkWidget *control;
      g_variant_get_child (choices, i, "(&s&s@a(ss)&s)", &id, &label, &items, &value);
      if (g_variant_n_children (items) == 0)
        {
          control = gtk_check_button_new_with_mnemonic (label);
          gtk_toggle_button_set_active (GTK_TOGGLE_BUTTON (control), g_str_equal (value, "true"));
          gtk_box_pack_start (box, control, FALSE, FALSE, 0);
        }
      else
        {
          GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8);
          GtkWidget *caption = gtk_label_new_with_mnemonic (label);
          control = gtk_combo_box_text_new ();
          for (gsize j = 0; j < g_variant_n_children (items); ++j)
            {
              const char *key, *text;
              g_variant_get_child (items, j, "(&s&s)", &key, &text);
              gtk_combo_box_text_append (GTK_COMBO_BOX_TEXT (control), key, text);
            }
          if (!gtk_combo_box_set_active_id (GTK_COMBO_BOX (control), value))
            gtk_combo_box_set_active (GTK_COMBO_BOX (control), 0);
          gtk_label_set_mnemonic_widget (GTK_LABEL (caption), control);
          gtk_box_pack_start (GTK_BOX (row), caption, FALSE, FALSE, 0);
          gtk_box_pack_start (GTK_BOX (row), control, FALSE, FALSE, 0);
          gtk_box_pack_start (box, row, FALSE, FALSE, 0);
        }
      g_object_set_data_full (G_OBJECT (control), "choice-id", g_strdup (id), g_free);
      g_ptr_array_add (c->choices, control);
    }
}

static void
finish (Chooser *c, GPtrArray *uris)
{
  GVariantBuilder results;
  g_variant_builder_init (&results, G_VARIANT_TYPE_VARDICT);
  g_variant_builder_add (&results, "{sv}", "uris",
                         g_variant_new_strv ((const char *const *) uris->pdata, uris->len));
  /* The broker assumes writable access if this key is missing. */
  if (!c->save && !c->batch)
    g_variant_builder_add (&results, "{sv}", "writable", g_variant_new_boolean (
        c->allow_edit && gtk_toggle_button_get_active (GTK_TOGGLE_BUTTON (c->allow_edit))));
  if (c->filters)
    {
      g_autoptr (GVariant) filters = g_variant_lookup_value (c->options, "filters", G_VARIANT_TYPE ("a(sa(us))"));
      g_autoptr (GVariant) active = g_variant_get_child_value (filters, gtk_combo_box_get_active (GTK_COMBO_BOX (c->filters)));
      g_variant_builder_add (&results, "{sv}", "current_filter", active);
    }
  else if (c->filter)
    {
      g_autoptr (GVariant) active = g_variant_lookup_value (c->options, "current_filter", G_VARIANT_TYPE ("(sa(us))"));
      g_variant_builder_add (&results, "{sv}", "current_filter", active);
    }
  if (c->choices->len)
    {
      GVariantBuilder choices;
      g_variant_builder_init (&choices, G_VARIANT_TYPE ("a(ss)"));
      for (guint i = 0; i < c->choices->len; ++i)
        {
          GtkWidget *control = g_ptr_array_index (c->choices, i);
          const char *value = GTK_IS_COMBO_BOX (control) ? gtk_combo_box_get_active_id (GTK_COMBO_BOX (control))
                             : gtk_toggle_button_get_active (GTK_TOGGLE_BUTTON (control)) ? "true" : "false";
          g_variant_builder_add (&choices, "(ss)", g_object_get_data (G_OBJECT (control), "choice-id"), value);
        }
      g_variant_builder_add (&results, "{sv}", "choices", g_variant_builder_end (&choices));
    }
  if (c->invocation != NULL)
    kanso_portal_reply (c->invocation, 0, g_variant_builder_end (&results));
  else
    {
      g_variant_builder_clear (&results);
      g_print ("%s\n", (char *) uris->pdata[0]);
    }
  gtk_widget_destroy (c->window);
}

/* Validate all names as single path components. Do not follow symlinks for
 * collision detection, and reserve each returned name within the batch. */
static gboolean
batch_uris (Chooser *c, const char *directory, GPtrArray *uris)
{
  g_autoptr (GVariant) files = g_variant_lookup_value (c->options, "files", G_VARIANT_TYPE ("aay"));
  g_autoptr (GHashTable) used = g_hash_table_new_full (g_str_hash, g_str_equal, g_free, NULL);
  if (files == NULL || g_variant_n_children (files) == 0)
    return FALSE;

  for (gsize i = 0; i < g_variant_n_children (files); ++i)
    {
      g_autoptr (GVariant) bytes = g_variant_get_child_value (files, i);
      const char *name = g_variant_get_bytestring (bytes);
      if (!valid_name (name) || strlen (name) + 1 != g_variant_get_size (bytes))
        return FALSE;
      const char *ext = thunar_util_str_get_extension (name);
      if (!ext)
        ext = name + strlen (name);
      g_autofree char *path = g_build_filename (directory, name, NULL);
      GStatBuf st;
      for (guint n = 1; g_hash_table_contains (used, path) || g_lstat (path, &st) == 0; ++n)
        {
          if (n > 10000)
            return FALSE;
          g_autofree char *next = g_strdup_printf ("%.*s (%u)%s", (int) (ext - name), name, n, ext);
          g_free (path);
          path = g_build_filename (directory, next, NULL);
        }
      if (errno != ENOENT)
        return FALSE;
      g_ptr_array_add (uris, g_filename_to_uri (path, NULL, NULL));
      g_hash_table_add (used, g_steal_pointer (&path));
    }
  return TRUE;
}

static void
replace_response (GtkDialog *dialog, int response, Chooser *c)
{
  /* Confirm exactly the target shown, even if the directory contents or
   * selection changed while the question was open. */
  g_autoptr (GPtrArray) uris = g_object_steal_data (G_OBJECT (dialog), "uris");
  gtk_widget_destroy (GTK_WIDGET (dialog));
  if (response == GTK_RESPONSE_ACCEPT && uris != NULL)
    finish (c, uris);
}

static void
accept_selection (Chooser *c)
{
  g_autoptr (GPtrArray) uris = g_ptr_array_new_with_free_func (g_free);
  g_autolist (GObject) files = selection (c);
  if (current (c) == NULL)
    return;
  if (files && !files->next && !c->directory && thunar_file_is_directory (files->data))
    {
      change_folder (c, files->data);
      return;
    }
  if (c->save || c->batch)
    {
      ThunarFile *folder = c->batch && files ? files->data : current (c);
      g_autofree char *directory = local_path (folder);
      if (directory == NULL || !g_file_test (directory, G_FILE_TEST_IS_DIR)
          || g_access (directory, W_OK | X_OK) != 0)
        {
          message (c, _("Choose a writable folder."));
          return;
        }
      if (c->batch)
        {
          if (!batch_uris (c, directory, uris))
            {
              message (c, _("Could not create unique file names in this folder."));
              return;
            }
        }
      else
        {
          const char *name = gtk_entry_get_text (GTK_ENTRY (c->name));
          if (!valid_name (name))
            {
              message (c, _("Enter a file name without slashes."));
              gtk_widget_grab_focus (c->name);
              return;
            }
          g_autofree char *path = g_build_filename (directory, name, NULL);
          GStatBuf st;
          g_ptr_array_add (uris, g_filename_to_uri (path, NULL, NULL));
          if (g_lstat (path, &st) == 0)
            {
              if (g_file_test (path, G_FILE_TEST_IS_DIR))
                {
                  message (c, _("A folder already has that name."));
                  return;
                }
              if (!g_file_test (path, G_FILE_TEST_IS_REGULAR))
                {
                  message (c, _("Choose a regular file."));
                  return;
                }
              GtkWidget *dialog = gtk_message_dialog_new (GTK_WINDOW (c->window),
                   GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT, GTK_MESSAGE_QUESTION,
                   GTK_BUTTONS_NONE, _("Replace “%s”?"), name);
              g_autofree char *display = g_filename_display_name (path);
              gtk_message_dialog_format_secondary_text (GTK_MESSAGE_DIALOG (dialog),
                   _("Replacing “%s” will overwrite its contents."), display);
              gtk_dialog_add_buttons (GTK_DIALOG (dialog), _("_Cancel"), GTK_RESPONSE_CANCEL,
                                      _("_Replace"), GTK_RESPONSE_ACCEPT, NULL);
              gtk_dialog_set_default_response (GTK_DIALOG (dialog), GTK_RESPONSE_CANCEL);
              g_object_set_data_full (G_OBJECT (dialog), "uris", g_steal_pointer (&uris), (GDestroyNotify) g_ptr_array_unref);
              g_signal_connect (dialog, "response", G_CALLBACK (replace_response), c);
              gtk_widget_show (dialog);
              return;
            }
          if (errno != ENOENT)
            {
              message (c, g_strerror (errno));
              return;
            }
        }
    }
  else
    {
      if (files == NULL && c->directory)
        files = g_list_append (NULL, g_object_ref (current (c)));
      if (files == NULL || (files->next && !c->multiple))
        {
          message (c, _("Select a file."));
          return;
        }
      for (GList *lp = files; lp; lp = lp->next)
        {
          g_autofree char *path = local_path (lp->data);
          if (!path || !g_file_test (path, c->directory ? G_FILE_TEST_IS_DIR : G_FILE_TEST_IS_REGULAR))
            {
              message (c, c->directory ? _("Select an accessible folder.") : _("Select accessible files only."));
              return;
            }
          g_ptr_array_add (uris, g_filename_to_uri (path, NULL, NULL));
        }
    }
  finish (c, uris);
}

/* The GVfs metadata store is separate from the filesystem. An ordinary
 * directory monitor won't see a highlight applied by another Thunar process.
 * Resolve only an existing cached child of this dialog's current folder.
 * The metadata path can be relative to a volume rather than to /. */
static void
metadata_changed (GDBusConnection *bus, const char *sender, const char *path,
                  const char *interface, const char *signal, GVariant *parameters, gpointer data)
{
  Chooser *c = data;
  const char *changed;
  if (!current (c) || !g_variant_is_of_type (parameters, G_VARIANT_TYPE ("(ss)")))
    return;
  g_variant_get_child (parameters, 1, "&s", &changed);
  g_autofree char *name = g_path_get_basename (changed);
  if (!valid_name (name))
    return;
  g_autoptr (GFile) child = g_file_get_child (thunar_file_get_file (current (c)), name);
  ThunarFile *file = thunar_file_cache_lookup (child);
  if (file != NULL)
    {
      thunar_file_reload (file);
      g_object_unref (file);
      gtk_widget_queue_draw (c->view);
    }
}

static void
preview_updated (Chooser *c)
{
  const char *path = thunar_file_get_thumbnail_path (c->preview_file, THUNAR_THUMBNAIL_SIZE_LARGE);
  if (path)
    {
      g_autoptr (GdkPixbuf) pixbuf = gdk_pixbuf_new_from_file_at_scale (path, 160, 150, TRUE, NULL);
      gtk_image_set_from_pixbuf (GTK_IMAGE (c->preview), pixbuf);
    }
}

static void
clear_preview (Chooser *c)
{
  if (c->preview_file)
    {
      g_signal_handlers_disconnect_by_data (c->preview_file, c);
      g_clear_object (&c->preview_file);
    }
}

static void
update_preview (Chooser *c, ThunarFile *file)
{
  clear_preview (c);
  gtk_image_clear (GTK_IMAGE (c->preview));
  gboolean enabled = gtk_toggle_button_get_active (GTK_TOGGLE_BUTTON (c->preview_toggle));
  gtk_widget_set_visible (c->preview, enabled);
  const char *type = enabled && file && thunar_file_is_regular (file)
      ? thunar_file_get_content_type (file) : NULL;
  if (type && g_str_has_prefix (type, "image/"))
    {
      c->preview_file = g_object_ref (file);
      g_signal_connect_swapped (file, "thumbnail-updated", G_CALLBACK (preview_updated), c);
      thunar_file_request_thumbnail (file, THUNAR_THUMBNAIL_SIZE_LARGE);
      preview_updated (c);
    }
}

static void
selection_changed (Chooser *c)
{
  g_autolist (GObject) files = selection (c);
  ThunarFile *file = files && !files->next ? THUNAR_FILE (files->data) : NULL;
  update_preview (c, file);
  if (c->save && file && !thunar_file_is_directory (file))
    {
      const char *basename = thunar_file_get_basename (file);
      if (g_utf8_validate (basename, -1, NULL))
        gtk_entry_set_text (GTK_ENTRY (c->name), basename);
    }
  if (!c->save && !c->directory)
    gtk_widget_set_sensitive (c->accept, files != NULL);
}

static void
preview_toggled (Chooser *c)
{
  g_autolist (GObject) files = selection (c);
  update_preview (c, files && !files->next ? THUNAR_FILE (files->data) : NULL);
}

static void
clear_selection (Chooser *c)
{
  if (GTK_IS_TREE_VIEW (c->view))
    gtk_tree_selection_unselect_all (gtk_tree_view_get_selection (GTK_TREE_VIEW (c->view)));
  else
    exo_icon_view_unselect_all (EXO_ICON_VIEW (c->view));
}

static void
open_path (Chooser *c, const char *path)
{
  g_autoptr (GFile) location = g_file_parse_name (path);
  g_autoptr (GError) error = NULL;
  ThunarFile *file = thunar_file_get (location, &error);
  if (file == NULL)
    message (c, error ? error->message : _("Could not open this folder."));
  else
    {
      change_folder (c, file);
      g_object_unref (file);
    }
}

static void
show_address (Chooser *c)
{
  gtk_entry_set_text (GTK_ENTRY (c->search), "");
  g_autofree char *path = g_file_get_parse_name (thunar_file_get_file (current (c)));
  gtk_entry_set_text (GTK_ENTRY (c->address), path);
  gtk_stack_set_visible_child (GTK_STACK (c->location), c->address);
  gtk_widget_grab_focus (c->address);
  gtk_editable_select_region (GTK_EDITABLE (c->address), 0, -1);
}

static void
enter_address (Chooser *c)
{
  open_path (c, gtk_entry_get_text (GTK_ENTRY (c->address)));
}

static void
search_changed (Chooser *c)
{
  if (!current (c))
    return;
  g_autofree char *query = g_strdup (gtk_entry_get_text (GTK_ENTRY (c->search)));
  /* The name entry is always relative to the visible save destination.
   * Never offer a nested match whose basename would save somewhere else. */
  if (c->save)
    {
      g_free (c->save_query);
      c->save_query = *query ? g_utf8_casefold (query, -1) : NULL;
      gtk_tree_model_filter_refilter (GTK_TREE_MODEL_FILTER (c->filtered));
      return;
    }
  ThunarFolder *folder = thunar_folder_get_for_file (current (c));
  thunar_standard_view_model_set_folder (c->model, folder, query);
  g_object_unref (folder);
}

static void
change_folder (Chooser *c, ThunarFile *file)
{
  if (!thunar_file_is_directory (file))
    {
      message (c, _("Choose a folder."));
      return;
    }
  gtk_stack_set_visible_child (GTK_STACK (c->location), c->crumbs);
  if (*gtk_entry_get_text (GTK_ENTRY (c->search)))
    gtk_entry_set_text (GTK_ENTRY (c->search), "");
  ThunarFolder *folder = thunar_folder_get_for_file (file);
  if (folder == NULL)
    return;
  message (c, NULL);
  thunar_navigator_set_current_directory (THUNAR_NAVIGATOR (c->history), file);
  thunar_navigator_set_current_directory (THUNAR_NAVIGATOR (c->places), file);
  thunar_navigator_set_current_directory (THUNAR_NAVIGATOR (c->crumbs), file);
  gtk_widget_set_sensitive (c->back, thunar_history_has_back (c->history));
  gtk_widget_set_sensitive (c->forward, thunar_history_has_forward (c->history));
  if (folder != thunar_standard_view_model_get_folder (c->model))
    {
      clear_selection (c);
      thunar_standard_view_model_set_folder (c->model, folder, NULL);
      gtk_adjustment_set_value (gtk_scrolled_window_get_vadjustment (GTK_SCROLLED_WINDOW (c->scroll)), 0);
    }
  g_object_unref (folder);
}

static void
go_parent (Chooser *c)
{
  ThunarFile *parent = thunar_file_get_parent (current (c), NULL);
  if (parent)
    {
      change_folder (c, parent);
      g_object_unref (parent);
    }
}

static void
go_home (Chooser *c)
{
  open_path (c, g_get_home_dir ());
}

static void
reload (Chooser *c)
{
  ThunarFolder *folder = thunar_standard_view_model_get_folder (c->model);
  if (folder)
    thunar_folder_reload (folder, TRUE);
}

static void
model_error (Chooser *c, const GError *error)
{
  message (c, error->message);
}

static void
folder_response (GtkDialog *dialog, int response, Chooser *c)
{
  if (response == GTK_RESPONSE_ACCEPT)
    {
      GtkEntry *entry = g_object_get_data (G_OBJECT (dialog), "entry");
      const char *name = gtk_entry_get_text (entry);
      g_autoptr (GError) error = NULL;
      g_autoptr (GFile) child = valid_name (name)
          ? g_file_get_child_for_display_name (thunar_file_get_file (current (c)), name, &error) : NULL;
      if (!child || !g_file_make_directory (child, NULL, &error))
        {
          gtk_entry_set_icon_from_icon_name (entry, GTK_ENTRY_ICON_SECONDARY, "dialog-warning-symbolic");
          GtkLabel *reason = g_object_get_data (G_OBJECT (dialog), "reason");
          gtk_label_set_text (reason, error ? error->message : _("Enter a folder name without slashes."));
          gtk_widget_show (GTK_WIDGET (reason));
          return;
        }
      g_autofree char *path = g_file_get_parse_name (child);
      open_path (c, path);
    }
  gtk_widget_destroy (GTK_WIDGET (dialog));
}

static void
new_folder (Chooser *c)
{
  GtkWidget *dialog = gtk_dialog_new_with_buttons (_("New Folder"), GTK_WINDOW (c->window),
      GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT,
      _("_Cancel"), GTK_RESPONSE_CANCEL, _("_Create"), GTK_RESPONSE_ACCEPT, NULL);
  GtkWidget *box = gtk_dialog_get_content_area (GTK_DIALOG (dialog));
  GtkWidget *entry = gtk_entry_new ();
  GtkWidget *reason = gtk_label_new (NULL);
  gtk_container_set_border_width (GTK_CONTAINER (box), 12);
  gtk_box_set_spacing (GTK_BOX (box), 8);
  gtk_entry_set_width_chars (GTK_ENTRY (entry), 32);
  gtk_entry_set_placeholder_text (GTK_ENTRY (entry), _("Folder name"));
  gtk_entry_set_activates_default (GTK_ENTRY (entry), TRUE);
  gtk_dialog_set_default_response (GTK_DIALOG (dialog), GTK_RESPONSE_ACCEPT);
  gtk_box_pack_start (GTK_BOX (box), entry, FALSE, FALSE, 0);
  gtk_label_set_line_wrap (GTK_LABEL (reason), TRUE);
  gtk_box_pack_start (GTK_BOX (box), reason, FALSE, FALSE, 0);
  g_object_set_data (G_OBJECT (dialog), "entry", entry);
  g_object_set_data (G_OBJECT (dialog), "reason", reason);
  g_signal_connect (dialog, "response", G_CALLBACK (folder_response), c);
  gtk_widget_show (entry);
  gtk_widget_show (dialog);
}

static void
activate_path (Chooser *c, GtkTreePath *path)
{
  GtkTreeIter iter;
  ThunarFile *file = NULL;
  if (!gtk_tree_model_get_iter (c->filtered, &iter, path))
    return;
  gtk_tree_model_get (c->filtered, &iter, THUNAR_COLUMN_FILE, &file, -1);
  if (file == NULL)
    return;
  if (thunar_file_is_directory (file))
    change_folder (c, file);
  else if (thunar_file_is_mountable (file)
           || (thunar_file_is_shortcut (file) && !thunar_file_is_in_recent (file)))
    {
      g_autoptr (GFile) target = thunar_file_get_target_location (file);
      if (target)
        {
          g_autofree char *location = g_file_get_parse_name (target);
          open_path (c, location);
        }
      else
        message (c, _("Mount the device in Places first."));
    }
  else
    accept_selection (c);
  g_object_unref (file);
}

/* Use the exact same highlight data, Cairo gradients, foreground colors
 * and active/backdrop styles as the full Thunar window. */
static void
highlight_cell (GtkCellLayout *layout, GtkCellRenderer *cell, GtkTreeModel *model,
                GtkTreeIter *iter, gpointer data)
{
  Chooser *c = data;
  if (c->highlighting)
    {
      GtkTreeIter child;
      gtk_tree_model_filter_convert_iter_to_child_iter (GTK_TREE_MODEL_FILTER (model), &child, iter);
      thunar_standard_view_cell_layout_data_func (layout, cell, GTK_TREE_MODEL (c->model), &child, c->view);
    }
  else if (THUNAR_IS_TEXT_RENDERER (cell))
    g_object_set (cell, "foreground-set", FALSE, NULL);
}

static void
highlight_changed (Chooser *c)
{
  g_object_get (c->prefs, "misc-highlighting-enabled", &c->highlighting, NULL);
  thunar_standard_view_highlight_css (gtk_widget_get_style_context (c->view), &c->css, c->highlighting);
  gtk_widget_queue_draw (c->view);
}

static void
pack_cell (Chooser *c, GtkCellLayout *layout, GtkCellRenderer *cell, ThunarColumn column)
{
  gboolean icon = column == THUNAR_COLUMN_FILE;
  gtk_cell_layout_pack_start (layout, cell, !icon);
  gtk_cell_layout_add_attribute (layout, cell, icon ? "file" : "text", column);
  gtk_cell_layout_set_cell_data_func (layout, cell, highlight_cell, c, NULL);
  g_object_bind_property (c->prefs, "misc-highlighting-enabled", cell, "highlighting-enabled", G_BINDING_SYNC_CREATE);
}

static void
add_name (Chooser *c, GtkCellLayout *layout, const char *zoom, gboolean compact)
{
  GtkCellRenderer *icon = thunar_icon_renderer_new ();
  GtkCellRenderer *text = thunar_text_renderer_new ();
  gboolean tree = GTK_IS_TREE_VIEW (c->view);
  g_object_set_data (G_OBJECT (text), "kanso-is-name-renderer", GINT_TO_POINTER (TRUE));
  g_object_bind_property (c->prefs, zoom, icon, "size", G_BINDING_SYNC_CREATE);
  g_object_set (icon, "follow-state", !tree, "rounded-corners", !tree, NULL);
  g_object_set (text, "rounded-corners", !tree, NULL);
  if (tree || compact)
    g_object_set (text, "xalign", 0.0, "ellipsize", PANGO_ELLIPSIZE_END,
                  "width-chars", compact ? 24 : 12, NULL);
  else
    g_object_set (text, "xalign", 0.5, "yalign", 0.0, "alignment", PANGO_ALIGN_CENTER,
                  "wrap-mode", PANGO_WRAP_WORD_CHAR, "wrap-width", 104, NULL);
  pack_cell (c, layout, icon, THUNAR_COLUMN_FILE);
  pack_cell (c, layout, text, THUNAR_COLUMN_NAME);
}

static void
sort_column (GtkTreeViewColumn *column, Chooser *c)
{
  int id = GPOINTER_TO_INT (g_object_get_data (G_OBJECT (column), "column-id"));
  int previous;
  GtkSortType order;
  GtkTreeSortable *sortable = GTK_TREE_SORTABLE (c->model);
  gtk_tree_sortable_get_sort_column_id (sortable, &previous, &order);
  order = previous == id && order == GTK_SORT_ASCENDING ? GTK_SORT_DESCENDING : GTK_SORT_ASCENDING;
  gtk_tree_sortable_set_sort_column_id (sortable, id, order);
  g_autoptr (GList) columns = gtk_tree_view_get_columns (GTK_TREE_VIEW (c->view));
  for (GList *lp = columns; lp; lp = lp->next)
    gtk_tree_view_column_set_sort_indicator (lp->data, lp->data == column);
  gtk_tree_view_column_set_sort_order (column, order);
}

static void
details_view (Chooser *c, GtkSelectionMode mode)
{
  ThunarColumnModel *columns = thunar_column_model_get_default ();
  const ThunarColumn *order = thunar_column_model_get_column_order (columns);
  int sort;
  GtkSortType direction;
  gtk_tree_sortable_get_sort_column_id (GTK_TREE_SORTABLE (c->model), &sort, &direction);
  c->view = exo_tree_view_new ();
  GtkTreeView *tree = GTK_TREE_VIEW (c->view);
  gtk_tree_view_set_model (tree, c->filtered);
  gtk_tree_view_set_search_column (tree, THUNAR_COLUMN_NAME);
  gtk_tree_view_set_rubber_banding (tree, c->multiple);
  for (int i = 0; i < THUNAR_N_VISIBLE_COLUMNS; i++)
    {
      ThunarColumn id = order[i];
      if (!thunar_column_model_get_column_visible (columns, id))
        continue;
      GtkTreeViewColumn *column = gtk_tree_view_column_new ();
      gtk_tree_view_column_set_title (column, thunar_column_model_get_column_name (columns, id));
      gtk_tree_view_column_set_resizable (column, TRUE);
      gtk_tree_view_column_set_expand (column, id == THUNAR_COLUMN_NAME);
      gtk_tree_view_column_set_min_width (column, 50);
      gtk_tree_view_column_set_clickable (column, TRUE);
      gtk_tree_view_column_set_sort_indicator (column, (int) id == sort);
      gtk_tree_view_column_set_sort_order (column, direction);
      g_object_set_data (G_OBJECT (column), "column-id", GINT_TO_POINTER (id));
      g_signal_connect (column, "clicked", G_CALLBACK (sort_column), c);
      if (id == THUNAR_COLUMN_NAME)
        add_name (c, GTK_CELL_LAYOUT (column), "last-details-view-zoom-level", FALSE);
      else
        {
          GtkCellRenderer *text = thunar_text_renderer_new ();
          g_object_set (text, "xpad", 6u, NULL);
          if (id == THUNAR_COLUMN_SIZE || id == THUNAR_COLUMN_SIZE_IN_BYTES)
            g_object_set (text, "xalign", 1.0, NULL);
          pack_cell (c, GTK_CELL_LAYOUT (column), text, id);
        }
      gtk_tree_view_append_column (tree, column);
    }
  g_object_unref (columns);
  GtkTreeSelection *selected = gtk_tree_view_get_selection (tree);
  gtk_tree_selection_set_mode (selected, mode);
  g_signal_connect_swapped (selected, "changed", G_CALLBACK (selection_changed), c);
  g_signal_connect_swapped (tree, "row-activated", G_CALLBACK (activate_path), c);
}

static void
view_changed (Chooser *c)
{
  GtkSelectionMode mode = c->multiple ? GTK_SELECTION_MULTIPLE : GTK_SELECTION_SINGLE;
  int view = gtk_combo_box_get_active (GTK_COMBO_BOX (c->views));
  if (c->view)
    gtk_widget_destroy (c->view);
  if (view == 0)
    details_view (c, mode);
  else
    {
      gboolean compact = view == 2;
      c->view = exo_icon_view_new_with_model (c->filtered);
      ExoIconView *icons = EXO_ICON_VIEW (c->view);
      exo_icon_view_set_selection_mode (icons, mode);
      exo_icon_view_set_search_column (icons, THUNAR_COLUMN_NAME);
      if (compact)
        {
          exo_icon_view_set_orientation (icons, GTK_ORIENTATION_HORIZONTAL);
          exo_icon_view_set_layout_mode (icons, EXO_ICON_VIEW_LAYOUT_COLS);
          exo_icon_view_set_margin (icons, 3);
        }
      else
        exo_icon_view_set_item_width (icons, 108);
      add_name (c, GTK_CELL_LAYOUT (icons), compact ? "last-compact-view-zoom-level" : "last-icon-view-zoom-level", compact);
      g_signal_connect_swapped (icons, "selection-changed", G_CALLBACK (selection_changed), c);
      g_signal_connect_swapped (icons, "item-activated", G_CALLBACK (activate_path), c);
    }
  gtk_container_add (GTK_CONTAINER (c->scroll), c->view);
  gtk_widget_show (c->view);
  highlight_changed (c);
  selection_changed (c);
}

static void
toggle_search (Chooser *c)
{
  if (gtk_stack_get_visible_child (GTK_STACK (c->location)) == c->search)
    {
      gtk_entry_set_text (GTK_ENTRY (c->search), "");
      gtk_stack_set_visible_child (GTK_STACK (c->location), c->crumbs);
      gtk_widget_grab_focus (c->view);
    }
  else
    {
      gtk_stack_set_visible_child (GTK_STACK (c->location), c->search);
      gtk_widget_grab_focus (c->search);
    }
}

static gboolean
key_pressed (GtkWidget *window, GdkEventKey *event, Chooser *c)
{
  guint mods = event->state & gtk_accelerator_get_default_mod_mask ();
  guint key = gdk_keyval_to_lower (event->keyval);
  gboolean editing = GTK_IS_EDITABLE (gtk_window_get_focus (GTK_WINDOW (window)));
  if (key == GDK_KEY_Escape)
    {
      if (gtk_stack_get_visible_child (GTK_STACK (c->location)) == c->crumbs)
        gtk_widget_destroy (window);
      else
        {
          gtk_entry_set_text (GTK_ENTRY (c->search), "");
          gtk_stack_set_visible_child (GTK_STACK (c->location), c->crumbs);
          gtk_widget_grab_focus (c->view);
        }
    }
  else if (mods == GDK_CONTROL_MASK && key == GDK_KEY_l)
    show_address (c);
  else if (mods == GDK_CONTROL_MASK && key == GDK_KEY_f)
    toggle_search (c);
  else if (mods == GDK_CONTROL_MASK && key == GDK_KEY_h)
    thunar_standard_view_model_set_show_hidden (c->model, !thunar_standard_view_model_get_show_hidden (c->model));
  else if (mods == (GDK_CONTROL_MASK | GDK_SHIFT_MASK) && key == GDK_KEY_n)
    new_folder (c);
  else if (mods == GDK_MOD1_MASK && key == GDK_KEY_Left)
    thunar_history_action_back (c->history);
  else if (mods == GDK_MOD1_MASK && key == GDK_KEY_Right)
    thunar_history_action_forward (c->history);
  else if ((mods == GDK_MOD1_MASK && key == GDK_KEY_Up)
           || (!mods && key == GDK_KEY_BackSpace && !editing))
    go_parent (c);
  else if (mods == GDK_MOD1_MASK && key == GDK_KEY_Home)
    go_home (c);
  else if (key == GDK_KEY_F5)
    reload (c);
  else
    return FALSE;
  return TRUE;
}

static GtkWidget *
tool (GtkBox *bar, const char *icon, const char *label, GCallback callback, gpointer data)
{
  GtkWidget *button = callback ? gtk_button_new () : gtk_toggle_button_new ();
  gtk_button_set_image (GTK_BUTTON (button), gtk_image_new_from_icon_name (icon, GTK_ICON_SIZE_BUTTON));
  gtk_button_set_relief (GTK_BUTTON (button), GTK_RELIEF_NONE);
  gtk_widget_set_tooltip_text (button, label);
  atk_object_set_name (gtk_widget_get_accessible (button), label);
  gtk_box_pack_start (bar, button, FALSE, FALSE, 0);
  if (callback)
    g_signal_connect_swapped (button, "clicked", callback, data);
  return button;
}

static GtkWidget *
toolbar (Chooser *c)
{
  GtkBox *bar = GTK_BOX (gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 4));
  gtk_container_set_border_width (GTK_CONTAINER (bar), 6);
  gtk_style_context_add_class (gtk_widget_get_style_context (GTK_WIDGET (bar)), "primary-toolbar");
  tool (bar, "go-home-symbolic", _("Home"), G_CALLBACK (go_home), c);
  c->back = tool (bar, "go-previous-symbolic", _("Back"), G_CALLBACK (thunar_history_action_back), c->history);
  c->forward = tool (bar, "go-next-symbolic", _("Forward"), G_CALLBACK (thunar_history_action_forward), c->history);
  tool (bar, "edit-find-symbolic", _("Search"), G_CALLBACK (toggle_search), c);
  c->location = gtk_stack_new ();
  gtk_stack_set_homogeneous (GTK_STACK (c->location), FALSE);
  c->crumbs = g_object_new (THUNAR_TYPE_LOCATION_BUTTONS, NULL);
  c->address = gtk_entry_new ();
  c->search = gtk_search_entry_new ();
  gtk_entry_set_placeholder_text (GTK_ENTRY (c->search), c->save ? _("Search this folder") : _("Search"));
  gtk_container_add (GTK_CONTAINER (c->location), c->crumbs);
  gtk_container_add (GTK_CONTAINER (c->location), c->address);
  gtk_container_add (GTK_CONTAINER (c->location), c->search);
  gtk_box_pack_start (bar, c->location, TRUE, TRUE, 0);
  g_signal_connect_swapped (c->crumbs, "entry-requested", G_CALLBACK (show_address), c);
  g_signal_connect_swapped (c->crumbs, "change-directory", G_CALLBACK (change_folder), c);
  g_signal_connect_swapped (c->crumbs, "open-new-tab", G_CALLBACK (change_folder), c);
  g_signal_connect_swapped (c->address, "activate", G_CALLBACK (enter_address), c);
  g_signal_connect_swapped (c->search, "search-changed", G_CALLBACK (search_changed), c);
  tool (bar, "view-refresh-symbolic", _("Reload"), G_CALLBACK (reload), c);
  c->preview_toggle = tool (bar, "insert-image-symbolic", _("Image Preview"), NULL, NULL);
  c->views = gtk_combo_box_text_new ();
  gtk_combo_box_text_append_text (GTK_COMBO_BOX_TEXT (c->views), _("Details"));
  gtk_combo_box_text_append_text (GTK_COMBO_BOX_TEXT (c->views), _("Icons"));
  gtk_combo_box_text_append_text (GTK_COMBO_BOX_TEXT (c->views), _("Compact"));
  gtk_box_pack_start (bar, c->views, FALSE, FALSE, 0);
  return GTK_WIDGET (bar);
}

static GtkWidget *
browser (Chooser *c)
{
  int width;
  g_object_get (c->prefs, "last-separator-position", &width, NULL);
  GtkWidget *split = gtk_paned_new (GTK_ORIENTATION_HORIZONTAL);
  GtkWidget *sidebar = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  gtk_style_context_add_class (gtk_widget_get_style_context (sidebar), "sidebar");
  c->places = g_object_new (THUNAR_TYPE_SHORTCUTS_PANE, NULL);
  gtk_box_pack_start (GTK_BOX (sidebar), c->places, TRUE, TRUE, 0);
  g_signal_connect_swapped (c->places, "change-directory", G_CALLBACK (change_folder), c);
  g_signal_connect_swapped (c->places, "open-new-tab", G_CALLBACK (change_folder), c);
  c->preview = gtk_image_new ();
  gtk_widget_set_size_request (c->preview, -1, 150);
  gtk_box_pack_start (GTK_BOX (sidebar), c->preview, FALSE, FALSE, 0);
  gtk_paned_pack1 (GTK_PANED (split), sidebar, FALSE, FALSE);
  gtk_paned_set_position (GTK_PANED (split), CLAMP (width, 150, 360));
  c->scroll = gtk_scrolled_window_new (NULL, NULL);
  gtk_style_context_add_class (gtk_widget_get_style_context (c->scroll), "standard-view");
  gtk_paned_pack2 (GTK_PANED (split), c->scroll, TRUE, FALSE);
  return split;
}

static void
name_edited (Chooser *c)
{
  if (gtk_widget_has_focus (c->name) && c->view)
    clear_selection (c);
  message (c, NULL);
}

static GtkWidget *
footer (Chooser *c)
{
  GtkBox *box = GTK_BOX (gtk_box_new (GTK_ORIENTATION_VERTICAL, 8));
  GtkBox *row = GTK_BOX (gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8));
  const char *accept = NULL;
  gtk_container_set_border_width (GTK_CONTAINER (box), 12);
  c->message = gtk_label_new (NULL);
  gtk_label_set_line_wrap (GTK_LABEL (c->message), TRUE);
  gtk_label_set_xalign (GTK_LABEL (c->message), 0);
  gtk_label_set_max_width_chars (GTK_LABEL (c->message), 72);
  gtk_style_context_add_class (gtk_widget_get_style_context (c->message), GTK_STYLE_CLASS_ERROR);
  gtk_box_pack_start (box, c->message, FALSE, FALSE, 0);
  if (c->save)
    {
      GtkWidget *label = gtk_label_new_with_mnemonic (_("_Name:"));
      c->name = gtk_entry_new ();
      gtk_entry_set_activates_default (GTK_ENTRY (c->name), TRUE);
      gtk_label_set_mnemonic_widget (GTK_LABEL (label), c->name);
      gtk_box_pack_start (row, label, FALSE, FALSE, 0);
      gtk_box_pack_start (row, c->name, TRUE, TRUE, 0);
      g_signal_connect_swapped (c->name, "changed", G_CALLBACK (name_edited), c);
    }
  add_filters (c, row);
  if (c->save || c->filters)
    gtk_box_pack_start (box, GTK_WIDGET (row), FALSE, FALSE, 0);
  else
    g_object_unref (g_object_ref_sink (row));
  add_choices (c, box);
  row = GTK_BOX (gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 8));
  gtk_box_pack_start (box, GTK_WIDGET (row), FALSE, FALSE, 0);
  g_variant_lookup (c->options, "accept_label", "&s", &accept);
  if (!accept || !*accept)
    accept = c->save ? _("_Save") : c->directory ? _("_Select") : _("_Open");
  c->accept = gtk_button_new_with_mnemonic (accept);
  GtkWidget *cancel = gtk_button_new_with_mnemonic (_("_Cancel"));
  GtkWidget *create = gtk_button_new_with_label (_("New Folder"));
  gtk_button_set_image (GTK_BUTTON (create), gtk_image_new_from_icon_name ("folder-new-symbolic", GTK_ICON_SIZE_BUTTON));
  gtk_button_set_always_show_image (GTK_BUTTON (create), TRUE);
  if (!c->save && !c->batch && c->invocation)
    {
      const char *app_id;
      g_variant_get_child (g_dbus_method_invocation_get_parameters (c->invocation), 1, "&s", &app_id);
      if (*app_id)
        {
          c->allow_edit = gtk_check_button_new_with_mnemonic (_("Allow _editing"));
          gtk_widget_set_tooltip_text (c->allow_edit, _("Grant write access to the selected items for sandboxed apps."));
          gtk_box_pack_start (row, c->allow_edit, FALSE, FALSE, 0);
        }
    }
  gtk_style_context_add_class (gtk_widget_get_style_context (c->accept), GTK_STYLE_CLASS_SUGGESTED_ACTION);
  gtk_widget_set_can_default (c->accept, TRUE);
  gtk_widget_set_size_request (c->accept, 96, -1);
  gtk_widget_set_size_request (cancel, 96, -1);
  gtk_box_pack_end (row, c->accept, FALSE, FALSE, 0);
  gtk_box_pack_end (row, cancel, FALSE, FALSE, 0);
  gtk_box_pack_end (row, create, FALSE, FALSE, 0);
  g_signal_connect_swapped (create, "clicked", G_CALLBACK (new_folder), c);
  g_signal_connect_swapped (cancel, "clicked", G_CALLBACK (gtk_widget_destroy), c->window);
  g_signal_connect_swapped (c->accept, "clicked", G_CALLBACK (accept_selection), c);
  return GTK_WIDGET (box);
}

static void
initial_location (Chooser *c)
{
  const char *folder = NULL, *file = NULL, *name = NULL;
  g_autofree char *parent = NULL;
  g_autofree char *basename = NULL;
  g_variant_lookup (c->options, "current_folder", "^&ay", &folder);
  if (c->save)
    {
      g_variant_lookup (c->options, "current_name", "&s", &name);
      if (g_variant_lookup (c->options, "current_file", "^&ay", &file) && g_path_is_absolute (file))
        {
          folder = parent = g_path_get_dirname (file);
          if (!name)
            name = basename = g_filename_display_basename (file);
        }
      if (name)
        gtk_entry_set_text (GTK_ENTRY (c->name), name);
    }
  if (!folder || !g_path_is_absolute (folder) || !g_file_test (folder, G_FILE_TEST_IS_DIR))
    folder = g_get_home_dir ();
  g_autoptr (GFile) dir = g_file_new_for_path (folder);
  ThunarFile *initial = thunar_file_get (dir, NULL);
  if (initial)
    {
      change_folder (c, initial);
      g_object_unref (initial);
    }
  if (!current (c))
    go_home (c);
  gtk_widget_grab_focus (c->save ? c->name : c->view);
  if (c->save && name)
    {
      const char *ext = thunar_util_str_get_extension (name);
      gtk_editable_select_region (GTK_EDITABLE (c->name), 0, ext ? g_utf8_pointer_to_offset (name, ext) : -1);
    }
}

static void
chooser_destroyed (Chooser *c)
{
  if (c->metadata_subscription)
    g_dbus_connection_signal_unsubscribe (c->bus, c->metadata_subscription);
  clear_preview (c);
  g_signal_handlers_disconnect_by_data (c->prefs, c);
  g_signal_handlers_disconnect_by_data (c->model, c);
  g_signal_handlers_disconnect_by_data (c->history, c);
  thunar_standard_view_model_set_folder (c->model, NULL, NULL);
}

static void
chooser_free (gpointer data)
{
  Chooser *c = data;
  g_clear_object (&c->bus);
  g_clear_object (&c->css);
  g_clear_object (&c->filter);
  g_free (c->save_query);
  g_object_unref (c->filtered);
  g_object_unref (c->model);
  g_object_unref (c->history);
  g_object_unref (c->prefs);
  g_variant_unref (c->options);
  g_ptr_array_unref (c->choices);
  g_free (c);
}

GtkWidget *
kanso_chooser_new (const char *method, const char *title, GVariant *options,
                   GDBusMethodInvocation *invocation)
{
  Chooser *c = g_new0 (Chooser, 1);
  c->options = g_variant_ref (options);
  c->invocation = invocation;
  c->batch = g_str_equal (method, "SaveFiles");
  c->save = g_str_equal (method, "SaveFile");
  c->directory = c->batch;
  if (!c->save && !c->batch)
    {
      g_variant_lookup (options, "multiple", "b", &c->multiple);
      g_variant_lookup (options, "directory", "b", &c->directory);
    }

  c->prefs = thunar_preferences_get ();
  c->history = g_object_new (THUNAR_TYPE_HISTORY, NULL);
  g_signal_connect_swapped (c->history, "change-directory", G_CALLBACK (change_folder), c);
  c->model = thunar_list_model_new ();
  g_signal_connect_swapped (c->model, "error", G_CALLBACK (model_error), c);
  const char *properties[] = { "case-sensitive", "date-style", "date-custom-style", "folders-first",
                                "file-size-binary", "folder-item-count" };
  for (guint i = 0; i < G_N_ELEMENTS (properties); ++i)
    {
      g_autofree char *pref = g_strconcat ("misc-", properties[i], NULL);
      g_object_bind_property (c->prefs, pref, c->model, properties[i], G_BINDING_SYNC_CREATE);
    }
  g_autofree char *view = NULL;
  GtkSortType direction;
  ThunarColumn sort;
  gboolean hidden, preview;
  g_object_get (c->prefs, "last-view", &view, "last-sort-column", &sort, "last-sort-order", &direction,
                "last-show-hidden", &hidden, "last-image-preview-visible", &preview, NULL);
  gtk_tree_sortable_set_sort_column_id (GTK_TREE_SORTABLE (c->model), sort, direction);
  thunar_standard_view_model_set_show_hidden (c->model, hidden);
  c->filtered = gtk_tree_model_filter_new (GTK_TREE_MODEL (c->model), NULL);
  gtk_tree_model_filter_set_visible_func (GTK_TREE_MODEL_FILTER (c->filtered), visible, c, NULL);

  c->window = gtk_window_new (GTK_WINDOW_TOPLEVEL);
  GdkScreen *screen = gtk_widget_get_screen (c->window);
  GdkVisual *visual = gdk_screen_get_rgba_visual (screen);
  if (visual && gdk_screen_is_composited (screen))
    gtk_widget_set_visual (c->window, visual);
  gtk_window_set_title (GTK_WINDOW (c->window), *title ? title : c->save ? _("Save As") : c->directory ? _("Select Folder") : _("Open"));
  gtk_window_set_type_hint (GTK_WINDOW (c->window), GDK_WINDOW_TYPE_HINT_DIALOG);
  gtk_window_set_default_size (GTK_WINDOW (c->window), 920, 660);
  gtk_style_context_add_class (gtk_widget_get_style_context (c->window), "thunar");
  GtkBox *box = GTK_BOX (gtk_box_new (GTK_ORIENTATION_VERTICAL, 0));
  gtk_container_add (GTK_CONTAINER (c->window), GTK_WIDGET (box));
  gtk_box_pack_start (box, toolbar (c), FALSE, FALSE, 0);
  gtk_box_pack_start (box, browser (c), TRUE, TRUE, 0);
  gtk_box_pack_start (box, footer (c), FALSE, FALSE, 0);
  gtk_window_set_default (GTK_WINDOW (c->window), c->accept);
  gtk_widget_show_all (GTK_WIDGET (box));
  gtk_widget_hide (c->message);
  gtk_toggle_button_set_active (GTK_TOGGLE_BUTTON (c->preview_toggle), preview);
  g_signal_connect_swapped (c->preview_toggle, "toggled", G_CALLBACK (preview_toggled), c);
  g_signal_connect_swapped (c->views, "changed", G_CALLBACK (view_changed), c);
  gtk_combo_box_set_active (GTK_COMBO_BOX (c->views), g_strcmp0 (view, "ThunarIconView") == 0 ? 1 :
                            g_strcmp0 (view, "ThunarCompactView") == 0 ? 2 : 0);
  g_signal_connect_swapped (c->prefs, "notify::misc-highlighting-enabled", G_CALLBACK (highlight_changed), c);
  g_signal_connect (c->window, "key-press-event", G_CALLBACK (key_pressed), c);
  g_signal_connect_swapped (c->window, "destroy", G_CALLBACK (chooser_destroyed), c);
  g_object_set_data_full (G_OBJECT (c->window), "kanso-chooser", c, chooser_free);
  initial_location (c);
  c->bus = g_bus_get_sync (G_BUS_TYPE_SESSION, NULL, NULL);
  if (c->bus)
    c->metadata_subscription = g_dbus_connection_signal_subscribe (c->bus, "org.gtk.vfs.Metadata",
        "org.gtk.vfs.Metadata", "AttributeChanged", "/org/gtk/vfs/metadata", NULL,
        G_DBUS_SIGNAL_FLAGS_NONE, metadata_changed, c, NULL);
  return c->window;
}
