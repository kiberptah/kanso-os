// Kanso OS — draw startup feedback without changing a client's cursor or focus.
#include <wayfire/plugin.hpp>
#include <wayfire/option-wrapper.hpp>
#include <wayfire/plugins/common/cairo-util.hpp>
#include <wayfire/plugins/ipc/ipc-rules-common.hpp>
#include <wayfire/render-manager.hpp>
#include <wayfire/signal-definitions.hpp>
#include <wayfire/util/log.hpp>
#include <array>
#include <chrono>
#include <cstdio>
#include <poll.h>
#include <sys/pidfd.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/stat.h>
#include <unistd.h>

namespace
{
using clock_type = std::chrono::steady_clock;
using namespace std::chrono_literals;

class launch_feedback : public wf::plugin_interface_t
{
    struct pending
    {
        int fd;
        clock_type::time_point deadline;
    };
    std::map<pid_t, pending> launches;
    int listener = -1;
    std::string path;
    wl_event_source *input = nullptr, *timer = nullptr;
    wf::output_t *output = nullptr;
    wf::geometry_t box{};
    wf::option_wrapper_t<wf::color_t> accent{"scale/highlight_color"};
    wf::option_wrapper_t<int> cursor_size{"input/cursor_size"};
    wf::color_t color{};
    std::array<wf::owned_texture_t, 24> frames;
    size_t frame = 0;

    void prepare()
    {
        if (!(color == accent.value()))
        {
            color = accent.value();
            frames = {};
        }

        if (frames[frame].get_texture())
            return;

        auto surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, 40, 40);
        auto cr = cairo_create(surface);
        cairo_scale(cr, 2, 2);
        cairo_translate(cr, 10, 10);
        cairo_rotate(cr, frame * 2 * M_PI / frames.size());
        // A contrasting rim keeps the accent readable over either theme.
        const double rim = (color.r + color.g + color.b > 1.5) ? 0 : 1;
        cairo_set_source_rgba(cr, rim, rim, rim, .65);
        cairo_set_line_width(cr, 4);
        cairo_arc(cr, 0, 0, 7, 0, 2 * M_PI);
        cairo_stroke(cr);
        cairo_set_line_width(cr, 2.5);
        cairo_set_line_cap(cr, CAIRO_LINE_CAP_ROUND);
        for (int i = 0; i < 32; ++i)
        {
            cairo_set_source_rgba(cr, color.r, color.g, color.b, (i + 1) / 32.);
            cairo_arc(cr, 0, 0, 7, i * .16, (i + 1) * .16);
            cairo_stroke(cr);
        }

        cairo_destroy(cr);
        cairo_surface_flush(surface);
        frames[frame] = wf::owned_texture_t{surface};
        cairo_surface_destroy(surface);
    }

    wf::effect_hook_t draw = [this]
    {
        auto target = output->render->get_target_framebuffer();
        auto damage = target.geometry_region_from_framebuffer_region(output->render->get_swap_damage());
        auto repaint = damage & box;
        if (!repaint.empty() && frames[frame].get_texture())
            output->render->get_current_pass()->add_texture(
                frames[frame].get_texture(), target, box, repaint);
    };

    void detach()
    {
        if (output)
        {
            output->render->rem_effect(&draw);
            output->render->damage(box);
            output = nullptr;
        }
    }

    wf::signal::connection_t<wf::output_pre_remove_signal> removed = [this] (auto ev)
    {
        if (ev->output == output)
            detach();
    };

    void tick()
    {
        const auto now = clock_type::now();
        std::erase_if(launches, [now] (auto& item)
        {
            pollfd fd{item.second.fd, POLLIN, 0};
            if (now < item.second.deadline && poll(&fd, 1, 0) <= 0)
                return false;
            close(fd.fd);
            return true;
        });
        if (launches.empty())
        {
            detach();
            return;
        }

        wl_event_source_timer_update(timer, 33);
        auto& core = wf::get_core();
        const auto point = core.get_cursor_position();
        auto next = std::isfinite(point.x) && std::isfinite(point.y) ?
            core.output_layout->find_closest_output(point) : nullptr;
        if (next != output)
        {
            detach();
            output = next;
            if (output)
                output->render->add_effect(&draw, wf::OUTPUT_EFFECT_OVERLAY);
        } else if (output)
        {
            output->render->damage(box);
        }

        if (!output)
            return;

        const auto p = output->get_cursor_position();
        const auto bounds = output->get_relative_geometry();
        const double gap = std::clamp(cursor_size.value() * .85, 14., 64.);
        box = {p.x + gap + 20 > bounds.width ? p.x - 24 : p.x + gap,
            std::clamp(p.y - 5, 0., std::max(0., bounds.height - 20)), 20, 20};
        frame = (frame + 1) % frames.size();
        prepare();
        output->render->damage(box);
    }

    void mapped(wayfire_view view)
    {
        if (launches.empty() || !view || view->role != wf::VIEW_ROLE_TOPLEVEL)
            return;

        // systemd-run, shell launchers and AppImages can fork the GUI child.
        pid_t pid = wf::ipc_rules::get_view_pid(view);
        for (int depth = 0; pid > 1 && depth < 12; ++depth)
        {
            if (auto it = launches.find(pid); it != launches.end())
            {
                close(it->second.fd);
                launches.erase(it);
                if (launches.empty())
                    detach();
                return;
            }

            auto file = fopen(("/proc/" + std::to_string(pid) + "/stat").c_str(), "re");
            if (!file)
                break;
            char buf[1024];
            const auto n = fread(buf, 1, sizeof(buf) - 1, file);
            fclose(file);
            buf[n] = 0;
            auto end = strrchr(buf, ')');
            if (!end || sscanf(end, ") %*c %d", &pid) != 1)
                break;
        }
    }

    wf::signal::connection_t<wf::view_mapped_signal> on_map = [this] (auto ev)
    {
        mapped(ev->view);
    };

    void receive()
    {
        pid_t pid = 0;
        if (recv(listener, &pid, sizeof(pid), MSG_TRUNC) != sizeof(pid) ||
            pid <= 1 || launches.contains(pid) || launches.size() >= 32)
            return;

        const int fd = pidfd_open(pid, 0);
        if (fd < 0)
            return;

        launches.emplace(pid, pending{fd, clock_type::now() + 10s});
        // A fast application may have mapped before the datagram was read.
        for (auto view : wf::get_core().get_all_views())
        {
            if (view->is_mapped() && wf::ipc_rules::get_view_pid(view) == pid)
                mapped(view);
            if (launches.empty())
                break;
        }
        tick();
    }

  public:
    void init() override
    {
        auto& core = wf::get_core();
        const char *runtime = getenv("XDG_RUNTIME_DIR");
        if (!runtime || core.wayland_display.empty())
            return;

        sockaddr_un addr{};
        addr.sun_family = AF_UNIX;
        path = std::string(runtime) + "/kanso-launch-" + core.wayland_display;
        if (path.size() >= sizeof(addr.sun_path))
            return;

        strcpy(addr.sun_path, path.c_str());
        listener = socket(AF_UNIX, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
        if (listener < 0)
            return;
        struct stat st{};
        if (lstat(addr.sun_path, &st) == 0 && S_ISSOCK(st.st_mode) && st.st_uid == getuid())
            unlink(addr.sun_path);
        if (bind(listener, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) < 0)
        {
            LOGE("Cannot bind launch feedback socket: ", strerror(errno));
            close(listener);
            listener = -1;
            return;
        }

        timer = wl_event_loop_add_timer(core.ev_loop, [] (void *self)
        {
            static_cast<launch_feedback*>(self)->tick();
            return 0;
        }, this);
        if (timer)
            input = wl_event_loop_add_fd(core.ev_loop, listener, WL_EVENT_READABLE,
                [] (int, uint32_t, void *self)
            {
                static_cast<launch_feedback*>(self)->receive();
                return 0;
            }, this);
        core.connect(&on_map);
        core.output_layout->connect(&removed);
    }

    void fini() override
    {
        detach();
        if (input)
            wl_event_source_remove(input);
        if (timer)
            wl_event_source_remove(timer);
        if (listener >= 0)
        {
            close(listener);
            unlink(path.c_str());
        }
        for (const auto& [pid, request] : launches)
            close(request.fd);
    }
};
}

DECLARE_WAYFIRE_PLUGIN(launch_feedback);
