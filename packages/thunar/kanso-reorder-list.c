/* vi:set et ai sw=2 sts=2 ts=2: */
/*-
 * Copyright (c) 2026 Kanso OS
 *
 * Shared VSync spring-animated direct-pointer drag-to-reorder controller for
 * GtkListBox configuration dialogs (Toolbar Editor, Column Editor, Custom Actions).
 *
 * Intentionally a plain C controller (not a GType) so both the `thunar` binary
 * and dynamically loaded `thunar-uca.so` plugin can link it without GType
 * registration collisions or libthunarx ABI changes.
 *
 * This program is free software; you can redistribute it and/or modify it
 * under the terms of the GNU General Public License as published by the Free
 * Software Foundation; either version 2 of the License, or (at your option)
 * any later version.
 *
 * This program is distributed in the hope that it will be useful, but WITHOUT
 * ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
 * FITNESS FOR A PARTICULAR PURPOSE.  See the GNU General Public License for
 * more details.
 *
 * You should have received a copy of the GNU General Public License along with
 * this program; if not, write to the Free Software Foundation, Inc., 59 Temple
 * Place, Suite 330, Boston, MA  02111-1307  USA
 */

#ifdef HAVE_CONFIG_H
#include "config.h"
#endif

#include "thunar/kanso-reorder-list.h"

#include <gdk/gdkkeysyms.h>



#define KANSO_REORDER_DRAG_THRESHOLD    5.0
#define KANSO_REORDER_SWAP_HYSTERESIS   1.5
#define KANSO_REORDER_SPRING_OMEGA      30.0
#define KANSO_REORDER_CATCHUP_RATE      48.0
#define KANSO_REORDER_SCROLL_EDGE       40.0
#define KANSO_REORDER_SCROLL_MAX_SPEED  480.0



typedef struct _KansoReorderAnimItem
{
  GtkWidget *row;
  gdouble    cur_y;
  gdouble    vel_y;
  gdouble    target_y;
} KansoReorderAnimItem;

typedef struct _KansoReorderDragSlot
{
  GtkWidget     *row;
  GtkAllocation  alloc;
} KansoReorderDragSlot;

struct _KansoReorderList
{
  GtkWidget                 *dialog;
  GtkWidget                 *swin;
  GtkWidget                 *list_box;

  KansoReorderListCallbacks  callbacks;
  gpointer                   user_data;

  /* Connected signal handler IDs */
  gulong dialog_key_press_id;
  gulong list_draw_id;
  gulong list_alloc_id;
  gulong list_press_id;
  gulong list_motion_id;
  gulong list_release_id;
  gulong list_grab_broken_id;
  gulong list_destroy_id;

  /* Direct pointer drag-and-drop & spring animation state */
  GtkWidget  *press_row;
  gdouble     press_y;
  gboolean    drag_active;
  GtkWidget  *drag_row;
  gint        drag_orig_idx;
  gint        drag_target_idx;
  gint        drag_live_idx;
  gdouble     drag_grab_y;
  gdouble     drag_cursor_y;
  gdouble     drag_catchup_y;
  gdouble     drag_min_y;
  gdouble     drag_max_y;
  gdouble     drag_gap;
  GArray     *drag_slots;
  GHashTable *anim_items;
  GtkWidget  *top_child;
  guint       anim_tick_id;
  gint64      anim_last_time;
};



static gboolean kanso_reorder_list_drag_snapshot          (KansoReorderList *controller);
static void     kanso_reorder_list_drag_recompute_targets (KansoReorderList *controller);



static gdouble
kanso_reorder_list_exp_neg (gdouble u)
{
  gdouble t, p;

  if (u <= 0.0)
    return 1.0;
  if (u >= 20.0)
    return 0.0;

  /* Range-reduce u -> u/8 so t <= 0.3 for clamped dt <= 0.05s */
  t = u * 0.125;
  p = 1.0 - t * (1.0 - t * (0.5 - t * ((1.0 / 6.0) - t * ((1.0 / 24.0) - t * (1.0 / 120.0)))));
  if (p < 0.0)
    p = 0.0;
  p *= p;
  p *= p;
  p *= p;
  return p;
}



static void
kanso_reorder_list_spring_step (gdouble *pos,
                                gdouble *vel,
                                gdouble  target,
                                gdouble  omega,
                                gdouble  dt)
{
  gdouble x0 = *pos - target;
  gdouble v0 = *vel;
  gdouble decay = kanso_reorder_list_exp_neg (omega * dt);
  gdouble coeff = v0 + omega * x0;

  *pos = target + (x0 + coeff * dt) * decay;
  *vel = (v0 - omega * coeff * dt) * decay;
}



static void
kanso_reorder_list_set_drag_cursor (KansoReorderList *controller,
                                    gboolean          grabbing)
{
  GdkWindow *win;

  if (controller->list_box == NULL)
    return;

  win = gtk_widget_get_window (controller->list_box);
  if (win == NULL)
    return;

  if (grabbing)
    {
      GdkDisplay *display = gdk_window_get_display (win);
      GdkCursor  *cursor = gdk_cursor_new_from_name (display, "grabbing");

      if (cursor == NULL)
        cursor = gdk_cursor_new_from_name (display, "move");
      gdk_window_set_cursor (win, cursor);
      if (cursor != NULL)
        g_object_unref (cursor);
    }
  else
    {
      gdk_window_set_cursor (win, NULL);
    }
}



static KansoReorderAnimItem *
kanso_reorder_list_anim_get_or_create (KansoReorderList *controller,
                                       GtkWidget        *row,
                                       gdouble           init_y)
{
  KansoReorderAnimItem *item;

  if (controller->anim_items == NULL)
    controller->anim_items = g_hash_table_new_full (g_direct_hash, g_direct_equal, NULL, g_free);

  item = g_hash_table_lookup (controller->anim_items, row);
  if (item == NULL)
    {
      item = g_new0 (KansoReorderAnimItem, 1);
      item->row = row;
      item->cur_y = init_y;
      item->target_y = init_y;
      g_hash_table_insert (controller->anim_items, row, item);
    }

  return item;
}



static gdouble
kanso_reorder_list_drag_want_y (const KansoReorderList *controller)
{
  gdouble raw_y = controller->drag_cursor_y - controller->drag_grab_y;
  return CLAMP (raw_y, controller->drag_min_y, controller->drag_max_y);
}



static gdouble
kanso_reorder_list_drag_slot_y (const KansoReorderList *controller,
                                gint                    slot_idx)
{
  gint    n, i, seen = 0;
  gdouble pos;

  n = (gint) controller->drag_slots->len;
  slot_idx = CLAMP (slot_idx, 0, n - 1);
  pos = controller->drag_min_y;

  for (i = 0; i < n && seen < slot_idx; i++)
    {
      KansoReorderDragSlot *s;

      if (i == controller->drag_orig_idx)
        continue;
      s = &g_array_index (controller->drag_slots, KansoReorderDragSlot, i);
      pos += (gdouble) s->alloc.height + controller->drag_gap;
      seen++;
    }

  return pos;
}



static gboolean
kanso_reorder_list_anim_tick_cb (GtkWidget     *widget,
                                 GdkFrameClock *clock,
                                 gpointer       user_data)
{
  KansoReorderList *controller = user_data;
  GHashTableIter    iter;
  gpointer          key, val;
  gint64            now;
  gdouble           dt;
  gboolean          moving = FALSE;

  now = clock != NULL ? gdk_frame_clock_get_frame_time (clock) : g_get_monotonic_time ();
  if (controller->anim_last_time <= 0)
    dt = 1.0 / 60.0;
  else
    dt = (gdouble) (now - controller->anim_last_time) / 1000000.0;
  dt = CLAMP (dt, 0.001, 0.050);
  controller->anim_last_time = now;

  /* Smooth edge auto-scroll inside the scrolled window while dragging */
  if (controller->drag_active && controller->swin != NULL)
    {
      GtkAdjustment *vadj = gtk_scrolled_window_get_vadjustment (GTK_SCROLLED_WINDOW (controller->swin));
      if (vadj != NULL)
        {
          gdouble v_val = gtk_adjustment_get_value (vadj);
          gdouble v_page = gtk_adjustment_get_page_size (vadj);
          gdouble v_upper = gtk_adjustment_get_upper (vadj);
          gdouble max_scroll = MAX (0.0, v_upper - v_page);
          gdouble view_y = controller->drag_cursor_y - v_val;
          gdouble speed = 0.0;

          if (view_y < KANSO_REORDER_SCROLL_EDGE && v_val > 0.0)
            {
              gdouble factor = CLAMP ((KANSO_REORDER_SCROLL_EDGE - view_y) / KANSO_REORDER_SCROLL_EDGE, 0.0, 1.0);
              speed = -KANSO_REORDER_SCROLL_MAX_SPEED * factor * factor;
            }
          else if (view_y > v_page - KANSO_REORDER_SCROLL_EDGE && v_val < max_scroll)
            {
              gdouble factor = CLAMP ((view_y - (v_page - KANSO_REORDER_SCROLL_EDGE)) / KANSO_REORDER_SCROLL_EDGE, 0.0, 1.0);
              speed = KANSO_REORDER_SCROLL_MAX_SPEED * factor * factor;
            }

          if (speed != 0.0)
            {
              gdouble new_val = CLAMP (v_val + speed * dt, 0.0, max_scroll);
              gdouble delta = new_val - v_val;
              if (ABS (delta) > 0.01)
                {
                  gtk_adjustment_set_value (vadj, new_val);
                  controller->drag_cursor_y += delta;
                  kanso_reorder_list_drag_recompute_targets (controller);
                  moving = TRUE;
                }
            }
        }
    }

  if (controller->drag_active && controller->drag_slots != NULL && controller->drag_row != NULL)
    {
      KansoReorderAnimItem *drag_item;
      gdouble               want_y;

      if (ABS (controller->drag_catchup_y) > 0.05)
        {
          controller->drag_catchup_y *= kanso_reorder_list_exp_neg (KANSO_REORDER_CATCHUP_RATE * dt);
          if (ABS (controller->drag_catchup_y) < 0.05)
            controller->drag_catchup_y = 0.0;
          moving = TRUE;
        }

      want_y = kanso_reorder_list_drag_want_y (controller);
      drag_item = controller->anim_items != NULL
                    ? g_hash_table_lookup (controller->anim_items, controller->drag_row)
                    : NULL;
      if (drag_item != NULL)
        {
          drag_item->target_y = want_y;
          drag_item->cur_y = CLAMP (want_y + controller->drag_catchup_y,
                                    controller->drag_min_y,
                                    controller->drag_max_y);
        }
    }

  if (controller->anim_items != NULL)
    {
      g_hash_table_iter_init (&iter, controller->anim_items);
      while (g_hash_table_iter_next (&iter, &key, &val))
        {
          KansoReorderAnimItem *item = val;

          if (controller->drag_active && item->row == controller->drag_row)
            continue;

          kanso_reorder_list_spring_step (&item->cur_y, &item->vel_y, item->target_y,
                                          KANSO_REORDER_SPRING_OMEGA, dt);

          if (ABS (item->cur_y - item->target_y) < 0.25 && ABS (item->vel_y) < 2.0)
            {
              item->cur_y = item->target_y;
              item->vel_y = 0.0;
            }
          else
            moving = TRUE;
        }
    }

  gtk_widget_queue_draw (widget);

  if (!moving)
    {
      controller->anim_tick_id = 0;
      controller->anim_last_time = 0;
      if (!controller->drag_active)
        {
          controller->top_child = NULL;
          if (controller->anim_items != NULL)
            g_hash_table_remove_all (controller->anim_items);
        }
      return G_SOURCE_REMOVE;
    }

  return G_SOURCE_CONTINUE;
}



static void
kanso_reorder_list_anim_ensure_tick (KansoReorderList *controller)
{
  if (controller->anim_tick_id == 0
      && controller->list_box != NULL
      && gtk_widget_get_mapped (controller->list_box))
    {
      controller->anim_last_time = 0;
      controller->anim_tick_id = gtk_widget_add_tick_callback (controller->list_box,
                                                               kanso_reorder_list_anim_tick_cb,
                                                               controller,
                                                               NULL);
    }
}



static void
kanso_reorder_list_draw_row (GtkWidget        *list_box,
                             GtkWidget        *row,
                             KansoReorderList *controller,
                             cairo_t          *cr,
                             gboolean          is_top)
{
  KansoReorderAnimItem *item;
  GtkAllocation         alloc;

  if (!gtk_widget_get_visible (row))
    return;

  item = controller->anim_items != NULL
           ? g_hash_table_lookup (controller->anim_items, row)
           : NULL;
  gtk_widget_get_allocation (row, &alloc);

  if (item != NULL || is_top)
    {
      gdouble dy = item != NULL ? (item->cur_y - (gdouble) alloc.y) : 0.0;

      cairo_save (cr);
      cairo_translate (cr, 0.0, dy);

      if (is_top)
        {
          GtkStyleContext *list_ctx = gtk_widget_get_style_context (list_box);
          gtk_render_background (list_ctx, cr, alloc.x, alloc.y, alloc.width, alloc.height);
        }

      gtk_container_propagate_draw (GTK_CONTAINER (list_box), row, cr);

      if (is_top && controller->drag_active)
        {
          GtkStyleContext *list_ctx = gtk_widget_get_style_context (list_box);
          GdkRGBA          border_color;

          if (!gtk_style_context_lookup_color (list_ctx, "kanso_border_hi", &border_color))
            {
              border_color.red = 0.5;
              border_color.green = 0.5;
              border_color.blue = 0.5;
              border_color.alpha = 0.35;
            }
          gdk_cairo_set_source_rgba (cr, &border_color);
          cairo_set_line_width (cr, 1.0);
          cairo_move_to (cr, alloc.x, alloc.y + 0.5);
          cairo_line_to (cr, alloc.x + alloc.width, alloc.y + 0.5);
          cairo_move_to (cr, alloc.x, alloc.y + alloc.height - 0.5);
          cairo_line_to (cr, alloc.x + alloc.width, alloc.y + alloc.height - 0.5);
          cairo_stroke (cr);
        }

      cairo_restore (cr);
    }
  else
    gtk_container_propagate_draw (GTK_CONTAINER (list_box), row, cr);
}



static gboolean
kanso_reorder_list_draw_cb (GtkWidget        *list_box,
                            cairo_t          *cr,
                            KansoReorderList *controller)
{
  GtkStyleContext *ctx;
  GList           *children;
  gboolean         draw_top = FALSE;

  if (!controller->drag_active
      && (controller->anim_items == NULL || g_hash_table_size (controller->anim_items) == 0))
    return FALSE;

  ctx = gtk_widget_get_style_context (list_box);
  gtk_render_background (ctx, cr, 0, 0,
                         gtk_widget_get_allocated_width (list_box),
                         gtk_widget_get_allocated_height (list_box));
  gtk_render_frame (ctx, cr, 0, 0,
                    gtk_widget_get_allocated_width (list_box),
                    gtk_widget_get_allocated_height (list_box));

  children = gtk_container_get_children (GTK_CONTAINER (list_box));
  for (GList *lp = children; lp != NULL; lp = lp->next)
    {
      if (lp->data == controller->top_child)
        {
          draw_top = TRUE;
          continue;
        }
      kanso_reorder_list_draw_row (list_box, GTK_WIDGET (lp->data), controller, cr, FALSE);
    }

  if (draw_top && controller->top_child != NULL)
    kanso_reorder_list_draw_row (list_box, controller->top_child, controller, cr, TRUE);

  g_list_free (children);
  return TRUE;
}



static void
kanso_reorder_list_alloc_cb (GtkWidget        *list_box,
                             GdkRectangle     *alloc,
                             KansoReorderList *controller)
{
  GHashTableIter iter;
  gpointer       key, val;

  if (controller->drag_active)
    {
      if (!kanso_reorder_list_drag_snapshot (controller))
        {
          kanso_reorder_list_cancel_drag (controller);
          return;
        }
      kanso_reorder_list_drag_recompute_targets (controller);
      gtk_widget_queue_draw (list_box);
      return;
    }

  if (controller->anim_items != NULL && g_hash_table_size (controller->anim_items) > 0)
    {
      g_hash_table_iter_init (&iter, controller->anim_items);
      while (g_hash_table_iter_next (&iter, &key, &val))
        {
          KansoReorderAnimItem *item = val;
          GtkAllocation         c_alloc;

          if (gtk_widget_get_parent (item->row) != list_box || !gtk_widget_get_visible (item->row))
            {
              if (controller->top_child == item->row)
                controller->top_child = NULL;
              g_hash_table_iter_remove (&iter);
              continue;
            }
          gtk_widget_get_allocation (item->row, &c_alloc);
          item->target_y = c_alloc.y;
        }

      if (g_hash_table_size (controller->anim_items) == 0)
        kanso_reorder_list_stop_animations (controller);
      else
        kanso_reorder_list_anim_ensure_tick (controller);
      gtk_widget_queue_draw (list_box);
    }
}



static gboolean
kanso_reorder_list_event_coords (GtkWidget *list_box,
                                 GdkEvent  *ev,
                                 gdouble   *out_x,
                                 gdouble   *out_y)
{
  GdkWindow *ev_win, *list_win, *top_win, *w;
  gdouble    ex, ey, gx = 0.0, gy = 0.0;

  if (ev == NULL || !gdk_event_get_coords (ev, &ex, &ey))
    return FALSE;

  ev_win = ev->any.window;
  list_win = gtk_widget_get_window (list_box);
  if (ev_win == NULL || list_win == NULL)
    return FALSE;

  if (ev_win == list_win)
    {
      *out_x = ex;
      *out_y = ey;
      return TRUE;
    }

  top_win = gdk_window_get_toplevel (list_win);
  if (gdk_window_get_toplevel (ev_win) != top_win)
    return FALSE;

  w = ev_win;
  while (w != NULL && w != top_win)
    {
      gdk_window_coords_to_parent (w, ex, ey, &ex, &ey);
      w = gdk_window_get_parent (w);
    }

  w = list_win;
  while (w != NULL && w != top_win)
    {
      gdk_window_coords_to_parent (w, gx, gy, &gx, &gy);
      w = gdk_window_get_parent (w);
    }

  *out_x = ex - gx;
  *out_y = ey - gy;
  return TRUE;
}



static gboolean
kanso_reorder_list_drag_snapshot (KansoReorderList *controller)
{
  GList                *children;
  KansoReorderDragSlot *s_drag;
  gint                  i, n, orig_idx = -1;
  gint                  y_min = G_MAXINT, max_bottom = G_MININT;
  gdouble               total_h = 0.0;

  if (controller->drag_row == NULL || controller->list_box == NULL)
    return FALSE;

  if (controller->drag_slots == NULL)
    controller->drag_slots = g_array_new (FALSE, FALSE, sizeof (KansoReorderDragSlot));
  else
    g_array_set_size (controller->drag_slots, 0);

  children = gtk_container_get_children (GTK_CONTAINER (controller->list_box));
  for (GList *lp = children; lp != NULL; lp = lp->next)
    {
      GtkWidget            *row = GTK_WIDGET (lp->data);
      KansoReorderDragSlot  slot;

      if (!gtk_widget_get_visible (row))
        continue;
      gtk_widget_get_allocation (row, &slot.alloc);
      if (slot.alloc.height <= 0)
        continue;
      slot.row = row;
      if (row == controller->drag_row)
        orig_idx = (gint) controller->drag_slots->len;
      g_array_append_val (controller->drag_slots, slot);
    }
  g_list_free (children);

  n = (gint) controller->drag_slots->len;
  if (orig_idx < 0 || n < 2)
    {
      g_clear_pointer (&controller->drag_slots, g_array_unref);
      return FALSE;
    }

  for (i = 0; i < n; i++)
    {
      KansoReorderDragSlot *s = &g_array_index (controller->drag_slots, KansoReorderDragSlot, i);
      y_min = MIN (y_min, s->alloc.y);
      max_bottom = MAX (max_bottom, s->alloc.y + s->alloc.height);
      total_h += (gdouble) s->alloc.height;
    }

  controller->drag_orig_idx = orig_idx;
  s_drag = &g_array_index (controller->drag_slots, KansoReorderDragSlot, orig_idx);
  controller->drag_min_y = (gdouble) y_min;
  controller->drag_max_y = MAX ((gdouble) y_min, (gdouble) (max_bottom - s_drag->alloc.height));
  controller->drag_gap = ((gdouble) (max_bottom - y_min) - total_h) / (gdouble) (n - 1);

  return TRUE;
}



static void
kanso_reorder_list_drag_recompute_targets (KansoReorderList *controller)
{
  KansoReorderDragSlot *s_drag;
  KansoReorderAnimItem *drag_item;
  gdouble              *centers;
  gdouble               want_y, drag_center, pos;
  gint                  n, i, cur, oi;

  if (!controller->drag_active || controller->drag_slots == NULL || controller->drag_row == NULL)
    return;

  n = (gint) controller->drag_slots->len;
  s_drag = &g_array_index (controller->drag_slots, KansoReorderDragSlot, controller->drag_orig_idx);
  want_y = kanso_reorder_list_drag_want_y (controller);

  drag_item = kanso_reorder_list_anim_get_or_create (controller, controller->drag_row, s_drag->alloc.y);
  drag_item->target_y = want_y;
  drag_item->cur_y = CLAMP (want_y + controller->drag_catchup_y,
                            controller->drag_min_y,
                            controller->drag_max_y);
  drag_item->vel_y = 0.0;

  cur = CLAMP (controller->drag_target_idx, 0, n - 1);
  centers = g_new (gdouble, n);
  drag_center = want_y + (gdouble) s_drag->alloc.height * 0.5;

  for (i = 0; i < n; i++)
    centers[i] = kanso_reorder_list_drag_slot_y (controller, i) + (gdouble) s_drag->alloc.height * 0.5;

  while (cur + 1 < n && drag_center > 0.5 * (centers[cur] + centers[cur + 1]) + KANSO_REORDER_SWAP_HYSTERESIS)
    cur++;
  while (cur > 0 && drag_center < 0.5 * (centers[cur - 1] + centers[cur]) - KANSO_REORDER_SWAP_HYSTERESIS)
    cur--;

  g_free (centers);
  controller->drag_target_idx = cur;

  /* Live-sync model/UI as slots cross */
  if (controller->drag_live_idx != cur)
    {
      gint prev_live = controller->drag_live_idx;
      controller->drag_live_idx = cur;

      if (controller->callbacks.on_live_move != NULL)
        controller->callbacks.on_live_move (controller, prev_live, cur, controller->user_data);

      if (controller->callbacks.on_state_changed != NULL)
        controller->callbacks.on_state_changed (controller, cur, n, controller->user_data);
    }

  pos = controller->drag_min_y;
  oi = 0;
  for (i = 0; i < n; i++)
    {
      if (i == cur)
        {
          pos += (gdouble) s_drag->alloc.height + controller->drag_gap;
        }
      else
        {
          KansoReorderDragSlot *os;
          KansoReorderAnimItem *item;

          if (oi == controller->drag_orig_idx)
            oi++;
          os = &g_array_index (controller->drag_slots, KansoReorderDragSlot, oi++);
          item = kanso_reorder_list_anim_get_or_create (controller, os->row, os->alloc.y);
          item->target_y = pos;
          pos += (gdouble) os->alloc.height + controller->drag_gap;
        }
    }

  kanso_reorder_list_anim_ensure_tick (controller);
  gtk_widget_queue_draw (controller->list_box);
}



static gboolean
kanso_reorder_list_drag_start (KansoReorderList *controller,
                               gdouble           ly)
{
  KansoReorderDragSlot *s_drag;
  KansoReorderAnimItem *existing, *drag_item;
  gdouble               start_vis_y, want_y;

  if (controller->press_row == NULL || controller->list_box == NULL)
    return FALSE;

  controller->drag_row = controller->press_row;
  if (!kanso_reorder_list_drag_snapshot (controller))
    {
      controller->drag_row = NULL;
      return FALSE;
    }

  s_drag = &g_array_index (controller->drag_slots, KansoReorderDragSlot, controller->drag_orig_idx);
  existing = controller->anim_items != NULL
               ? g_hash_table_lookup (controller->anim_items, controller->drag_row)
               : NULL;
  start_vis_y = existing != NULL ? existing->cur_y : (gdouble) s_drag->alloc.y;

  controller->drag_grab_y = controller->press_y - start_vis_y;
  controller->drag_cursor_y = ly;
  controller->drag_active = TRUE;
  controller->drag_target_idx = controller->drag_orig_idx;
  controller->drag_live_idx = controller->drag_orig_idx;
  controller->top_child = controller->drag_row;

  want_y = kanso_reorder_list_drag_want_y (controller);
  controller->drag_catchup_y = start_vis_y - want_y;

  drag_item = kanso_reorder_list_anim_get_or_create (controller, controller->drag_row, start_vis_y);
  drag_item->cur_y = start_vis_y;
  drag_item->vel_y = 0.0;

  kanso_reorder_list_set_drag_cursor (controller, TRUE);
  gtk_widget_unset_state_flags (controller->drag_row, GTK_STATE_FLAG_ACTIVE);
  gtk_list_box_select_row (GTK_LIST_BOX (controller->list_box),
                           GTK_LIST_BOX_ROW (controller->drag_row));

  kanso_reorder_list_drag_recompute_targets (controller);
  return TRUE;
}



static gboolean
kanso_reorder_list_press_cb (GtkWidget        *list_box,
                             GdkEventButton   *ev,
                             KansoReorderList *controller)
{
  GtkListBoxRow *row;
  gdouble        lx, ly;

  if (ev->type == GDK_2BUTTON_PRESS || ev->type == GDK_3BUTTON_PRESS)
    {
      controller->press_row = NULL;
      return FALSE;
    }

  if (ev->type != GDK_BUTTON_PRESS)
    return FALSE;

  /* Right-click cancels an active drag cleanly */
  if (ev->button == 3 && (controller->drag_active || controller->press_row != NULL))
    {
      kanso_reorder_list_cancel_drag (controller);
      return TRUE;
    }

  if (ev->button != 1 || controller->drag_active)
    return FALSE;

  /* Ignore presses originating on child GdkWindows such as GtkCheckButton */
  if (ev->window != gtk_widget_get_window (list_box))
    return FALSE;

  if (!kanso_reorder_list_event_coords (list_box, (GdkEvent *) ev, &lx, &ly))
    return FALSE;

  row = gtk_list_box_get_row_at_y (GTK_LIST_BOX (list_box), (gint) ly);
  if (row == NULL)
    return FALSE;

  controller->press_row = GTK_WIDGET (row);
  controller->press_y = ly;

  return FALSE;
}



static gboolean
kanso_reorder_list_motion_cb (GtkWidget        *list_box,
                              GdkEventMotion   *ev,
                              KansoReorderList *controller)
{
  gdouble lx, ly;

  if (controller->press_row == NULL)
    return FALSE;

  if (!(ev->state & GDK_BUTTON1_MASK))
    {
      if (controller->drag_active)
        kanso_reorder_list_finish_drag (controller, TRUE);
      else
        controller->press_row = NULL;
      return FALSE;
    }

  if (!kanso_reorder_list_event_coords (list_box, (GdkEvent *) ev, &lx, &ly))
    return FALSE;

  if (!controller->drag_active)
    {
      if (ABS (ly - controller->press_y) < KANSO_REORDER_DRAG_THRESHOLD)
        return FALSE;

      if (!kanso_reorder_list_drag_start (controller, ly))
        {
          controller->press_row = NULL;
          return FALSE;
        }
      return TRUE;
    }

  controller->drag_cursor_y = ly;
  kanso_reorder_list_drag_recompute_targets (controller);
  return TRUE;
}



static gboolean
kanso_reorder_list_release_cb (GtkWidget        *list_box,
                               GdkEventButton   *ev,
                               KansoReorderList *controller)
{
  if (ev->button != 1)
    return FALSE;

  if (controller->drag_active)
    {
      gdouble lx, ly;

      if (kanso_reorder_list_event_coords (list_box, (GdkEvent *) ev, &lx, &ly))
        {
          controller->drag_cursor_y = ly;
          kanso_reorder_list_drag_recompute_targets (controller);
        }
      kanso_reorder_list_finish_drag (controller, TRUE);
      return FALSE;
    }

  controller->press_row = NULL;
  return FALSE;
}



static gboolean
kanso_reorder_list_grab_broken_cb (GtkWidget          *list_box,
                                   GdkEventGrabBroken *ev,
                                   KansoReorderList   *controller)
{
  if (controller->drag_active || controller->press_row != NULL)
    kanso_reorder_list_cancel_drag (controller);
  return FALSE;
}



static gboolean
kanso_reorder_list_dialog_key_press_cb (GtkWidget        *dialog,
                                        GdkEventKey      *ev,
                                        KansoReorderList *controller)
{
  GdkModifierType mods;

  if (ev->keyval == GDK_KEY_Escape && (controller->drag_active || controller->press_row != NULL))
    {
      kanso_reorder_list_cancel_drag (controller);
      return TRUE;
    }

  if (controller->drag_active || controller->list_box == NULL)
    return FALSE;

  /* Support Alt+Up / Alt+Down keyboard reordering when the list has focus */
  mods = ev->state & gtk_accelerator_get_default_mod_mask ();
  if (mods == GDK_MOD1_MASK
      && (ev->keyval == GDK_KEY_Up || ev->keyval == GDK_KEY_KP_Up
          || ev->keyval == GDK_KEY_Down || ev->keyval == GDK_KEY_KP_Down))
    {
      GtkWidget     *focus = gtk_window_get_focus (GTK_WINDOW (dialog));
      GtkListBoxRow *selected;
      GList         *children;
      gint           idx, target, n_rows;

      if (focus == NULL || (focus != controller->list_box && !gtk_widget_is_ancestor (focus, controller->list_box)))
        return FALSE;

      selected = gtk_list_box_get_selected_row (GTK_LIST_BOX (controller->list_box));
      if (selected == NULL)
        return FALSE;

      children = gtk_container_get_children (GTK_CONTAINER (controller->list_box));
      n_rows = (gint) g_list_length (children);
      g_list_free (children);

      idx = gtk_list_box_row_get_index (selected);
      target = (ev->keyval == GDK_KEY_Up || ev->keyval == GDK_KEY_KP_Up) ? (idx - 1) : (idx + 1);
      if (idx < 0 || target < 0 || target >= n_rows)
        return TRUE;

      kanso_reorder_list_swap_rows (controller, idx, target, TRUE, GTK_WIDGET (selected));

      if (controller->callbacks.on_live_move != NULL)
        controller->callbacks.on_live_move (controller, idx, target, controller->user_data);

      if (controller->callbacks.on_commit != NULL)
        controller->callbacks.on_commit (controller, idx, target, controller->user_data);

      if (controller->callbacks.on_state_changed != NULL)
        controller->callbacks.on_state_changed (controller, target, n_rows, controller->user_data);

      return TRUE;
    }

  return FALSE;
}



static void
kanso_reorder_list_list_destroy_cb (GtkWidget        *list_box,
                                    KansoReorderList *controller)
{
  kanso_reorder_list_stop_animations (controller);
  controller->drag_active = FALSE;
  controller->press_row = NULL;
  controller->drag_row = NULL;
  g_clear_pointer (&controller->drag_slots, g_array_unref);
}



KansoReorderList *
kanso_reorder_list_attach (GtkWidget                       *dialog,
                           GtkWidget                       *scrolled_window,
                           GtkWidget                       *list_box,
                           const KansoReorderListCallbacks *callbacks,
                           gpointer                         user_data)
{
  KansoReorderList *controller;

  g_return_val_if_fail (GTK_IS_LIST_BOX (list_box), NULL);
  g_return_val_if_fail (dialog == NULL || GTK_IS_WIDGET (dialog), NULL);
  g_return_val_if_fail (scrolled_window == NULL || GTK_IS_SCROLLED_WINDOW (scrolled_window), NULL);

  controller = g_new0 (KansoReorderList, 1);
  controller->dialog = dialog;
  controller->swin = scrolled_window;
  controller->list_box = list_box;
  if (callbacks != NULL)
    controller->callbacks = *callbacks;
  controller->user_data = user_data;

  if (dialog != NULL)
    g_object_add_weak_pointer (G_OBJECT (dialog), (gpointer *) &controller->dialog);
  if (scrolled_window != NULL)
    g_object_add_weak_pointer (G_OBJECT (scrolled_window), (gpointer *) &controller->swin);
  g_object_add_weak_pointer (G_OBJECT (list_box), (gpointer *) &controller->list_box);

  gtk_widget_add_events (list_box,
                         GDK_BUTTON_PRESS_MASK
                         | GDK_BUTTON_RELEASE_MASK
                         | GDK_POINTER_MOTION_MASK
                         | GDK_BUTTON1_MOTION_MASK);

  controller->list_draw_id = g_signal_connect (G_OBJECT (list_box), "draw",
                                               G_CALLBACK (kanso_reorder_list_draw_cb), controller);
  controller->list_alloc_id = g_signal_connect_after (G_OBJECT (list_box), "size-allocate",
                                                      G_CALLBACK (kanso_reorder_list_alloc_cb), controller);
  controller->list_press_id = g_signal_connect (G_OBJECT (list_box), "button-press-event",
                                                G_CALLBACK (kanso_reorder_list_press_cb), controller);
  controller->list_motion_id = g_signal_connect (G_OBJECT (list_box), "motion-notify-event",
                                                 G_CALLBACK (kanso_reorder_list_motion_cb), controller);
  controller->list_release_id = g_signal_connect (G_OBJECT (list_box), "button-release-event",
                                                  G_CALLBACK (kanso_reorder_list_release_cb), controller);
  controller->list_grab_broken_id = g_signal_connect (G_OBJECT (list_box), "grab-broken-event",
                                                      G_CALLBACK (kanso_reorder_list_grab_broken_cb), controller);
  controller->list_destroy_id = g_signal_connect (G_OBJECT (list_box), "destroy",
                                                  G_CALLBACK (kanso_reorder_list_list_destroy_cb), controller);

  if (dialog != NULL)
    controller->dialog_key_press_id = g_signal_connect (G_OBJECT (dialog), "key-press-event",
                                                        G_CALLBACK (kanso_reorder_list_dialog_key_press_cb), controller);

  return controller;
}



void
kanso_reorder_list_destroy (KansoReorderList *controller)
{
  if (controller == NULL)
    return;

  kanso_reorder_list_set_drag_cursor (controller, FALSE);
  kanso_reorder_list_stop_animations (controller);

  if (controller->dialog != NULL)
    {
      if (controller->dialog_key_press_id != 0)
        g_signal_handler_disconnect (controller->dialog, controller->dialog_key_press_id);
      g_object_remove_weak_pointer (G_OBJECT (controller->dialog), (gpointer *) &controller->dialog);
      controller->dialog = NULL;
    }

  if (controller->swin != NULL)
    {
      g_object_remove_weak_pointer (G_OBJECT (controller->swin), (gpointer *) &controller->swin);
      controller->swin = NULL;
    }

  if (controller->list_box != NULL)
    {
      if (controller->list_draw_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_draw_id);
      if (controller->list_alloc_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_alloc_id);
      if (controller->list_press_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_press_id);
      if (controller->list_motion_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_motion_id);
      if (controller->list_release_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_release_id);
      if (controller->list_grab_broken_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_grab_broken_id);
      if (controller->list_destroy_id != 0)
        g_signal_handler_disconnect (controller->list_box, controller->list_destroy_id);
      g_object_remove_weak_pointer (G_OBJECT (controller->list_box), (gpointer *) &controller->list_box);
      controller->list_box = NULL;
    }

  controller->press_row = NULL;
  controller->drag_row = NULL;
  controller->drag_active = FALSE;
  g_clear_pointer (&controller->drag_slots, g_array_unref);
  g_clear_pointer (&controller->anim_items, g_hash_table_destroy);

  g_free (controller);
}



gboolean
kanso_reorder_list_is_dragging (const KansoReorderList *controller)
{
  return controller != NULL && controller->drag_active;
}



void
kanso_reorder_list_stop_animations (KansoReorderList *controller)
{
  if (controller == NULL)
    return;

  if (controller->anim_tick_id != 0)
    {
      if (controller->list_box != NULL)
        gtk_widget_remove_tick_callback (controller->list_box, controller->anim_tick_id);
      controller->anim_tick_id = 0;
    }
  controller->anim_last_time = 0;
  controller->top_child = NULL;
  if (controller->anim_items != NULL)
    g_hash_table_remove_all (controller->anim_items);
}



void
kanso_reorder_list_finish_drag (KansoReorderList *controller,
                                gboolean          commit)
{
  GtkWidget            *drag_row;
  KansoReorderAnimItem *drag_item;
  gdouble               final_y = 0.0;
  gint                  orig_idx, target_idx, n_rows = 0;

  if (controller == NULL)
    return;

  if (!controller->drag_active)
    {
      controller->press_row = NULL;
      return;
    }

  drag_row = controller->drag_row;
  orig_idx = controller->drag_orig_idx;
  target_idx = controller->drag_target_idx;

  if (controller->drag_slots != NULL
      && controller->drag_slots->len >= 2
      && orig_idx >= 0
      && orig_idx < (gint) controller->drag_slots->len)
    {
      n_rows = (gint) controller->drag_slots->len;
      if (!commit)
        {
          if (controller->drag_live_idx != orig_idx)
            {
              gint prev_live = controller->drag_live_idx;
              controller->drag_live_idx = orig_idx;
              if (controller->callbacks.on_live_move != NULL)
                controller->callbacks.on_live_move (controller, prev_live, orig_idx, controller->user_data);
            }
          controller->drag_target_idx = orig_idx;
          for (gint i = 0; i < n_rows; i++)
            {
              KansoReorderDragSlot *s = &g_array_index (controller->drag_slots, KansoReorderDragSlot, i);
              KansoReorderAnimItem *item = kanso_reorder_list_anim_get_or_create (controller, s->row, s->alloc.y);
              item->target_y = (gdouble) s->alloc.y;
            }
          target_idx = orig_idx;
        }
      final_y = kanso_reorder_list_drag_slot_y (controller, target_idx);
    }

  if (drag_row != NULL
      && controller->anim_items != NULL
      && (drag_item = g_hash_table_lookup (controller->anim_items, drag_row)) != NULL)
    {
      drag_item->target_y = final_y;
      drag_item->vel_y = 0.0;
    }

  kanso_reorder_list_set_drag_cursor (controller, FALSE);

  controller->top_child = drag_row;
  controller->drag_active = FALSE;
  controller->drag_row = NULL;
  controller->press_row = NULL;
  controller->drag_catchup_y = 0.0;
  g_clear_pointer (&controller->drag_slots, g_array_unref);

  if (commit && drag_row != NULL && target_idx != orig_idx && controller->list_box != NULL)
    {
      g_object_ref (drag_row);
      gtk_container_remove (GTK_CONTAINER (controller->list_box), drag_row);
      gtk_list_box_insert (GTK_LIST_BOX (controller->list_box), drag_row, target_idx);
      g_object_unref (drag_row);
      gtk_list_box_select_row (GTK_LIST_BOX (controller->list_box), GTK_LIST_BOX_ROW (drag_row));

      if (controller->callbacks.on_commit != NULL)
        controller->callbacks.on_commit (controller, orig_idx, target_idx, controller->user_data);
    }

  if (controller->callbacks.on_state_changed != NULL && n_rows > 0)
    controller->callbacks.on_state_changed (controller, target_idx, n_rows, controller->user_data);

  if (controller->anim_items != NULL && g_hash_table_size (controller->anim_items) > 0)
    kanso_reorder_list_anim_ensure_tick (controller);
  if (controller->list_box != NULL)
    gtk_widget_queue_draw (controller->list_box);
}



void
kanso_reorder_list_cancel_drag (KansoReorderList *controller)
{
  if (controller == NULL)
    return;

  if (controller->drag_active)
    kanso_reorder_list_finish_drag (controller, FALSE);
  else
    controller->press_row = NULL;
}



static void
kanso_reorder_list_ensure_y_visible (KansoReorderList *controller,
                                     gdouble           target_y,
                                     gdouble           target_h)
{
  GtkAdjustment *vadj;
  gdouble        v_val, v_page, v_upper, max_scroll;

  if (controller == NULL || controller->swin == NULL || target_h <= 0.0)
    return;

  vadj = gtk_scrolled_window_get_vadjustment (GTK_SCROLLED_WINDOW (controller->swin));
  if (vadj == NULL)
    return;

  v_val = gtk_adjustment_get_value (vadj);
  v_page = gtk_adjustment_get_page_size (vadj);
  v_upper = gtk_adjustment_get_upper (vadj);
  max_scroll = MAX (0.0, v_upper - v_page);

  if (target_y < v_val)
    gtk_adjustment_set_value (vadj, CLAMP (target_y, 0.0, max_scroll));
  else if (target_y + target_h > v_val + v_page)
    gtk_adjustment_set_value (vadj, CLAMP (target_y + target_h - v_page, 0.0, max_scroll));
}



void
kanso_reorder_list_swap_rows (KansoReorderList *controller,
                              gint              index_a,
                              gint              index_b,
                              gboolean          animate,
                              GtkWidget        *primary_row)
{
  GtkListBoxRow *row_a;
  GtkListBoxRow *row_b;
  GtkAllocation  alloc_a = { 0, 0, 0, 0 };
  GtkAllocation  alloc_b = { 0, 0, 0, 0 };
  gboolean       selected_a;
  gboolean       selected_b;
  gboolean       had_focus;
  gboolean       mapped;

  if (controller == NULL || controller->list_box == NULL || index_a == index_b)
    return;

  if (index_a > index_b)
    {
      gint tmp = index_a;
      index_a = index_b;
      index_b = tmp;
    }

  row_a = gtk_list_box_get_row_at_index (GTK_LIST_BOX (controller->list_box), index_a);
  row_b = gtk_list_box_get_row_at_index (GTK_LIST_BOX (controller->list_box), index_b);
  if (row_a == NULL || row_b == NULL)
    return;

  had_focus = primary_row != NULL && gtk_widget_has_focus (primary_row);
  mapped = gtk_widget_get_mapped (controller->list_box);

  if (mapped)
    {
      gtk_widget_get_allocation (GTK_WIDGET (row_a), &alloc_a);
      gtk_widget_get_allocation (GTK_WIDGET (row_b), &alloc_b);
      if (animate)
        {
          kanso_reorder_list_anim_get_or_create (controller, GTK_WIDGET (row_a), alloc_a.y);
          kanso_reorder_list_anim_get_or_create (controller, GTK_WIDGET (row_b), alloc_b.y);
          controller->top_child = primary_row;
        }
    }

  selected_a = gtk_list_box_row_is_selected (row_a);
  selected_b = gtk_list_box_row_is_selected (row_b);

  g_object_ref (row_a);
  g_object_ref (row_b);
  gtk_container_remove (GTK_CONTAINER (controller->list_box), GTK_WIDGET (row_b));
  gtk_container_remove (GTK_CONTAINER (controller->list_box), GTK_WIDGET (row_a));
  gtk_list_box_insert (GTK_LIST_BOX (controller->list_box), GTK_WIDGET (row_b), index_a);
  gtk_list_box_insert (GTK_LIST_BOX (controller->list_box), GTK_WIDGET (row_a), index_b);
  g_object_unref (row_a);
  g_object_unref (row_b);

  if (selected_a)
    gtk_list_box_select_row (GTK_LIST_BOX (controller->list_box), row_a);
  else if (selected_b)
    gtk_list_box_select_row (GTK_LIST_BOX (controller->list_box), row_b);

  if (had_focus && primary_row != NULL)
    gtk_widget_grab_focus (primary_row);

  if (mapped && primary_row != NULL)
    {
      if (primary_row == GTK_WIDGET (row_b))
        kanso_reorder_list_ensure_y_visible (controller, (gdouble) alloc_a.y, (gdouble) alloc_b.height);
      else if (primary_row == GTK_WIDGET (row_a))
        kanso_reorder_list_ensure_y_visible (controller,
                                             (gdouble) (alloc_b.y + alloc_b.height - alloc_a.height),
                                             (gdouble) alloc_a.height);
    }
}



GtkWidget *
kanso_reorder_list_create_grip_icon (void)
{
  GtkWidget *grip;

  grip = gtk_image_new_from_icon_name ("list-drag-handle-symbolic", GTK_ICON_SIZE_MENU);
  gtk_image_set_pixel_size (GTK_IMAGE (grip), 16);
  gtk_widget_set_opacity (grip, 0.45);
  gtk_widget_set_valign (grip, GTK_ALIGN_CENTER);
  gtk_widget_set_margin_start (grip, 6);
  gtk_widget_set_margin_end (grip, 2);
  return grip;
}
