//! `:Squeal` subcommands (and the plugin's internal ones) dispatched to the app.

use super::App;
use crate::commands::{statements, AppCommand, SUBS};
use crate::db::TableRef;
use crate::panes::results::Format;
use crate::panes::Focus;
use crate::settings;

impl App {
    pub fn handle(&mut self, cmd: &AppCommand) {
        if self.handle_saved(cmd) {
            return;
        }
        let nvim = &self.nvim;
        match cmd.sub.as_str() {
            "run" => {
                let stmts = statements(cmd);
                let Some(conn) = self.run_conn(cmd) else {
                    return;
                };
                if stmts.is_empty() {
                    return nvim.echo("squeal: no statement under cursor", "WarningMsg");
                }
                // Values for {variables} are remembered per buffer.
                let key = match (cmd.file.is_empty(), cmd.buf) {
                    (false, _) => cmd.file.clone(),
                    (true, Some(b)) => format!("buffer {b}"),
                    (true, None) => String::new(),
                };
                let title = if stmts.len() > 1 {
                    "Run script"
                } else {
                    "Run statement"
                };
                self.run_checked(conn, stmts, cmd.buf, key, title.into());
            }
            // Internal: the production dialog's answer.
            "run_confirmed" => {
                if let Some((conn, stmts, tab)) = self.pending_run.take() {
                    self.run_statements(&conn, stmts, tab);
                }
            }
            "run_cancelled" => {
                if self.pending_run.take().is_some() {
                    self.saved_run_over(false);
                    nvim.echo("squeal: not run", "WarningMsg");
                }
            }
            "select" => {
                if let Some(t) = self.table_arg(cmd) {
                    self.select(&t);
                }
            }
            "describe" => {
                if let Some(t) = self.table_arg(cmd) {
                    self.describe(&t);
                }
            }
            "explorer" if cmd.args.first().is_some_and(|a| a == "toggle") => {
                self.toggle_request = Some(Focus::Explorer)
            }
            "explorer" if cmd.args.first().is_some_and(|a| a == "hide") => {
                self.hide_request = Some(crate::panes::Pane::Explorer)
            }
            "results" if cmd.args.first().is_some_and(|a| a == "hide") => {
                self.hide_request = Some(crate::panes::Pane::Results)
            }
            // Internal: nvim's mapleader (init.lua), for pane leader maps.
            "leader" => {
                if let Some(l) = cmd.args.first().filter(|l| !l.is_empty()) {
                    self.leader = l.clone();
                }
            }
            "explorer" if cmd.args.first().is_some_and(|a| a == "window") => {
                self.window_request = Some(crate::panes::Pane::Explorer)
            }
            "results" if cmd.args.first().is_some_and(|a| a == "window") => {
                self.window_request = Some(crate::panes::Pane::Results)
            }
            "explorer" => self.focus_request = Some(Focus::Explorer),
            "results" if cmd.args.first().is_some_and(|a| a == "toggle") => {
                self.toggle_request = Some(Focus::Results)
            }
            "inspector" if cmd.args.first().is_some_and(|a| a == "window") => {
                self.window_request = Some(crate::panes::Pane::Inspector)
            }
            "inspector" => self.inspector_toggle = true,
            "save" => {
                self.save_request = Some(match cmd.args.first().map(String::as_str) {
                    // Internal: `:w` in the grid (init.lua), and its dialog's answer.
                    Some("confirm") => super::SaveRequest::Confirm,
                    Some("confirmed") => super::SaveRequest::Confirmed,
                    Some("cancelled") => super::SaveRequest::Cancelled,
                    _ => super::SaveRequest::Plain,
                })
            }
            "copy" => match Format::parse(cmd.args.first().map_or("tsv", String::as_str)) {
                Some(f) => self.copy_request = Some(f),
                None => nvim.echo(
                    &format!("squeal: copy as one of {}", Format::NAMES.join(", ")),
                    "ErrorMsg",
                ),
            },
            // Internal: a cell buffer was written (see nvim/lua/squeal/cell.lua).
            "cell" => {
                if let Some(id) = cmd.args.first() {
                    self.cell_writes.push((id.clone(), cmd.lines.join("\n")));
                }
            }
            // Internal: a field's window opened (see nvim/lua/squeal/field.lua).
            "field_open" => {
                if let [id, win, ..] = cmd.args.as_slice() {
                    self.field_win = win.parse().ok().map(|w| (id.clone(), w));
                }
            }
            // Internal: a field closed (see nvim/lua/squeal/field.lua).
            "field" => {
                if let [id, action, ..] = cmd.args.as_slice() {
                    let text = (action != "cancel").then(|| cmd.lines.join("\n"));
                    self.field_events.push((id.clone(), action.clone(), text));
                }
            }
            // Internal: an open field's text changed (field.lua). Queued
            // with the closes, as action "change", to keep their order.
            "field_change" => {
                if let Some(id) = cmd.args.first() {
                    let text = cmd.lines.join("\n");
                    self.field_events
                        .push((id.clone(), "change".into(), Some(text)));
                }
            }
            "results" => match self.results {
                Some(_) => self.focus_request = Some(Focus::Results),
                None => nvim.echo("squeal: no results yet", "WarningMsg"),
            },
            "open" => match cmd.args.first().and_then(|n| self.scripts.path(n)) {
                Some(p) if p.exists() => nvim.edit(&p),
                Some(p) => nvim.echo(&format!("squeal: no script {}", p.display()), "ErrorMsg"),
                None => nvim.echo("squeal: usage :Squeal open <script>", "ErrorMsg"),
            },
            "new" => match cmd.args.first() {
                Some(name) => match self.scripts.create(name) {
                    Ok(p) => {
                        nvim.edit(&p);
                        self.refresh_scripts();
                    }
                    Err(e) => nvim.echo(&format!("squeal: {e}"), "ErrorMsg"),
                },
                None => nvim.echo("squeal: usage :Squeal new <name>", "ErrorMsg"),
            },
            // Names may contain spaces ('acme local'), so join the args.
            "connect" if cmd.args.iter().all(|a| a.trim().is_empty()) => {
                self.launcher_request = true
            }
            "connect" => self.connect(&cmd.args.join(" ")),
            "folder" => self.set_scope(&cmd.args.join(" ")),
            // `unconnected`: only if the window isn't (`App::open_settings_from_splash`).
            "home" => {
                self.splash_request = cmd.args.first().map(String::as_str) != Some("unconnected")
                    || self.active.is_none()
            }
            "mcp" => {
                let msg = match cmd.args.first().map(String::as_str) {
                    Some("on") => crate::mcp::force(true),
                    Some("off") => crate::mcp::force(false),
                    _ => crate::mcp::status(),
                };
                nvim.echo(&msg, "Normal");
            }
            "reconnect" => {
                self.reconnect(Some(cmd.args.join(" ")).filter(|n| !n.trim().is_empty()))
            }
            // Internal: the 1Password picker's answers (app/onepassword.rs).
            "op_item" | "op_field" => {
                let i = cmd.args.first().and_then(|a| a.parse().ok());
                self.on_op_answer(&cmd.sub, i);
            }
            // Internal: nvim's picker answering for a variables form choice.
            "vars_choice" => self.vars_choice = Some(cmd.args.first().and_then(|a| a.parse().ok())),
            "store_secret" => self.on_store_answer(cmd.args.first().and_then(|a| a.parse().ok())),
            "connection" => match cmd.args.split_first() {
                Some((save, name)) if save == "save" => {
                    let name = Some(name.join(" "))
                        .filter(|n| !n.is_empty())
                        .or(self.active.clone());
                    match name {
                        Some(n) if self.settings.connection(&n).is_some() => {
                            self.form_request = Some(n)
                        }
                        Some(n) => nvim.echo(&format!("squeal: no connection '{n}'"), "ErrorMsg"),
                        None => nvim.echo(
                            "squeal: no active connection; :Squeal connection save <name>",
                            "ErrorMsg",
                        ),
                    }
                }
                _ => nvim.echo("squeal: usage :Squeal connection save [name]", "ErrorMsg"),
            },
            // Internal: entered a buffer with a `-- squeal: <name>` header (squeal/scratch.lua).
            "buffer" => self.buffer_entered(&cmd.args.join(" ")),
            // Internal: the listed buffers changed (squeal/tabs.lua).
            "tabs" => match cmd.args.first().map(|a| crate::tabs::Tabs::parse(a)) {
                Some(Ok(t)) => {
                    if t != self.tabs {
                        // Closing the last tab on a connection disconnects
                        // (so the session comes back unconnected), and the
                        // splash shows again.
                        if self.tabs.last_connected_closed(&t) && self.active.is_some() {
                            self.disconnect();
                        }
                        self.tabs = t;
                        self.tabs_seq += 1;
                    }
                }
                Some(Err(e)) => eprintln!("squeal: bad tab list from nvim: {e}"),
                None => {}
            },
            // Internal: <C-w>h/j/k/l past nvim's last window (squeal/init.lua).
            "focus" => match cmd.args.first().map(String::as_str) {
                Some("h") => self.focus_request = Some(Focus::Explorer),
                Some("j") => self.focus_request = Some(Focus::Results),
                Some("l") => self.focus_right = true,
                _ => {}
            },
            // Internal: <C-w>z (squeal/init.lua).
            "zoom" => self.zoom_request = true,
            // Internal: <C-w><Space> (squeal/init.lua), with nvim's windows.
            "pick_window" => {
                let wins = cmd
                    .args
                    .first()
                    .map(|a| crate::workspace::NvimWin::parse(a));
                match wins {
                    Some(Ok(w)) => self.pick_request = Some(w),
                    Some(Err(e)) => eprintln!("squeal: bad window list from nvim: {e}"),
                    None => {}
                }
            }
            // Internal: the pick from that list (squeal.select_window).
            "window_picked" => {
                self.window_picked = Some(cmd.args.first().cloned().unwrap_or_default())
            }
            "scratch" => {
                let name = Some(cmd.args.join(" "))
                    .filter(|n| !n.is_empty())
                    .or(self.active.clone());
                match name {
                    Some(n) if self.settings.connection(&n).is_some() => {
                        self.open_scratch(&n, false)
                    }
                    Some(n) => nvim.echo(&format!("squeal: no connection '{n}'"), "ErrorMsg"),
                    None => nvim.echo(
                        "squeal: no active connection; :Squeal scratch <name>",
                        "ErrorMsg",
                    ),
                }
            }
            "log" => match &self.log_path {
                Some(p) if p.exists() => {
                    nvim.edit(p);
                    nvim.exec_lua("vim.cmd('normal! G')", vec![]);
                }
                _ => nvim.echo("squeal: nothing logged yet", "WarningMsg"),
            },
            "settings" => {
                self.open_settings();
            }
            "reload" => settings::reload(nvim),
            "" => nvim.echo(
                &SUBS
                    .iter()
                    .map(|s| format!("{:<8} {}", s.name, s.desc))
                    .collect::<Vec<_>>()
                    .join("\n"),
                "Normal",
            ),
            other => nvim.echo(&format!("squeal: unknown command '{other}'"), "ErrorMsg"),
        }
    }

    /// The table named by a command's args, from the active connection.
    fn table_arg(&self, cmd: &AppCommand) -> Option<TableRef> {
        let label = cmd.args.join(" ");
        let t = self.tables.iter().find(|t| t.label() == label).cloned();
        if t.is_none() {
            let msg = if label.is_empty() {
                format!("squeal: usage :Squeal {} <table>", cmd.sub)
            } else {
                format!("squeal: no table '{label}' on the active connection")
            };
            self.nvim.echo(&msg, "ErrorMsg");
        }
        t
    }
}
