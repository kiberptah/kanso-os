PKGS = wayland-client libswscale libavutil json-c libpng
XMLDIR = $(shell pkg-config --variable=pkgdatadir wayland-protocols)/staging
PROTOCOLS = ext-foreign-toplevel-list ext-image-capture-source ext-image-copy-capture
HEADERS = $(PROTOCOLS:%=build/%-v1.h)
SOURCES = $(PROTOCOLS:%=build/%-v1.c)
CFLAGS ?= -O2

kanso-media-capture: capture.c sources.c capture.h $(HEADERS) $(SOURCES)
	$(CC) $(CPPFLAGS) $(CFLAGS) -std=c11 -Wall -Wextra -Wno-unused-parameter -Ibuild \
		$(shell pkg-config --cflags $(PKGS)) -o $@ $(filter %.c,$^) \
		$(LDFLAGS) $(shell pkg-config --libs $(PKGS))

build/%-v1.h:
	mkdir -p build
	wayland-scanner client-header $(XMLDIR)/$*/$*-v1.xml $@

build/%-v1.c:
	mkdir -p build
	wayland-scanner private-code $(XMLDIR)/$*/$*-v1.xml $@

.PHONY: check
check: kanso-media-capture
	../../../scripts/run-isolated-session.py -- env PYTHONPATH=$(abspath ../../..) python3 test_capture.py
