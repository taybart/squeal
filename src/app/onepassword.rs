//! The form's secrets. Storing a typed password: where (Keychain or
//! 1Password) is a `vim.ui.select`, then the db worker stores it.
//!
//! The 1Password picker: `op` runs in the db worker (it may wait on
//! Touch ID), and each step is a `vim.ui.select` in nvim, your picker if
//! you have one. Only titles and field labels reach nvim.

use super::App;
use crate::db::worker::Job;
use crate::secrets::picker::{OpField, OpItem};
use crate::secrets::Store;
use rmpv::Value;

/// A typed password waiting for `store_secret`'s answer.
pub struct StoreRequest {
    conn: String,
    user: Option<String>,
    host: Option<String>,
    password: String,
}

impl App {
    /// Saving the form with a typed password: ask where it goes.
    pub fn store_password(
        &mut self,
        conn: String,
        user: Option<String>,
        host: Option<String>,
        password: String,
    ) {
        self.store_pending = Some(StoreRequest {
            conn,
            user,
            host,
            password,
        });
        self.ui_select(
            "Store the password in",
            vec!["Keychain (macOS)".into(), "1Password (new item)".into()],
            "store_secret",
        );
    }

    /// `store_secret` from nvim: 1 = Keychain, 2 = 1Password, none = cancelled.
    pub(super) fn on_store_answer(&mut self, index: Option<usize>) {
        let Some(req) = self.store_pending.take() else {
            return;
        };
        let to = match index {
            Some(1) => Store::Keychain,
            Some(2) => Store::OnePassword,
            _ => return self.secret_stored = Some(Ok(None)),
        };
        let StoreRequest {
            conn,
            user,
            host,
            password,
        } = req;
        self.nvim.echo(
            if to == Store::Keychain {
                "Keychain: storing…"
            } else {
                "1Password: creating item…"
            },
            "Normal",
        );
        self.worker.submit(Job::StoreSecret {
            to,
            conn,
            user,
            host,
            password,
        });
    }

    /// ⌘O in the form: list items.
    pub fn pick_op(&mut self) {
        self.op_items.clear();
        self.op_fields.clear();
        self.nvim.echo("1Password: listing items…", "Normal");
        self.worker.submit(Job::OpItems);
    }

    /// `vim.ui.select` over `labels`; the answer comes back as
    /// `:Squeal <sub> <index>` (1-based), or with no index if cancelled.
    pub(super) fn ui_select(&self, prompt: &str, labels: Vec<String>, sub: &str) {
        self.nvim.exec_lua(
            "local prompt, labels, sub = ...
             vim.schedule(function()
               vim.ui.select(labels, { prompt = prompt }, function(_, i)
                 require('squeal').notify({ sub = sub, args = i and { tostring(i) } or {} })
               end)
             end)",
            vec![
                Value::from(prompt),
                Value::Array(labels.into_iter().map(Value::from).collect()),
                Value::from(sub),
            ],
        );
    }

    pub(super) fn on_op_items(&mut self, result: Result<Vec<OpItem>, String>) {
        match result {
            Ok(items) if items.is_empty() => {
                self.op_picked = Some(Err("1Password: no items".into()))
            }
            Ok(items) => {
                let labels = items
                    .iter()
                    .map(|i| format!("{}  ({})", i.title, i.vault))
                    .collect();
                self.op_items = items;
                self.ui_select("1Password item", labels, "op_item");
            }
            Err(e) => self.op_picked = Some(Err(e)),
        }
    }

    pub(super) fn on_op_fields(&mut self, title: String, result: Result<Vec<OpField>, String>) {
        match result {
            Ok(fields) if fields.is_empty() => {
                self.op_picked = Some(Err(format!("1Password: '{title}' has no fields")))
            }
            Ok(fields) => {
                let labels = fields.iter().map(|f| f.label.clone()).collect();
                self.op_fields = fields;
                self.ui_select(&format!("{title}: field"), labels, "op_field");
            }
            Err(e) => self.op_picked = Some(Err(e)),
        }
    }

    /// `op_item` / `op_field` answers from nvim.
    pub(super) fn on_op_answer(&mut self, sub: &str, index: Option<usize>) {
        let i = index.and_then(|i| i.checked_sub(1));
        match (sub, i) {
            ("op_item", Some(i)) if i < self.op_items.len() => {
                let item = self.op_items[i].clone();
                self.worker.submit(Job::OpFields {
                    id: item.id,
                    title: item.title,
                });
            }
            ("op_field", Some(i)) if i < self.op_fields.len() => {
                self.op_picked = Some(Ok(Some(self.op_fields[i].reference.clone())));
            }
            _ => self.op_picked = Some(Ok(None)),
        }
    }
}
