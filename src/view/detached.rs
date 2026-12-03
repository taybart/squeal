//! Panes in their own windows (`:Squeal <pane> window`, "Pop out" on a
//! pane's right-click menu, the View menu). The main view keeps all the
//! state; a pane window holds a handle to it, redraws whenever it changes,
//! and hands its keys, clicks and wheel back to it.
//!
//! Focus follows the window in front: bringing a pane's window forward
//! focuses that pane, and bringing the main one forward takes focus back
//! from a pane that isn't in it. When a key or pick does something that
//! shows in another window (the launcher, a dialog), that window comes
//! forward; an edit started in the inspector's window opens there. nvim's cmdline and messages show in
//! the window you're typing in (`prompt_pane`).

use super::{NvimView, PAD};
use crate::menu;
use crate::panes::{Focus, Painter, Pane};
use crate::session::WinRect;
use crate::theme::Theme;
use gpui::{
    canvas, div, point, prelude::*, px, rgb, size, AnyWindowHandle, App, Bounds, Context, Entity,
    FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollDelta, ScrollWheelEvent, Subscription, TitlebarOptions, WeakEntity, Window, WindowBounds,
    WindowHandle, WindowOptions,
};

/// A pane's window, from the main view's side.
#[derive(Default)]
pub enum WinState {
    #[default]
    Closed,
    /// Asked for; it opens after this frame.
    Opening,
    Open(WindowHandle<PaneWindow>),
}

/// Bring a window forward, after the current update.
fn activate(w: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = w.update(cx, |_, w, _| w.activate_window());
    });
}

impl NvimView {
    /// Open or close pane windows to match the workspace, and bring forward
    /// the one focus moved to. Windows can't open or close mid-render, so it
    /// happens right after.
    pub(super) fn sync_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main_win = window.window_handle();
        for p in Pane::ALL {
            let want = self.ws.is_detached(p);
            let state = self.windows.entry(p).or_default();
            match (&*state, want) {
                (WinState::Closed, true) => {
                    *state = WinState::Opening;
                    let main = cx.entity();
                    let saved = self.pane_bounds.get(&p).copied();
                    cx.defer(move |cx| {
                        let h = PaneWindow::open(p, main.clone(), main_win, saved, cx);
                        main.update(cx, |v, cx| {
                            let state = v.windows.entry(p).or_default();
                            match h {
                                Some(h) if v.ws.is_detached(p) => *state = WinState::Open(h),
                                // Docked again before it opened.
                                Some(h) => {
                                    *state = WinState::Closed;
                                    close(h, cx);
                                }
                                None => {
                                    *state = WinState::Closed;
                                    v.ws.pane_window_closed(p);
                                    v.nvim.echo(
                                        &format!("squeal: couldn't open the {} window", p.name()),
                                        "ErrorMsg",
                                    );
                                }
                            }
                            cx.notify();
                        });
                    });
                }
                (WinState::Open(h), false) => {
                    let h = *h;
                    *state = WinState::Closed;
                    cx.defer(move |cx| close(h, cx));
                }
                _ => {}
            }
        }
        // Focus moved on its own (a `<C-w>` motion, a command, the grid taking
        // focus for a table opened in the explorer's window): to its window,
        // if squeal is the app in front.
        if self.ws.focus != self.last_focus {
            self.last_focus = self.ws.focus;
            if let Some(front) = cx.active_window() {
                let target = match self.home(None) {
                    Some(p) => self.pane_win(p),
                    None => Some(main_win),
                };
                if let Some(h) = target.filter(|h| *h != front) {
                    activate(h, cx);
                }
            }
        }
    }

    /// A click in the main window gave the grid focus (on the docked
    /// inspector, which works the grid): the main window stays in front,
    /// rather than the grid's own window coming forward.
    pub(super) fn stay_in_main(&mut self) {
        self.last_focus = self.ws.focus;
    }

    /// The pane window you're typing in, if its pane has focus: nvim's
    /// cmdline and messages show there instead of in the main window.
    pub(super) fn prompt_pane(&self) -> Option<Pane> {
        let p = self.key_window?;
        let focused = match p {
            // The inspector's window works the grid.
            Pane::Inspector => self.ws.focus == Focus::Results,
            p => self.ws.focus == p.focus(),
        };
        (focused && self.pane_win(p).is_some() && !self.main_modal()).then_some(p)
    }

    /// `p`'s window, if it's open.
    /// Every pane window that's open.
    pub(super) fn pane_windows(&self) -> impl Iterator<Item = AnyWindowHandle> + '_ {
        self.windows.values().filter_map(|s| match s {
            WinState::Open(h) => Some((*h).into()),
            _ => None,
        })
    }

    fn pane_win(&self, p: Pane) -> Option<AnyWindowHandle> {
        match self.windows.get(&p)? {
            WinState::Open(h) => Some((*h).into()),
            _ => None,
        }
    }

    /// The main window came forward: a pane in another window can't keep focus.
    pub(super) fn main_activated(&mut self, cx: &mut Context<Self>) {
        self.take_menu_bar(cx);
        if self.home(None).is_some() {
            self.ws.set_focus(Focus::Editor);
            self.last_focus = Focus::Editor;
            self.report_focus();
            cx.notify();
        }
    }

    /// `p`'s window came forward: its pane takes focus.
    fn pane_activated(&mut self, p: Pane, cx: &mut Context<Self>) {
        if self.main_modal() || (p.focus() == Focus::Results && self.ws.results.is_none()) {
            return;
        }
        if self.ws.focus != p.focus() {
            self.ws.set_focus(p.focus());
            self.report_focus();
        }
        self.last_focus = self.ws.focus;
        cx.notify();
    }

    /// `p`'s window was closed from its title bar or ⌘W.
    fn pane_window_closed(&mut self, p: Pane, cx: &mut Context<Self>) {
        self.windows.insert(p, WinState::Closed);
        self.ws.pane_window_closed(p);
        self.report_focus();
        cx.notify();
    }

    /// Something that lives in the main window is up: a dialog, the
    /// launcher, or a right-click menu opened there.
    fn main_modal(&self) -> bool {
        self.ws.modal()
            || self.ws.launcher.is_some()
            || self.ws.menu.as_ref().is_some_and(|m| m.window.is_none())
    }

    /// Which window what has focus shows in (None: the main one). `from`:
    /// the pane window the input came from, which keeps it if it shows
    /// there (the inspector's window, with the grid focused).
    fn home(&self, from: Option<Pane>) -> Option<Pane> {
        if let Some(p) = self.ws.menu.as_ref().and_then(|m| m.window) {
            return Some(p);
        }
        if self.main_modal() {
            return None;
        }
        let out = |p: Pane| self.ws.is_detached(p).then_some(p);
        match self.ws.focus {
            Focus::Editor | Focus::Saved => None,
            Focus::Explorer => out(Pane::Explorer),
            // An open field is drawn over the grid, or the inspector.
            Focus::Results if self.ws.field_in_inspector() => out(Pane::Inspector),
            Focus::Results if self.ws.field_open() => out(Pane::Results),
            Focus::Results if from == Some(Pane::Inspector) => Some(Pane::Inspector),
            Focus::Results => out(Pane::Results),
        }
    }

    /// Bring `p`'s window forward (None: the main one) for what focus
    /// moved to, and keep it there.
    pub(super) fn raise(&mut self, p: Option<Pane>, cx: &mut Context<Self>) {
        self.last_focus = self.ws.focus;
        self.raised = true;
        let target = match p {
            Some(p) => self.pane_win(p),
            None => self.main_win,
        };
        if let Some(h) = target.filter(|h| cx.active_window() != Some(*h)) {
            activate(h, cx);
        }
    }

    /// After input in `from`'s window: bring forward the window it shows in.
    fn follow(&self, from: Pane, main_win: AnyWindowHandle, cx: &mut App) {
        if self.raised {
            return;
        }
        match self.home(Some(from)) {
            Some(p) if p == from => {}
            Some(p) => {
                if let Some(h) = self.pane_win(p) {
                    activate(h, cx);
                }
            }
            None => activate(main_win, cx),
        }
    }

    /// A key in `p`'s window: that pane's keys (the grid's in the inspector:
    /// `j`/`k` change the row, `h`/`l` the field).
    fn pane_window_key(&mut self, p: Pane, ks: &gpui::Keystroke, cx: &mut Context<Self>) {
        self.key_window = Some(p);
        // A grid field open over the inspector's grid keeps its keys.
        let field_elsewhere =
            p == Pane::Inspector && self.ws.field_open() && !self.ws.field_in_inspector();
        if !self.main_modal() && !field_elsewhere && self.ws.menu.is_none() {
            self.pane_activated(p, cx);
        }
        // An edit started here (`i`, `<CR>`…) opens over the value here.
        self.ws.edit_from_inspector(p == Pane::Inspector);
        self.key(ks, cx);
        self.ws.edit_from_inspector(false);
        cx.notify();
    }

    /// What `p`'s window paints: None until the main window has drawn once
    /// (font, metrics, colors).
    fn pane_paint(&self, p: Pane) -> Option<PanePaint> {
        let frame = self.frame.as_ref()?;
        let t = Theme::from_frame(frame);
        let menu = self.ws.menu.clone().filter(|m| m.window == Some(p));
        let content = match p {
            Pane::Explorer => {
                let badge = self
                    .ws
                    .explorer
                    .conn
                    .as_deref()
                    .and_then(|c| self.ws.badge(c, &t));
                Content::Explorer(self.ws.explorer.clone(), badge)
            }
            Pane::Results | Pane::Inspector => match self.ws.results.clone() {
                None => Content::Empty,
                Some(v) => {
                    let badge = self.ws.badge(&v.set.conn, &t);
                    let field = self
                        .ws
                        .detached_field_rect(p)
                        .filter(|_| self.field_grid().is_some())
                        .map(|r| (r, frame.clone()));
                    if p == Pane::Inspector {
                        Content::Inspector(v, badge, field)
                    } else {
                        Content::Results(v, badge, field)
                    }
                }
            },
        };
        let focused = self.ws.focus == p.focus();
        Some(PanePaint {
            font: self.font.clone()?,
            m: self.metrics?,
            t,
            bg: frame.default_bg,
            content,
            label: self.ws.picker.as_ref().and_then(|k| k.window_label(p)),
            menu,
            focused,
        })
    }
}

enum Content {
    Empty,
    Explorer(
        crate::panes::explorer::ExplorerView,
        Option<crate::panes::Badge>,
    ),
    /// The inspector, and a field open over one of its values.
    Inspector(
        crate::panes::results::ResultsView,
        Option<crate::panes::Badge>,
        Option<PaneField>,
    ),
    /// The grid, and an open cell field.
    Results(
        crate::panes::results::ResultsView,
        Option<crate::panes::Badge>,
        Option<PaneField>,
    ),
}

/// An open nvim field in a pane's window: (col, row, width, the lines it
/// may take) and nvim's frame.
type PaneField = (
    (usize, usize, usize, usize),
    std::sync::Arc<crate::grid::Frame>,
);

/// Paint an open field: nvim's window, over the cell or value it edits.
fn paint_field(
    field: &PaneField,
    p: &PanePaint,
    origin: gpui::Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let ((fc, fr, w, h), f) = field;
    let Some(g) = &f.field else { return };
    let lines = (*h).min(g.rows.len().max(1));
    let at = origin + point(p.m.cell_w * *fc as f32, p.m.cell_h * *fr as f32);
    let clip = Bounds::new(at, size(p.m.cell_w * *w as f32, p.m.cell_h * lines as f32));
    window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
        crate::render::paint_rows(f, &g.rows, g.cursor, &p.font, &p.m, at, window, cx);
    });
}

struct PanePaint {
    font: crate::render::ResolvedFont,
    m: crate::render::CellMetrics,
    t: Theme,
    bg: u32,
    content: Content,
    /// `<C-w><Space>`'s label for this window, while they're up.
    label: Option<char>,
    /// Its right-click menu, when open.
    menu: Option<crate::context_menu::ContextMenu>,
    focused: bool,
}

fn close(h: WindowHandle<PaneWindow>, cx: &mut App) {
    let _ = h.update(cx, |_, window, _| window.remove_window());
}

pub struct PaneWindow {
    pane: Pane,
    main: WeakEntity<NvimView>,
    main_win: AnyWindowHandle,
    focus: FocusHandle,
    /// Size in cells, as last told to the workspace.
    size: (usize, usize),
    scroll_acc: f32,
    scroll_acc_x: f32,
    /// A left press in the grid, so moves drag (column edge or row selection).
    pressed: bool,
    _subs: Vec<Subscription>,
}

impl PaneWindow {
    /// Open `pane`'s window where it last was (`saved`, if that's still on
    /// a display), else centered.
    fn open(
        pane: Pane,
        main: Entity<NvimView>,
        main_win: AnyWindowHandle,
        saved: Option<WinRect>,
        cx: &mut App,
    ) -> Option<WindowHandle<Self>> {
        let (w, h) = match pane {
            Pane::Explorer => (300., 640.),
            Pane::Results => (900., 420.),
            Pane::Inspector => (440., 640.),
        };
        let bounds = saved.and_then(|r| r.window_bounds(cx)).unwrap_or_else(|| {
            WindowBounds::Windowed(Bounds::centered(None, size(px(w), px(h)), cx))
        });
        let opts = WindowOptions {
            window_bounds: Some(bounds),
            titlebar: Some(TitlebarOptions {
                title: Some(format!("squeal: {}", pane.name()).into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(opts, |window, cx| {
            let weak = main.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                if let Some(main) = weak.upgrade() {
                    main.update(cx, |v, cx| v.pane_window_closed(pane, cx));
                }
                true
            });
            // Remembered for next time it opens (this launch or the next).
            let at = WinRect::from_bounds(window.window_bounds());
            main.update(cx, |v, cx| {
                v.pane_bounds.insert(pane, at);
                v.save_session_soon(cx);
            });
            let view = cx.new(|cx| {
                let subs = vec![
                    cx.observe_window_bounds(window, move |this: &mut PaneWindow, window, cx| {
                        let at = WinRect::from_bounds(window.window_bounds());
                        if let Some(main) = this.main.upgrade() {
                            main.update(cx, |v, cx| {
                                v.pane_bounds.insert(pane, at);
                                v.save_session_soon(cx);
                            });
                        }
                    }),
                    // Redraw with the main view (its every frame and change).
                    cx.observe(&main, |_, _, cx| cx.notify()),
                    // Coming forward focuses the pane.
                    cx.observe_window_activation(
                        window,
                        move |this: &mut PaneWindow, window, cx| {
                            if !window.is_window_active() {
                                return;
                            }
                            if let Some(main) = this.main.upgrade() {
                                main.update(cx, |v, cx| {
                                    v.take_menu_bar(cx);
                                    v.pane_activated(pane, cx)
                                });
                            }
                        },
                    ),
                ];
                PaneWindow {
                    pane,
                    main: main.downgrade(),
                    main_win,
                    focus: cx.focus_handle(),
                    size: (0, 0),
                    scroll_acc: 0.0,
                    scroll_acc_x: 0.0,
                    pressed: false,
                    _subs: subs,
                }
            });
            window.focus(&view.read(cx).focus.clone());
            view
        })
        .ok()
    }

    /// Run `f` on the main view, then bring forward the window its result shows in.
    fn with_main(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut NvimView, &mut Context<NvimView>),
    ) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let (pane, main_win) = (self.pane, self.main_win);
        main.update(cx, |v, cx| {
            f(v, cx);
            v.follow(pane, main_win, cx);
        });
    }

    fn menu_action(&mut self, a: &dyn gpui::Action, cx: &mut Context<Self>) {
        let a = a.boxed_clone();
        self.with_main(cx, |v, cx| v.menu_action(a.as_ref(), cx));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let ks = ev.keystroke.clone();
        let pane = self.pane;
        // ⌘W closes this window, not nvim's tab.
        if ks.modifiers.platform && ks.key == "w" {
            if let Some(main) = self.main.upgrade() {
                main.update(cx, |v, cx| v.pane_window_closed(pane, cx));
            }
            window.remove_window();
            return;
        }
        self.with_main(cx, |v, cx| v.pane_window_key(pane, &ks, cx));
    }

    /// Window position → (col, row) in this window's cells (off the top or
    /// left edge: the first cell).
    fn cell_at(&self, pos: gpui::Point<Pixels>, cx: &App) -> Option<(usize, usize)> {
        let m = self.main.upgrade()?.read(cx).metrics?;
        let col = ((f32::from(pos.x) - PAD) / f32::from(m.cell_w)).max(0.0);
        let row = ((f32::from(pos.y) - PAD) / f32::from(m.cell_h)).max(0.0);
        Some((col as usize, row as usize))
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((col, row)) = self.cell_at(ev.position, cx) else {
            return;
        };
        let (pane, count) = (self.pane, ev.click_count);
        let mut pressed = false;
        self.with_main(cx, |v, cx| {
            v.ws.picker = None;
            // A menu is open: pick an item, or close it.
            if v.ws.menu.is_some() {
                let here = v.ws.menu.as_ref().is_some_and(|m| m.window == Some(pane));
                let action = if here {
                    v.ws.menu_click(col, row, &mut v.app)
                } else {
                    v.ws.menu_click(usize::MAX, usize::MAX, &mut v.app)
                };
                v.run_action(action, cx);
                return;
            }
            if v.main_modal() {
                return;
            }
            match pane {
                Pane::Inspector => {
                    if v.detached_field_click(pane, col, row) {
                        return;
                    }
                    let action = v.ws.inspector_click(row, count, &mut v.app);
                    v.run_action(action, cx);
                }
                Pane::Explorer => v.ws.click(Focus::Explorer, col, row, count, &mut v.app),
                Pane::Results => {
                    if v.detached_field_click(pane, col, row) {
                        return;
                    }
                    v.ws.click(Focus::Results, col, row, count, &mut v.app);
                    pressed = true;
                }
            }
            v.report_focus();
            cx.notify();
        });
        self.pressed = pressed;
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pressed) {
            if let Some(main) = self.main.upgrade() {
                main.update(cx, |v, cx| {
                    v.ws.end_drag();
                    cx.notify();
                });
            }
        }
    }

    /// Right-click: the pane's menu, with its cursor moved under the pointer.
    fn on_right_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((col, row)) = self.cell_at(ev.position, cx) else {
            return;
        };
        let (pane, (cols, rows)) = (self.pane, self.size);
        self.with_main(cx, |v, cx| {
            if v.ws.field_open() {
                v.app.commit_field();
            }
            let at = (col, row, cols, rows);
            match pane {
                Pane::Inspector => {
                    v.ws.open_inspector_menu(row, col, row, cols, rows, Some(pane))
                }
                p => {
                    v.ws.open_pane_menu(p.focus(), col, row, false, at, Some(pane))
                }
            };
            v.report_focus();
            cx.notify();
        });
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some((col, row)), Some(main)) = (self.cell_at(ev.position, cx), self.main.upgrade())
        else {
            return;
        };
        let (pane, pressed) = (
            self.pane,
            self.pressed && ev.pressed_button == Some(MouseButton::Left),
        );
        main.update(cx, |v, cx| {
            if v.ws.menu.as_ref().is_some_and(|m| m.window == Some(pane)) {
                if v.ws.menu_hover(col, row) {
                    cx.notify();
                }
            } else if pressed && v.ws.drag(col, row) {
                cx.notify();
            }
        });
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let Some(m) = main.read(cx).metrics else {
            return;
        };
        // Nothing while the menu is open (see `NvimView::on_scroll`).
        if main.read(cx).ws.menu.is_some() {
            return;
        }
        // Positive is wheel up / left: earlier rows / columns.
        let (lines, cells) = match ev.delta {
            ScrollDelta::Pixels(p) => (
                f32::from(p.y) / f32::from(m.cell_h),
                f32::from(p.x) / f32::from(m.cell_w),
            ),
            ScrollDelta::Lines(l) => (l.y, l.x * super::SIDE_STEP),
        };
        self.scroll_acc += lines;
        self.scroll_acc_x += cells;
        let whole = self.scroll_acc.trunc();
        self.scroll_acc -= whole;
        let side = (self.scroll_acc_x / super::SIDE_STEP).trunc();
        self.scroll_acc_x -= side * super::SIDE_STEP;
        if whole == 0.0 && side == 0.0 {
            return;
        }
        let pane = self.pane;
        main.update(cx, |v, cx| {
            match pane {
                Pane::Inspector => v.ws.inspector_scroll(-(whole as isize)),
                p => {
                    v.ws.scroll(p.focus(), -(whole as isize));
                    v.ws.scroll_cols(p.focus(), -(side as isize));
                }
            }
            cx.notify();
        });
    }
}

impl NvimView {
    /// With a field open over `pane`'s window (a grid cell, or a value in
    /// the inspector): a click on it goes to nvim's field window (true);
    /// anywhere else keeps its value (false).
    fn detached_field_click(&mut self, pane: Pane, col: usize, row: usize) -> bool {
        if !self.ws.field_open() {
            return false;
        }
        let grid = self.field_grid().map(|g| g.grid);
        let lines = self.field_lines();
        match (self.ws.detached_field_rect(pane), grid) {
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
}

impl Render for PaneWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .size_full()
            .track_focus(&self.focus)
            // ⌘O opens the launcher here too (`menu::bind_keys`).
            .key_context("workspace")
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            // The menu bar acts on the window in front: hand its actions to the main view.
            .on_action(cx.listener(|w, a: &menu::OpenSettings, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::NewConnection, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::EditConnection, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::ReloadSettings, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::ShowConnections, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::Connect, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::TogglePane, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::TogglePaneWindow, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::ToggleSaved, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::AllConnections, _, cx| w.menu_action(a, cx)))
            .on_action(cx.listener(|w, a: &menu::Quit, _, cx| w.menu_action(a, cx)));
        let Some(main) = self.main.upgrade() else {
            return root;
        };
        let Some(m) = main.read(cx).metrics else {
            return root;
        };
        let win = window.viewport_size();
        let cols = ((f32::from(win.width) - 2.0 * PAD) / f32::from(m.cell_w))
            .floor()
            .max(1.0) as usize;
        let rows = ((f32::from(win.height) - 2.0 * PAD) / f32::from(m.cell_h))
            .floor()
            .max(1.0) as usize;
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            let pane = self.pane;
            main.update(cx, |v, _| v.ws.set_detached_size(pane, cols, rows));
        }
        let Some(p) = main.read(cx).pane_paint(self.pane) else {
            return root;
        };
        let root = root.bg(rgb(p.bg));
        // nvim's cmdline and messages, while you type here.
        let prompts = main.read(cx).prompt_pane() == Some(self.pane);
        let grid = self.size;
        let prompts = if prompts {
            main.update(cx, |v, cx| v.prompt_overlays(win, grid, cx))
        } else {
            Vec::new()
        };
        // Over the pane (added last, so painted last).
        let prompts = div()
            .absolute()
            .top_0()
            .left_0()
            .w(win.width)
            .h(win.height)
            .children(prompts);
        // The inspector shows the window's focus; the others the pane's.
        let focused = if self.pane == Pane::Inspector {
            window.is_window_active()
        } else {
            p.focused
        };
        if let Content::Empty = p.content {
            return root
                .p(px(PAD))
                .text_color(rgb(p.t.fg))
                .font_family(p.font.family.clone())
                .child("no results")
                .child(prompts);
        }
        root.child(
            canvas(
                |_, _, _| (),
                move |b, (), window, cx| {
                    let origin = b.origin + point(px(PAD), px(PAD));
                    let painter = Painter {
                        font: &p.font,
                        m: p.m,
                        origin,
                    };
                    match &p.content {
                        Content::Empty => {}
                        Content::Explorer(v, badge) => v.paint(
                            &painter,
                            window,
                            cx,
                            cols,
                            rows,
                            focused,
                            &p.t,
                            badge.as_ref(),
                        ),
                        Content::Inspector(v, badge, field) => {
                            v.paint_inspector(
                                &painter,
                                window,
                                cx,
                                cols,
                                rows,
                                focused,
                                &p.t,
                                badge.as_ref(),
                            );
                            if let Some(field) = field {
                                paint_field(field, &p, origin, window, cx);
                            }
                        }
                        Content::Results(v, badge, field) => {
                            v.paint(
                                &painter,
                                window,
                                cx,
                                cols,
                                rows,
                                focused,
                                &p.t,
                                badge.as_ref(),
                            );
                            if let Some(field) = field {
                                paint_field(field, &p, origin, window, cx);
                            }
                        }
                    }
                    if let Some(c) = p.label {
                        crate::workspace::paint_label(&painter, window, cx, cols, rows, c, &p.t);
                    }
                    if let Some(menu) = &p.menu {
                        let (x, y, _, _) = menu.rect;
                        let origin = origin + point(p.m.cell_w * x as f32, p.m.cell_h * y as f32);
                        menu.paint(
                            &Painter {
                                font: &p.font,
                                m: p.m,
                                origin,
                            },
                            window,
                            cx,
                            &p.t,
                        );
                    }
                },
            )
            .size_full(),
        )
        .child(prompts)
    }
}
