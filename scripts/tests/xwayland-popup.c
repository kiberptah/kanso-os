// Reproduce SWELL's normal-window to override-redirect transition before map.
#include <X11/Xlib.h>
#include <stdio.h>
#include <unistd.h>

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

    XCloseDisplay(display);
    return 0;
}
