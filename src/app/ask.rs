//! Running statements that have `{variables}` (`crate::vars`): ask for
//! their values in a form first, then fill them in and run. The last
//! values are remembered per connection and query (a saved query's file,
//! or the buffer it ran from), in `vars.json` in the state dir. A var
//! that's a secret (`squeal.op(…)` in `vars`) is read first, off the main
//! thread, and the run carries on when it's in.

use super::App;
use crate::db::worker::Job;
use crate::secrets::SecretRef;
use crate::settings::Connection;
use crate::vars::{self, form::VarsForm, Var};
use std::collections::HashMap;
use std::path::PathBuf;

/// A run waiting on its variables' values.
pub(super) struct PendingVars {
    conn: Connection,
    stmts: Vec<String>,
    tab: Option<i64>,
    /// What the values are remembered under.
    key: String,
    vars: Vec<Var>,
    /// The connection's values (its `vars` in config.lua) by name.
    conn_values: HashMap<String, String>,
}

/// A run waiting on secrets in its connection's `vars` (`Job::ReadSecrets`).
pub(super) struct WaitingSecrets {
    conn: Connection,
    stmts: Vec<String>,
    tab: Option<i64>,
    key: String,
    title: String,
}

/// Remembered values: "<connection>\u{1f}<query>" → name → value.
pub(super) type Remembered = HashMap<String, HashMap<String, String>>;

fn remembered_path() -> Option<PathBuf> {
    // Tests never touch the real state dir.
    (!cfg!(test)).then(|| crate::commands::state_dir().join("vars.json"))
}

fn load_remembered() -> Remembered {
    remembered_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

impl App {
    /// Run `stmts` on `conn` into `tab`'s grid: production asks first
    /// about changes. Statements with variables ask for their values
    /// before that (`key` and `title` name the query for the form).
    pub(super) fn run_checked(
        &mut self,
        conn: Connection,
        stmts: Vec<String>,
        tab: Option<i64>,
        key: String,
        title: String,
    ) {
        let text = stmts.join("\n");
        let found = match vars::find(&text) {
            Ok(v) => v,
            Err(e) => return self.nvim.echo(&format!("squeal: {e}"), "ErrorMsg"),
        };
        if found.is_empty() {
            return self.run_now(conn, stmts, tab);
        }
        let from_conn = self.settings.vars_for(&conn);
        // Secrets the statement uses that haven't been read: read them, then run.
        let mut unread: Vec<SecretRef> = found
            .iter()
            .filter_map(|v| from_conn.get(&v.name)?.secret.clone())
            .filter(|s| !self.var_secrets.contains_key(&s.key()))
            .collect();
        unread.dedup_by_key(|s| s.key());
        if !unread.is_empty() {
            let what: Vec<&str> = unread.iter().map(|s| s.reference.as_str()).collect();
            self.nvim
                .echo(&format!("squeal: reading {}…", what.join(", ")), "Normal");
            self.waiting_secrets = Some(WaitingSecrets {
                conn,
                stmts,
                tab,
                key,
                title,
            });
            return self.worker.submit(Job::ReadSecrets { refs: unread });
        }
        let secret_values: HashMap<String, String> = from_conn
            .iter()
            .filter_map(|(k, v)| {
                let s = v.secret.as_ref()?;
                Some((k.clone(), self.var_secrets.get(&s.key())?.clone()))
            })
            .collect();
        // `{@name}` with a list: the connection doesn't settle it, so it's asked.
        let found: Vec<Var> = found
            .into_iter()
            .map(|v| match from_conn.get(&v.name) {
                Some(c) if v.fixed && !c.choices.is_empty() => Var { fixed: false, ..v },
                _ => v,
            })
            .collect();
        let conn_values: HashMap<String, String> = from_conn
            .iter()
            .map(|(k, v)| {
                let value = secret_values.get(k).unwrap_or(&v.value);
                (k.clone(), value.clone())
            })
            .collect();
        // `{@name}` ones come from the connection: missing there, don't ask the rest.
        let fixed: Vec<Var> = found.iter().filter(|v| v.fixed).cloned().collect();
        let lits = match vars::literals(&fixed, &HashMap::new(), &conn_values) {
            Ok(l) => l,
            Err(e) => {
                return self
                    .nvim
                    .echo(&format!("squeal: {e} ({})", conn.name), "ErrorMsg")
            }
        };
        if fixed.len() == found.len() {
            // Nothing to ask: fill them in and run.
            if let Err(e) = vars::check(&text, &lits) {
                return self
                    .nvim
                    .echo(&format!("squeal: {e} ({})", conn.name), "ErrorMsg");
            }
            let stmts = stmts.iter().map(|s| vars::fill(s, &lits)).collect();
            return self.run_now(conn, stmts, tab);
        }
        let mem_key = format!("{}\u{1f}{key}", conn.name);
        let mem = self
            .remembered
            .get_or_insert_with(load_remembered)
            .get(&mem_key)
            .cloned()
            .unwrap_or_default();
        let values = found
            .iter()
            .filter(|v| !v.fixed)
            .map(|v| mem.get(&v.name).cloned().unwrap_or_default())
            .collect();
        self.vars_request = Some(VarsForm::new(
            title,
            conn.name.clone(),
            conn.production,
            text,
            found.clone(),
            values,
            from_conn,
        )
        .with_secrets(secret_values));
        self.pending_vars = Some(PendingVars {
            conn,
            stmts,
            tab,
            key: mem_key,
            vars: found,
            conn_values,
        });
    }

    /// `Job::ReadSecrets` answered: keep the values for the session and
    /// carry on with the run that waited on them.
    pub(super) fn on_secrets_read(&mut self, result: Result<HashMap<String, String>, String>) {
        let Some(w) = self.waiting_secrets.take() else {
            return;
        };
        match result {
            Ok(values) => {
                self.var_secrets.extend(values);
                self.run_checked(w.conn, w.stmts, w.tab, w.key, w.title);
            }
            Err(e) => {
                self.saved_run_over(false);
                self.nvim.echo(
                    &format!("squeal: {e} ({}'s vars; not run)", w.conn.name),
                    "ErrorMsg",
                )
            }
        }
    }

    /// `conn`'s `vars` secrets, read again next time (`:Squeal reconnect`).
    pub(super) fn forget_var_secrets(&mut self, conn: &Connection) -> Vec<SecretRef> {
        let refs: Vec<SecretRef> = self
            .settings
            .vars_for(conn)
            .into_values()
            .filter_map(|v| v.secret)
            .collect();
        for s in &refs {
            self.var_secrets.remove(&s.key());
        }
        refs
    }

    /// Run as is: production asks before anything that changes data.
    pub(super) fn run_now(&mut self, conn: Connection, stmts: Vec<String>, tab: Option<i64>) {
        if conn.production && stmts.iter().any(|s| crate::sql::changes_data(s)) {
            return self.confirm_run(conn, stmts, tab);
        }
        self.run_statements(&conn, stmts, tab);
    }

    /// The form's Run: fill the values in, remember them, and run.
    pub fn vars_submit(&mut self, values: HashMap<String, String>) {
        let Some(p) = self.pending_vars.take() else {
            return;
        };
        let checked = vars::literals(&p.vars, &values, &p.conn_values).and_then(|l| {
            p.stmts
                .iter()
                .try_for_each(|s| vars::check(s, &l))
                .map(|_| l)
        });
        let lits = match checked {
            Ok(l) => l,
            Err(e) => {
                self.saved_run_over(false);
                return self.nvim.echo(&format!("squeal: {e}"), "ErrorMsg");
            }
        };
        // Only what was typed: a default stays a default.
        let typed: HashMap<String, String> =
            values.into_iter().filter(|(_, v)| !v.is_empty()).collect();
        self.remembered
            .get_or_insert_with(load_remembered)
            .insert(p.key, typed);
        self.save_remembered();
        let stmts = p.stmts.iter().map(|s| vars::fill(s, &lits)).collect();
        self.run_now(p.conn, stmts, p.tab);
    }

    /// A saved query moved: its remembered values go with it.
    pub(super) fn vars_renamed(&mut self, old: &str, new: &str) {
        let mem = self.remembered.get_or_insert_with(load_remembered);
        let moved: Vec<String> = mem
            .keys()
            .filter(|k| k.ends_with(&format!("\u{1f}{old}")))
            .cloned()
            .collect();
        if moved.is_empty() {
            return;
        }
        for k in moved {
            if let Some(v) = mem.remove(&k) {
                let conn = k.split('\u{1f}').next().unwrap_or_default();
                mem.insert(format!("{conn}\u{1f}{new}"), v);
            }
        }
        self.save_remembered();
    }

    fn save_remembered(&self) {
        let (Some(path), Some(mem)) = (remembered_path(), self.remembered.as_ref()) else {
            return;
        };
        let text = serde_json::to_string_pretty(mem).unwrap_or_default();
        if let Err(e) = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, text))
        {
            eprintln!(
                "squeal: couldn't remember values in {}: {e}",
                path.display()
            );
        }
    }

    /// A choice row of the form: nvim's picker on its list.
    pub fn vars_pick(&self, prompt: &str, labels: Vec<String>) {
        self.ui_select(prompt, labels, "vars_choice");
    }

    /// The form's Cancel.
    pub fn vars_cancel(&mut self) {
        if self.pending_vars.take().is_some() {
            self.saved_run_over(false);
            self.nvim.echo("squeal: not run", "WarningMsg");
        }
    }
}
