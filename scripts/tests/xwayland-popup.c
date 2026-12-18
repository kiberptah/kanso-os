// Reproduce SWELL's normal-window to override-redirect transition before map.
#include <X11/Xlib.h>
#include <stdio.h>
#include <unistd.h>

// Steam desktop toasts have an inset browser child. A stale relative delta
// after pointer enter can put the next click on the outer window instead.
static int check_toast_input(Display *display)
{
    Window root = DefaultRootWindow(display);
    int x = DisplayWidth(display, DefaultScreen(display)) - 283;
    int y = DisplayHeight(display, DefaultScreen(display)) - 70;
    Window source = XCreateSimpleWindow(display, root, 100, 100, 500, 350, 0, 0, 0);
    Window toast = XCreateSimpleWindow(display, root, x, y, 283, 70, 0, 0, 0);
    Window child = XCreateSimpleWindow(display, toast, 4, 4, 275, 62, 0, 0, 0);
    XSetWindowAttributes attrs = {.override_redirect = True};
    XChangeWindowAttributes(display, source, CWOverrideRedirect, &attrs);
    XChangeWindowAttributes(display, toast, CWOverrideRedirect, &attrs);
    XSelectInput(display, source, EnterWindowMask);
    XSelectInput(display, toast, ButtonPressMask | ButtonReleaseMask);
    XSelectInput(display, child, EnterWindowMask | ButtonPressMask | ButtonReleaseMask);
    XMapRaised(display, source);
    XMapWindow(display, child);
    XMapRaised(display, toast);
    XSync(display, False);
    printf("%d %d\n", x + 100, y + 42);
    fflush(stdout);

    XEvent event;
    XWindowEvent(display, source, EnterWindowMask, &event);
    puts("source");
    fflush(stdout);
    XWindowEvent(display, child, EnterWindowMask, &event);
    if (event.xcrossing.x != 96 || event.xcrossing.y != 38)
    {
        fprintf(stderr, "Incorrect toast entry at (%d,%d)\n", event.xcrossing.x, event.xcrossing.y);
        return 1;
    }

    for (unsigned int button = 1; button <= 3; ++button)
    {
        for (int press = 1; press >= 0; --press)
        {
            XMaskEvent(display, ButtonPressMask | ButtonReleaseMask, &event);
            if (event.type != (press ? ButtonPress : ButtonRelease) ||
                event.xbutton.button != button || event.xbutton.window != child ||
                event.xbutton.x != 96 || event.xbutton.y != 38)
            {
                fprintf(stderr, "Button %u landed on %s at (%d,%d), expected child (96,38)\n",
                    event.xbutton.button, event.xbutton.window == child ? "child" : "outer window",
                    event.xbutton.x, event.xbutton.y);
                return 1;
            }
        }
    }
    return 0;
}

int main(void)
{
    Display *display = XOpenDisplay(NULL);
    if (!display)
    {
        fprintf(stderr, "Cannot open the headless Xwayland display\n");
        return 2;
    }

    for (int i = 0; i < 5; ++i)
    {
        int x = 248 + 47 * i, y = 55 + i;
        Window menu = XCreateSimpleWindow(display, DefaultRootWindow(display),
            x, y, 437, 536, 0, 0, 0);
        XSetWindowAttributes attrs = {.override_redirect = True};
        XChangeWindowAttributes(display, menu, CWOverrideRedirect, &attrs);
        XMapRaised(display, menu);
        XSync(display, False);

        // A server round trip alone does not drain Wayfire's idle transactions.
        for (int tick = 0; tick < 20; ++tick)
        {
            usleep(10000);
            XWindowAttributes actual;
            if (!XGetWindowAttributes(display, menu, &actual) || actual.map_state != IsViewable)
            {
                fprintf(stderr, "Popup is not viewable\n");
                return 1;
            }
            if (actual.x != x || actual.y != y)
            {
                fprintf(stderr, "Expected popup at (%d,%d), got (%d,%d)\n",
                    x, y, actual.x, actual.y);
                return 1;
            }
        }

        XDestroyWindow(display, menu);
        XSync(display, False);
    }

    int result = check_toast_input(display);
    XCloseDisplay(display);
    return result;
}
