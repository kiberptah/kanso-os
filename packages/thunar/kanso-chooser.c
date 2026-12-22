/* SPDX-License-Identifier: GPL-2.0-or-later
 * Portal-specific controls and request validation for a real ThunarWindow.
 * Navigation, context menus, file operations and previews belong to Thunar.
 */
#include "config.h"
#include "kanso-portal.h"
#include "thunar/thunar-application.h"
#include "thunar/thunar-gio-extensions.h"
#include "thunar/thunar-standard-view.h"
#include "thunar/thunar-util.h"
#include "thunar/thunar-window.h"

#include <exo/exo.h>
#include <libxfce4ui/libxfce4ui.h>
#include <libxfce4util/libxfce4util.h>
#include <glib/gstdio.h>
#include <errno.h>

typedef struct
{
  GDBusMethodInvocation *invocation; /* borrowed until destroy */
  GVariant *options;
  gboolean save, batch, directory, multiple;
  GtkFileFilter *filter;
  GtkWidget *window, *name, *filters, *accept, *message, *allow_edit;
  GPtrArray *choices;
  GDBusConnection *bus;
  guint metadata_subscription;
} Chooser;

static void
message (Chooser *c, const char *text)
{
  gtk_label_set_text (GTK_LABEL (c->message), text);
  gtk_widget_set_visible (c->message, text != NULL && *text != '\0');
}

static ThunarFile *
current (Chooser *c)
{
  return thunar_window_get_current_directory (THUNAR_WINDOW (c->window));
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
  GtkWidget *view = kanso_window_view (c->window);
  return view ? thunar_view_get_selected_files (THUNAR_VIEW (view)) : NULL;
}

static gboolean
is_container (ThunarFile *file)
{
  return thunar_file_is_directory (file) || thunar_file_is_mountable (file)
         || (thunar_file_is_shortcut (file) && !thunar_file_is_in_recent (file));
}

/* Each tab owns the filter used by its model. A search job may outlive
 * the dialog, so model callbacks must never dereference a Chooser. */
gboolean
kanso_chooser_matches (GObject *model, ThunarFile *file)
{
  if (!kanso_chooser_mode)
    return TRUE;
  if (is_container (file))
    return TRUE;
  if (g_object_get_data (model, "kanso-directory"))
    return FALSE;
  GtkFileFilter *filter = g_object_get_data (model, "kanso-filter");
  if (!filter)
    return TRUE;
  GtkFileFilterInfo info = { .contains = GTK_FILE_FILTER_DISPLAY_NAME,
                             .display_name = thunar_file_get_display_name (file) };
  if (gtk_file_filter_get_needed (filter) & GTK_FILE_FILTER_MIME_TYPE)
    {
      info.mime_type = thunar_file_get_content_type (file);
      if (info.mime_type)
        info.contains |= GTK_FILE_FILTER_MIME_TYPE;
    }
  return gtk_file_filter_filter (filter, &info);
}

static void
apply_filter (Chooser *c, ThunarStandardView *view)
{
  GObject *model = G_OBJECT (view->model);
  if (g_object_get_data (model, "kanso-filter") == c->filter)
    return;
  g_object_set_data_full (model, "kanso-filter", c->filter ? g_object_ref (c->filter) : NULL, g_object_unref);
  if (thunar_standard_view_model_get_folder (view->model))
    {
      g_autofree char *query = g_strdup (thunar_standard_view_get_search_query (view));
      thunar_standard_view_set_searching (view, query);
    }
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
  GtkWidget *view = kanso_window_view (c->window);
  if (view)
    apply_filter (c, THUNAR_STANDARD_VIEW (view));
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

enum
{
  RESPONSE_SAVE_AS_NEW = 1,
  RESPONSE_REPLACE = 2,
};

typedef struct
{
  char     *directory;
  char     *name;
  char     *existing_path;
  char     *new_path;
  GStatBuf  original;
} ConflictData;

static void
conflict_data_free (gpointer ptr)
{
  ConflictData *data = ptr;
  if (data == NULL)
    return;
  g_free (data->directory);
  g_free (data->name);
  g_free (data->existing_path);
  g_free (data->new_path);
  g_free (data);
}

static gboolean
file_can_trash (GFile *file)
{
  g_autoptr (GFileInfo) info = g_file_query_info (file,
      G_FILE_ATTRIBUTE_ACCESS_CAN_TRASH, G_FILE_QUERY_INFO_NOFOLLOW_SYMLINKS,
      NULL, NULL);
  return info != NULL
         && g_file_info_get_attribute_boolean (info, G_FILE_ATTRIBUTE_ACCESS_CAN_TRASH);
}

static void
replace_response (GtkDialog *dialog, int response, Chooser *c)
{
  /* Confirm the exact target folder and name shown when the prompt opened,
   * even if the directory contents or selection changed while it was open. */
  ConflictData *data = g_object_steal_data (G_OBJECT (dialog), "conflict");
  gtk_widget_destroy (GTK_WIDGET (dialog));
  if (data == NULL)
    return;

  if (response == RESPONSE_SAVE_AS_NEW)
    {
      g_autofree char *chosen_path = NULL;
      GStatBuf st;
      if (data->new_path != NULL && g_lstat (data->new_path, &st) != 0 && errno == ENOENT)
        chosen_path = g_strdup (data->new_path);
      else
        {
          g_autofree char *next_name = thunar_util_next_available_numbered_name (data->directory, data->name, FALSE);
          if (next_name != NULL)
            chosen_path = g_build_filename (data->directory, next_name, NULL);
        }
      if (chosen_path == NULL)
        {
          message (c, _("Could not create a unique file name in this folder."));
          conflict_data_free (data);
          return;
        }
      g_autoptr (GPtrArray) uris = g_ptr_array_new_with_free_func (g_free);
      g_ptr_array_add (uris, g_filename_to_uri (chosen_path, NULL, NULL));
      conflict_data_free (data);
      finish (c, uris);
      return;
    }

  if (response == RESPONSE_REPLACE)
    {
      /* The caller writes after we return. Refuse a stale confirmation
       * and never return the old URI after a failed Trash operation. */
      if (c->invocation != NULL)
        {
          g_autoptr (GFile) existing = g_file_new_for_path (data->existing_path);
          g_autoptr (GError) err = NULL;
          GStatBuf st;
          if (g_lstat (data->existing_path, &st) != 0
              || data->original.st_dev != st.st_dev || data->original.st_ino != st.st_ino
              || data->original.st_ctim.tv_sec != st.st_ctim.tv_sec
              || data->original.st_ctim.tv_nsec != st.st_ctim.tv_nsec)
            {
              message (c, _("The file changed. Check the destination and try again."));
              conflict_data_free (data);
              return;
            }
          if (!thunar_g_file_trash_for_replace (NULL, existing, NULL, &err))
            {
              message (c, err->message);
              conflict_data_free (data);
              return;
            }
        }
      g_autoptr (GPtrArray) uris = g_ptr_array_new_with_free_func (g_free);
      g_ptr_array_add (uris, g_filename_to_uri (data->existing_path, NULL, NULL));
      conflict_data_free (data);
      finish (c, uris);
      return;
    }

  conflict_data_free (data);
}

static void
save_to_folder (Chooser *c, const char *directory)
{
  g_autoptr (GPtrArray) uris = g_ptr_array_new_with_free_func (g_free);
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
          g_autofree char *new_name = thunar_util_next_available_numbered_name (directory, name, FALSE);
          g_autoptr (GFile) existing = g_file_new_for_path (path);
          gboolean can_trash = file_can_trash (existing);
          g_autofree char *display = g_filename_display_name (path);

          GtkWidget *dialog = gtk_message_dialog_new (GTK_WINDOW (c->window),
               GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT, GTK_MESSAGE_QUESTION,
               GTK_BUTTONS_NONE, _("“%s” already exists."), name);
          if (new_name != NULL && can_trash)
            gtk_message_dialog_format_secondary_text (GTK_MESSAGE_DIALOG (dialog),
                 _("Save as “%s”, or replace “%s” (the existing file will be moved to the Trash)."),
                 new_name, display);
          else if (new_name != NULL)
            gtk_message_dialog_format_secondary_text (GTK_MESSAGE_DIALOG (dialog),
                 _("Trash is unavailable here. Save as “%s” to keep both files."), new_name);
          else if (can_trash)
            gtk_message_dialog_format_secondary_text (GTK_MESSAGE_DIALOG (dialog),
                 _("Replacing “%s” will move the existing file to the Trash."), display);
          else
            gtk_message_dialog_format_secondary_text (GTK_MESSAGE_DIALOG (dialog),
                 _("Trash is unavailable here. Choose a different name for “%s”."), display);

          GtkWidget *cancel_btn = gtk_dialog_add_button (GTK_DIALOG (dialog), _("_Cancel"), GTK_RESPONSE_CANCEL);
          if (can_trash)
            gtk_dialog_add_button (GTK_DIALOG (dialog), _("_Replace"), RESPONSE_REPLACE);

          GtkWidget *default_btn = cancel_btn;
          int default_response = GTK_RESPONSE_CANCEL;
          if (new_name != NULL)
            {
              GtkWidget *save_new_btn = gtk_dialog_add_button (GTK_DIALOG (dialog), _("Save as _New"), RESPONSE_SAVE_AS_NEW);
              g_autofree char *tip = g_strdup_printf (_("Save safely as “%s”"), new_name);
              gtk_widget_set_tooltip_text (save_new_btn, tip);
              gtk_style_context_add_class (gtk_widget_get_style_context (save_new_btn), GTK_STYLE_CLASS_SUGGESTED_ACTION);
              default_btn = save_new_btn;
              default_response = RESPONSE_SAVE_AS_NEW;
            }

          gtk_widget_set_can_default (default_btn, TRUE);
          gtk_dialog_set_default_response (GTK_DIALOG (dialog), default_response);

          ConflictData *data = g_new0 (ConflictData, 1);
          data->directory = g_strdup (directory);
          data->name = g_strdup (name);
          data->existing_path = g_strdup (path);
          data->new_path = new_name != NULL ? g_build_filename (directory, new_name, NULL) : NULL;
          data->original = st;

          g_object_set_data_full (G_OBJECT (dialog), "conflict", data, conflict_data_free);
          g_signal_connect (dialog, "response", G_CALLBACK (replace_response), c);
          gtk_widget_grab_focus (default_btn);
          gtk_widget_show (dialog);
          gtk_widget_grab_focus (default_btn);
          return;
        }
      if (errno != ENOENT)
        {
          message (c, g_strerror (errno));
          return;
        }
    }
  finish (c, uris);
}

static void
save_here (GtkMenuItem *item, GtkWidget *window)
{
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  save_to_folder (c, g_object_get_data (G_OBJECT (item), "kanso-save-directory"));
}

void
kanso_chooser_append_save_here (GtkWidget *origin, GtkMenuShell *menu, ThunarFile *folder)
{
  GtkWidget *window = gtk_widget_get_toplevel (origin);
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  if (!c || (!c->save && !c->batch) || !thunar_file_is_directory (folder))
    return;

  /* Only context menus start with the Open section. The File menu
   * already has commands when Thunar asks for this section. */
  g_autoptr (GList) existing = gtk_container_get_children (GTK_CONTAINER (menu));
  if (existing)
    return;

  /* Pin the clicked folder independently of the listing's selection.
   * A Places shortcut or breadcrumb can point outside the current view. */
  char *directory = local_path (folder);
  if (!directory)
    return;
  GtkWidget *item = xfce_gtk_image_menu_item_new_from_icon_name (
      _("_Save Here"), _("Save in this folder"), NULL, NULL, NULL, "document-save", menu);
  g_object_set_data_full (G_OBJECT (item), "kanso-save-directory", directory, g_free);
  g_signal_connect_object (item, "activate", G_CALLBACK (save_here), window, 0);
  xfce_gtk_menu_append_separator (menu);
}

static void
accept_selection (Chooser *c)
{
  g_autolist (GObject) files = thunar_g_list_copy_deep (selection (c));
  if (current (c) == NULL)
    return;
  if (c->save)
    {
      /* Save targets the currently open folder even when a folder (or multiple
       * items) is selected; only a single selected file redirects to its own
       * directory (e.g. a nested search match or expanded Details row). */
      g_autofree char *selected = (files && !files->next && !is_container (files->data))
          ? local_path (files->data) : NULL;
      g_autofree char *directory = selected ? g_path_get_dirname (selected) : local_path (current (c));
      save_to_folder (c, directory);
      return;
    }
  if (files && files->next && !c->multiple)
    {
      message (c, c->directory ? _("Select one folder.") : _("Select one file."));
      return;
    }
  if (files && !files->next && !c->directory && thunar_file_is_directory (files->data))
    {
      thunar_window_set_current_directory (THUNAR_WINDOW (c->window), files->data);
      return;
    }
  if (c->batch)
    {
      ThunarFile *folder = files ? files->data : current (c);
      g_autofree char *directory = local_path (folder);
      save_to_folder (c, directory);
      return;
    }

  g_autoptr (GPtrArray) uris = g_ptr_array_new_with_free_func (g_free);
  if (files == NULL && c->directory)
    files = g_list_append (NULL, g_object_ref (current (c)));
  if (files == NULL)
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
      gtk_widget_queue_draw (c->window);
    }
}

static void name_edited (Chooser *c);

static void
selection_changed (GtkWidget *view, GParamSpec *pspec, GtkWidget *window)
{
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  if (!c || gtk_widget_in_destruction (window) || view != kanso_window_view (window))
    return;
  GList *files = selection (c);
  if (c->save && files && !files->next && !is_container (files->data))
    {
      const char *basename = thunar_file_get_basename (files->data);
      if (g_utf8_validate (basename, -1, NULL))
        {
          g_signal_handlers_block_by_func (c->name, name_edited, c);
          gtk_entry_set_text (GTK_ENTRY (c->name), basename);
          g_signal_handlers_unblock_by_func (c->name, name_edited, c);
        }
    }
  if (!c->save && !c->directory)
    gtk_widget_set_sensitive (c->accept, files != NULL);
}

/* Use a short timeout to pick the view before GTK draws the folder. Leave
 * the file manager asleep and fall back to preferences if it cannot reply. */
GType
kanso_chooser_open_view (GtkWidget *window, ThunarFile *directory)
{
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  if (!c || !c->bus)
    return G_TYPE_INVALID;

  g_autofree char *uri = thunar_file_dup_uri (directory);
  g_autoptr (GVariant) reply = g_dbus_connection_call_sync (
      c->bus, "org.xfce.Thunar", "/org/xfce/FileManager", "org.xfce.Thunar", "GetFolderView",
      g_variant_new ("(s)", uri), G_VARIANT_TYPE ("(s)"), G_DBUS_CALL_FLAGS_NO_AUTO_START,
      50, NULL, NULL);
  if (!reply)
    return G_TYPE_INVALID;

  const char *name;
  g_variant_get (reply, "(&s)", &name);
  return g_type_from_name (name);
}

static void
disable_typeahead (GtkWidget *widget)
{
  if (GTK_IS_TREE_VIEW (widget))
    gtk_tree_view_set_enable_search (GTK_TREE_VIEW (widget), FALSE);
  else if (EXO_IS_ICON_VIEW (widget))
    exo_icon_view_set_enable_search (EXO_ICON_VIEW (widget), FALSE);
}

static void
focus_changed (GtkWindow *window, GtkWidget *focus, Chooser *c)
{
  if (c->save && focus != NULL)
    disable_typeahead (focus);
}

void
kanso_chooser_prepare_view (GtkWidget *window, GtkWidget *view)
{
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  GObject *model = G_OBJECT (THUNAR_STANDARD_VIEW (view)->model);
  g_object_set_data (model, "kanso-directory", GINT_TO_POINTER (c->directory));
  g_object_set_data (model, "kanso-save", GINT_TO_POINTER (c->save));
  if (c->save)
    disable_typeahead (gtk_bin_get_child (GTK_BIN (view)));
  apply_filter (c, THUNAR_STANDARD_VIEW (view));
  g_signal_connect_object (view, "notify::selected-files", G_CALLBACK (selection_changed), window, 0);
}

void
kanso_chooser_switch_view (GtkWidget *window, GtkWidget *view)
{
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  apply_filter (c, THUNAR_STANDARD_VIEW (view));
  selection_changed (view, NULL, window);
}

/* Only direct activation in the file list is a portal response. Explicit
 * Open With and other context menu actions keep their normal semantics. */
gboolean
kanso_chooser_activate (GtkWidget *window)
{
  Chooser *c = g_object_get_data (G_OBJECT (window), "kanso-chooser");
  if (!c)
    return FALSE;
  GList *files = selection (c);
  if (!files)
    return TRUE;
  if (!files->next)
    {
      ThunarFile *file = files->data;
      if (is_container (file))
        return FALSE;
    }
  accept_selection (c);
  return TRUE;
}

/* A typed path or a bookmark can resolve to a file after mounting.
 * Select it in its own folder without running it or granting access. */
gboolean
kanso_chooser_reveal (GtkWidget *origin, ThunarFile *file, GError **error)
{
  if (!kanso_chooser_mode || !origin)
    return FALSE;
  GtkWidget *window = gtk_widget_get_toplevel (origin);
  if (!g_object_get_data (G_OBJECT (window), "kanso-chooser"))
    return FALSE;
  ThunarFile *parent = thunar_file_get_parent (file, error);
  if (parent)
    {
      GList files = { thunar_file_get_file (file), NULL, NULL };
      thunar_window_set_current_directory (THUNAR_WINDOW (window), parent);
      thunar_window_show_and_select_files (THUNAR_WINDOW (window), &files);
      g_object_unref (parent);
    }
  return TRUE;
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
      thunar_window_set_current_directory (THUNAR_WINDOW (c->window), file);
      g_object_unref (file);
    }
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
select_name_stem (Chooser *c)
{
  const char *name = gtk_entry_get_text (GTK_ENTRY (c->name));
  const char *ext = thunar_util_str_get_extension (name);
  gtk_editable_select_region (GTK_EDITABLE (c->name), 0,
                              ext ? g_utf8_pointer_to_offset (name, ext) : -1);
}

static gboolean
is_filename_typing_key (const GdkEventKey *event)
{
  guint32 ch = gdk_keyval_to_unicode (event->keyval);
  if (ch != 0)
    return !g_unichar_iscntrl (ch) && !g_unichar_isspace (ch) && ch != '/';
  return event->keyval >= GDK_KEY_dead_grave && event->keyval <= GDK_KEY_dead_greek;
}

static gboolean
key_pressed (GtkWidget *window, GdkEventKey *event, Chooser *c)
{
  guint mods = event->state & gtk_accelerator_get_default_mod_mask ();
  if (c->save && !mods && (event->keyval == GDK_KEY_Return || event->keyval == GDK_KEY_KP_Enter))
    {
      /* Navigation focuses the listing, which consumes Return even with no
       * selection. Leave selected rows and editing widgets to Thunar. */
      GtkWidget *view = kanso_window_view (window);
      if (view && gtk_widget_is_focus (gtk_bin_get_child (GTK_BIN (view))) && !selection (c))
        {
          accept_selection (c);
          return TRUE;
        }
    }
  if (event->keyval == GDK_KEY_Escape && !mods)
    {
      GtkWidget *focus = gtk_window_get_focus (GTK_WINDOW (window));
      if (thunar_window_action_cancel_search (THUNAR_WINDOW (window)))
        return TRUE;
      if (GTK_IS_EDITABLE (focus) && focus != c->name)
        return FALSE;
      gtk_widget_destroy (window);
      return TRUE;
    }
  if (mods == (GDK_CONTROL_MASK | GDK_SHIFT_MASK) && gdk_keyval_to_lower (event->keyval) == GDK_KEY_n)
    {
      new_folder (c);
      return TRUE;
    }
  if (c->save && (mods & ~GDK_SHIFT_MASK) == 0 && is_filename_typing_key (event))
    {
      /* In Save dialogs, typing outside editable controls edits the filename
       * instead of starting GTK/Exo type-ahead search; Search uses Ctrl+F or
       * the toolbar toggle just like Thunar itself. */
      GtkWidget *focus = gtk_window_get_focus (GTK_WINDOW (window));
      if (focus == NULL || (!GTK_IS_EDITABLE (focus) && !GTK_IS_TEXT_VIEW (focus)))
        {
          gtk_widget_grab_focus (c->name);
          select_name_stem (c);
          gtk_window_propagate_key_event (GTK_WINDOW (window), event);
          return TRUE;
        }
    }
  return FALSE;
}

static void
name_edited (Chooser *c)
{
  GtkWidget *view = kanso_window_view (c->window);
  if (view && selection (c))
    THUNAR_STANDARD_VIEW_GET_CLASS (view)->unselect_all (THUNAR_STANDARD_VIEW (view));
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
      thunar_window_set_current_directory (THUNAR_WINDOW (c->window), initial);
      g_object_unref (initial);
      /* GTK3 can suggest an existing file for a single Open request.
       * Select only a direct child of the starting folder. Never activate it. */
      if (!c->save && !c->directory && !c->multiple
          && g_variant_lookup (c->options, "current_file", "^&ay", &file)
          && g_path_is_absolute (file) && g_file_test (file, G_FILE_TEST_IS_REGULAR))
        {
          g_autoptr (GFile) target = g_file_new_for_path (file);
          if (g_file_has_parent (target, dir))
            {
              GList files = { target, NULL, NULL };
              thunar_window_show_and_select_files (THUNAR_WINDOW (c->window), &files);
            }
        }
    }
  if (!current (c))
    open_path (c, g_get_home_dir ());
  if (c->save)
    gtk_widget_grab_focus (c->name);
  if (c->save && name)
    select_name_stem (c);
}

static void
chooser_destroyed (Chooser *c)
{
  if (c->metadata_subscription)
    g_dbus_connection_signal_unsubscribe (c->bus, c->metadata_subscription);
}

static void
chooser_free (gpointer data)
{
  Chooser *c = data;
  g_clear_object (&c->bus);
  g_clear_object (&c->filter);
  g_variant_unref (c->options);
  g_ptr_array_unref (c->choices);
  g_free (c);
}

GtkWidget *
kanso_chooser_new (const char *method, const char *title, GVariant *options,
                   GDBusMethodInvocation *invocation)
{
  /* GtkApplication can ask the broker for desktop settings at startup.
   * Register only after the backend has its name and a request arrived. */
  if (!g_application_get_default ())
    {
      g_autoptr (GError) error = NULL;
      ThunarApplication *application = thunar_application_get ();
      g_application_set_flags (G_APPLICATION (application), G_APPLICATION_NON_UNIQUE);
      if (!g_application_register (G_APPLICATION (application), NULL, &error))
        {
          g_printerr ("Cannot start the file chooser: %s\n", error->message);
          g_object_unref (application);
          return NULL;
        }
    }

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

  ThunarApplication *app = THUNAR_APPLICATION (g_application_get_default ());
  c->window = g_object_new (THUNAR_TYPE_WINDOW, NULL);
  g_object_set_data_full (G_OBJECT (c->window), "kanso-chooser", c, chooser_free);
  if (thunar_application_accel_map_init (app))
    thunar_window_reconnect_accelerators (THUNAR_WINDOW (c->window));
  thunar_application_take_window (app, GTK_WINDOW (c->window));
  GtkWidget *actions = footer (c);
  kanso_window_setup (c->window, actions);
  gtk_widget_show_all (actions);
  gtk_widget_hide (c->message);
  gtk_window_set_title (GTK_WINDOW (c->window), *title ? title : c->save ? _("Save As") : c->directory ? _("Select Folder") : _("Open"));
  gtk_window_set_type_hint (GTK_WINDOW (c->window), GDK_WINDOW_TYPE_HINT_DIALOG);
  gtk_window_set_default_size (GTK_WINDOW (c->window), 920, 660);
  gtk_window_set_default (GTK_WINDOW (c->window), c->accept);
  g_signal_connect (c->window, "key-press-event", G_CALLBACK (key_pressed), c);
  if (c->save)
    g_signal_connect (c->window, "set-focus", G_CALLBACK (focus_changed), c);
  g_signal_connect_swapped (c->window, "destroy", G_CALLBACK (chooser_destroyed), c);
  c->bus = g_bus_get_sync (G_BUS_TYPE_SESSION, NULL, NULL);
  initial_location (c);
  if (c->bus)
    c->metadata_subscription = g_dbus_connection_signal_subscribe (c->bus, "org.gtk.vfs.Metadata",
        "org.gtk.vfs.Metadata", "AttributeChanged", "/org/gtk/vfs/metadata", NULL,
        G_DBUS_SIGNAL_FLAGS_NONE, metadata_changed, c, NULL);
  return c->window;
}
