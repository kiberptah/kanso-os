// Reproduce embedded X11 plugin windows (created on root, then reparented into
// a host top-level window) calling XSetInputFocus() on themselves.
//
// Phase 1: Map host, create plugin on root, reparent plugin into host, focus
//          plugin, and verify _NET_ACTIVE_WINDOW stays on host (not plugin).
// Phase 2: Wait for caller to deactivate and reactivate host via Wayfire
//          workspace switch (SIGUSR1), then verify host receives a real
//          non-NotifyInferior FocusIn event (the exact event GDK requires to
//          clear REAPER/SWELL's s_app_deactivated flag).
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static volatile sig_atomic_t g_refocus_done = 0;

static void handle_sigusr1(int sig)
{
    (void)sig;
    g_refocus_done = 1;
}

static Window get_net_active_window(Display *display, Atom net_active_window)
{
    Atom actual_type = None;
    int actual_format = 0;
    unsigned long nitems = 0;
    unsigned long bytes_after = 0;
    unsigned char *prop = NULL;
    Window active = None;

    if (XGetWindowProperty(display, DefaultRootWindow(display), net_active_window,
            0, 1, False, XA_WINDOW, &actual_type, &actual_format, &nitems,
            &bytes_after, &prop) == Success && prop)
    {
        if (actual_format == 32 && nitems >= 1)
        {
            active = *(Window *)prop;
        }
        XFree(prop);
    }

    return active;
}

static bool drain_focus_in(Display *display, Window host, bool *saw_real_focus_in,
    bool *saw_inferior_focus_in)
{
    bool any = false;
    while (XPending(display) > 0)
    {
        XEvent ev;
        XNextEvent(display, &ev);
        if (ev.type == FocusIn && ev.xfocus.window == host)
        {
            any = true;
            if (ev.xfocus.detail == NotifyInferior)
            {
                if (saw_inferior_focus_in)
                {
                    *saw_inferior_focus_in = true;
                }
            } else if (ev.xfocus.detail != NotifyPointer)
            {
                if (saw_real_focus_in)
                {
                    *saw_real_focus_in = true;
                }
            }
        }
    }
    return any;
}

int main(int argc, char **argv)
{
    const char *ready_file = argc > 1 ? argv[1] : NULL;
    signal(SIGUSR1, handle_sigusr1);

    Display *dpy_host = XOpenDisplay(NULL);
    Display *dpy_plugin = XOpenDisplay(NULL);
    if (!dpy_host || !dpy_plugin)
    {
        fprintf(stderr, "Cannot open headless Xwayland display\n");
        return 2;
    }

    Window root = DefaultRootWindow(dpy_host);
    Atom net_active_window = XInternAtom(dpy_host, "_NET_ACTIVE_WINDOW", False);

    Window host = XCreateSimpleWindow(dpy_host, root, 100, 100, 480, 320, 0, 0, 0);
    XStoreName(dpy_host, host, "Embedded Focus Host");
    XSelectInput(dpy_host, host, FocusChangeMask | StructureNotifyMask);
    XMapRaised(dpy_host, host);
    XSync(dpy_host, False);

    // Wait for host to become the active top-level window.
    bool host_focused = false;
    for (int tick = 0; tick < 100; ++tick)
    {
        drain_focus_in(dpy_host, host, &host_focused, NULL);
        if (host_focused && get_net_active_window(dpy_host, net_active_window) == host)
        {
            break;
        }
        usleep(20000);
    }

    if (!host_focused || get_net_active_window(dpy_host, net_active_window) != host)
    {
        fprintf(stderr, "Host window did not receive initial focus (active=0x%lx, host=0x%lx)\n",
            (unsigned long)get_net_active_window(dpy_host, net_active_window),
            (unsigned long)host);
        return 1;
    }

    // Mimic CLAP/VST/JUCE plugin UI: create on root first, sync so XWM sees
    // CreateNotify, then reparent into the host window and map.
    Window plugin = XCreateSimpleWindow(dpy_plugin, root, 0, 0, 300, 200, 0, 0, 0);
    XSync(dpy_plugin, False);
    usleep(50000);

    XReparentWindow(dpy_plugin, plugin, host, 20, 20);
    XMapWindow(dpy_plugin, plugin);
    XSync(dpy_plugin, False);
    usleep(50000);

    // Clicking inside the embedded plugin calls XSetInputFocus(plugin).
    XSetInputFocus(dpy_plugin, plugin, RevertToParent, CurrentTime);
    XSync(dpy_plugin, False);
    usleep(100000);

    Window active_after_plugin_focus = get_net_active_window(dpy_host, net_active_window);
    if (active_after_plugin_focus != host)
    {
        fprintf(stderr,
            "FAIL: _NET_ACTIVE_WINDOW hijacked by embedded window (expected host=0x%lx, got 0x%lx, plugin=0x%lx)\n",
            (unsigned long)host,
            (unsigned long)active_after_plugin_focus,
            (unsigned long)plugin);
        return 1;
    }

    // Drain any pre-switch events before signaling harness to switch focus away and back.
    drain_focus_in(dpy_host, host, NULL, NULL);

    if (ready_file)
    {
        FILE *fp = fopen(ready_file, "w");
        if (!fp)
        {
            perror("fopen ready_file");
            return 2;
        }
        fprintf(fp, "0x%lx\n", (unsigned long)host);
        fclose(fp);

        for (int tick = 0; tick < 200 && !g_refocus_done; ++tick)
        {
            usleep(20000);
        }
        if (!g_refocus_done)
        {
            fprintf(stderr, "Timed out waiting for SIGUSR1 after focus cycle\n");
            return 2;
        }

        bool saw_real_focus_in = false;
        bool saw_inferior_focus_in = false;
        for (int tick = 0; tick < 50; ++tick)
        {
            drain_focus_in(dpy_host, host, &saw_real_focus_in, &saw_inferior_focus_in);
            if (saw_real_focus_in)
            {
                break;
            }
            usleep(20000);
        }

        if (!saw_real_focus_in)
        {
            fprintf(stderr,
                "FAIL: Host did not receive a real FocusIn after focus cycle (saw_inferior=%d, active=0x%lx)\n",
                saw_inferior_focus_in ? 1 : 0,
                (unsigned long)get_net_active_window(dpy_host, net_active_window));
            return 1;
        }
    }

    XDestroyWindow(dpy_plugin, plugin);
    XDestroyWindow(dpy_host, host);
    XSync(dpy_plugin, False);
    XSync(dpy_host, False);
    XCloseDisplay(dpy_plugin);
    XCloseDisplay(dpy_host);
    return 0;
}
