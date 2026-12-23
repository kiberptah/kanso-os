//! Studio navigation follows the gallery layout, independent of pixel positions.
use gtk::gdk::{keys::constants as key, EventKey, ModifierType};
use gtk::glib::{Propagation, WeakRef};
use gtk::prelude::*;
use gtk::{ListBox, ListBoxRow, RadioButton, Widget};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// Arrows follow visual neighbors. Tab finishes a logical group before moving
// to its sibling, even if the two columns have different numbers of controls.
type Rows = Vec<Vec<Widget>>;

#[derive(Clone, Copy, PartialEq)]
enum Order<'a> {
    Visual,
    Vertical(&'a Widget),
    Logical,
}

fn rows(widget: &Widget, order: Order<'_>) -> Rows {
    if !widget.is_mapped() || !widget.is_sensitive() {
        return vec![];
    }
    if let Some(pane) = widget.downcast_ref::<gtk::Paned>() {
        let mut result = pane.child1().map_or_else(Vec::new, |w| rows(&w, order));
        result.push(vec![widget.clone()]);
        if let Some(right) = pane.child2() {
            result.extend(rows(&right, order));
        }
        return result;
    }
    // GtkGrid enumerates children in reverse attachment order. The calendar
    // has one row of navigation buttons and a single stop for the selected day.
    if let Some(grid) = widget
        .downcast_ref::<gtk::Grid>()
        .filter(|g| g.style_context().has_class("date-picker"))
    {
        let header = (0..7)
            .filter_map(|x| grid.child_at(x, 0))
            .filter(|w| w.can_focus())
            .collect();
        let selection = grid
            .children()
            .into_iter()
            .filter(|w| w.can_focus() && w.style_context().has_class("date-day"))
            .collect();
        return vec![header, selection];
    }
    let mut result = Vec::new();
    if widget.can_focus() && !widget.is::<gtk::ScrolledWindow>() {
        result.push(vec![widget.clone()]);
        // GTK can leave the contents mapped while an expander is closed.
        if !widget
            .downcast_ref::<gtk::Expander>()
            .is_some_and(|e| e.is_expanded())
        {
            return result;
        }
    }
    if let Some(container) = widget.downcast_ref::<gtk::Container>() {
        let horizontal = widget
            .downcast_ref::<gtk::Box>()
            .is_some_and(|b| b.orientation() == gtk::Orientation::Horizontal);
        // Stay in the active column when neighboring groups have more rows.
        if let Order::Vertical(current) = order {
            if horizontal && widget.style_context().has_class("parallel-columns") {
                if let Some(column) = container
                    .children()
                    .iter()
                    .find(|c| current.is_ancestor(*c))
                {
                    return rows(column, order);
                }
            }
        }
        // Include the internal toggle of GtkComboBoxText.
        container.forall(|child| {
            let group = rows(child, order);
            if horizontal && order != Order::Logical {
                for (i, row) in group.into_iter().enumerate() {
                    if i == result.len() {
                        result.push(row);
                    } else {
                        result[i].extend(row);
                    }
                }
            } else {
                result.extend(group);
            }
        });
    }
    // Typography has no interactive children. Its viewport is the stop.
    if result.is_empty() && widget.is::<gtk::ScrolledWindow>() {
        result.push(vec![widget.clone()]);
    }
    result
}

// Treat each list as a single stop. A deliberate cursor move wins over selection.
fn tab_stops(rows: &Rows, cursors: &[Widget]) -> Vec<Widget> {
    let mut stops: Vec<Widget> = vec![];
    for w in rows.iter().flatten() {
        if let Some(row) = w.downcast_ref::<ListBoxRow>() {
            if let Some(last) = stops.iter_mut().find(|prev| prev.parent() == w.parent()) {
                if cursors.contains(w) || (row.is_selected() && !cursors.contains(last)) {
                    *last = w.clone();
                }
                continue;
            }
        }
        stops.push(w.clone());
    }
    stops
}

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Tab,
    BackTab,
    Escape,
    Enter,
    Up,
    Down,
    In,
    Out,
}

use Command::*;

fn command(event: &EventKey, direction: gtk::TextDirection) -> Option<Command> {
    let mods = event.state() & gtk::accelerator_get_default_mod_mask();
    match event.keyval() {
        key::Tab | key::KP_Tab | key::ISO_Left_Tab
            if (mods - ModifierType::SHIFT_MASK).is_empty() =>
        {
            Some(
                if event.keyval() == key::ISO_Left_Tab || mods.contains(ModifierType::SHIFT_MASK) {
                    BackTab
                } else {
                    Tab
                },
            )
        }
        _ if !mods.is_empty() => None,
        key::Escape => Some(Escape),
        key::Return | key::KP_Enter => Some(Enter),
        key::Down | key::KP_Down => Some(Down),
        key::Up | key::KP_Up => Some(Up),
        key::Left | key::KP_Left => Some(if direction == gtk::TextDirection::Rtl {
            In
        } else {
            Out
        }),
        key::Right | key::KP_Right => Some(if direction == gtk::TextDirection::Rtl {
            Out
        } else {
            In
        }),
        _ => None,
    }
}

fn uses_arrows(w: &Widget, cmd: Command) -> bool {
    w.is::<gtk::Scale>()
        || w.is::<gtk::TreeView>()
        || w.downcast_ref::<gtk::Paned>().is_some_and(|pane| {
            if pane.orientation() == gtk::Orientation::Vertical {
                matches!(cmd, Up | Down)
            } else {
                matches!(cmd, In | Out)
            }
        })
        || w.is::<gtk::SpinButton>()
        || w.style_context().has_class("date-day")
        || w.is::<gtk::TextView>()
        || (matches!(cmd, In | Out) && (w.is::<gtk::Entry>() || w.is::<gtk::Label>()))
        || (matches!(cmd, Up | Down) && w.ancestor(gtk::ComboBox::static_type()).is_some())
}

fn move_to(current: &Widget, next: &Widget, cmd: Command) {
    next.grab_focus();
    // Both branches of the folder tree share a selection. Side by side
    // comparison lists keep their selections when the cursor crosses.
    if let Some(row) = next.downcast_ref::<ListBoxRow>() {
        if let Some(list) = row.parent().and_then(|p| p.downcast::<ListBox>().ok()) {
            if current.is_ancestor(&list)
                || (matches!(cmd, Up | Down) && list.style_context().has_class("library-folders"))
            {
                list.select_row(Some(row));
            }
        }
    }
    // Only arrows within a radio group change its value.
    if let (Some(from), Some(to)) = (
        current.downcast_ref::<RadioButton>(),
        next.downcast_ref::<RadioButton>(),
    ) {
        if from.group().contains(to) {
            to.set_active(true);
        }
    }
}

struct Navigation {
    nav: ListBox,
    header: gtk::Box,
    stack: gtk::Stack,
    modes: gtk::Box,
    previous: WeakRef<Widget>,
    cursors: RefCell<Vec<Widget>>,
    // Keep a proportional column when crossing rows of different lengths.
    column: Cell<Option<(usize, usize)>>,
}

impl Navigation {
    fn tab(&self, current: &Widget, page: &Widget, cmd: Command) -> Option<Widget> {
        let cursors = self.cursors.borrow();
        let mut stops = vec![];
        for root in [
            self.nav.upcast_ref(),
            self.header.upcast_ref(),
            page,
            self.modes.upcast_ref(),
        ] {
            stops.extend(tab_stops(&rows(root, Order::Logical), &cursors));
        }
        let i = stops.iter().position(|w| w == current)?;
        let offset = if cmd == BackTab { stops.len() - 1 } else { 1 };
        Some(stops[(i + offset) % stops.len()].clone())
    }

    fn handle(&self, current: &Widget, cmd: Command) -> Option<()> {
        let page = self.stack.visible_child()?;
        let selected = self.nav.selected_row()?.upcast::<Widget>();
        let sidebar = current.is_ancestor(&self.nav);
        let in_page = *current == page || current.is_ancestor(&page);
        let root = if in_page {
            &page
        } else if current.is_ancestor(&self.header) {
            self.header.upcast_ref()
        } else if current.is_ancestor(&self.modes) {
            self.modes.upcast_ref()
        } else if sidebar {
            self.nav.upcast_ref()
        } else {
            return None;
        };

        if !matches!(cmd, Up | Down) {
            self.column.set(None);
        }
        match cmd {
            Tab | BackTab => self.tab(current, &page, cmd)?.grab_focus(),
            Escape if !sidebar => {
                if let Some(search) = current
                    .downcast_ref::<gtk::SearchEntry>()
                    .filter(|s| !s.text().is_empty())
                {
                    search.set_text("");
                    return Some(());
                }
                if in_page {
                    self.previous.set(Some(current));
                }
                selected.grab_focus();
            }
            Enter | In if sidebar => {
                // Ctrl+Up/Down can put the cursor on an unselected page.
                self.nav
                    .select_row(Some(current.downcast_ref::<ListBoxRow>()?));
                let grid = rows(&self.stack.visible_child()?, Order::Logical);
                if let Some(target) = self
                    .previous
                    .upgrade()
                    .filter(|w| grid.iter().flatten().any(|t| t == w))
                {
                    target.grab_focus();
                } else {
                    tab_stops(&grid, &[]).first()?.grab_focus();
                }
            }
            Escape | Enter => return None,
            _ if uses_arrows(current, cmd) => return None,
            Up | Down if current.is::<gtk::ScrolledWindow>() => {
                let scroll = current.downcast_ref::<gtk::ScrolledWindow>()?.vadjustment();
                let step = scroll.step_increment();
                scroll.set_value(scroll.value() + if cmd == Down { step } else { -step });
            }
            _ => {
                let order = match cmd {
                    Up | Down => Order::Vertical(current),
                    _ => Order::Visual,
                };
                let grid = rows(root, order);
                let (y, x) = grid
                    .iter()
                    .enumerate()
                    .find_map(|(i, row)| row.iter().position(|w| w == current).map(|j| (i, j)))?;
                if cmd == Out && x == 0 && in_page {
                    self.previous.set(Some(current));
                    selected.grab_focus();
                } else if let Some(next) = self.neighbor(&grid, cmd, x, y) {
                    move_to(current, next, cmd);
                }
            }
        }
        Some(())
    }

    fn neighbor<'a>(&self, grid: &'a Rows, cmd: Command, x: usize, y: usize) -> Option<&'a Widget> {
        match cmd {
            Out => grid[y].get(x.checked_sub(1)?),
            In => grid[y].get(x + 1),
            Up | Down => {
                let row = grid.get(if cmd == Up { y.checked_sub(1)? } else { y + 1 })?;
                // A pointer click or a changed layout may have moved the cursor.
                let (col, width) = self
                    .column
                    .get()
                    .filter(|(col, width)| col * grid[y].len() / width == x)
                    .unwrap_or((x, grid[y].len()));
                self.column.set(Some((col, width)));
                row.get(col * row.len() / width)
            }
            _ => None,
        }
    }
}

pub fn install(
    window: &gtk::Window,
    nav: &ListBox,
    header: &gtk::Box,
    stack: &gtk::Stack,
    modes: &gtk::Box,
) {
    let navigation = Rc::new(Navigation {
        nav: nav.clone(),
        header: header.clone(),
        stack: stack.clone(),
        modes: modes.clone(),
        previous: WeakRef::new(),
        cursors: RefCell::default(),
        column: Cell::new(None),
    });
    let state = navigation.clone();
    window.connect_set_focus(move |_, focus| {
        if let Some(row) = focus.filter(|w| w.is::<ListBoxRow>()) {
            let mut cursors = state.cursors.borrow_mut();
            cursors.retain(|w| w.parent() != row.parent());
            cursors.push(row.clone());
        }
    });
    window.connect_key_press_event(move |window, event| {
        // Leave popovers, menus, typing and modified keys with GTK.
        if !navigation.stack.is_sensitive() || gtk::grab_get_current().is_some() {
            return Propagation::Proceed;
        }
        let Some(cmd) = command(event, window.direction()) else {
            return Propagation::Proceed;
        };
        let Some(current) = window.focused_widget() else {
            return Propagation::Proceed;
        };
        if current
            .ancestor(gtk::Stack::static_type())
            .is_some_and(|s| s.style_context().has_class("album-dragging"))
        {
            return Propagation::Proceed;
        }
        if !matches!(cmd, Tab | BackTab) && current.style_context().has_class("shortcut-recording")
        {
            return Propagation::Proceed;
        }
        if navigation.handle(&current, cmd).is_none() {
            return Propagation::Proceed;
        }
        window.set_focus_visible(true);
        Propagation::Stop
    });
}
