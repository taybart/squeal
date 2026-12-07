//! Checking the form, the connection it describes, and testing then saving it.

use super::{split_folder, split_url, ConnForm, FormOutcome, Problem, Row, TestState, COLORS};
use crate::secrets::{self, SecretRef};
use crate::settings::{self, Connection, DbKind, Source};

impl ConnForm {
    /// An `op://` or `keychain:` reference, not a value.
    pub(super) fn is_op(s: &str) -> bool {
        secrets::is_reference(s)
    }

    /// The account a reference had in the file being edited.
    pub(super) fn account_of(&self, reference: &str) -> Option<String> {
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

    pub(super) fn can_test(&self) -> bool {
        match self.kind {
            DbKind::Sqlite => !self.path.is_empty(),
            DbKind::Postgres if self.by_parts() => !self.host.is_empty(),
            DbKind::Postgres => split_url(&self.url).is_some() || Self::is_op(&self.url),
        }
    }

    pub(super) fn start_test(&mut self) -> FormOutcome {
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

    /// ⇧⌘↵: connect for this session without saving. The name is optional
    /// (the file or host stands in) and a typed password stays in memory.
    pub fn connect(&mut self) -> FormOutcome {
        if self.editing.is_some() {
            return FormOutcome::Notify("it's saved already: ⌘↵ saves the changes".into());
        }
        let blocking: Vec<Problem> = self
            .problems()
            .into_iter()
            .filter(|p| p.row != Row::Name)
            .collect();
        if let Some(p) = blocking.first() {
            self.row = p.row;
            return FormOutcome::Notify(p.text.clone());
        }
        let mut conn = self.connection(true);
        conn.source = Source::Temp;
        conn.name = if self.name.is_empty() {
            self.default_name()
        } else {
            self.full_name()
        };
        FormOutcome::Connect(conn)
    }

    /// A name for an unnamed connection: the file (`app.db @prod` over ssh),
    /// or `host/database`.
    fn default_name(&self) -> String {
        let at = settings::uri::parse_ssh(&self.ssh)
            .map(|s| format!(" @{}", s.host))
            .unwrap_or_default();
        let base = match self.kind {
            DbKind::Sqlite => std::path::Path::new(&self.path)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.clone()),
            DbKind::Postgres if self.by_parts() => [self.host.as_str(), self.database.as_str()]
                .iter()
                .filter(|s| !s.is_empty() && !Self::is_op(s))
                .copied()
                .collect::<Vec<_>>()
                .join("/"),
            DbKind::Postgres => match split_url(&self.url) {
                Some(p) => match p.database {
                    Some(db) => format!("{}/{db}", p.host),
                    None => p.host,
                },
                None => String::new(),
            },
        };
        let base = if base.is_empty() {
            "unsaved".into()
        } else {
            base
        };
        format!("{base}{at}")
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
}
