//! The connection form (new / edit), painted on the cell grid over the
//! dimmed editor (`paint.rs`). Text fields are nvim fields
//! (nvim/lua/squeal/field.lua) drawn over the field boxes, so your own vim
//! setup edits them; the form itself is driven like a normal-mode buffer:
//! `j`/`k` rows, `i`/`a`/`<CR>` edit, `h`/`l` toggles and swatches, `⌘t`
//! test, `⌘↵` save (tests first), `⇧⌘↵` connect without saving (a new
//! connection only; it lasts the session, and needs no name), `<Esc>`/`q`
//! cancel.
//!
//! Saved connections go to connections.lua, which never holds a password: a
//! typed one is stored in the Keychain or 1Password when you save (you pick),
//! and the file gets the reference. Or use an `op://` / `keychain:` reference
//! directly, or leave it empty for ~/.pgpass / PGPASSWORD. The url (or sqlite
//! path) can be a reference too.
//!
//! A postgres connection is a url or, with "separate fields" checked (`x`),
//! host / port / user / database, saved as those keys; each can be a
//! reference on its own.

mod onepassword;
mod url;
use url::join_url;
pub use url::split_url;
#[cfg(test)]
use url::UrlParts;
mod input;
mod paint;
mod row;
mod save;
pub use row::Row;

#[cfg(test)]
pub use paint::{row_y, FIELD_X};
pub use paint::{HEIGHT, MAX_WIDTH};
#[cfg(test)]
mod tests;

use crate::settings::{self, Connection, DbKind, Source};

/// `work / prod/` → `["work", "prod"]`.
pub fn split_folder(s: &str) -> Vec<String> {
    s.split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// Badge colors offered as swatches (theme Diagnostic groups).
pub const COLORS: [&str; 5] = ["error", "warn", "ok", "info", "hint"];

#[derive(Clone, Debug, PartialEq)]
pub enum TestState {
    Idle,
    Running,
    Ok(String),
    Failed(String),
}

/// What the form asks the workspace to do.
#[derive(Debug, PartialEq)]
pub enum FormOutcome {
    None,
    OpenField {
        id: String,
        text: String,
        width: usize,
        start: &'static str,
    },
    /// Try this connection; the result comes back to `tested` with `token`.
    Test {
        conn: Connection,
        token: u64,
    },
    /// ⇧⌘↵: use it this session without saving, like `:Squeal connect <uri>`.
    Connect(Connection),
    /// Tested fine while saving: write it (replacing `replacing`).
    Write {
        conn: Connection,
        replacing: Option<String>,
    },
    Cancel,
    Notify(String),
    /// ⌘O: pick an `op://` reference for the password (`picked` gets it).
    PickSecret,
    /// Saving with a typed password: store it (Keychain or 1Password, the
    /// user picks) and hand the reference to `stored`.
    StorePassword {
        conn: String,
        user: Option<String>,
        host: Option<String>,
        password: String,
    },
}

/// One problem with the form: which row, and whether it blocks saving.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub row: Row,
    pub error: bool,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct ConnForm {
    /// The name of the connection being edited (None: a new one).
    pub editing: Option<String>,
    pub kind: DbKind,
    pub name: String,
    /// `work/prod`.
    pub folder: String,
    pub url: String,
    /// "separate fields": host / port / user / database instead of `url`.
    pub parts: bool,
    pub host: String,
    pub port: String,
    pub user: String,
    pub database: String,
    pub path: String,
    pub password: String,
    /// `host`, `user@host` or `user@host:port`; empty connects directly.
    pub ssh: String,
    /// An `ssh.key` from the file being edited (the form has no row for it).
    ssh_key: Option<String>,
    /// A `proxy` from the file being edited (no row either; dropped if an
    /// ssh host is set, which it can't be combined with).
    proxy: Option<settings::Proxy>,
    /// 1Password accounts of the edited connection's references (no row
    /// either): kept while the reference stays the same.
    op_accounts: Vec<(String, String)>,
    pub label: String,
    /// Index into `COLORS`.
    pub color: usize,
    pub production: bool,
    /// The row under the cursor.
    pub row: Row,
    /// The row open in an nvim field.
    pub field: Option<Row>,
    pub test: TestState,
    /// ⌘↵ pressed: test, then write if it worked.
    pub saving: bool,
    /// A picker is open in nvim (⌘O's 1Password items, or where to store a
    /// typed password): the form hides, keys go to nvim.
    pub picking: bool,
    /// Other connections' names and where they live, for clashes.
    taken: Vec<(String, Source)>,
    token: u64,
    /// Where the form sits, in window cells: (col, row, cols, rows).
    pub rect: (usize, usize, usize, usize),
}

impl ConnForm {
    pub fn new(taken: Vec<(String, Source)>) -> Self {
        Self {
            editing: None,
            kind: DbKind::Postgres,
            name: String::new(),
            folder: String::new(),
            url: String::new(),
            parts: false,
            host: String::new(),
            port: String::new(),
            user: String::new(),
            database: String::new(),
            path: String::new(),
            password: String::new(),
            ssh: String::new(),
            ssh_key: None,
            proxy: None,
            op_accounts: Vec::new(),
            label: String::new(),
            color: 3,
            production: false,
            row: Row::Name,
            field: None,
            test: TestState::Idle,
            saving: false,
            picking: false,
            taken,
            token: 0,
            rect: (0, 0, 0, 0),
        }
    }

    /// The form filled in from a saved connection.
    pub fn edit(c: &Connection, taken: Vec<(String, Source)>) -> Self {
        let mut f = Self::new(taken.into_iter().filter(|(n, _)| *n != c.name).collect());
        f.editing = Some(c.name.clone());
        f.kind = c.kind.clone();
        f.name = c.leaf().to_string();
        f.folder = c.folder.join("/");
        let secret = |field: &str| {
            c.secrets
                .iter()
                .find(|s| s.field == field)
                .map(|s| s.reference.clone())
        };
        f.path = c
            .path
            .clone()
            .or_else(|| secret("path"))
            .unwrap_or_default();
        f.url = c.url.clone().or_else(|| secret("url")).unwrap_or_default();
        // Saved by parts (no url): edited by parts.
        let part = |v: &Option<String>, field: &str| {
            v.clone().or_else(|| secret(field)).unwrap_or_default()
        };
        f.host = part(&c.host, "host");
        f.port = part(&c.port.map(|p| p.to_string()), "port");
        f.user = part(&c.user, "user");
        f.database = part(&c.database, "database");
        f.parts = c.kind == DbKind::Postgres && f.url.is_empty() && !f.parts_empty();
        f.password = secret("password")
            .or_else(|| c.password.clone())
            .unwrap_or_default();
        f.label = c.label.clone().unwrap_or_default();
        f.ssh = c
            .ssh
            .as_ref()
            .map(settings::uri::ssh_target)
            .unwrap_or_default();
        f.ssh_key = c.ssh.as_ref().and_then(|s| s.key.clone());
        f.proxy = c.proxy.clone();
        f.op_accounts = c
            .secrets
            .iter()
            .filter_map(|s| Some((s.reference.clone(), s.account.clone()?)))
            .collect();
        f.color = c
            .color
            .as_deref()
            .and_then(|col| COLORS.iter().position(|x| *x == col))
            .unwrap_or(3);
        f.production = c.production;
        f
    }

    /// Saving a temporary (`:Squeal connect <uri>`) connection: a new one,
    /// pre-filled. A password in the url moves to the password row, where
    /// saving stores it in the Keychain or 1Password (Test still uses it).
    pub fn save_temp(c: &Connection, taken: Vec<(String, Source)>) -> Self {
        let mut f = Self::edit(c, taken);
        f.editing = None;
        let (url, pw) = settings::uri::split_password(&f.url);
        f.url = url;
        f.parts = false;
        if let Some(pw) = pw.filter(|_| f.password.is_empty()) {
            f.password = pw;
        }
        f
    }

    pub fn title(&self) -> &'static str {
        if self.editing.is_some() {
            "edit connection"
        } else {
            "new connection"
        }
    }

    /// Rows in order; sqlite has no password.
    pub fn rows(&self) -> Vec<Row> {
        let mut v = vec![Row::Type, Row::Name, Row::Folder];
        if self.by_parts() {
            v.extend([Row::Host, Row::Port, Row::User, Row::Database]);
        } else {
            v.push(Row::Target);
        }
        v.push(Row::Ssh);
        if self.kind == DbKind::Postgres {
            v.push(Row::Password);
        }
        v.extend([Row::Badge, Row::Color, Row::Production]);
        v
    }

    fn text(&self, r: Row) -> &str {
        match r {
            Row::Name => &self.name,
            Row::Folder => &self.folder,
            Row::Target if self.kind == DbKind::Sqlite => &self.path,
            Row::Target => &self.url,
            Row::Host => &self.host,
            Row::Port => &self.port,
            Row::User => &self.user,
            Row::Database => &self.database,
            Row::Ssh => &self.ssh,
            Row::Password => &self.password,
            Row::Badge => &self.label,
            _ => "",
        }
    }

    /// Set a row's text. A url pasted into a part that can't be split says
    /// why (it stays in the url instead).
    fn set_text(&mut self, r: Row, v: String) -> FormOutcome {
        let v = v.trim().to_string();
        match r {
            Row::Name => self.name = v,
            Row::Folder => self.folder = split_folder(&v).join("/"),
            Row::Target => {
                // A pasted URL of the other kind switches the type.
                if let Some(p) = v
                    .strip_prefix("sqlite://")
                    .or_else(|| v.strip_prefix("sqlite:"))
                {
                    self.kind = DbKind::Sqlite;
                    self.path = p.to_string();
                } else if split_url(&v).is_some() {
                    self.kind = DbKind::Postgres;
                    self.parts = false;
                    self.url = v;
                } else if self.kind == DbKind::Sqlite {
                    self.path = v;
                } else {
                    self.url = v;
                }
            }
            // A url pasted into a part fills them all in.
            Row::Host | Row::Port | Row::User | Row::Database if split_url(&v).is_some() => {
                self.url = v;
                self.parts = false;
                let note = self.toggle_parts();
                if !self.parts {
                    self.test = TestState::Idle;
                    return note;
                }
            }
            Row::Host => self.host = v,
            Row::Port => self.port = v,
            Row::User => self.user = v,
            Row::Database => self.database = v,
            Row::Ssh => self.ssh = v,
            Row::Password => self.password = v,
            Row::Badge => self.label = v,
            _ => {}
        }
        // Edits make an old test result stale.
        self.test = TestState::Idle;
        FormOutcome::None
    }

    /// Postgres, edited as host / port / user / database.
    pub fn by_parts(&self) -> bool {
        self.parts && self.kind == DbKind::Postgres
    }

    fn parts_empty(&self) -> bool {
        [&self.host, &self.port, &self.user, &self.database]
            .iter()
            .all(|s| s.is_empty())
    }

    /// The "separate fields" checkbox: carries the url over to the parts or
    /// back. Says why when it can't (a url read from 1Password, or with
    /// options the parts can't hold).
    pub fn toggle_parts(&mut self) -> FormOutcome {
        if self.kind != DbKind::Postgres {
            return FormOutcome::Notify(
                "separate fields are for postgres; sqlite has a path".into(),
            );
        }
        if self.parts {
            if let Some(p) = [&self.host, &self.port, &self.user, &self.database]
                .into_iter()
                .find(|p| Self::is_op(p))
            {
                return FormOutcome::Notify(format!(
                    "{p} is read when connecting, so it can't go in a url; clear it first"
                ));
            }
            self.url = join_url(&self.host, &self.port, &self.user, &self.database);
            self.parts = false;
            return FormOutcome::None;
        }
        if self.url.is_empty() {
            self.parts = true;
            return FormOutcome::None;
        }
        if Self::is_op(&self.url) {
            return FormOutcome::Notify(
                "the url is read when connecting, so it can't be split; clear it first".into(),
            );
        }
        let Some(parts) = split_url(&self.url) else {
            return FormOutcome::Notify(
                "that isn't a postgres:// url, so it can't be split".into(),
            );
        };
        if self.url.contains(['?', '#']) {
            return FormOutcome::Notify(
                "the url has options (?sslmode=…) that separate fields can't hold".into(),
            );
        }
        if parts.password {
            let (url, pw) = settings::uri::split_password(&self.url);
            if !self.password.is_empty() {
                return FormOutcome::Notify(
                    "the url has a password and so does the password row; remove one first".into(),
                );
            }
            self.url = url;
            self.password = pw.unwrap_or_default();
        }
        self.host = parts.host;
        self.port = parts.port.unwrap_or_default();
        self.user = parts.user.unwrap_or_default();
        self.database = parts.database.unwrap_or_default();
        self.url.clear();
        self.parts = true;
        FormOutcome::None
    }
}
