//! The connection form (new / edit), painted on the cell grid over the
//! dimmed editor (`paint.rs`). Text fields are nvim fields
//! (nvim/lua/squeal/field.lua) drawn over the field boxes, so your own vim
//! setup edits them; the form itself is driven like a normal-mode buffer:
//! `j`/`k` rows, `i`/`a`/`<CR>` edit, `h`/`l` toggles and swatches, `⌘t`
//! test, `⌘↵` save (tests first), `<Esc>`/`q` cancel.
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
mod paint;

#[cfg(test)]
pub use paint::{row_y, FIELD_X};
pub use paint::{HEIGHT, MAX_WIDTH};
#[cfg(test)]
mod tests;

use crate::secrets::{self, SecretRef};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Type,
    Name,
    /// Nested folders, `work/prod`; empty is the top level.
    Folder,
    /// url (postgres) or path (sqlite).
    Target,
    /// Postgres by parts (`parts`): host and port share the url's line,
    /// user and database the line under it.
    Host,
    Port,
    User,
    Database,
    /// Over ssh: a host from ~/.ssh/config, or user@host:port.
    Ssh,
    Password,
    Badge,
    Color,
    /// Confirm before statements that change data (and grid saves).
    Production,
}

impl Row {
    fn key(self) -> &'static str {
        match self {
            Row::Type => "type",
            Row::Name => "name",
            Row::Folder => "folder",
            Row::Target => "target",
            Row::Host => "host",
            Row::Port => "port",
            Row::User => "user",
            Row::Database => "database",
            Row::Ssh => "ssh",
            Row::Password => "password",
            Row::Badge => "badge",
            Row::Color => "color",
            Row::Production => "production",
        }
    }

    fn from_key(k: &str) -> Option<Row> {
        [
            Row::Type,
            Row::Name,
            Row::Folder,
            Row::Target,
            Row::Host,
            Row::Port,
            Row::User,
            Row::Database,
            Row::Ssh,
            Row::Password,
            Row::Badge,
            Row::Color,
            Row::Production,
        ]
        .into_iter()
        .find(|r| r.key() == k)
    }

    fn is_text(self) -> bool {
        matches!(
            self,
            Row::Name
                | Row::Folder
                | Row::Target
                | Row::Host
                | Row::Port
                | Row::User
                | Row::Database
                | Row::Ssh
                | Row::Password
                | Row::Badge
        )
    }

    /// A row of the postgres target, either way it's shown.
    fn is_target(self) -> bool {
        matches!(
            self,
            Row::Target | Row::Host | Row::Port | Row::User | Row::Database
        )
    }
}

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

    /// Width of a row's text field, in cells.
    pub fn field_width(&self, r: Row) -> usize {
        let inner = self.inner();
        match r {
            Row::Name | Row::Folder => inner.min(28),
            Row::Badge => 12.min(inner),
            Row::Port => paint::PORT_W,
            Row::Host => self
                .field_x(Row::Port)
                .saturating_sub(paint::FIELD_X + 2 + "port".len() + 2),
            Row::User => (inner.saturating_sub("database".len() + 4) / 2).max(4),
            Row::Database => (paint::FIELD_X + inner).saturating_sub(self.field_x(Row::Database)),
            _ => inner,
        }
    }

    /// Room inside a full-width field box.
    fn inner(&self) -> usize {
        self.rect.2.saturating_sub(paint::FIELD_X + 4).max(8)
    }

    /// Column (in the form) where a row's field box starts. Port and
    /// database sit after host and user, ending where a full-width box does.
    pub fn field_x(&self, r: Row) -> usize {
        match r {
            Row::Port => paint::FIELD_X + self.inner() - paint::PORT_W,
            Row::Database => {
                paint::FIELD_X + self.field_width(Row::User) + 2 + "database".len() + 2
            }
            _ => paint::FIELD_X,
        }
    }

    /// The row whose label or field is at form cell (x, y).
    fn row_at(&self, x: usize, y: usize) -> Option<Row> {
        let on_line: Vec<Row> = self
            .rows()
            .into_iter()
            .filter(|r| paint::row_y(*r) == y)
            .collect();
        // The later of two on a line owns everything from its label on.
        on_line
            .iter()
            .rev()
            .find(|r| x + paint::label(**r).len() + 1 >= self.field_x(**r))
            .or(on_line.first())
            .copied()
    }

    /// Where the open field's text goes, in window cells: (col, row, width).
    pub fn field_rect(&self) -> Option<(usize, usize, usize)> {
        let r = self.field?;
        let (x, y, _, _) = self.rect;
        Some((
            x + self.field_x(r) + 1,
            y + paint::row_y(r),
            self.field_width(r),
        ))
    }

    /// An `op://` or `keychain:` reference, not a value.
    fn is_op(s: &str) -> bool {
        secrets::is_reference(s)
    }

    /// The account a reference had in the file being edited.
    fn account_of(&self, reference: &str) -> Option<String> {
        self.op_accounts
            .iter()
            .find(|(r, _)| r == reference)
            .map(|(_, a)| a.clone())
    }

    /// A typed password (not a reference): saving stores it first.
    pub fn plain_password(&self) -> bool {
        self.kind == DbKind::Postgres && !self.password.is_empty() && !Self::is_op(&self.password)
    }

    /// The name it'll be picked by: folders first (`work:prod:api`).
    pub fn full_name(&self) -> String {
        settings::qualified(&split_folder(&self.folder), &self.name)
    }

    pub fn problems(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        let mut err = |row, text: String| {
            out.push(Problem {
                row,
                error: true,
                text,
            })
        };
        if self.name.is_empty() {
            err(Row::Name, "a name is required".into());
        } else if let Some((_, src)) = self.taken.iter().find(|(n, _)| *n == self.full_name()) {
            let file = if *src == Source::Settings {
                "config.lua"
            } else {
                "connections.lua"
            };
            err(
                Row::Name,
                format!(
                    "{file} already has \"{}\"; pick another name",
                    self.full_name()
                ),
            );
        }
        if self.by_parts() {
            if self.host.is_empty() {
                err(
                    Row::Host,
                    "a host is required (a name, an ip, or /a/socket/dir)".into(),
                );
            }
            if !self.port.is_empty()
                && !Self::is_op(&self.port)
                && self.port.parse::<u16>().is_err()
            {
                err(Row::Port, format!("\"{}\" isn't a port", self.port));
            }
        }
        match self.kind {
            DbKind::Postgres if self.by_parts() => {}
            DbKind::Sqlite if self.path.is_empty() => err(
                Row::Target,
                "a path to the database file is required".into(),
            ),
            DbKind::Postgres if self.url.is_empty() => err(
                Row::Target,
                "a url is required: postgres://user@host:5432/db".into(),
            ),
            DbKind::Postgres if Self::is_op(&self.url) => {}
            DbKind::Postgres => match split_url(&self.url) {
                None => err(Row::Target, "expected postgres://user@host:5432/db".into()),
                Some(p) if p.password => err(
                    Row::Target,
                    "the url has a password: move it to the password row".into(),
                ),
                Some(_) => {}
            },
            DbKind::Sqlite => {}
        }
        if !self.ssh.is_empty() && settings::uri::parse_ssh(&self.ssh).is_none() {
            err(
                Row::Ssh,
                "expected a host from ~/.ssh/config, or user@host:port".into(),
            );
        }
        out
    }

    /// The connection as typed. `for_test` keeps a plain password (or one in
    /// the url) for this session's test; saving never writes one.
    pub fn connection(&self, for_test: bool) -> Connection {
        let mut secrets = Vec::new();
        let mut password = None;
        if self.kind == DbKind::Postgres && !self.password.is_empty() {
            if Self::is_op(&self.password) {
                secrets.push(SecretRef {
                    field: "password",
                    reference: self.password.clone(),
                    account: self.account_of(&self.password),
                });
            } else if for_test {
                password = Some(self.password.clone());
            }
        }
        // The url / path, unless it's read from 1Password.
        let target = match self.kind {
            DbKind::Sqlite => ("path", &self.path),
            DbKind::Postgres => ("url", &self.url),
        };
        let target_op = Self::is_op(target.1);
        if target_op && !self.by_parts() {
            secrets.push(SecretRef {
                field: target.0,
                reference: target.1.clone(),
                account: self.account_of(target.1),
            });
        }
        // By parts: each is a value, a reference, or left out.
        let mut part = |field: &'static str, v: &str| -> Option<String> {
            if !self.by_parts() || v.is_empty() {
                None
            } else if Self::is_op(v) {
                secrets.push(SecretRef {
                    field,
                    reference: v.to_string(),
                    account: self.account_of(v),
                });
                None
            } else {
                Some(v.to_string())
            }
        };
        let host = part("host", &self.host);
        let port = part("port", &self.port).and_then(|p| p.parse().ok());
        let user = part("user", &self.user);
        let database = part("database", &self.database);
        let label = Some(self.label.clone()).filter(|l| !l.is_empty());
        Connection {
            // A test runs under its own name so it never reuses a cached pool.
            name: if for_test {
                format!("{} (test)", self.full_name())
            } else {
                self.full_name()
            },
            source: Source::Squeal,
            kind: self.kind.clone(),
            // Over ssh the path is on the other machine: `~` is its home.
            path: (self.kind == DbKind::Sqlite && !target_op).then(|| {
                if for_test && self.ssh.is_empty() {
                    settings::expand(&self.path)
                } else {
                    self.path.clone()
                }
            }),
            url: (self.kind == DbKind::Postgres && !self.by_parts() && !target_op)
                .then(|| self.url.clone()),
            host,
            port,
            user,
            password,
            database,
            ssh: settings::uri::parse_ssh(&self.ssh).map(|s| settings::Ssh {
                key: self.ssh_key.clone(),
                ..s
            }),
            proxy: self
                .proxy
                .clone()
                .filter(|_| self.kind == DbKind::Postgres && self.ssh.is_empty()),
            color: label.as_ref().map(|_| COLORS[self.color].to_string()),
            label,
            secrets,
            production: self.production,
            folder: split_folder(&self.folder),
        }
    }

    fn can_test(&self) -> bool {
        match self.kind {
            DbKind::Sqlite => !self.path.is_empty(),
            DbKind::Postgres if self.by_parts() => !self.host.is_empty(),
            DbKind::Postgres => split_url(&self.url).is_some() || Self::is_op(&self.url),
        }
    }

    fn start_test(&mut self) -> FormOutcome {
        if !self.can_test() {
            self.saving = false;
            let what = match self.kind {
                DbKind::Sqlite => "a path",
                _ if self.by_parts() => "a host",
                _ => "a postgres:// url",
            };
            return FormOutcome::Notify(format!("{what} first, then test"));
        }
        self.token += 1;
        self.test = TestState::Running;
        FormOutcome::Test {
            conn: self.connection(true),
            token: self.token,
        }
    }

    pub fn save(&mut self) -> FormOutcome {
        let n = self.problems().len();
        if n > 0 {
            self.row = self.problems()[0].row;
            return FormOutcome::Notify(format!(
                "{n} problem{} to fix before saving",
                if n == 1 { "" } else { "s" }
            ));
        }
        if self.plain_password() {
            // Store it first; `stored` comes back here with the reference.
            let (user, host) = if self.by_parts() {
                let plain =
                    |s: &str| Some(s.to_string()).filter(|s| !s.is_empty() && !Self::is_op(s));
                (plain(&self.user), plain(&self.host))
            } else {
                let parts = split_url(&self.url);
                (
                    parts.as_ref().and_then(|p| p.user.clone()),
                    parts.map(|p| p.host).filter(|h| !h.is_empty()),
                )
            };
            self.picking = true;
            return FormOutcome::StorePassword {
                conn: self.full_name(),
                user,
                host,
                password: self.password.clone(),
            };
        }
        self.saving = true;
        self.start_test()
    }

    /// Where the typed password went: its reference (then saving carries on),
    /// None if the choice was cancelled, or why storing failed.
    pub fn stored(&mut self, result: Result<Option<String>, String>) -> FormOutcome {
        self.picking = false;
        match result {
            Ok(Some(reference)) => {
                self.password = reference;
                self.save()
            }
            Ok(None) => FormOutcome::Notify(
                "not saved: a typed password goes to the Keychain or 1Password (or leave it empty)"
                    .into(),
            ),
            Err(e) => FormOutcome::Notify(e),
        }
    }

    /// A test came back. While saving, a good test writes the connection.
    pub fn tested(&mut self, token: u64, result: Result<String, String>) -> FormOutcome {
        if token != self.token {
            return FormOutcome::None;
        }
        let ok = result.is_ok();
        self.test = match result {
            Ok(s) => TestState::Ok(s),
            Err(e) => TestState::Failed(e),
        };
        if std::mem::take(&mut self.saving) && ok {
            return FormOutcome::Write {
                conn: self.connection(false),
                replacing: self.editing.clone(),
            };
        }
        FormOutcome::None
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        let i = rows.iter().position(|r| *r == self.row).unwrap_or(0) as isize;
        self.row = rows[(i + by).clamp(0, rows.len() as isize - 1) as usize];
    }

    fn open_field(&mut self, start: &'static str) -> FormOutcome {
        let r = self.row;
        self.field = Some(r);
        FormOutcome::OpenField {
            id: format!("form:{}", r.key()),
            text: self.text(r).to_string(),
            width: self.field_width(r),
            start,
        }
    }

    /// h/l on the type toggle or the swatches.
    fn shift(&mut self, by: isize) {
        match self.row {
            Row::Type => {
                self.kind = if self.kind == DbKind::Postgres {
                    DbKind::Sqlite
                } else {
                    DbKind::Postgres
                };
                self.test = TestState::Idle;
            }
            Row::Color => {
                self.color = (self.color as isize + by).rem_euclid(COLORS.len() as isize) as usize
            }
            Row::Production => self.production = !self.production,
            _ => {}
        }
    }

    pub fn key(&mut self, key: &str) -> FormOutcome {
        if self.field.is_some() {
            return FormOutcome::None; // nvim has the keys
        }
        match key {
            "j" | "<Down>" | "<Tab>" | "<C-n>" => self.step(1),
            "k" | "<Up>" | "<S-Tab>" | "<C-p>" => self.step(-1),
            "g" => self.row = Row::Type,
            "G" => self.row = Row::Production,
            "i" | "I" if self.row.is_text() => return self.open_field("i"),
            "a" | "A" | "<CR>" if self.row.is_text() => return self.open_field("a"),
            "c" | "s" | "S" if self.row.is_text() => {
                self.set_text(self.row, String::new());
                return self.open_field("a");
            }
            "h" | "<Left>" => self.shift(-1),
            "l" | "<Right>" | "<CR>" | "<Space>" => self.shift(1),
            "<D-t>" => return self.start_test(),
            "<D-CR>" => return self.save(),
            "<D-o>" => return self.start_pick(),
            "x" if self.row == Row::Type || self.row.is_target() => return self.toggle_parts(),
            "<Esc>" | "q" => return FormOutcome::Cancel,
            _ => {}
        }
        FormOutcome::None
    }

    /// A field closed in nvim (`id` is `form:<row>`).
    pub fn field_done(&mut self, id: &str, action: &str, text: Option<String>) -> FormOutcome {
        let Some(r) = id.strip_prefix("form:").and_then(Row::from_key) else {
            return FormOutcome::None;
        };
        // A click can open the next field before this one's answer arrives.
        if self.field == Some(r) {
            self.field = None;
        }
        self.row = r;
        if let Some(t) = text {
            let note = self.set_text(r, t);
            if note != FormOutcome::None {
                return note;
            }
            // A url pasted into a part moved the cursor to its row.
            if !self.rows().contains(&self.row) {
                self.row = if self.by_parts() {
                    Row::Host
                } else {
                    Row::Target
                };
            }
        }
        match action {
            "down" | "right" => self.step(1),
            "up" | "left" => self.step(-1),
            "save" => return self.save(),
            "test" => return self.start_test(),
            "pick" => return self.start_pick(),
            _ => {}
        }
        FormOutcome::None
    }

    /// The open field's id (`form:<row>`), to match its nvim window.
    pub fn field_id(&self) -> Option<String> {
        self.field.map(|r| format!("form:{}", r.key()))
    }

    /// A click at window cell (col, row).
    pub fn click(&mut self, col: usize, row: usize) -> FormOutcome {
        let (x0, y0, w, h) = self.rect;
        if col < x0 || row < y0 || col >= x0 + w || row >= y0 + h {
            return FormOutcome::None;
        }
        let (x, y) = (col - x0, row - y0);
        if y == paint::BUTTONS_Y {
            for (bx, bw, action) in paint::buttons(w) {
                if (bx..bx + bw).contains(&x) {
                    return match action {
                        "test" => self.start_test(),
                        "cancel" => FormOutcome::Cancel,
                        _ => self.save(),
                    };
                }
            }
            return FormOutcome::None;
        }
        let Some(r) = self.row_at(x, y) else {
            return FormOutcome::None;
        };
        self.row = r;
        match r {
            Row::Type if self.kind == DbKind::Postgres && x >= paint::PARTS_X => {
                return self.toggle_parts()
            }
            Row::Type => {
                let want = if x < paint::FIELD_X + paint::TYPE_PG_W {
                    DbKind::Postgres
                } else {
                    DbKind::Sqlite
                };
                if x >= paint::FIELD_X && want != self.kind {
                    self.shift(1);
                }
            }
            Row::Production => {
                if x >= paint::FIELD_X {
                    let want = x < paint::FIELD_X + paint::TOGGLE_OFF_W;
                    self.production = !want;
                }
            }
            Row::Color => {
                if x >= paint::FIELD_X {
                    let i = (x - paint::FIELD_X) / paint::SWATCH_W;
                    if i < COLORS.len() {
                        self.color = i;
                    }
                }
            }
            r if r.is_text() && x >= self.field_x(r) => return self.open_field("a"),
            _ => {}
        }
        FormOutcome::None
    }
}
