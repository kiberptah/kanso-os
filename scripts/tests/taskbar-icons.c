/* Run under scripts/run-isolated-session.py with GTK Broadway.
 * Link against the patched libsfwbar and gtk+-3.0. */
#include <gtk/gtk.h>

void scanner_init(void);
void app_info_init(void);
GtkWidget *scale_image_new_application(void);
void taskbar_item_set_image(GtkWidget *, gchar *);

static guint render(gchar *id)
{
    GtkWidget *window = gtk_offscreen_window_new();
    GtkWidget *icon = scale_image_new_application();
    gtk_widget_set_size_request(icon, 48, 48);
    gtk_container_add(GTK_CONTAINER(window), icon);
    taskbar_item_set_image(icon, id);
    gtk_widget_show_all(window);
    cairo_surface_t *surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, 48, 48);
    cairo_t *cr = cairo_create(surface);
    gtk_widget_draw(icon, cr);
    cairo_surface_flush(surface);
    guint hash = 0;
    const guchar *pixels = cairo_image_surface_get_data(surface);
    for (int i = 0; i < 48 * 48 * 4; ++i)
        hash = hash * 33 + pixels[i];
    cairo_destroy(cr);
    cairo_surface_destroy(surface);
    gtk_widget_destroy(window);
    return hash;
}

int main(int argc, char **argv)
{
    gtk_init(&argc, &argv);
    scanner_init();
    app_info_init();
    const char *themes[] = {"Kanso-Dark", "Kanso-Light"};
    for (unsigned i = 0; i < G_N_ELEMENTS(themes); ++i) {
        g_object_set(gtk_settings_get_default(), "gtk-icon-theme-name", themes[i], NULL);
        guint generic = render("unknown");
        g_assert_cmpuint(generic, !=, 0);
        g_assert_cmpuint(render("application-x-executable"), !=, generic);
        g_assert_cmpuint(render(NULL), ==, generic);
        g_assert_cmpuint(render(""), ==, generic);
        g_assert_cmpuint(render("kanso-nonexistent-90321"), ==, generic);
        g_assert_cmpuint(render("firefox"), !=, generic);
        g_assert_cmpuint(render("kanso-test-path-90321"), ==, render("firefox"));
        g_assert_cmpuint(render("sfwbar"), !=, generic);
        g_print("%s passed\n", themes[i]);
    }
}
