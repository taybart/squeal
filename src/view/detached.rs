//! Panes in their own windows (`:Squeal inspector window`). The main view
//! keeps all the state; a pane window holds a handle to it, redraws whenever
//! it changes, and hands its keys, clicks and wheel back to it. Only the row
//! inspector pops out so far.

use super::{NvimView, PAD};
use crate::panes::{Focus, Painter};
use crate::theme::Theme;
use gpui::{
    canvas, div, point, prelude::*, px, rgb, size, AnyWindowHandle, App, Bounds, Context, Entity, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, ScrollDelta, ScrollWheelEvent, Subscription, TitlebarOptions,
    WeakEntity, Window, WindowBounds, WindowHandle, WindowOptions,
};

/// The inspector window, from the main view's side.
pub enum WinState {
    Closed,
    /// Asked for; it opens after this frame.
    Opening,
    Open(WindowHandle<PaneWindow>),
}

impl NvimView {
    /// Open or close the inspector's window to match the workspace. Windows
    /// can't open or close mid-render, so it happens right after.
    pub(super) fn sync_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let want = self.ws.inspector_detached;
        match (&self.inspector_win, want) {
            (WinState::Closed, true) => {
                self.inspector_win = WinState::Opening;
                let (main, main_win) = (cx.entity(), window.window_handle());
                cx.defer(move |cx| {
                    let h = PaneWindow::open(main.clone(), main_win, cx);
                    main.update(cx, |v, cx| {
                        match h {
                            Some(h) if v.ws.inspector_detached => v.inspector_win = WinState::Open(h),
                            // Docked again before it opened.
                            Some(h) => {
                                v.inspector_win = WinState::Closed;
                                close(h, cx);
                            }
                            None => {
                                v.inspector_win = WinState::Closed;
                                v.ws.inspector_detached = false;
                                v.nvim.echo("squeal: couldn't open the inspector's window", "ErrorMsg");
                            }
                        }
                        cx.notify();
                    });
                });
            }
            (WinState::Open(h), false) => {
                let h = *h;
                self.inspector_win = WinState::Closed;
                cx.defer(move |cx| close(h, cx));
            }
            _ => {}
        }
    }

    /// The window was closed from its title bar or ⌘W.
    fn inspector_window_closed(&mut self, cx: &mut Context<Self>) {
        self.inspector_win = WinState::Closed;
        self.ws.inspector_window_closed();
        cx.notify();
    }

    /// A key in the inspector's window: the grid's keys (`j`/`k` change the
    /// row, `h`/`l` the field), as if the grid had focus. True if what it
    /// did happens in the main window (an open cell field, nvim's cmdline,
    /// a dialog), so that should come forward.
    fn inspector_key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        if !self.main_modal() && self.ws.results.is_some() {
            self.ws.set_focus(Focus::Results);
            self.report_focus();
        }
        self.key(ks, cx);
        cx.notify();
        self.wants_main()
    }

    /// Something that lives in the main window is up: a dialog, the
    /// launcher, or a right-click menu opened there.
    fn main_modal(&self) -> bool {
        self.ws.form.is_some() || self.ws.launcher.is_some() || self.ws.menu.as_ref().is_some_and(|m| !m.detached)
    }

    /// After a key or menu pick in the inspector's window: what it did
    /// happens in the main window (an open cell field, nvim's cmdline, a
    /// dialog), so that should come forward.
    fn wants_main(&self) -> bool {
        self.main_modal() || self.ws.focus != Focus::Results || self.ws.field_open()
    }

    /// What the inspector's window paints: None until the main window has
    /// drawn once (font, metrics, colors).
    fn inspector_paint(&self) -> Option<InspectorPaint> {
        let frame = self.frame.as_ref()?;
        let t = Theme::from_frame(frame);
        let view = self.ws.results.clone();
        let badge = view.as_ref().and_then(|v| self.ws.badge(&v.set.conn, &t));
        let menu = self.ws.menu.clone().filter(|m| m.detached);
        Some(InspectorPaint { font: self.font.clone()?, m: self.metrics?, t, bg: frame.default_bg, view, badge, menu })
    }
}

struct InspectorPaint {
    font: crate::render::ResolvedFont,
    m: crate::render::CellMetrics,
    t: Theme,
    bg: u32,
    view: Option<crate::panes::results::ResultsView>,
    badge: Option<crate::panes::Badge>,
    /// Its right-click menu, when open.
    menu: Option<crate::context_menu::ContextMenu>,
}

fn close(h: WindowHandle<PaneWindow>, cx: &mut App) {
    let _ = h.update(cx, |_, window, _| window.remove_window());
}

pub struct PaneWindow {
    main: WeakEntity<NvimView>,
    main_win: AnyWindowHandle,
    focus: FocusHandle,
    /// Size in cells, as last told to the workspace.
    size: (usize, usize),
    scroll_acc: f32,
    _subs: Vec<Subscription>,
}

impl PaneWindow {
    fn open(main: Entity<NvimView>, main_win: AnyWindowHandle, cx: &mut App) -> Option<WindowHandle<Self>> {
        let bounds = Bounds::centered(None, size(px(440.), px(640.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("squeal: inspector".into()), ..Default::default() }),
            ..Default::default()
        };
        cx.open_window(opts, |window, cx| {
            let weak = main.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                if let Some(main) = weak.upgrade() {
                    main.update(cx, |v, cx| v.inspector_window_closed(cx));
                }
                true
            });
            let view = cx.new(|cx| {
                let subs = vec![
                    // Redraw with the main view (its every frame and change).
                    cx.observe(&main, |_, _, cx| cx.notify()),
                    // The statusline shows focus.
                    cx.observe_window_activation(window, |_, _, cx| cx.notify()),
                ];
                PaneWindow { main: main.downgrade(), main_win, focus: cx.focus_handle(), size: (0, 0), scroll_acc: 0.0, _subs: subs }
            });
            window.focus(&view.read(cx).focus.clone());
            view
        })
        .ok()
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        cx.stop_propagation();
        let ks = &ev.keystroke;
        // ⌘W closes this window, not nvim's tab.
        if ks.modifiers.platform && ks.key == "w" {
            main.update(cx, |v, cx| v.inspector_window_closed(cx));
            window.remove_window();
            return;
        }
        if main.update(cx, |v, cx| v.inspector_key(ks, cx)) {
            let _ = self.main_win.update(cx, |_, w, _| w.activate_window());
        }
    }

    /// Window position → (col, row) in this window's cells.
    fn cell_at(&self, pos: gpui::Point<gpui::Pixels>, cx: &App) -> Option<(usize, usize)> {
        let m = self.main.upgrade()?.read(cx).metrics?;
        let col = (f32::from(pos.x) - PAD) / f32::from(m.cell_w);
        let row = (f32::from(pos.y) - PAD) / f32::from(m.cell_h);
        (col >= 0.0 && row >= 0.0).then_some((col as usize, row as usize))
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let (col, row) = self.cell_at(ev.position, cx).unwrap_or((usize::MAX, usize::MAX));
        let wants_main = main.update(cx, |v, cx| {
            // The menu is open: pick an item, or close it.
            if v.ws.menu.is_some() {
                let action = v.ws.menu_click(col, row, &mut v.app);
                v.run_action(action, cx);
                return v.wants_main();
            }
            if row != usize::MAX {
                v.ws.inspector_click(row);
                v.report_focus();
            }
            cx.notify();
            false
        });
        if wants_main {
            let _ = self.main_win.update(cx, |_, w, _| w.activate_window());
        }
    }

    /// Right-click: the inspector's menu, on the field under the pointer.
    fn on_right_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some((col, row)), Some(main)) = (self.cell_at(ev.position, cx), self.main.upgrade()) else { return };
        let (cols, rows) = self.size;
        main.update(cx, |v, cx| {
            if v.ws.field_open() {
                v.app.commit_field();
            }
            v.ws.open_inspector_menu(row, col, row, cols, rows, true);
            v.report_focus();
            cx.notify();
        });
    }

    fn on_mouse_move(&mut self, ev: &gpui::MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some((col, row)), Some(main)) = (self.cell_at(ev.position, cx), self.main.upgrade()) else { return };
        main.update(cx, |v, cx| {
            if v.ws.menu.as_ref().is_some_and(|m| m.detached) && v.ws.menu_hover(col, row) {
                cx.notify();
            }
        });
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else { return };
        let Some(m) = main.read(cx).metrics else { return };
        if main.read(cx).ws.menu.is_some() {
            main.update(cx, |v, cx| {
                v.ws.menu = None;
                cx.notify();
            });
            return;
        }
        self.scroll_acc += match ev.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(m.cell_h),
            ScrollDelta::Lines(l) => l.y,
        };
        let whole = self.scroll_acc.trunc();
        self.scroll_acc -= whole;
        if whole != 0.0 {
            main.update(cx, |v, cx| {
                v.ws.inspector_scroll(-(whole as isize));
                cx.notify();
            });
        }
    }
}

impl Render for PaneWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll));
        let Some(main) = self.main.upgrade() else { return root };
        let Some(m) = main.read(cx).metrics else { return root };
        let win = window.viewport_size();
        let cols = ((f32::from(win.width) - 2.0 * PAD) / f32::from(m.cell_w)).floor().max(1.0) as usize;
        let rows = ((f32::from(win.height) - 2.0 * PAD) / f32::from(m.cell_h)).floor().max(1.0) as usize;
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            main.update(cx, |v, _| v.ws.set_detached_size(cols, rows));
        }
        let Some(p) = main.read(cx).inspector_paint() else { return root };
        let focused = window.is_window_active();
        let root = root.bg(rgb(p.bg));
        let Some(view) = p.view else {
            return root.p(px(PAD)).text_color(rgb(p.t.fg)).font_family(p.font.family.clone()).child("no results");
        };
        root.child(
            canvas(
                |_, _, _| (),
                move |b, (), window, cx| {
                    let origin = b.origin + point(px(PAD), px(PAD));
                    let painter = Painter { font: &p.font, m: p.m, origin };
                    view.paint_inspector(&painter, window, cx, cols, rows, focused, &p.t, p.badge.as_ref());
                    if let Some(menu) = &p.menu {
                        let (x, y, _, _) = menu.rect;
                        let origin = origin + point(p.m.cell_w * x as f32, p.m.cell_h * y as f32);
                        menu.paint(&Painter { font: &p.font, m: p.m, origin }, window, cx, &p.t);
                    }
                },
            )
            .size_full(),
        )
    }
}
