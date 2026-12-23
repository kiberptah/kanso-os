// Test-only wlroots failures. Loaded into one isolated, single-output Wayfire.
#define _GNU_SOURCE
#define WLR_USE_UNSTABLE
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <GLES3/gl3.h>
#include <wlr/render/allocator.h>
#include <libdrm/drm_fourcc.h>
#include <wlr/render/drm_format_set.h>
#include <wlr/render/gles2.h>
#include <wlr/render/pass.h>
#include <wlr/render/swapchain.h>
#include <wlr/types/wlr_buffer.h>
#include <wlr/types/wlr_output.h>

#define REAL(fn) ((__typeof__(&fn))dlsym(RTLD_NEXT, #fn))

static struct wlr_buffer *primary;
static struct wlr_buffer *foreground;
static bool blurred;
static unsigned primary_passes;

static void record(const char *event)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    fprintf(stderr, "TEST %ld %s\n", t.tv_sec * 1000 + t.tv_nsec / 1000000, event);
}

static bool fail(const char *operation)
{
    FILE *f = fopen("fault", "r");
    if (!f)
        return false;
    char name[32];
    bool match = fscanf(f, "%31s", name) == 1 && strcmp(name, operation) == 0;
    fclose(f);
    if (match)
        record(operation);
    return match;
}

struct wlr_buffer *wlr_swapchain_acquire(struct wlr_swapchain *chain)
{
    record("acquire");
    primary_passes = 0;
    blurred = false;
    primary = fail("swapchain") ? NULL : REAL(wlr_swapchain_acquire)(chain);
    return primary;
}

GLuint wlr_gles2_renderer_get_buffer_fbo(struct wlr_renderer *r, struct wlr_buffer *b)
{
    if (b == primary && fail("fbo"))
        return 0;
    return REAL(wlr_gles2_renderer_get_buffer_fbo)(r, b);
}

struct wlr_buffer *wlr_allocator_create_buffer(struct wlr_allocator *a,
    int width, int height, const struct wlr_drm_format *format)
{
    // Reproduce the failed window-sized allocation during a transform
    // without starving the output swapchain or the blur pyramid.
    if (width == 952 && height == 1100 && format->format == DRM_FORMAT_ARGB8888 && fail("transform"))
        return NULL;
    // At 1280x1440 with degrade=4 only the blur pyramid is this small.
    if ((width <= 320 && fail("pyramid")) || fail("aux"))
        return NULL;
    struct wlr_buffer *b = REAL(wlr_allocator_create_buffer)(a, width, height, format);
    if (width >= 420 && width < 600)
        foreground = b;
    return b;
}

struct wlr_texture *wlr_texture_from_buffer(struct wlr_renderer *r, struct wlr_buffer *b)
{
    if (b == foreground && fail("texture"))
        return NULL;
    return REAL(wlr_texture_from_buffer)(r, b);
}

struct wlr_render_pass *wlr_renderer_begin_buffer_pass(struct wlr_renderer *r,
    struct wlr_buffer *b, const struct wlr_buffer_pass_options *opts)
{
    if (fail(b == primary ? (++primary_passes == 1 ? "begin" : "cursor") : "nested"))
        return NULL;
    return REAL(wlr_renderer_begin_buffer_pass)(r, b, opts);
}

bool wlr_render_pass_submit(struct wlr_render_pass *pass)
{
    // wlroots consumes the pass even when submit fails.
    bool ok = REAL(wlr_render_pass_submit)(pass);
    return !fail("submit") && ok;
}

void glBlitFramebuffer(GLint x, GLint y, GLint x2, GLint y2,
    GLint dx, GLint dy, GLint dx2, GLint dy2, GLbitfield mask, GLenum filter)
{
    // Kawase downsamples the backdrop with a linear blit before its draws.
    if (filter == GL_LINEAR)
        blurred = true;
    REAL(glBlitFramebuffer)(x, y, x2, y2, dx, dy, dx2, dy2, mask, filter);
}

bool wlr_output_commit_state(struct wlr_output *output, const struct wlr_output_state *state)
{
    if (state->buffer && fail("commit"))
        return false;
    bool ok = REAL(wlr_output_commit_state)(output, state);
    if (ok && state->buffer) {
        pixman_box32_t full = {0, 0, state->buffer->width, state->buffer->height};
        if (pixman_region32_contains_rectangle(&state->damage, &full) == PIXMAN_REGION_IN)
            record("full");
        record(blurred ? "blurred" : "plain");
    }
    return ok;
}
