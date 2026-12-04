#ifndef KANSO_SETTINGS_WLR_OUTPUT_BRIDGE_H
#define KANSO_SETTINGS_WLR_OUTPUT_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ks_wlr_mode {
    int32_t width;
    int32_t height;
    int32_t refresh_mhz;
    int32_t preferred;
} ks_wlr_mode_t;

typedef struct ks_wlr_head {
    char *name;
    char *description;
    char *make;
    char *model;
    char *serial_number;
    int32_t physical_width_mm;
    int32_t physical_height_mm;
    int32_t enabled;
    int32_t x;
    int32_t y;
    int32_t transform;
    double scale;
    int32_t adaptive_sync;
    int32_t adaptive_sync_supported;
    int32_t current_mode_index;
    ks_wlr_mode_t *modes;
    size_t mode_count;
} ks_wlr_head_t;

typedef struct ks_wlr_snapshot {
    uint32_t serial;
    uint32_t manager_version;
    ks_wlr_head_t *heads;
    size_t head_count;
} ks_wlr_snapshot_t;

typedef struct ks_wlr_apply_head {
    const char *name;
    int32_t enabled;
    int32_t width;
    int32_t height;
    int32_t refresh_mhz;
    int32_t x;
    int32_t y;
    int32_t transform;
    double scale;
    int32_t adaptive_sync;
} ks_wlr_apply_head_t;

/*
 * Query all live Wayland outputs via zwlr_output_manager_v1.
 * Returns 0 on success, non-zero on error (writes human-readable message to err_buf).
 */
int ks_wlr_query_outputs(ks_wlr_snapshot_t *out, char *err_buf, size_t err_len);

/*
 * Free all heap memory inside a snapshot returned by ks_wlr_query_outputs.
 */
void ks_wlr_free_snapshot(ks_wlr_snapshot_t *snap);

/*
 * Test (test_only != 0) or apply (test_only == 0) an output layout atomically
 * via zwlr_output_manager_v1. Returns 0 on success, non-zero on error.
 */
int ks_wlr_apply_outputs(
    const ks_wlr_apply_head_t *heads,
    size_t head_count,
    int32_t test_only,
    char *err_buf,
    size_t err_len
);

#ifdef __cplusplus
}
#endif

#endif
