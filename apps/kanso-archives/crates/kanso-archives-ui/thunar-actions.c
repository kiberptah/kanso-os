// Local selections only. Pass filenames as individual argv values to the UI.
#include <thunarx/thunarx.h>

typedef GObject KansoArchives;
typedef GObjectClass KansoArchivesClass;
static void menu_init(ThunarxMenuProviderIface *iface);
THUNARX_DEFINE_TYPE_WITH_CODE(KansoArchives, kanso_archives, G_TYPE_OBJECT,
    THUNARX_IMPLEMENT_INTERFACE(THUNARX_TYPE_MENU_PROVIDER, menu_init))

static void kanso_archives_init(KansoArchives *self) { (void)self; }
static void kanso_archives_class_init(KansoArchivesClass *klass) { (void)klass; }

static void launch(ThunarxMenuItem *item, gpointer data) {
    (void)item;
    g_autoptr(GError) error = NULL;
    if (!g_spawn_async(NULL, data, NULL, G_SPAWN_DEFAULT, NULL, NULL, NULL, &error))
        g_warning("Cannot launch Kanso Archives: %s", error->message);
}

static ThunarxMenuItem *action(GPtrArray *paths, const char *mode, const char *label) {
    g_autofree char *id = g_strconcat("KansoArchives::", mode, NULL);
    ThunarxMenuItem *item = thunarx_menu_item_new(id, label, label, "package-x-generic");
    char **argv = g_new0(char *, paths->len + 4);
    argv[0] = g_strdup("/usr/bin/kanso-archives");
    guint offset = 1;
    if (strcmp(mode, "browse") != 0) {
        argv[offset++] = g_strdup(mode);
        argv[offset++] = g_path_get_dirname(paths->pdata[0]);
    }
    for (guint i = 0; i < paths->len; ++i)
        argv[i + offset] = g_strdup(paths->pdata[i]);
    g_object_set_data_full(G_OBJECT(item), "argv", argv, (GDestroyNotify)g_strfreev);
    g_signal_connect(item, "activate", G_CALLBACK(launch), argv);
    return item;
}

static GList *items(ThunarxMenuProvider *provider, GtkWidget *window, GList *files) {
    (void)provider;
    (void)window;
    if (!files) return NULL;
    g_autoptr(GPtrArray) paths = g_ptr_array_new_with_free_func(g_free);
    g_autoptr(GRegex) suffix = g_regex_new(
        "\\.(tar\\.(gz|bz2|xz|zst)|(zip|7z)(\\.[0-9]{3,5})?|(part[0-9]+\\.)?rar|[rz][0-9]{2,4}|tar|tgz|tbz2|txz|gz|bz2|xz|zst|iso)$",
        G_REGEX_CASELESS, 0, NULL);
    gboolean archives = TRUE;
    for (; files; files = files->next) {
        g_autoptr(GFile) file = thunarx_file_info_get_location(files->data);
        char *path = g_file_get_path(file);
        if (!path) return NULL;
        g_ptr_array_add(paths, path);
        if (thunarx_file_info_is_directory(files->data) ||
            !g_utf8_validate(path, -1, NULL) || !g_regex_match(suffix, path, 0, NULL))
            archives = FALSE;
    }
    GList *result = g_list_append(NULL, action(paths, "--quick-zip", "Compress to ZIP"));
    if (archives) {
        if (paths->len == 1)
            result = g_list_append(result, action(paths, "browse", "Browse Archive"));
        g_autofree char *base = g_path_get_basename(paths->pdata[0]);
        g_autofree char *stem = g_regex_replace_literal(suffix, base, -1, 0, "", 0, NULL);
        if (!*stem || !strcmp(stem, ".") || !strcmp(stem, "..")) {
            g_free(stem);
            stem = g_strdup("Archive");
        }
        g_auto(GStrv) segments = g_strsplit(stem, "_", -1);
        g_autofree char *escaped = g_strjoinv("__", segments);
        g_autofree char *label = paths->len == 1 ? g_strdup_printf("Extract to “%s/”", escaped)
                                               : g_strdup("Extract to Named Folders");
        result = g_list_append(result, action(paths, "--quick-extract", label));
        result = g_list_append(result, action(paths, "--quick-test", "Test Archive"));
    }
    return result;
}

static void menu_init(ThunarxMenuProviderIface *iface) { iface->get_file_menu_items = items; }
static GType types[1];
G_MODULE_EXPORT void thunar_extension_initialize(ThunarxProviderPlugin *plugin) {
    kanso_archives_register_type(plugin);
    types[0] = kanso_archives_get_type();
}
G_MODULE_EXPORT void thunar_extension_shutdown(void) {}
G_MODULE_EXPORT void thunar_extension_list_types(const GType **list, gint *n) {
    *list = types;
    *n = G_N_ELEMENTS(types);
}
