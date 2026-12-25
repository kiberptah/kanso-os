#pragma once
#include "build/kanso-output.h"
#include <wayfire/opengl.hpp>
#include <wayfire/output-layout.hpp>
#include <wayfire/output.hpp>
#include <wayfire/scene-operations.hpp>
#include <wayfire/scene-render.hpp>
#include <map>
#include <set>
extern "C" {
#include <wlr/interfaces/wlr_ext_image_capture_source_v1.h>
#include <wlr/types/wlr_ext_image_copy_capture_v1.h>
}

namespace
{
// One source per output and cursor policy. Only render on a requested frame,
// after a real output commit, without modifying the displayed framebuffer.
class CleanOutput : public wlr_ext_image_capture_source_v1
{
    wf::output_t *output;
    bool cursor, pending = false;
    unsigned users = 0;
    wf::wl_listener_wrapper commit;
    wf::auxilliary_buffer_t buffer;
    timespec when{};

    static CleanOutput *self(wlr_ext_image_capture_source_v1 *s)
    {
        return static_cast<CleanOutput*>(s);
    }

    bool render()
    {
        auto& core = wf::get_core();
        auto handle = output->handle;
        if (output->is_inhibited()) return false;
        if (buffer.allocate({handle->width, handle->height}) ==
            wf::buffer_reallocation_result_t::FAILED)
        {
            return false;
        }

        // Only the temporary instance list omits the layer. Do not broadcast
        // a scene update, change input focus or touch the output render tree.
        std::vector<wf::scene::node_ptr> hidden;
        for (auto view : core.get_all_views())
        {
            if (view->is_mapped() && view->get_output() == output &&
                (view->get_app_id() == "kanso-media-recording" ||
                 view->get_app_id() == "kanso-media" ||
                 view->get_app_id() == "kanso-media-backdrop" ||
                 view->get_app_id() == "kanso-media-performance") &&
                view->role == wf::VIEW_ROLE_DESKTOP_ENVIRONMENT)
            {
                hidden.push_back(view->get_root_node());
            }
        }

        std::vector<wf::scene::render_instance_uptr> instances;
        for (auto& node : hidden) node->set_enabled(false);
        core.scene()->gen_render_instances(instances, [] (auto&) {}, output);
        for (auto& node : hidden) node->set_enabled(true);

        wf::render_pass_params_t params;
        params.target = wf::render_target_t{buffer};
        params.target.geometry = output->get_layout_geometry();
        params.target.scale = handle->scale;
        params.target.wl_transform = handle->transform;
        params.instances = &instances;
        params.damage = params.target.geometry;
        params.background_color = {0, 0, 0, 1};
        params.flags = wf::RPASS_CLEAR_BACKGROUND;
        wf::render_pass_t::run(params);
        if (cursor)
        {
            auto pass = wlr_renderer_begin_buffer_pass(core.renderer, buffer.get_buffer(), nullptr);
            if (!pass) return false;
            wlr_output_add_software_cursors_to_render_pass(handle, pass, nullptr);
            if (!wlr_render_pass_submit(pass)) return false;
        }

        return true;
    }

    void on_commit(wlr_output_event_commit *ev)
    {
        if (!pending || !(ev->state->committed & WLR_OUTPUT_STATE_BUFFER) || !ev->state->buffer) return;
        auto handle = output->handle;
        if (width != unsigned(handle->width) || height != unsigned(handle->height))
        {
            if (!configure()) return;
            wl_signal_emit_mutable(&events.constraints_update, nullptr);
        }

        pending = false;
        when = ev->when;
        pixman_region32_t damage;
        pixman_region32_init_rect(&damage, 0, 0, width, height);
        wlr_ext_image_capture_source_v1_frame_event frame{&damage};
        wl_signal_emit_mutable(&events.frame, &frame);
        pixman_region32_fini(&damage);
    }

    static constexpr wlr_ext_image_capture_source_v1_interface ops = {
        .start = [] (auto *source, bool)
        {
            auto s = self(source);
            if (s->users++ == 0)
            {
                wlr_output_lock_attach_render(s->output->handle, true);
                if (s->cursor) wlr_output_lock_software_cursors(s->output->handle, true);
                s->commit.connect(&s->output->handle->events.commit);
            }
        },
        .stop = [] (auto *source)
        {
            auto s = self(source);
            if (--s->users == 0)
            {
                s->commit.disconnect();
                s->pending = false;
                if (s->cursor) wlr_output_lock_software_cursors(s->output->handle, false);
                wlr_output_lock_attach_render(s->output->handle, false);
                s->buffer.free();
            }
        },
        .request_frame = [] (auto *source, bool schedule)
        {
            auto s = self(source);
            s->pending = true;
            if (schedule) wlr_output_schedule_frame(s->output->handle);
        },
        .copy_frame = [] (auto *source, auto *frame, auto*)
        {
            auto s = self(source);
            if (!s->render())
            {
                wlr_ext_image_copy_capture_frame_v1_fail(frame, EXT_IMAGE_COPY_CAPTURE_FRAME_V1_FAILURE_REASON_UNKNOWN);
                return;
            }
            if (wlr_ext_image_copy_capture_frame_v1_copy_buffer(frame, s->buffer.get_buffer(), wf::get_core().renderer))
            {
                // Match the toplevel bridge on drivers without implicit DMA-BUF fences.
                wf::gles::run_in_context_if_gles([] { GL_CALL(glFinish()); });
                wlr_ext_image_copy_capture_frame_v1_ready(frame, s->output->handle->transform, &s->when);
            }
        },
        .get_pointer_cursor = nullptr,
    };

  public:
    CleanOutput(wf::output_t *out, bool pointer) :
        wlr_ext_image_capture_source_v1{}, output(out), cursor(pointer)
    {
        wlr_ext_image_capture_source_v1_init(this, &ops);
        commit.set_callback([this] (void *data) { on_commit(static_cast<wlr_output_event_commit*>(data)); });
    }

    bool configure()
    {
        auto chain = output->handle->swapchain;
        return chain && wlr_ext_image_capture_source_v1_set_constraints_from_swapchain(
            this, chain, wf::get_core().renderer);
    }

    ~CleanOutput()
    {
        wlr_ext_image_capture_source_v1_finish(this);
    }
};

class CleanOutputManager
{
    wl_global *global = nullptr;
    std::set<wl_resource*> bindings;
    std::map<std::pair<wf::output_t*, bool>, std::unique_ptr<CleanOutput>> sources;
    wf::signal::connection_t<wf::output_pre_remove_signal> remove = [this] (auto *ev)
    {
        sources.erase({ev->output, false});
        sources.erase({ev->output, true});
    };

    static CleanOutputManager *owner(wl_resource *r)
    {
        return static_cast<CleanOutputManager*>(wl_resource_get_user_data(r));
    }

    static void create(wl_client *client, wl_resource *r, uint32_t id,
        wl_resource * /* standard output capture manager */, wl_resource *screen, uint32_t cursor)
    {
        auto handle = wlr_output_from_resource(screen);
        auto out = handle ? wf::get_core().output_layout->find_output(handle) : nullptr;
        if (out)
        {
            auto& src = owner(r)->sources[{out, cursor != 0}];
            if (!src) src = std::make_unique<CleanOutput>(out, cursor != 0);
            if (src->configure() && wlr_ext_image_capture_source_v1_create_resource(src.get(), client, id))
                return;
        }

        wl_resource_post_error(r, 0, "Kanso output unavailable");
    }

    static void bind(wl_client *client, void *data, uint32_t version, uint32_t id)
    {
        static const struct kanso_output_manager_v1_interface impl = {
            create, [] (wl_client*, wl_resource *r) { wl_resource_destroy(r); }
        };
        auto r = wl_resource_create(client, &kanso_output_manager_v1_interface, version, id);
        if (!r) return wl_client_post_no_memory(client);
        wl_resource_set_implementation(r, &impl, data, [] (wl_resource *res) { owner(res)->bindings.erase(res); });
        owner(r)->bindings.insert(r);
    }

  public:
    void init()
    {
        wf::get_core().output_layout->connect(&remove);
        global = wl_global_create(wf::get_core().display, &kanso_output_manager_v1_interface, 3, this, bind);
    }

    void fini()
    {
        if (global) wl_global_destroy(global);
        while (!bindings.empty()) wl_resource_destroy(*bindings.begin());
        remove.disconnect();
        sources.clear();
    }
};
}
