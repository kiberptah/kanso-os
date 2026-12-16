/* vi:set et ai sw=2 sts=2 ts=2: */
/*-
 * Copyright (c) 2026 Kanso OS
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

#ifndef __KANSO_REORDER_LIST_H__
#define __KANSO_REORDER_LIST_H__

#include <gtk/gtk.h>

G_BEGIN_DECLS

typedef struct _KansoReorderList KansoReorderList;

typedef struct _KansoReorderListCallbacks
{
  /* Called immediately as the dragged row crosses slots (and on cancel revert)
   * or during Alt+Up/Down keyboard moves so callers can live-sync their model.
   * Optional (may be NULL). */
  void (*on_live_move)     (KansoReorderList *controller,
                            gint              old_index,
                            gint              new_index,
                            gpointer          user_data);

  /* Called once when a drag or Alt+Up/Down keyboard move commits a final
   * position change (orig_index != new_index), after the GtkListBox rows have
   * been reordered. Not called when a drag is cancelled. Optional (may be NULL). */
  void (*on_commit)        (KansoReorderList *controller,
                            gint              orig_index,
                            gint              new_index,
                            gpointer          user_data);

  /* Called when active drag target or keyboard move changes the active row
   * position so callers can update Move Up / Move Down button sensitivity.
   * Optional (may be NULL). */
  void (*on_state_changed) (KansoReorderList *controller,
                            gint              current_index,
                            gint              n_rows,
                            gpointer          user_data);
} KansoReorderListCallbacks;

KansoReorderList *kanso_reorder_list_attach           (GtkWidget                       *dialog,
                                                       GtkWidget                       *scrolled_window,
                                                       GtkWidget                       *list_box,
                                                       const KansoReorderListCallbacks *callbacks,
                                                       gpointer                         user_data);

void              kanso_reorder_list_destroy          (KansoReorderList                *controller);

gboolean          kanso_reorder_list_is_dragging      (const KansoReorderList          *controller);

void              kanso_reorder_list_cancel_drag      (KansoReorderList                *controller);

void              kanso_reorder_list_finish_drag      (KansoReorderList                *controller,
                                                       gboolean                         commit);

void              kanso_reorder_list_stop_animations  (KansoReorderList                *controller);

void              kanso_reorder_list_swap_rows        (KansoReorderList                *controller,
                                                       gint                             index_a,
                                                       gint                             index_b,
                                                       gboolean                         animate,
                                                       GtkWidget                       *primary_row);

GtkWidget        *kanso_reorder_list_create_grip_icon (void);

G_END_DECLS

#endif /* !__KANSO_REORDER_LIST_H__ */
