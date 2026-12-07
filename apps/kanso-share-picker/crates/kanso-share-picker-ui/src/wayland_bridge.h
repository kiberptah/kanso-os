#ifndef KANSO_SHARE_PICKER_WAYLAND_BRIDGE_H
#define KANSO_SHARE_PICKER_WAYLAND_BRIDGE_H

#include <cairo.h>
#include <stdint.h>

typedef void (*ksp_frame_ready_cb)(uint64_t source_id, void *user_data);

typedef void (*ksp_output_enum_cb)(const char *name,
                                   const char *description,
                                   int32_t logical_x,
                                   int32_t logical_y,
                                   int32_t logical_w,
                                   int32_t logical_h,
                                   int32_t physical_w,
                                   int32_t physical_h,
                                   int32_t refresh_mhz,
                                   int32_t scale,
                                   void *user_data);

typedef void (*ksp_toplevel_enum_cb)(const char *identifier,
                                     const char *app_id,
                                     const char *title,
                                     void *user_data);

int ksp_wl_init(ksp_frame_ready_cb frame_cb, void *user_data);
int ksp_wl_output_capture_available(void);
int ksp_wl_toplevel_capture_available(void);

void ksp_wl_enum_outputs(ksp_output_enum_cb cb, void *user_data);
void ksp_wl_enum_toplevels(ksp_toplevel_enum_cb cb, void *user_data);

int ksp_wl_start_monitor_capture(uint64_t source_id,
                                 const char *output_name,
                                 int max_w_px,
                                 int max_h_px,
                                 uint32_t interval_ms);

int ksp_wl_start_window_capture(uint64_t source_id,
                                const char *identifier,
                                const char *fallback_title,
                                int max_w_px,
                                int max_h_px,
                                uint32_t interval_ms);

cairo_surface_t *ksp_wl_get_cached_thumb(uint64_t source_id);
void ksp_wl_stop_all_captures(void);
void ksp_wl_shutdown(void);

#endif
