//! Mouse input: clicks and drags routed by pane (nvim gets editor clicks
//! and drags as `nvim_input_mouse`), pane border resizing, the wheel, and
//! the right-click menu.

use super::{NvimView, PAD, SIDE_STEP};
use crate::panes::Focus;
use crate::titlebar;
use gpui::{
    Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollWheelEvent, Window,
};
use std::time::Instant;

impl NvimView {
    /// Grid cell under a window position (below the titlebar).
    fn cell_at(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        let m = self.metrics?;
        let col = (f32::from(pos.x) - PAD) / f32::from(m.cell_w);
        let row = (f32::from(pos.y) - PAD - titlebar::HEIGHT) / f32::from(m.cell_h);
        (col >= 0.0 && row >= 0.0).then_some((col as usize, row as usize))
    }

    pub(super) fn on_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An MCP request waiting on you: answered with keys, clicks do nothing.
        if self.ws.approval.is_some() {
            return;
        }
        // A click takes <C-w><Space>'s labels and the key help down (and
        // does what it does).
        self.ws.picker = None;
        self.ws.help = None;
        if self.ws.menu.as_ref().is_some_and(|m| m.window.is_some()) {
            // Open in a pane's window: a click here just closes it.
            self.ws.menu = None;
            cx.notify();
            return;
        }
        if self.ws.menu.is_some() {
            // An item, or anywhere else just closes it.
            let (col, row) = self
                .cell_at(ev.position)
                .unwrap_or((usize::MAX, usize::MAX));
            let action = self.ws.menu_click(col, row, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        if self.ws.launcher.is_some() {
            if let Some((col, row)) = self.cell_at(ev.position) {
                if let crate::workspace::Action::Feed(keys) =
                    self.ws.launcher_click(col, row, &mut self.app)
                {
                    self.nvim.input(&keys);
                }
                self.report_focus();
            }
            cx.notify();
            return;
        }
        if self.ws.splash.is_some() && !self.ws.modal() {
            if let Some((col, row)) = self.cell_at(ev.position) {
                if let Some(action) = self.ws.splash_click(col, row, &mut self.app) {
                    if let crate::workspace::Action::Feed(keys) = action {
                        self.nvim.input(&keys);
                    }
                    self.report_focus();
                    cx.notify();
                    return;
                }
            }
        }
        if self.ws.form.is_some() {
            // Modal: clicks go to the form (or its open field).
            if let Some((col, row)) = self.cell_at(ev.position) {
                if !self.field_click(col, row) {
                    self.ws.form_click(col, row, &mut self.app);
                }
            }
            cx.notify();
            return;
        }
        if let Some(f) = &self.ws.save_form {
            if let Some((col, row)) = self.cell_at(ev.position) {
                // Save while typing: the field's value has to arrive first.
                if f.field.is_some() && f.on_save_button(col, row) {
                    self.app.commit_field_as("save");
                } else if !self.field_click(col, row) {
                    self.ws.save_form_click(col, row, &mut self.app);
                }
            }
            cx.notify();
            return;
        }
        // While nvim's picker is up for a choice, clicks are nvim's.
        if let Some(f) = self.ws.vars_form.as_ref().filter(|f| !f.picking) {
            if let Some((col, row)) = self.cell_at(ev.position) {
                // Run while typing: the field's value has to arrive first.
                if f.field.is_some() && f.on_run_button(col, row) {
                    self.app.commit_field_as("save");
                } else if !self.field_click(col, row) {
                    self.ws.vars_click(col, row, &mut self.app);
                }
            }
            cx.notify();
            return;
        }
        if let Some(m) = self.metrics {
            let col = (f32::from(ev.position.x) - PAD) / f32::from(m.cell_w);
            let row = (f32::from(ev.position.y) - PAD - titlebar::HEIGHT) / f32::from(m.cell_h);
            if let Some(b) = self.ws.border_at(col, row) {
                if ev.click_count >= 2 {
                    self.ws.reset_border(b);
                } else {
                    self.border_drag = Some(b);
                }
                cx.notify();
                return;
            }
        }
        let Some((col, row)) = self.cell_at(ev.position) else {
            return;
        };
        if self.field_click(col, row) {
            return;
        }
        // Outside the editor, the cell editor's float closes (in it, nvim
        // sees the click and the float closes on leaving its window).
        if !self.ws.layout.editor.contains(col, row) {
            self.app.close_cell_editor();
        }
        // The status bar, under the panes: retry a connection that failed,
        // else the launcher.
        if row >= self.ws.layout.rows {
            if matches!(self.app.conn_state, crate::app::ConnState::Failed(_)) {
                self.app.reconnect(None);
            } else {
                self.ws.open_launcher(&self.app);
            }
            cx.notify();
            return;
        }
        // A tab: show it (nvim switches; the bar follows).
        if let Some(tab) = self.ws.tab_at(col, row) {
            if let Some(buf) = tab {
                self.app.show_tab(buf);
                self.ws.set_focus(Focus::Editor);
                self.report_focus();
            }
            cx.notify();
            return;
        }
        if let Some(r) = self.ws.inspector_row(col, row) {
            let action = self.ws.inspector_click(r, ev.click_count, &mut self.app);
            self.stay_in_main();
            self.run_action(action, cx);
            self.report_focus();
            cx.notify();
            return;
        }
        let Some((pane, c, r)) = self.ws.hit(col, row) else {
            return;
        };
        self.ws.click(pane, c, r, ev.click_count, &mut self.app);
        // What the click asked the app for (a saved query's variables form,
        // say) shows now, not whenever nvim next sends something.
        self.ws.sync(&mut self.app);
        if pane == Focus::Editor {
            self.nvim
                .input_mouse("left", "press", "", r as u64, c as u64);
            self.editor_press = Some((r as u64, c as u64));
        }
        self.report_focus();
        cx.notify();
    }

    /// With a field open: a click on it goes to nvim's field window (true);
    /// anywhere else keeps its value and the click carries on (false).
    fn field_click(&mut self, col: usize, row: usize) -> bool {
        if !self.ws.field_open() {
            return false;
        }
        let grid = self.field_grid().map(|g| g.grid);
        let lines = self.field_lines();
        match (self.ws.field_rect(), grid) {
            (Some((fc, fr, w, h)), Some(grid))
                if (fr..fr + h.min(lines)).contains(&row) && (fc..fc + w).contains(&col) =>
            {
                let (r, c) = ((row - fr) as u64, (col - fc) as u64);
                self.nvim.input_mouse_on(grid, "left", "press", "", r, c);
                self.nvim.input_mouse_on(grid, "left", "release", "", r, c);
                true
            }
            _ => {
                self.app.commit_field();
                false
            }
        }
    }

    /// Right-click: the pane's menu, with its cursor moved there first (in
    /// the editor, unless there's a visual selection to act on).
    /// Middle click on a tab closes it.
    pub(super) fn on_middle_down(
        &mut self,
        ev: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ws.modal() || self.ws.launcher.is_some() {
            return;
        }
        let Some((col, row)) = self.cell_at(ev.position) else {
            return;
        };
        if let Some(Some(buf)) = self.ws.tab_at(col, row) {
            self.app.close_tab(buf);
            cx.notify();
        }
    }

    pub(super) fn on_right_down(
        &mut self,
        ev: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((col, row)) = self.cell_at(ev.position) else {
            return;
        };
        if self.ws.modal() || self.ws.launcher.is_some() || row >= self.ws.layout.rows {
            return;
        }
        if self.ws.field_open() {
            self.app.commit_field();
        }
        let visual = self.frame.as_ref().is_some_and(|f| f.visual);
        if let Some((crate::panes::Focus::Editor, c, r)) = self.ws.hit(col, row) {
            if !visual {
                self.nvim
                    .input_mouse("left", "press", "", r as u64, c as u64);
                self.nvim
                    .input_mouse("left", "release", "", r as u64, c as u64);
            }
        }
        let on_inspector = self.ws.inspector_row(col, row).is_some();
        self.ws.open_menu(col, row, visual);
        if on_inspector {
            self.stay_in_main();
        }
        self.report_focus();
        cx.notify();
    }

    pub(super) fn on_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(m) = &self.ws.menu {
            if m.window.is_some() {
                return;
            }
            if let Some((col, row)) = self.cell_at(ev.position) {
                if self.ws.menu_hover(col, row) {
                    cx.notify();
                }
            }
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            // Just moving: the saved pane and explorer show what a click would do.
            let (col, row) = self.cell_at(ev.position).unwrap_or((usize::MAX, usize::MAX));
            if self.ws.hover(col, row) {
                cx.notify();
            }
            return;
        }
        let Some(m) = self.metrics else { return };
        // Off the window's top/left edge counts as the first cell.
        let col = ((f32::from(ev.position.x) - PAD) / f32::from(m.cell_w)).max(0.0) as usize;
        let row = ((f32::from(ev.position.y) - PAD - titlebar::HEIGHT) / f32::from(m.cell_h))
            .max(0.0) as usize;
        if let Some(b) = self.border_drag {
            self.ws.drag_border(b, col, row);
            cx.notify();
            return;
        }
        if let Some(last) = self.editor_press {
            // A drag that began in the editor stays in it (visual selection in nvim).
            let e = self.ws.layout.editor;
            let c = (col.clamp(e.col, e.col + e.cols.max(1) - 1) - e.col) as u64;
            let r = (row.clamp(e.row, e.row + e.rows.max(1) - 1) - e.row) as u64;
            if (r, c) != last {
                self.nvim.input_mouse("left", "drag", "", r, c);
                self.editor_press = Some((r, c));
            }
            return;
        }
        if self.ws.drag(col, row) {
            cx.notify();
        }
    }

    pub(super) fn on_mouse_up(
        &mut self,
        _ev: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.border_drag.take().is_some() {
            self.ws.save_splits();
        }
        self.ws.end_drag();
        if let Some((r, c)) = self.editor_press.take() {
            self.nvim.input_mouse("left", "release", "", r, c);
        }
    }

    pub(super) fn on_scroll(
        &mut self,
        ev: &ScrollWheelEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = self.metrics else { return };
        if self.ws.modal() {
            return;
        }
        // The wheel does nothing while the menu is open (as with a mac
        // menu). Closing it here closed it right after a two-finger click
        // on a trackpad, which sends a little scroll with the click.
        if self.ws.menu.is_some() {
            return;
        }
        if self.ws.launcher.is_some() {
            let lines = match ev.delta {
                ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(m.cell_h),
                ScrollDelta::Lines(l) => l.y,
            };
            self.scroll_acc += lines;
            let whole = self.scroll_acc.trunc();
            self.scroll_acc -= whole;
            if whole != 0.0 {
                self.ws.launcher_scroll(-(whole as isize));
                cx.notify();
            }
            return;
        }
        // Positive is wheel up / left: show earlier rows / columns.
        let (lines, cells) = match ev.delta {
            ScrollDelta::Pixels(p) => (
                f32::from(p.y) / f32::from(m.cell_h),
                f32::from(p.x) / f32::from(m.cell_w),
            ),
            ScrollDelta::Lines(l) => (l.y, l.x * SIDE_STEP),
        };
        let Some((gcol, grow)) = self.cell_at(ev.position) else {
            return;
        };
        if self.ws.inspector_row(gcol, grow).is_some() {
            self.scroll_acc += lines;
            let whole = self.scroll_acc.trunc();
            self.scroll_acc -= whole;
            if whole != 0.0 {
                self.ws.inspector_scroll(-(whole as isize));
                cx.notify();
            }
            return;
        }
        let Some((pane, col, row)) = self.ws.hit(gcol, grow) else {
            return;
        };
        self.scroll_acc += lines;
        self.scroll_acc_x += cells;
        let side = (self.scroll_acc_x / SIDE_STEP).trunc();
        self.scroll_acc_x -= side * SIDE_STEP;
        if pane != Focus::Editor {
            let whole = self.scroll_acc.trunc();
            self.scroll_acc -= whole;
            self.ws.scroll(pane, -(whole as isize));
            self.ws.scroll_cols(pane, -(side as isize));
            cx.notify();
            return;
        }
        let (row, col) = (row as u64, col as u64);
        let mut mods = String::new();
        if ev.modifiers.control {
            mods.push('C');
        }
        if ev.modifiers.shift {
            mods.push('S');
        }
        let wheel = |dir: &str| {
            self.lat.borrow_mut().on_key(Instant::now());
            self.nvim.input_mouse("wheel", dir, &mods, row, col);
        };
        while self.scroll_acc.abs() >= 1.0 {
            wheel(if self.scroll_acc > 0.0 { "up" } else { "down" });
            self.scroll_acc -= self.scroll_acc.signum();
        }
        for _ in 0..side.abs() as usize {
            wheel(if side > 0.0 { "left" } else { "right" });
        }
    }
}
