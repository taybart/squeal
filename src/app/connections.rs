//! Choosing, adding and editing connections (the explorer's connections
//! level and the Connection menu).

use super::App;
use crate::commands::set_completion;
use crate::db::worker::Job;
use crate::settings::{self, uri, Connection, Settings, Source};
use rmpv::Value;
use std::path::PathBuf;

impl App {
    /// Make `name` active (its tables load into the explorer) and open its
    /// scratch pad. A URI or sqlite path becomes a temporary connection
    /// (`:Squeal connect postgres://…`).
    pub fn connect(&mut self, name: &str) {
        let name = &match self.settings.connection(name) {
            None => match uri::from_uri(name) {
                Some(c) => self.add_temp(c),
                None => name.to_string(),
            },
            Some(c) => c.name.clone(),
        };
        match self.settings.connection(name) {
            Some(c) => {
                self.nvim
                    .echo(&format!("active: {} ({})", c.name, c.summary()), "Normal");
                self.activate(name);
                self.open_scratch(name, true);
            }
            None if name.is_empty() => self
                .nvim
                .echo("squeal: usage :Squeal connect <name>", "ErrorMsg"),
            None => self
                .nvim
                .echo(&format!("squeal: no connection '{name}'"), "ErrorMsg"),
        }
    }

    /// Connect to `c` for this session without saving it (the form's
    /// Connect): a temporary connection, as `:Squeal connect <uri>` makes.
    pub fn connect_unsaved(&mut self, c: Connection) {
        let name = self.add_temp(c);
        self.connect(&name);
    }

    /// Start `name` (default: the active connection) over: drop its pool and
    /// cached secrets so they're read again, then connect as picking it
    /// would. For a connection that failed, or one whose password changed.
    pub fn reconnect(&mut self, name: Option<String>) {
        let Some(name) = name.or_else(|| self.active.clone()) else {
            return self.nvim.echo(
                "squeal: no active connection; :Squeal reconnect <name>",
                "ErrorMsg",
            );
        };
        let Some(conn) = self.settings.connection(&name).cloned() else {
            return self
                .nvim
                .echo(&format!("squeal: no connection '{name}'"), "ErrorMsg");
        };
        // Its `vars` secrets too (`apply` passes over them).
        let mut forget = conn.clone();
        forget.secrets.extend(self.forget_var_secrets(&conn));
        self.worker.submit(Job::Forget { conn: forget });
        if self.active.as_deref() == Some(conn.name.as_str()) {
            self.table_cache.remove(&conn.name);
            self.nvim.echo(
                &format!("reconnecting: {} ({})", conn.name, conn.summary()),
                "Normal",
            );
            self.activate(&conn.name);
        } else {
            self.connect(&conn.name);
        }
    }

    pub fn connections_path(&self) -> PathBuf {
        settings::connections_path_for(&self.settings_path)
    }

    /// Open config.lua in nvim, creating it from the template first;
    /// whether it opened.
    pub fn open_settings(&self) -> bool {
        let p = self.settings_path.clone();
        let ok = self.ensure(&p, settings::TEMPLATE);
        if ok {
            self.nvim.edit(&p);
        }
        ok
    }

    /// Open config.lua over the splash (⌘,): `:bd` on it brings the splash
    /// back, unless the window has connected since (`:Squeal home
    /// unconnected`). Leaving the buffer any other way disarms that. (By
    /// BufDelete nvim has already switched buffers, so "is it showing"
    /// can't be asked there; BufLeave comes first, and its scheduled check
    /// sees whether the buffer survived.)
    pub fn open_settings_from_splash(&self) {
        if !self.open_settings() {
            return;
        }
        self.nvim.exec_lua(
            "local buf = vim.api.nvim_get_current_buf()
            local home = vim.api.nvim_create_autocmd('BufDelete', {
              buffer = buf,
              once = true,
              callback = function()
                vim.schedule(function() vim.cmd('Squeal home unconnected') end)
              end,
            })
            vim.api.nvim_create_autocmd('BufLeave', {
              buffer = buf,
              once = true,
              callback = function()
                vim.schedule(function()
                  if vim.api.nvim_buf_is_valid(buf) and vim.bo[buf].buflisted then
                    pcall(vim.api.nvim_del_autocmd, home)
                  end
                end)
              end,
            })",
            vec![],
        );
    }

    /// Open the file a connection is defined in, on its entry.
    pub fn edit_connection(&self, name: &str) {
        let Some(c) = self.settings.connection(name) else {
            return self
                .nvim
                .echo(&format!("squeal: no connection '{name}'"), "ErrorMsg");
        };
        let path = match c.source {
            Source::Settings => self.settings_path.clone(),
            Source::Squeal => self.connections_path(),
            Source::Temp => {
                return self.nvim.echo(
                    &format!("'{name}' isn't saved: :Squeal connection save"),
                    "WarningMsg",
                )
            }
        };
        self.nvim.edit(&path);
        self.nvim.exec_lua(
            "local name = ...
             for i, l in ipairs(vim.api.nvim_buf_get_lines(0, 0, -1, false)) do
               if l:find(\"'\" .. name .. \"'\", 1, true) or l:find('\"' .. name .. '\"', 1, true) then
                 vim.api.nvim_win_set_cursor(0, { i, 0 })
                 return
               end
             end",
            vec![Value::from(name)],
        );
    }

    /// Try a connection for the form; the result comes back in `tests`.
    pub fn test_connection(&self, conn: Connection, token: u64) {
        self.worker.submit(Job::Test { conn, token });
    }

    /// Write `conn` to connections.lua (replacing `replacing`, when the form
    /// edited an existing one), reload, and connect to it once loaded.
    pub fn save_connection(
        &mut self,
        conn: Connection,
        replacing: Option<&str>,
    ) -> Result<(), String> {
        let name = conn.name.clone();
        self.rewrite_connections(|list| {
            list.retain(|c| Some(c.name.as_str()) != replacing && c.name != name);
            list.push(conn);
        })?;
        if self.active.as_deref() == replacing {
            self.active = None;
        }
        self.pending_connect = Some(name);
        Ok(())
    }

    /// A new tab on `conn` holding `sql` (an MCP write opened to look at).
    pub fn open_sql_tab(&self, conn: &str, label: &str, sql: &str) {
        self.nvim.exec_lua(
            "require('squeal.tabs').open_text(...)",
            vec![conn.into(), label.into(), sql.into()],
        );
    }

    /// No connection: the explorer empties, and the splash shows.
    pub(super) fn disconnect(&mut self) {
        self.active = None;
        self.conn_state = super::ConnState::Idle;
        self.set_tables(Vec::new());
        self.splash_request = true;
    }

    /// Remove a connection from connections.lua (config.lua is yours).
    pub fn delete_connection(&mut self, name: &str) -> Result<(), String> {
        match self.settings.connection(name).map(|c| c.source) {
            Some(Source::Settings) => {
                return Err(format!("'{name}' is in config.lua; remove it there"))
            }
            Some(Source::Temp) => {
                self.temp_conns.retain(|c| c.name != name);
                self.settings.connections.retain(|c| c.name != name);
                if self.active.as_deref() == Some(name) {
                    self.active = None;
                    self.set_tables(Vec::new());
                }
                self.connections_changed();
                self.nvim.echo(&format!("forgot '{name}'"), "Normal");
                return Ok(());
            }
            _ => {}
        }
        self.rewrite_connections(|list| list.retain(|c| c.name != name))?;
        self.nvim.echo(&format!("deleted '{name}'"), "Normal");
        Ok(())
    }

    /// Rewrite connections.lua from its loaded connections after `change`, then reload.
    fn rewrite_connections(
        &mut self,
        change: impl FnOnce(&mut Vec<Connection>),
    ) -> Result<(), String> {
        if self.settings.connections_broken {
            return Err(
                "connections.lua has an error (see :messages); fix it before saving here".into(),
            );
        }
        let mut list: Vec<Connection> = self
            .settings
            .connections
            .iter()
            .filter(|c| c.source == Source::Squeal)
            .cloned()
            .collect();
        change(&mut list);
        if let Some(e) = settings::write::folder_clash(&list) {
            return Err(e);
        }
        let path = self.connections_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Temp file + rename, so a crash never leaves half a file.
        let tmp = path.with_extension("lua.tmp");
        std::fs::write(&tmp, settings::write::connections_lua(&list))
            .and_then(|_| std::fs::rename(&tmp, &path))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        settings::reload(&self.nvim);
        Ok(())
    }

    /// Create `path` with `template` if it doesn't exist. False (and an
    /// error shown) if that failed.
    fn ensure(&self, path: &std::path::Path, template: &str) -> bool {
        if path.exists() {
            return true;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(path, template) {
            Ok(()) => true,
            Err(e) => {
                self.nvim
                    .echo(&format!("squeal: {}: {e}", path.display()), "ErrorMsg");
                false
            }
        }
    }

    /// Add a temporary connection, reusing one for the same database. Its
    /// name gets ` 2`, ` 3`… if taken. Returns the name.
    fn add_temp(&mut self, c: Connection) -> String {
        if let Some(have) = self
            .settings
            .connections
            .iter()
            .find(|h| uri::same_target(h, &c))
        {
            return have.name.clone();
        }
        let base = c.name.clone();
        let name = (1..)
            .map(|i| {
                if i == 1 {
                    base.clone()
                } else {
                    format!("{base} {i}")
                }
            })
            .find(|n| self.settings.connection(n).is_none())
            .unwrap_or(base);
        let c = Connection {
            name: name.clone(),
            ..c
        };
        self.temp_conns.push(c.clone());
        self.settings.connections.push(c);
        self.connections_changed();
        name
    }

    /// Put this session's temporary connections back into freshly loaded
    /// settings: dropped once saved (same database), renamed on a clash.
    pub(super) fn merge_temps(&mut self, s: &mut Settings) {
        self.temp_conns
            .retain(|t| !s.connections.iter().any(|c| uri::same_target(c, t)));
        for t in &mut self.temp_conns {
            if s.connection(&t.name).is_some() {
                let base = t.name.clone();
                t.name = (2..)
                    .map(|i| format!("{base} {i}"))
                    .find(|n| s.connection(n).is_none())
                    .unwrap_or(base.clone());
                if self.active.as_deref() == Some(&base) {
                    self.active = Some(t.name.clone());
                }
            }
            s.connections.push(t.clone());
        }
    }

    /// The connection list changed outside a settings load.
    fn connections_changed(&mut self) {
        self.settings_seq += 1;
        self.send_connection_names();
    }

    /// Completion for `:Squeal connect` (this window's connections) and
    /// `:Squeal folder` (every folder).
    pub(super) fn send_connection_names(&self) {
        let names: Vec<String> = self.connections().map(|c| c.name.clone()).collect();
        set_completion(&self.nvim, "connections", &names);
        let folders: Vec<String> = settings::folders(&self.settings.connections)
            .iter()
            .map(|f| f.join(":"))
            .collect();
        set_completion(&self.nvim, "folders", &folders);
        // Production and badges, for buffer pickers (squeal/buffers.lua).
        let conns: Vec<(Value, Value)> = self
            .settings
            .connections
            .iter()
            .map(|c| {
                let mut info = vec![(Value::from("production"), Value::from(c.production))];
                if let Some(l) = &c.label {
                    info.push((Value::from("badge"), Value::from(l.as_str())));
                }
                (Value::from(c.name.as_str()), Value::Map(info))
            })
            .collect();
        self.nvim.exec_lua(
            "require('squeal.buffers').set_connections(...)",
            vec![Value::Map(conns)],
        );
    }

    /// Whether this window shows `c`: it's in the window's folder (or
    /// under it), or a URI connected to here.
    pub fn in_scope(&self, c: &Connection) -> bool {
        c.source == Source::Temp || c.folder.starts_with(&self.scope)
    }

    /// The connections this window shows (the launcher, the Connection menu).
    pub fn connections(&self) -> impl Iterator<Item = &Connection> {
        self.settings
            .connections
            .iter()
            .filter(|c| self.in_scope(c))
    }

    /// `:Squeal folder [path]`: show only the connections in `path` here
    /// (empty: all of them). A connection named outright still connects.
    pub fn set_scope(&mut self, path: &str) {
        let folder = settings::folder_path(path);
        if !folder.is_empty() && !settings::folders(&self.settings.connections).contains(&folder) {
            return self.nvim.echo(
                &format!("squeal: no folder '{}'", folder.join(":")),
                "ErrorMsg",
            );
        }
        let what = if folder.is_empty() {
            "all connections".to_string()
        } else {
            format!("folder {}", folder.join(":"))
        };
        self.scope = folder;
        self.connections_changed();
        self.nvim.echo(&format!("this window: {what}"), "Normal");
    }
}
