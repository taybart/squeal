//! ⌘O in the form: the password (or, on the url / path row or a separate
//! host / port / user / database field, that) from a 1Password picker (`op item list`, then the item's
//! fields), as an `op://` reference. The picker runs in nvim
//! (`vim.ui.select`), so the form steps aside until it answers.

use super::{ConnForm, FormOutcome, Row};
use crate::settings::DbKind;

impl ConnForm {
    pub(super) fn start_pick(&mut self) -> FormOutcome {
        if !self.row.is_target() {
            if self.kind != DbKind::Postgres {
                return FormOutcome::Notify(
                    "sqlite connections have no password; ⌘O on the path row picks the path".into(),
                );
            }
            self.row = Row::Password;
        }
        self.picking = true;
        FormOutcome::PickSecret
    }

    /// The picker's answer: a reference, None if cancelled, or why it failed.
    pub fn picked(&mut self, result: Result<Option<String>, String>) -> FormOutcome {
        self.picking = false;
        match result {
            Ok(Some(reference)) => {
                match (self.row, &self.kind) {
                    (Row::Target, DbKind::Postgres) => self.url = reference,
                    (Row::Target, DbKind::Sqlite) => self.path = reference,
                    (Row::Host, _) => self.host = reference,
                    (Row::Port, _) => self.port = reference,
                    (Row::User, _) => self.user = reference,
                    (Row::Database, _) => self.database = reference,
                    _ => self.password = reference,
                }
                self.test = super::TestState::Idle;
                FormOutcome::None
            }
            Ok(None) => FormOutcome::None,
            Err(e) => FormOutcome::Notify(e),
        }
    }
}
