#pragma once

#include <epoxy/gl.h>
#include <libavutil/frame.h>
#include <stdbool.h>

#define TRANSFER_SLOTS 3

bool transfer_init(int width, int height);
bool transfer_start(unsigned slot, GLuint texture, int x, int y, int w, int h);
bool transfer_read(unsigned slot, AVFrame *view, bool wait);
void transfer_close(void);
