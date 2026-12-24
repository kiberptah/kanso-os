// An Xdnd target that reads the URI list asynchronously, like Aseprite.
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
    Display *d = XOpenDisplay(NULL);
    if (!d) return 1;
    Window w = XCreateSimpleWindow(d, DefaultRootWindow(d), 0, 0, 300, 300, 0, 0, 0);
    XStoreName(d, w, "Xdnd target");
    unsigned long version = 5;
    XChangeProperty(d, w, XInternAtom(d, "XdndAware", False), XA_ATOM, 32,
                    PropModeReplace, (unsigned char *)&version, 1);
    XMapWindow(d, w);
    Atom selection = XInternAtom(d, "XdndSelection", False);
    Atom uri = XInternAtom(d, "text/uri-list", False);
    Atom copy = XInternAtom(d, "XdndActionCopy", False);
    bool dropped = false, left = false;
    Window source = None;
    for (;;) {
        XEvent e;
        XNextEvent(d, &e);
        XClientMessageEvent *msg = &e.xclient;
        XEvent reply = {.xclient = {.type = ClientMessage, .format = 32,
                                    .data.l = {w, 1, 0, 0, copy}}};
        if (e.type == SelectionNotify && dropped) {
            Atom type;
            int format;
            unsigned long n, remaining;
            unsigned char *bytes = NULL;
            if (e.xselection.property != selection ||
                XGetWindowProperty(d, w, selection, 0, 256, True, uri, &type, &format,
                                   &n, &remaining, &bytes) != Success ||
                type != uri || format != 8 || remaining || !bytes ||
                strcmp((char *)bytes, "file:///tmp/drop%20test.aseprite\r\n") != 0)
                return 2;
            XFree(bytes);
            reply.xclient.window = source;
            reply.xclient.message_type = XInternAtom(d, "XdndFinished", False);
            reply.xclient.data.l[2] = copy;
            reply.xclient.data.l[4] = 0;
            XSendEvent(d, source, False, NoEventMask, &reply);
            XSync(d, False);
            return left ? 0 : 3;
        }
        if (e.type != ClientMessage) continue;
        if (msg->message_type == XInternAtom(d, "XdndEnter", False)) {
            source = msg->data.l[0];
        } else if (msg->message_type == XInternAtom(d, "XdndPosition", False)) {
            reply.xclient.window = source;
            reply.xclient.message_type = XInternAtom(d, "XdndStatus", False);
            XSendEvent(d, source, False, NoEventMask, &reply);
        } else if (msg->message_type == XInternAtom(d, "XdndLeave", False)) {
            if (dropped) {
                fprintf(stderr, "Unexpected XdndLeave between XdndDrop and SelectionNotify\n");
                return 4;
            }
            left = true;
        } else if (msg->message_type == XInternAtom(d, "XdndDrop", False)) {
            dropped = true;
            XConvertSelection(d, selection, uri, selection, w, msg->data.l[2]);
        }
    }
}
