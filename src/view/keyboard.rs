//! Keys typed in the main window or a pane's: routed to whatever has them
//! (the window picker, a modal form, the launcher, an open nvim field,
//! nvim's cmdline, a pane), else to nvim.

use super::NvimView;
use crate::keys;
use crate::overlay;
use crate::panes::Focus;
use crate::workspace::Action;
use gpui::{Context, KeyDownEvent, Window};
use std::time::{Duration, Instant};

impl NvimView {
    pub(super) fn on_key(
        &mut self,
        ev: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.key_window = None;
        self.key(&ev.keystroke, cx);
    }

    /// nvim is waiting for keys: its cmdline is up (or about to be, after a
    /// pane's `:`), or a prompt like confirm() is.
    fn nvim_waiting(&self) -> bool {
        self.ws
            .cmdline_pending
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
            || self.frame.as_ref().is_some_and(|f| {
                overlay::cmdline_active(f)
                    || f.ext.messages.iter().any(|m| m.kind.starts_with("confirm"))
            })
    }

    /// A key typed in this window or one of the pane windows.
    pub(super) fn key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) {
        if ks.modifiers.platform && ks.key == "q" {
            self.lat.borrow().report("final");
            cx.quit();
            return;
        }
        // Any key dismisses the :messages panel (and is not sent to nvim).
        let history_seq = self.frame.as_ref().map_or(0, |f| f.ext.history_seq);
        if history_seq > self.history_dismissed {
            self.history_dismissed = history_seq;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let Some(input) = keys::to_nvim(ks, &self.key_opts) else {
            return;
        };
        cx.stop_propagation();
        self.raised = false;
        // An MCP request waiting on you has every key until it's answered.
        if self.ws.approval.is_some() {
            let action = self.ws.approval_key(&input, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        // <C-w><Space>'s labels are up: this key picks one (or cancels).
        if self.ws.picker.is_some() {
            let action = self.ws.picker_key(&input, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        // The connection form is modal; its open field is nvim's, and so is
        // everything while its 1Password picker (or the variables form's
        // picker on a choice) is up.
        if self.ws.form.as_ref().is_some_and(|f| f.picking)
            || self.ws.vars_form.as_ref().is_some_and(|f| f.picking)
        {
            self.nvim.input(&input);
            return;
        }
        // The right-click menu has every key while it's open.
        if self.ws.menu.is_some() {
            let action = self.ws.menu_key(&input, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        if self.ws.form.is_some() {
            if self.ws.field_open() {
                self.field_key(&input, cx);
            } else {
                self.ws.form_key(&input, &mut self.app);
            }
            self.report_focus();
            cx.notify();
            return;
        }
        if self.ws.vars_form.is_some() || self.ws.save_form.is_some() {
            if self.ws.field_open() {
                self.field_key(&input, cx);
            } else if self.ws.vars_form.is_some() {
                self.ws.vars_key(&input, &mut self.app);
            } else {
                self.ws.save_form_key(&input, &mut self.app);
            }
            cx.notify();
            return;
        }
        // The launcher is modal too: typing filters, `:` goes on to nvim.
        if self.ws.launcher.is_some() {
            if let Action::Feed(keys) = self.ws.launcher_key(&input, &mut self.app) {
                self.nvim.input(&keys);
            }
            self.report_focus();
            cx.notify();
            return;
        }
        // The splash over the editor takes the editor's keys, but not ⌘ ones
        // (⌘O, ⌘N… are the app's) or a cmdline nvim has up. The ⌘ keys that
        // show something in the editor (⌘E, ⌘K…) close it and go on to nvim.
        if self.ws.splash.is_some() && crate::splash::Splash::opens_editor(&input) {
            self.ws.close_splash();
            self.report_focus();
            cx.notify();
        }
        if self.ws.splash_takes_keys() && !input.starts_with("<D-") && !self.nvim_waiting() {
            if let Action::Feed(keys) = self.ws.splash_key(&input, &mut self.app) {
                self.nvim.input(&keys);
            }
            self.report_focus();
            cx.notify();
            return;
        }
        // A grid cell open in an nvim field: it's nvim's key (⌘v pastes there).
        if self.ws.focus == Focus::Results && self.ws.field_open() {
            self.field_key(&input, cx);
            return;
        }
        if self.ws.focus == Focus::Editor {
            self.lat.borrow_mut().on_key(Instant::now());
            self.nvim.input(&input);
            return;
        }
        // From here on a pane has focus.
        // nvim's cmdline or a prompt is up (a pane's `:`, `:w`'s confirm): its keys.
        if self.nvim_waiting() {
            self.nvim.input(&input);
            return;
        }
        // ⌘↵ / ⇧⌘↵ run from nvim's buffer whichever pane has focus, ⌘E opens
        // the scratch pad, and the tab keys (squeal/tabs.lua) switch or close
        // tabs. (⌘B / ⌘J and ⇧⌘B / ⇧⌘J are gpui bindings: `menu::bind_keys`.)
        if matches!(input.as_str(), "<D-CR>" | "<D-S-CR>" | "<D-e>") || is_tab_key(&input) {
            self.nvim.input(&input);
            return;
        }
        // ⌘K (`:Squeal ` cmdline) / ⇧⌘K (picker) happen in nvim, so it takes focus.
        if matches!(input.as_str(), "<D-k>" | "<D-S-k>") {
            self.ws.set_focus(Focus::Editor);
            self.report_focus();
            self.nvim.input(&input);
            cx.notify();
            return;
        }
        let action = self.ws.pane_key(&input, &mut self.app);
        self.run_action(action, cx);
    }

    /// A key for an open nvim field (⌘v pastes into it, as one line).
    /// ⌘ keys are squeal's, never text: ⌘v pastes (as one line), ⌘t / ⌘↵ /
    /// ⌘o in the form and ⌘s keep the value and test / save / pick from
    /// 1Password, others do nothing.
    fn field_key(&mut self, input: &str, cx: &mut Context<Self>) {
        let form = self.ws.form.is_some();
        let vars = self.ws.vars_form.is_some() || self.ws.save_form.is_some();
        match input {
            "<D-v>" => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.nvim
                        .paste(&text.trim_end_matches('\n').replace('\n', " "));
                }
            }
            "<D-t>" if form => self.app.commit_field_as("test"),
            "<D-CR>" if form || vars => self.app.commit_field_as("save"),
            "<D-S-CR>" if form => self.app.commit_field_as("connect"),
            "<D-o>" if form => self.app.commit_field_as("pick"),
            "<D-s>" => self.app.commit_field_as("save"),
            k if k.starts_with("<D-") => {}
            _ => {
                self.lat.borrow_mut().on_key(Instant::now());
                self.nvim.input(input);
            }
        }
    }
}

/// ⌘1…⌘9, ⇧⌘] / ⇧⌘[, <C-Tab> / <C-S-Tab> and ⌘W (nvim/lua/squeal/init.lua).
fn is_tab_key(input: &str) -> bool {
    matches!(
        input,
        "<D-}>" | "<D-{>" | "<D-S-]>" | "<D-S-[>" | "<C-Tab>" | "<C-S-Tab>" | "<D-w>"
    ) || input
        .strip_prefix("<D-")
        .and_then(|r| r.strip_suffix('>'))
        .is_some_and(|d| matches!(d, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
}
