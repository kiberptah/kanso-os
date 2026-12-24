// Exercise the real buffer callbacks without a compositor or PipeWire server.
#include "src/screencast/pipewire_screencast.c"

static int frame, session, destroyed;

struct xdpw_frame_damage merge_damage(struct xdpw_frame_damage *a, struct xdpw_frame_damage *b) { abort(); }
void logprint(enum LOGLEVEL level, char *msg, ...) {}
void xdpw_buffer_destroy(struct xdpw_buffer *buffer) {}
void xdpw_screencast_instance_destroy(struct xdpw_screencast_instance *cast) { abort(); }
int pw_stream_queue_buffer(struct pw_stream *stream, struct pw_buffer *buffer) { return 0; }
uint32_t wl_proxy_get_version(struct wl_proxy *proxy) { return 1; }

struct wl_proxy *wl_proxy_marshal_flags(struct wl_proxy *proxy, uint32_t opcode,
		const struct wl_interface *interface, uint32_t version, uint32_t flags, ...) {
	assert(proxy == (void *)&frame);
	assert(flags & WL_MARSHAL_FLAG_DESTROY);
	destroyed++;
	return NULL;
}

int main(void) {
	struct xdpw_screencast_context ctx = {0};
	ctx.ext_image_copy_capture_manager = (void *)&ctx;
	ctx.ext_output_image_capture_source_manager = (void *)&ctx;
	struct xdpw_screencast_instance cast = {.ctx = &ctx};
	cast.ext_session.capture_session = (void *)&session;
	struct spa_buffer spa = {0};
	struct pw_buffer current = {.buffer = &spa}, other = {.buffer = &spa};
	struct xdpw_buffer buffer = {0};

	// PAUSED returns the current buffer even if capture hasn't finished.
	cast.current_frame.pw_buffer = &current;
	cast.current_frame.xdpw_buffer = &buffer;
	cast.ext_session.frame = (void *)&frame;
	xdpw_pwr_enqueue_buffer(&cast);
	assert(!cast.ext_session.frame && destroyed == 1);

	// Renegotiation can remove unrelated buffers before the active one.
	cast.current_frame.pw_buffer = &current;
	cast.current_frame.xdpw_buffer = &buffer;
	cast.ext_session.frame = (void *)&frame;
	pwr_handle_stream_remove_buffer(&cast, &other);
	assert(cast.ext_session.frame && destroyed == 1);
	pwr_handle_stream_remove_buffer(&cast, &current);
	assert(!cast.ext_session.frame && destroyed == 2);
	assert(cast.ext_session.capture_session == (void *)&session);
	xdpw_pwr_enqueue_buffer(&cast);
	assert(destroyed == 2);
	return 0;
}
