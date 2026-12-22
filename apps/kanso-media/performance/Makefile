PLUGIN = libkanso-media-performance.so
PLUGINDIR ?= $(shell pkg-config --variable=plugindir wayfire)
METADATADIR ?= $(shell pkg-config --variable=metadatadir wayfire)
CXXFLAGS ?= -O2

$(PLUGIN): performance.cpp
	$(CXX) $(CPPFLAGS) $(CXXFLAGS) -std=c++20 -Wall -Wextra -fPIC -shared \
		$(shell pkg-config --cflags wayfire) -o $@ $< \
		$(LDFLAGS) $(shell pkg-config --libs wayfire)

.PHONY: install check
install: $(PLUGIN) kanso-media-performance.xml
	install -Dm755 $(PLUGIN) "$(DESTDIR)$(PLUGINDIR)/$(PLUGIN)"
	install -Dm644 kanso-media-performance.xml "$(DESTDIR)$(METADATADIR)/kanso-media-performance.xml"

check: $(PLUGIN)
	../../../scripts/run-isolated-session.py -- env PYTHONPATH=$(abspath ../../..) python3 test_performance.py
