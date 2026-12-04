//! The form's rows, and what kind of input each one takes.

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
    pub(super) fn key(self) -> &'static str {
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

    pub(super) fn from_key(k: &str) -> Option<Row> {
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

    pub(super) fn is_text(self) -> bool {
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
    pub(super) fn is_target(self) -> bool {
        matches!(
            self,
            Row::Target | Row::Host | Row::Port | Row::User | Row::Database
        )
    }
}
