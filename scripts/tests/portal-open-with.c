/* Build against makepkg's patched GTK backend. See the package SPEC.md. */
#include "appchooserdialog.c"

static void settle (void)
{
  for (int i = 0; i < 24; i++) {
    while (gtk_events_pending ()) gtk_main_iteration ();
    g_usleep (10000);
  }
}

int main (int argc, char **argv)
{
  gtk_init (&argc, &argv);
  const char *apps[] = {"org.xfce.mousepad", "org.pwmt.zathura", "firefox", "foot", "thunar", NULL};
  const char *file = "Quarterly financial report for a very long file name that exceeds the window width 2026.pdf";
  AppChooserDialog *dialog = app_chooser_dialog_new (apps, apps[1], "application/pdf", file);
  GtkWidget *window = GTK_WIDGET (dialog);
  gtk_widget_show (window);
  settle ();

  int width = gtk_widget_get_allocated_width (window);
  int height = gtk_widget_get_allocated_height (window);
  GtkListBox *list = GTK_LIST_BOX (dialog->list);
  GtkListBoxRow *first = gtk_list_box_get_row_at_index (list, 0);
  g_assert_cmpstr (gtk_label_get_text (GTK_LABEL (dialog->heading)), ==, file);
  g_assert_cmpint (gtk_label_get_ellipsize (GTK_LABEL (dialog->heading)), ==, PANGO_ELLIPSIZE_MIDDLE);
  g_assert_true (gtk_widget_get_sensitive (dialog->open_button));
  g_assert_true (dialog->selected_row == GTK_WIDGET (gtk_list_box_get_row_at_index (list, 1)));
  g_assert_cmpint (gtk_widget_get_allocated_height (dialog->scrolled_window), >=,
                   gtk_widget_get_allocated_height (dialog->list));

  gtk_list_box_unselect_all (list);
  g_assert_false (gtk_widget_get_sensitive (dialog->open_button));
  gtk_list_box_select_row (list, first);
  gtk_widget_grab_focus (GTK_WIDGET (first));
  gtk_window_set_focus_visible (GTK_WINDOW (window), TRUE);
  settle ();
  g_assert_cmpint (gtk_widget_get_allocated_width (window), ==, width);
  g_assert_cmpint (gtk_widget_get_allocated_height (window), ==, height);
  gtk_widget_activate (dialog->more_row);
  settle ();
  g_assert_false (gtk_widget_get_visible (dialog->more_row));
  g_assert_nonnull (gtk_list_box_get_row_at_index (list, 5));
  g_assert_true (dialog->selected_row == GTK_WIDGET (first));
  g_assert_cmpint (gtk_widget_get_allocated_width (window), ==, width);
  g_assert_cmpint (gtk_widget_get_allocated_height (window), ==, height);
  gtk_button_clicked (GTK_BUTTON (dialog->open_button));
  g_assert_cmpstr (g_app_info_get_id (app_chooser_dialog_get_info (dialog)), ==, "org.xfce.mousepad.desktop");
  gtk_widget_destroy (window);

  const char *none[] = {NULL};
  AppChooserDialog *empty = app_chooser_dialog_new (none, NULL, "image/x-aseprite", "sprite.aseprite");
  GtkWidget *empty_window = GTK_WIDGET (empty);
  gtk_widget_show (empty_window);
  settle ();
  g_assert_cmpstr (gtk_stack_get_visible_child_name (GTK_STACK (empty->stack)), ==, "empty");
  g_assert_true (gtk_widget_get_visible (empty->heading));
  g_assert_cmpstr (gtk_label_get_text (GTK_LABEL (empty->heading)), ==, "sprite.aseprite");
  g_assert_false (gtk_widget_get_sensitive (empty->open_button));
  g_assert_true (gtk_widget_has_default (empty->cancel_button));
  g_assert_nonnull (strstr (gtk_label_get_text (GTK_LABEL (empty->empty_label)), "image/x-aseprite"));
  g_assert_null (strstr (gtk_label_get_text (GTK_LABEL (empty->empty_label)), "Software"));
  gtk_button_clicked (GTK_BUTTON (empty->cancel_button));
  g_assert_null (app_chooser_dialog_get_info (empty));
  gtk_widget_destroy (empty_window);
  return 0;
}
