// Foreground submission sampling and the opt-in Media output capture source.
#include <algorithm>
#include <array>
#include <chrono>
#include <memory>
#include <wayfire/core.hpp>
#include <wayfire/nonstd/wlroots-full.hpp>
#include <wayfire/plugin.hpp>
#include <wayfire/plugins/common/shared-core-data.hpp>
#include <wayfire/plugins/ipc/ipc-method-repository.hpp>
#include <wayfire/seat.hpp>
#include <wayfire/toplevel-view.hpp>
#include <wayfire/util.hpp>
#include "clean-output.hpp"

namespace
{
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
constexpr auto method = "kanso-media/performance";

class Performance final : public wf::plugin_interface_t
{
    CleanOutputManager clean_output;
    wf::shared_data::ref_ptr_t<wf::ipc::method_repository_t> ipc;
    wf::wl_timer<false> expiry;
    std::weak_ptr<wf::toplevel_view_interface_t> foreground;
    wf::signal::connection_t<wf::keyboard_focus_changed_signal> focus =
        [this] (auto*) { follow_focus(); };

    // These listeners and the surface pointer always share a lifetime.
    wf::wl_listener_wrapper commit, unmap, destroy;
    wlr_surface *surface = nullptr;
    std::array<Clock::time_point, 1024> frames;
    size_t next = 0, count = 0;

    void detach()
    {
        commit.disconnect();
        unmap.disconnect();
        destroy.disconnect();
        surface = nullptr;
        count = next = 0;
    }

    void follow_focus()
    {
        auto active = wf::get_core().seat->get_active_view();
        if (auto view = wf::toplevel_cast(active))
        {
            foreground = view->weak_from_this();
        } else if (!active || active->get_app_id() != "kanso-media")
        {
            foreground.reset();
        }

        // Remember which app the exclusive Kanso Media layer covered, even
        // if its first IPC query arrives after the layer has taken focus.
        if (!expiry.is_connected())
        {
            return;
        }

        auto view = foreground.lock();
        auto target = view && view->is_mapped() && !view->minimized &&
            view->get_output() == wf::get_core().seat->get_active_output() ?
            view->get_wlr_surface() : nullptr;
        if (target == surface)
        {
            return;
        }

        detach();
        if (target && target->mapped)
        {
            surface = target;
            commit.connect(&surface->events.client_commit);
            unmap.connect(&surface->events.unmap);
            destroy.connect(&surface->events.destroy);
        }
    }

    wf::json_t sample()
    {
        expiry.set_timeout(3000, [this] { detach(); });
        follow_focus();
        auto reply = wf::ipc::json_ok();
        auto view = foreground.lock();
        if (!view || !surface)
        {
            return reply;
        }

        reply["view-id"] = view->get_id();
        auto now = Clock::now();
        auto oldest = (next + frames.size() - count) % frames.size();
        while (count && now - frames[oldest] > 1s)
        {
            --count;
            oldest = (oldest + 1) % frames.size();
        }

        if (count >= 2)
        {
            auto latest = frames[(next + frames.size() - 1) % frames.size()];
            auto span = latest - frames[oldest];
            // Avoid displaying an extrapolated rate for a short burst, e.g.
            // two commits back-to-back while a window acquires focus.
            if (span >= 100ms)
            {
                double ms = std::chrono::duration<double, std::milli>(span).count() / (count - 1);
                reply["fps"] = 1000.0 / ms;
                reply["ms"] = ms;
            }
        }

        return reply;
    }

  public:
    void init() override
    {
        clean_output.init();
        commit.set_callback([this] (void*)
        {
            // current.committed is cumulative in wlroots. Only the pending
            // state at client_commit identifies this submission, excluding
            // frame callbacks, metadata-only commits and null attachments.
            const auto& pending = surface->pending;
            if ((pending.committed & WLR_SURFACE_STATE_BUFFER) && pending.buffer)
            {
                frames[next] = Clock::now();
                next = (next + 1) % frames.size();
                count = std::min(count + 1, frames.size());
            }
        });
        unmap.set_callback([this] (void*) { detach(); });
        destroy.set_callback([this] (void*) { detach(); });
        wf::get_core().connect(&focus);
        follow_focus();
        ipc->register_method(method, [this] (wf::json_t) { return sample(); });
    }

    void fini() override
    {
        clean_output.fini();
        ipc->unregister_method(method);
        focus.disconnect();
        expiry.disconnect();
        detach();
    }
};
}

DECLARE_WAYFIRE_PLUGIN(Performance)
