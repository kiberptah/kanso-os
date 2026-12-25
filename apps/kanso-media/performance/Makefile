PLUGIN = libkanso-media-performance.so
PLUGINDIR ?= $(shell pkg-config --variable=plugindir wayfire)
METADATADIR ?= $(shell pkg-config --variable=metadatadir wayfire)
CXXFLAGS ?= -O2

$(PLUGIN): performance.cpp clean-output.hpp build/kanso-output.h build/kanso-output.o build/ext-source.o build/ext-foreign.o
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -std=c++20 -Wall -Wextra -fPIC -shared \
		$(shell pkg-config --cflags wayfire) -o $@ $< $(filter %.o,$^) \
		$(LDFLAGS) $(shell pkg-config --libs wayfire)

.PHONY: install check
install: $(PLUGIN) kanso-media-performance.xml
	install -Dm755 $(PLUGIN) "$(DESTDIR)$(PLUGINDIR)/$(PLUGIN)"
	install -Dm644 kanso-media-performance.xml "$(DESTDIR)$(METADATADIR)/kanso-media-performance.xml"

check: $(PLUGIN)
	../../../scripts/run-isolated-session.py -- env PYTHONPATH=$(abspath ../../..) python3 test_performance.py

build/kanso-output.h: ../capture/kanso-output-v1.xml
	mkdir -p build
	wayland-scanner server-header $< $@

build/kanso-output.o: ../capture/kanso-output-v1.xml
	mkdir -p build
	wayland-scanner private-code $< build/kanso-output.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -fPIC -c build/kanso-output.c -o $@

build/ext-source.o:
	mkdir -p build
	wayland-scanner private-code $(shell pkg-config --variable=pkgdatadir wayland-protocols)/staging/ext-image-capture-source/ext-image-capture-source-v1.xml build/ext-source.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -fPIC -c build/ext-source.c -o $@

build/ext-foreign.o:
	mkdir -p build
	wayland-scanner private-code $(shell pkg-config --variable=pkgdatadir wayland-protocols)/staging/ext-foreign-toplevel-list/ext-foreign-toplevel-list-v1.xml build/ext-foreign.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -fPIC -c build/ext-foreign.c -o $@
