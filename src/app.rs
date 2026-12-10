//! App state that `:Squeal` commands act on: settings, the active
//! connection, its tables, and the db worker.

mod ask;
mod commands;
mod connections;
mod look;
mod onepassword;
mod results;
mod saved;
mod scratch;

use crate::commands::{bootstrap, descriptions, set_completion, AppCommand, Scripts};
use crate::db::worker::{DescribeFor, Job, Worker};
use crate::db::{self, Edit, TableRef};
use crate::log;
use crate::overlay::CmdlinePos;
use crate::panes::results::{Format, ResultSet};
use crate::panes::Focus;
use crate::rpc::Nvim;
use crate::settings::{self, Connection, Loaded, Settings};
use rmpv::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// App state that commands act on. The db layer plugs in here.
pub struct App {
    pub nvim: Nvim,
    scripts: Scripts,
    script_list: Vec<String>,
    pub settings: Settings,
    pub active: Option<String>,
    tables: Vec<TableRef>,
    /// Bumped whenever `tables` or `active` changes, so the explorer can sync.
    pub tables_seq: u64,
    /// Bumped on every settings load, so the explorer and menu rebuild.
    pub settings_seq: u64,
    /// Latest query result, bumped `results_seq` on each. Weak: the grid
    /// owns it, and appends pages in place when it's the only owner.
    pub results: Option<std::sync::Weak<ResultSet>>,
    pub results_seq: u64,
    /// Results not yet handed to their tab's grid, oldest first (the workspace takes them).
    pub arrived: Vec<Arc<ResultSet>>,
    /// The tab bar: nvim's listed buffers (squeal/tabs.lua), bumped `tabs_seq` on each change.
    pub tabs: crate::tabs::Tabs,
    pub tabs_seq: u64,
    /// A pane the last command asked to focus (`:Squeal explorer`).
    pub focus_request: Option<Focus>,
    /// Open the connection launcher (`:Squeal connect` with no name, the
    /// splash's connect).
    pub launcher_request: bool,
    /// Show the splash screen (startup, `:Squeal home`).
    pub splash_request: bool,
    /// A pane to show/hide without focusing it (`:Squeal explorer toggle`).
    pub toggle_request: Option<Focus>,
    /// `:Squeal inspector`: show/hide the row inspector.
    pub inspector_toggle: bool,
    /// Saved queries changed on disk (saved, deleted, written in nvim).
    pub saved_seq: u64,
    /// Show (true) or hide the saved pane, without moving focus.
    pub saved_show: Option<bool>,
    /// <C-w>l past nvim's last window: the saved pane, if it's showing.
    pub focus_right: bool,
    /// `<C-w>z` in nvim: zoom the editor, or unzoom.
    pub zoom_request: bool,
    /// `:Squeal <pane> window`: move a pane into its own window, or back.
    pub window_request: Option<crate::panes::Pane>,
    /// `:Squeal <pane> hide` (and `:bd` from a pane): hide it.
    pub hide_request: Option<crate::panes::Pane>,
    /// `<C-w><Space>`: label nvim's windows (these) and the panes to jump to one.
    pub pick_request: Option<Vec<crate::workspace::NvimWin>>,
    /// What was picked from `<C-w><Space>`'s list in nvim (empty: nothing).
    pub window_picked: Option<String>,
    /// nvim's `mapleader` (init.lua sends it): typed in a pane, it hands the
    /// next key to nvim's map of `<leader>x` (squeal.pane_map).
    pub leader: String,
    /// `:Squeal save` from the editor; the grid builds the edits.
    pub save_request: Option<SaveRequest>,
    /// `:Squeal copy <format>`; the grid builds the text.
    pub copy_request: Option<Format>,
    /// Saves that failed, by the tab whose grid sent them, so it takes edits again.
    pub save_failed: Vec<Option<i64>>,
    /// Pages for a result's `Rest` (`Job::More`), for the workspace to append.
    pub pages: Vec<(u64, Result<crate::db::worker::MoreRows, String>)>,
    /// Columns/indexes loaded for the explorer tree, for the workspace to hand over.
    pub tree_infos: Vec<(TableRef, Result<db::TableInfo, String>)>,
    /// Cell values written from nvim (`:w` in a cell buffer): (id, text).
    pub cell_writes: Vec<(String, String)>,
    /// The open field's nvim window: (field id, window handle), from field.lua.
    pub field_win: Option<(String, i64)>,
    /// Connection tests finished (the form's `token`, summary or error).
    pub tests: Vec<(u64, Result<String, String>)>,
    /// Connect to this once settings reload with it (a connection just saved).
    pending_connect: Option<String>,
    /// `:Squeal connect <uri>` connections, kept across settings reloads.
    temp_conns: Vec<Connection>,
    /// The connection folder this window shows (`:Squeal folder`); empty: all.
    pub scope: Vec<String>,
    /// The 1Password picker's answer for the form: a reference, None if
    /// cancelled, or an error.
    pub op_picked: Option<Result<Option<String>, String>>,
    /// nvim's picker answered for the variables form's choice row (the
    /// 1-based item, None when cancelled); the workspace takes it.
    pub vars_choice: Option<Option<usize>>,
    op_items: Vec<crate::secrets::picker::OpItem>,
    op_fields: Vec<crate::secrets::picker::OpField>,
    /// The form's typed password, while you pick where to store it.
    store_pending: Option<onepassword::StoreRequest>,
    /// Where it went, for the form: a reference, None if cancelled, or an error.
    pub secret_stored: Option<Result<Option<String>, String>>,
    /// Statements for a production connection, waiting for its dialog.
    pending_run: Option<(Connection, Vec<String>, Option<i64>)>,
    /// A run waiting on its {variables}' values, and the values remembered
    /// (read from the state dir on first use).
    pending_vars: Option<ask::PendingVars>,
    remembered: Option<ask::Remembered>,
    /// A run waiting on secrets in its connection's `vars`, and the ones
    /// read so far (by `SecretRef::key`; never written or logged).
    waiting_secrets: Option<ask::WaitingSecrets>,
    var_secrets: HashMap<String, String>,
    /// The form to ask for them (the workspace takes it).
    pub vars_request: Option<crate::vars::form::VarsForm>,
    /// ⌘⇧S's form, for the workspace to show.
    pub save_form_request: Option<crate::vars::save::SaveForm>,
    /// `:Squeal savequery` waiting on a name or "replace it?".
    pending_save: Option<saved::PendingSave>,
    /// `:Squeal connection save`: open the form for this connection.
    pub form_request: Option<String>,
    /// Fields closed in nvim: (id, action, text; None when cancelled).
    pub field_events: Vec<(String, String, Option<String>)>,
    /// Saves in flight, by (connection, table label): the query to re-run
    /// afterwards and the tab it goes to.
    refresh_after_save: HashMap<(String, String), Refresh>,
    worker: Worker,
    /// Palette descriptions for `:Squeal` subcommands and their arguments.
    pub descriptions: Arc<HashMap<String, String>>,
    settings_loaded: bool,
    /// macOS is in dark mode (the view keeps this current); for `background = 'system'`.
    pub system_dark: bool,
    /// config.lua (connections.lua sits next to it). Tests point it at a temp dir.
    pub settings_path: std::path::PathBuf,
    /// The last session's tabs and connection, reopened once settings first
    /// load (`session.rs`); taken then.
    pub session: Option<crate::session::Session>,
    /// Where the query log goes; set by `start`, so tests don't write one.
    log_path: Option<std::path::PathBuf>,
    /// The active connection's state, for the status bar (Idle when none is active).
    pub conn_state: ConnState,
    /// Each connection's tables from its last listing, so switching back
    /// (entering its pad) shows them at once while they refresh.
    table_cache: HashMap<String, Vec<TableRef>>,
    /// A create/alter/drop ran on the active connection: list its tables
    /// and columns again when the run is over.
    schema_stale: bool,
    /// Queries sent and not back yet, and when the first of them went.
    in_flight: std::cell::Cell<(usize, Option<std::time::Instant>)>,
    /// The saved query the pane ran, for its ▶ to spin until it's back.
    saved_run: std::cell::RefCell<Option<saved::SavedRun>>,
}

/// A grid's query, to run again into its tab once its edits are saved.
struct Refresh {
    sql: String,
    source: Option<TableRef>,
    tab: Option<i64>,
}

/// Where the active connection is, as far as squeal knows: it connects to
/// list the tables, so that answer is the state.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ConnState {
    #[default]
    Idle,
    Connecting,
    Connected,
    Failed(String),
}

impl App {
    pub fn new(nvim: Nvim, worker: Worker) -> Self {
        Self {
            tables: Vec::new(),
            schema_stale: false,
            tables_seq: 0,
            settings_seq: 0,
            results: None,
            results_seq: 0,
            arrived: Vec::new(),
            pages: Vec::new(),
            tabs: Default::default(),
            tabs_seq: 0,
            focus_request: None,
            launcher_request: false,
            splash_request: false,
            session: None,
            toggle_request: None,
            inspector_toggle: false,
            saved_seq: 0,
            saved_show: None,
            focus_right: false,
            zoom_request: false,
            pending_save: None,
            pending_vars: None,
            remembered: None,
            waiting_secrets: None,
            var_secrets: HashMap::new(),
            vars_request: None,
            save_form_request: None,
            window_request: None,
            hide_request: None,
            pick_request: None,
            window_picked: None,
            leader: "\\".into(),
            save_request: None,
            copy_request: None,
            save_failed: Vec::new(),
            cell_writes: Vec::new(),
            field_events: Vec::new(),
            tests: Vec::new(),
            field_win: None,
            pending_connect: None,
            temp_conns: Vec::new(),
            scope: Vec::new(),
            form_request: None,
            op_picked: None,
            vars_choice: None,
            op_items: Vec::new(),
            op_fields: Vec::new(),
            store_pending: None,
            pending_run: None,
            secret_stored: None,
            tree_infos: Vec::new(),
            refresh_after_save: HashMap::new(),
            worker,
            nvim,
            scripts: Scripts::from_env(),
            script_list: Vec::new(),
            settings: Settings::default(),
            active: None,
            descriptions: Arc::new(HashMap::new()),
            settings_loaded: false,
            system_dark: true,
            log_path: None,
            conn_state: ConnState::Idle,
            table_cache: HashMap::new(),
            in_flight: std::cell::Cell::new((0, None)),
            saved_run: Default::default(),
            // Tests never touch your real config dir, even if one forgets to set this.
            settings_path: if cfg!(test) {
                std::env::temp_dir()
                    .join(format!("squeal-test-{}", std::process::id()))
                    .join("config.lua")
            } else {
                settings::path()
            },
        }
    }

    /// Call once after `ui_attach`.
    pub fn start(&mut self) {
        self.log_path = Some(log::path());
        bootstrap(&self.nvim);
        let formats: Vec<String> = Format::NAMES.iter().map(|s| s.to_string()).collect();
        set_completion(&self.nvim, "formats", &formats);
        set_completion(&self.nvim, "connection_subs", &["save".to_string()]);
        set_completion(
            &self.nvim,
            "pane_subs",
            &[
                "toggle".to_string(),
                "window".to_string(),
                "hide".to_string(),
            ],
        );
        set_completion(&self.nvim, "inspector_subs", &["window".to_string()]);
        set_completion(
            &self.nvim,
            "mcp_subs",
            &["on".to_string(), "off".to_string(), "status".to_string()],
        );
        set_completion(
            &self.nvim,
            "saved_subs",
            &["toggle".to_string(), "hide".to_string()],
        );
        settings::load_from(&self.nvim, &self.settings_path);
        self.watch_scripts();
        self.refresh_scripts();
    }

    pub fn cmdline_pos(&self) -> Option<CmdlinePos> {
        self.settings.cmdline
    }

    fn refresh_descriptions(&mut self) {
        self.descriptions = Arc::new(descriptions(
            &self.script_list,
            &self.settings,
            &self.tables,
        ));
    }

    fn refresh_scripts(&mut self) {
        self.script_list = self.scripts.list();
        self.saved_seq += 1;
        set_completion(&self.nvim, "scripts", &self.script_list);
        self.refresh_descriptions();
    }

    pub fn on_settings(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::Ok(mut s) => {
                self.merge_temps(&mut s);
                for w in &s.warnings {
                    self.nvim.echo(&format!("config.lua: {w}"), "WarningMsg");
                }
                if self.settings_loaded {
                    self.nvim.echo(
                        &format!("settings reloaded ({} connections)", s.connections.len()),
                        "Normal",
                    );
                }
                // Keep the active connection if it still exists. squeal never
                // connects on its own: at startup the splash's connect opens
                // the launcher with `default_connection` under the cursor.
                let keep = self
                    .active
                    .as_ref()
                    .is_some_and(|a| s.connection(a).is_some());
                let first = !self.settings_loaded;
                // A connection that changed lists its tables afresh.
                self.table_cache
                    .retain(|n, _| self.settings.connection(n) == s.connection(n));
                self.settings = s;
                self.settings_loaded = true;
                self.settings_seq += 1;
                self.mcp_settings_changed();
                self.send_connection_names();
                self.setup_scratch();
                self.apply_look();
                // The splash, unless the window comes back connected (a
                // restored session) or was opened for a connection.
                if first {
                    self.restore_session();
                    if self.active.is_none() && self.pending_connect.is_none() {
                        self.splash_request = true;
                    }
                }
                if !keep && self.active.is_some() {
                    self.active = None;
                    self.set_tables(Vec::new());
                }
                if let Some(name) = self.pending_connect.take_if(|n| {
                    self.settings.connection(n).is_some()
                        || crate::settings::uri::from_uri(n).is_some()
                }) {
                    self.connect(&name);
                }
            }
            Loaded::Missing(path) => {
                let first = !self.settings_loaded;
                if !first {
                    self.nvim
                        .echo(&format!("config.lua not found: {path}"), "WarningMsg");
                }
                let mut s = Settings::default();
                self.merge_temps(&mut s);
                self.settings = s;
                self.settings_loaded = true;
                self.settings_seq += 1;
                self.mcp_settings_changed();
                if first {
                    self.restore_session();
                    if self.active.is_none() && self.pending_connect.is_none() {
                        self.splash_request = true;
                    }
                }
            }
            Loaded::Error(e) => self.nvim.echo(&format!("config.lua: {e}"), "ErrorMsg"),
        }
    }

    /// Hand the MCP server the settings (it may start or stop with them).
    fn mcp_settings_changed(&self) {
        if cfg!(test) {
            return;
        }
        if let Some(msg) = crate::mcp::settings_changed(&self.settings) {
            self.nvim.echo(&msg, "Normal");
        }
    }

    /// A window opened for `name` (⌘N on it in the launcher): connect once
    /// settings load, rather than opening the launcher.
    pub fn connect_on_start(&mut self, name: String) {
        self.pending_connect = Some(name);
    }

    /// Settings have loaded once (squeal has started up).
    pub fn settings_loaded(&self) -> bool {
        self.settings_loaded
    }

    /// Reopen the last session's tabs (squeal/tabs.lua) and make its
    /// connection active again, instead of starting in the launcher. Only
    /// that connection lists its tables now; a tab on another connects when
    /// it's entered. False if there was nothing to come back to.
    fn restore_session(&mut self) -> bool {
        let Some(s) = self.session.take() else {
            return false;
        };
        let active = s.active.filter(|a| self.settings.connection(a).is_some());
        if active.is_none() && s.tabs.is_empty() {
            return false;
        }
        if let Some(a) = &active {
            self.activate(a);
        }
        if !s.tabs.is_empty() {
            let kv = |pairs: Vec<(&str, &str)>| {
                Value::Map(
                    pairs
                        .into_iter()
                        .map(|(k, v)| (Value::from(k), Value::from(v)))
                        .collect(),
                )
            };
            let tabs: Vec<Value> = s
                .tabs
                .iter()
                .map(|t| match t {
                    crate::session::SavedTab::File(p) => kv(vec![("file", p)]),
                    crate::session::SavedTab::Table { conn, label, text } => {
                        kv(vec![("table", label), ("conn", conn), ("text", text)])
                    }
                })
                .collect();
            let current = s.current.map_or(Value::Nil, |i| Value::from(i + 1));
            self.nvim.exec_lua(
                "require('squeal.tabs').restore(...)",
                vec![Value::Array(tabs), current],
            );
        }
        true
    }

    /// Make `name` the active connection and fetch its tables for completion.
    fn activate(&mut self, name: &str) {
        // Its full name, if it was named by its own alone (`local` for `acme:local`).
        let name = &self
            .settings
            .connection(name)
            .map_or(name.to_string(), |c| c.name.clone());
        self.active = Some(name.to_string());
        // Known tables show at once; the listing below refreshes them.
        match self.table_cache.get(name).cloned() {
            Some(t) => {
                self.conn_state = ConnState::Connected;
                self.set_tables(t);
            }
            None => {
                self.conn_state = ConnState::Connecting;
                self.set_tables(Vec::new());
            }
        }
        self.list_tables();
    }

    /// Ask for the active connection's tables (the explorer) and columns
    /// (completion in the editor).
    fn list_tables(&self) {
        if let Some(conn) = self
            .active
            .as_deref()
            .and_then(|n| self.settings.connection(n))
        {
            self.worker.submit(Job::Tables { conn: conn.clone() });
            self.worker.submit(Job::Schema { conn: conn.clone() });
        }
    }

    fn set_tables(&mut self, tables: Vec<TableRef>) {
        let labels: Vec<String> = tables.iter().map(TableRef::label).collect();
        set_completion(&self.nvim, "tables", &labels);
        // Editor completion falls back to the active connection's schema in
        // buffers without a `-- squeal:` header.
        let active = self.active.as_deref().map_or(Value::Nil, Value::from);
        self.nvim
            .exec_lua("require('squeal.complete').set_active(...)", vec![active]);
        self.tables = tables;
        self.tables_seq += 1;
        self.refresh_descriptions();
    }

    pub fn tables(&self) -> &[TableRef] {
        &self.tables
    }

    /// Entered a buffer whose first line names a connection (squeal/scratch.lua):
    /// make it active, so the explorer, status bar and title show what
    /// running in it will use. Unknown names are left alone.
    pub fn buffer_entered(&mut self, name: &str) {
        let Some(name) = self.settings.connection(name).map(|c| c.name.clone()) else {
            return;
        };
        if self.active.as_deref() != Some(name.as_str()) {
            self.activate(&name);
        }
    }

    /// When the oldest query still running was sent, if one is.
    pub fn running_since(&self) -> Option<std::time::Instant> {
        self.in_flight.get().1
    }

    /// A query or script went to the worker.
    fn query_started(&self) {
        let (n, since) = self.in_flight.get();
        self.in_flight
            .set((n + 1, since.or_else(|| Some(std::time::Instant::now()))));
        self.saved_run_sent();
    }

    /// A query came back (or failed).
    fn query_done(&self) {
        let (n, since) = self.in_flight.get();
        let n = n.saturating_sub(1);
        self.in_flight.set((n, if n == 0 { None } else { since }));
        if n == 0 {
            self.saved_run_over(true);
        }
    }

    /// Show a table's rows in the current tab's grid (editable: it's the
    /// table's own select). No limit: the grid loads more as you scroll.
    pub fn select(&self, t: &TableRef) {
        if let Some(conn) = self.active_conn() {
            let sql = format!("select * from {}", t.quoted());
            self.run_on(conn, sql, Some(t.clone()), self.tabs.current);
        }
    }

    /// Describe a table into the grid.
    pub fn describe(&self, t: &TableRef) {
        if let Some(conn) = self.active_conn() {
            self.worker.submit(Job::Describe {
                conn: conn.clone(),
                table: t.clone(),
                to: DescribeFor::Grid,
            });
        }
    }

    /// Load a table's columns and indexes for the explorer tree.
    pub fn expand(&self, t: &TableRef) {
        if let Some(conn) = self.active_conn() {
            self.worker.submit(Job::Describe {
                conn: conn.clone(),
                table: t.clone(),
                to: DescribeFor::Tree,
            });
        }
    }

    fn active_conn(&self) -> Option<&settings::Connection> {
        let c = self
            .active
            .as_deref()
            .and_then(|a| self.settings.connection(a));
        if c.is_none() {
            self.nvim.echo(
                "squeal: no active connection (:Squeal connect <name>)",
                "ErrorMsg",
            );
        }
        c
    }

    /// The connection a run uses: the buffer's `-- squeal: <name>` header
    /// (a scratch pad's), else the active one.
    fn run_conn(&self, cmd: &AppCommand) -> Option<Connection> {
        match &cmd.conn {
            Some(name) => {
                let c = self.settings.connection(name).cloned();
                if c.is_none() {
                    self.nvim.echo(
                        &format!(
                            "squeal: this buffer's header says '{name}', which isn't a connection"
                        ),
                        "ErrorMsg",
                    );
                }
                c
            }
            None => self.active_conn().cloned(),
        }
    }

    fn execute(&self, conn: &Connection, sql: String, tab: Option<i64>) {
        // Editability needs the table list, which is the active connection's.
        let source = if self.active.as_deref() == Some(conn.name.as_str()) {
            self.source_table(&sql)
        } else {
            None
        };
        self.run_on(conn, sql, source, tab);
    }

    /// `tab`: the buffer they came from, whose grid shows the results.
    fn run_statements(&self, conn: &Connection, mut stmts: Vec<String>, tab: Option<i64>) {
        match stmts.len() {
            0 => {}
            1 => self.execute(conn, stmts.remove(0), tab),
            _ => self.run_script(conn, stmts, tab),
        }
    }

    /// A production connection: say what's about to change and ask
    /// (`squeal.ask`, no by default). The answer comes back as
    /// `:Squeal run_confirmed|run_cancelled`.
    fn confirm_run(&mut self, conn: Connection, stmts: Vec<String>, tab: Option<i64>) {
        let writes: Vec<&String> = stmts
            .iter()
            .filter(|s| crate::sql::changes_data(s))
            .collect();
        let n = writes.len();
        let mut msg = format!(
            "'{}' is production. {} may change data:\n",
            conn.name,
            if n == 1 {
                "This statement".to_string()
            } else {
                format!("These {n} statements")
            }
        );
        for s in writes.iter().take(3) {
            let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = one_line.chars().take(72).collect();
            let more = if one_line.chars().count() > 72 {
                "…"
            } else {
                ""
            };
            msg.push_str(&format!("\n  {short}{more}"));
        }
        if n > 3 {
            msg.push_str(&format!("\n  …and {} more", n - 3));
        }
        self.pending_run = Some((conn, stmts, tab));
        self.nvim.exec_lua(
            "local msg = ...
             vim.schedule(function()
               local yes = require('squeal').ask(msg, 'Run on production?')
               require('squeal').notify({ sub = yes and 'run_confirmed' or 'run_cancelled', args = {} })
             end)",
            vec![Value::from(msg)],
        );
    }

    /// Whether a connection asks before changes (grid saves use it).
    pub fn is_production(&self, conn: &str) -> bool {
        self.settings.connection(conn).is_some_and(|c| c.production)
    }

    /// Several statements, in order; the grid ends on the last result.
    fn run_script(&self, conn: &Connection, statements: Vec<String>, tab: Option<i64>) {
        let max_rows = self.settings.row_cap();
        self.query_started();
        self.worker.submit(Job::Script {
            conn: conn.clone(),
            statements,
            max_rows,
            tab,
        });
    }

    /// The next page of a result that has more (its `Rest` id).
    pub fn more(&self, id: u64) {
        self.worker.submit(Job::More { id });
    }

    /// The latest result, while a grid still shows it.
    #[cfg(test)]
    pub fn last_result(&self) -> Option<Arc<ResultSet>> {
        self.results.as_ref()?.upgrade()
    }

    fn run_on(&self, conn: &Connection, sql: String, source: Option<TableRef>, tab: Option<i64>) {
        let max_rows = self.settings.row_cap();
        self.query_started();
        self.worker.submit(Job::Execute {
            conn: conn.clone(),
            sql,
            source,
            max_rows,
            tab,
        });
    }

    /// The known table a simple single-table select reads from.
    fn source_table(&self, sql: &str) -> Option<TableRef> {
        let (schema, name) = crate::sql::simple_select(sql)?;
        let mut hits = self.tables.iter().filter(|t| {
            name.matches(&t.name)
                && match (&schema, t.schema.as_deref()) {
                    (Some(s), Some(ts)) => s.matches(ts),
                    (Some(_), None) => false,
                    // Unqualified: the default schema (postgres search_path is usually public).
                    (None, ts) => matches!(ts, None | Some("public") | Some("main")),
                }
        });
        hits.next().cloned()
    }

    /// Write grid edits to the connection `set` came from; once saved, its
    /// query runs again into `tab`'s grid.
    pub fn apply(&mut self, set: &ResultSet, tab: Option<i64>, table: TableRef, edits: Vec<Edit>) {
        match self.settings.connection(&set.conn) {
            Some(c) => {
                let key = (set.conn.clone(), table.label());
                self.refresh_after_save.insert(
                    key,
                    Refresh {
                        sql: set.sql.clone(),
                        source: set.table.clone(),
                        tab,
                    },
                );
                self.worker.submit(Job::Apply {
                    conn: c.clone(),
                    table,
                    edits,
                });
            }
            None => self.nvim.echo(
                &format!("squeal: connection '{}' is gone", set.conn),
                "ErrorMsg",
            ),
        }
    }

    /// Switch nvim to tab `buf` (a click on the tab bar).
    pub fn show_tab(&self, buf: i64) {
        self.nvim
            .exec_lua("require('squeal.tabs').switch(...)", vec![Value::from(buf)]);
    }

    /// Close a tab like ⌘W does (asks first if it's modified). Scheduled, so
    /// its confirm() doesn't run inside the RPC call.
    pub fn close_tab(&self, buf: i64) {
        self.nvim.exec_lua(
            "local b = ...; vim.schedule(function() require('squeal.tabs').close(b) end)",
            vec![Value::from(buf)],
        );
    }

    /// Open a cell's value in a floating nvim buffer; `:w` sends it back
    /// to the grid. An empty `id` opens it read-only.
    pub fn edit_cell_in_nvim(&self, id: &str, text: &str, filetype: &str, title: &str) {
        self.nvim.exec_lua(
            "require('squeal.cell').open(...)",
            vec![
                Value::from(id),
                Value::from(text),
                Value::from(filetype),
                Value::from(title),
            ],
        );
    }

    /// Close the cell editor float, if it's open, keeping a changed value
    /// (a click outside the editor: squeal/cell.lua).
    pub fn close_cell_editor(&self) {
        self.nvim.exec_lua("require('squeal.cell').close()", vec![]);
    }

    /// Edit a value in a one-line nvim field that squeal draws over the cell
    /// (see nvim/lua/squeal/field.lua). `start`: "i", "a" or "n".
    /// `max_height` > 1: it wraps, and grows to that many lines.
    pub fn open_field(&self, id: &str, text: &str, width: usize, start: &str, max_height: usize) {
        self.nvim.exec_lua(
            "require('squeal.field').open(...)",
            vec![
                Value::from(id),
                Value::from(text),
                Value::from(width as u64),
                Value::from(start),
                Value::from(max_height as u64),
            ],
        );
    }

    /// Close the open field, keeping its value (a click elsewhere, focus moving).
    pub fn commit_field(&self) {
        self.commit_field_as("stay");
    }

    /// Close the open field, keeping its value, then do `action` ("test", "save", …).
    pub fn commit_field_as(&self, action: &str) {
        self.nvim.exec_lua(
            "require('squeal.field').commit(...)",
            vec![Value::from(action)],
        );
    }
}

/// How a save was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SaveRequest {
    /// `:Squeal save` / ⌘s: deletes ask y/n in the grid.
    Plain,
    /// `:w` in the grid: ask with a confirm dialog first.
    Confirm,
    /// The dialog's answer.
    Confirmed,
    Cancelled,
}

impl App {
    /// `:w`'s dialog (`squeal.ask`, drawn by the overlay); the answer
    /// comes back as `:Squeal save confirmed|cancelled`.
    pub fn confirm_save(&self, summary: &str) {
        self.nvim.exec_lua(
            "local msg = ...
             vim.schedule(function()
               local yes = require('squeal').ask(msg, 'Commit to database?')
               require('squeal').notify({ sub = 'save', args = { yes and 'confirmed' or 'cancelled' } })
             end)",
            vec![Value::from(summary)],
        );
    }
}
