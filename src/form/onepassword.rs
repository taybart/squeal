//! ⌘O in the form: the password from a 1Password picker (`op item list`,
//! then the item's fields), as an `op://` reference. The picker runs in
//! nvim (`vim.ui.select`), so the form steps aside until it answers.

use super::{ConnForm, FormOutcome, Row};
use crate::settings::DbKind;

impl ConnForm {
    pub(super) fn start_pick(&mut self) -> FormOutcome {
        if self.kind != DbKind::Postgres {
            return FormOutcome::Notify("sqlite connections have no password".into());
        }
        self.row = Row::Password;
        self.picking = true;
        FormOutcome::PickSecret
    }

    /// The picker's answer: a reference, None if cancelled, or why it failed.
    pub fn picked(&mut self, result: Result<Option<String>, String>) -> FormOutcome {
        self.picking = false;
        self.row = Row::Password;
        match result {
            Ok(Some(reference)) => {
                self.password = reference;
                FormOutcome::None
            }
            Ok(None) => FormOutcome::None,
            Err(e) => FormOutcome::Notify(e),
        }
    }
}
