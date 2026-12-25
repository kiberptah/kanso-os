PKGS = libavcodec libavformat libdrm libdrm_amdgpu gbm epoxy libva wayland-client libswscale libavutil json-c libpng
XMLDIR = $(shell pkg-config --variable=pkgdatadir wayland-protocols)/staging
PROTOCOLS = ext-foreign-toplevel-list ext-image-capture-source ext-image-copy-capture
HEADERS = build/kanso-output-v1.h build/linux-dmabuf-v1.h $(PROTOCOLS:%=build/%-v1.h)
SOURCES = build/kanso-output-v1.c build/linux-dmabuf-v1.c $(PROTOCOLS:%=build/%-v1.c)
CFLAGS ?= -O2

kanso-media-capture: capture.c sources.c video.c transfer.c transfer.h capture.h video.h $(HEADERS) $(SOURCES)
	$(CC) $(CPPFLAGS) $(CFLAGS) -std=c11 -Wall -Wextra -Wno-unused-parameter -Ibuild \
		$(shell pkg-config --cflags $(PKGS)) -o $@ $(filter %.c,$^) \
		$(LDFLAGS) $(shell pkg-config --libs $(PKGS))

build/%-v1.h:
	mkdir -p build
	wayland-scanner client-header $(if $(filter linux-dmabuf,$*),$(XMLDIR)/../stable,$(XMLDIR))/$*/$*-v1.xml $@

build/%-v1.c:
	mkdir -p build
	wayland-scanner private-code $(if $(filter linux-dmabuf,$*),$(XMLDIR)/../stable,$(XMLDIR))/$*/$*-v1.xml $@

.PHONY: check
check: kanso-media-capture
	../../../scripts/run-isolated-session.py -- env PYTHONPATH=$(abspath ../../..) python3 test_capture.py

build/kanso-output-v1.h: kanso-output-v1.xml
	mkdir -p build
	wayland-scanner client-header $< $@

build/kanso-output-v1.c: kanso-output-v1.xml
	mkdir -p build
	wayland-scanner private-code $< $@
