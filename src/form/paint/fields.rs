//! The form's upper rows: type, name, folder, the url / path (or its
//! parts), ssh and password, each with the note under it.

use super::{row_y, Ctx, FIELD_X, PARTS_X, TYPE_PG_W};
use crate::form::{split_url, Row};
use crate::panes::TextStyle;
use crate::settings::DbKind;
use gpui::{App, Window};

/// Where the notes under the boxes start.
const NOTE_X: usize = FIELD_X + 1;

impl Ctx<'_, '_> {
    pub(super) fn type_row(&self, window: &mut Window, cx: &mut App) {
        let (f, p, t, w) = (self.f, self.p, self.t, self.w);
        let y = row_y(Row::Type);
        self.label(window, cx, Row::Type, "type");
        let kinds = [
            (" postgres ", DbKind::Postgres, FIELD_X),
            (" sqlite ", DbKind::Sqlite, FIELD_X + TYPE_PG_W),
        ];
        for (name, kind, x) in kinds {
            self.segment(window, cx, y, x, name, f.kind == kind, t.title);
        }
        if f.kind == DbKind::Postgres && PARTS_X + 4 < w {
            let (box_, fg) = if f.parts {
                ("[x]", t.title)
            } else {
                ("[ ]", t.fg)
            };
            let st = TextStyle {
                fg,
                bold: f.parts,
                ..Default::default()
            };
            p.text(window, cx, y, PARTS_X, box_, st);
            let text = if f.row == Row::Type || f.row.is_target() {
                "separate fields  x"
            } else {
                "separate fields"
            };
            self.note(window, cx, y, PARTS_X + 4, text, self.muted);
        }
    }

    pub(super) fn name_and_folder(&self, window: &mut Window, cx: &mut App) {
        let f = self.f;
        self.label(window, cx, Row::Name, "name");
        self.field_box(window, cx, Row::Name, &f.name, self.t.fg);
        self.label(window, cx, Row::Folder, "folder");
        self.field_box(window, cx, Row::Folder, &f.folder, self.t.fg);
        let empty = "top level (work/prod nests)";
        self.placeholder(window, cx, Row::Folder, &f.folder, empty);
    }

    /// The url / path, and what it means on the row under it.
    pub(super) fn target(&self, window: &mut Window, cx: &mut App) {
        let f = self.f;
        if f.by_parts() {
            self.part_box(window, cx, Row::Host, &f.host, "db.example.com");
            self.part_box(window, cx, Row::Port, &f.port, "5432");
            self.part_box(window, cx, Row::User, &f.user, "$USER");
            self.part_box(window, cx, Row::Database, &f.database, "same as user");
        } else if f.kind == DbKind::Postgres {
            self.url(window, cx);
        } else {
            self.path(window, cx);
        }
    }

    fn url(&self, window: &mut Window, cx: &mut App) {
        let (f, p, t, w) = (self.f, self.p, self.t, self.w);
        let y = row_y(Row::Target) + 1;
        self.label(window, cx, Row::Target, "url");
        self.ref_box(window, cx, Row::Target, &f.url, &f.url);
        if crate::secrets::is_reference(&f.url) {
            let hint = if f.url.starts_with("op://") {
                "read from 1Password when connecting"
            } else {
                "read from the Keychain when connecting"
            };
            self.note(window, cx, y, NOTE_X, hint, self.muted);
        } else if let Some(parts) = split_url(&f.url) {
            let mut x = NOTE_X;
            let items = [
                ("host", Some(parts.host)),
                ("port", Some(parts.port.unwrap_or_else(|| "5432".into()))),
                ("user", parts.user),
                ("database", parts.database),
            ];
            for (k, v) in items {
                let Some(v) = v else { continue };
                if x + k.len() + v.chars().count() + 3 > w {
                    break;
                }
                p.text(window, cx, y, x, k, TextStyle::fg(self.muted));
                x += k.len() + 1;
                p.text(window, cx, y, x, &v, TextStyle::fg(t.fg));
                x += v.chars().count() + 2;
            }
        } else {
            let hint = "paste a postgres:// url (its parts show here), or ⌘O for one in 1Password";
            self.note(window, cx, y, NOTE_X, hint, self.muted);
        }
    }

    fn path(&self, window: &mut Window, cx: &mut App) {
        let f = self.f;
        self.label(window, cx, Row::Target, "path");
        self.field_box(window, cx, Row::Target, &f.path, self.t.fg);
        let hint = match crate::settings::uri::parse_ssh(&f.ssh) {
            Some(s) => format!(
                "the database file on {} (~ is its home; needs sqlite3 there)",
                s.host
            ),
            None => "the database file (~ works); Test opens it, it isn't created".into(),
        };
        self.note(
            window,
            cx,
            row_y(Row::Target) + 1,
            NOTE_X,
            &hint,
            self.muted,
        );
    }

    /// ssh: through a host, using your ~/.ssh/config and agent.
    pub(super) fn ssh(&self, window: &mut Window, cx: &mut App) {
        let (f, t, muted) = (self.f, self.t, self.muted);
        self.label(window, cx, Row::Ssh, "ssh");
        self.field_box(window, cx, Row::Ssh, &f.ssh, t.fg);
        let (note, fg) = match (
            self.problem(Row::Ssh),
            crate::settings::uri::parse_ssh(&f.ssh),
        ) {
            (Some(pr), _) => (format!("■ {}", pr.text), t.error),
            (None, Some(s)) if f.kind == DbKind::Postgres => (
                format!(
                    "tunnels to the url's host as {} sees it (localhost is {} itself)",
                    s.host, s.host
                ),
                muted,
            ),
            (None, Some(_)) => ("runs sqlite3 there; the file never leaves it".into(), muted),
            (None, None) => (
                "a host from ~/.ssh/config, or user@host:port; empty connects directly".into(),
                muted,
            ),
        };
        self.note(window, cx, row_y(Row::Ssh) + 1, NOTE_X, &note, fg);
    }

    /// Postgres only; a typed password shows as dots.
    pub(super) fn password(&self, window: &mut Window, cx: &mut App) {
        let (f, t, muted) = (self.f, self.t, self.muted);
        if f.kind != DbKind::Postgres {
            return;
        }
        self.label(window, cx, Row::Password, "password");
        let op = crate::secrets::is_reference(&f.password);
        let shown = if op || f.password.is_empty() {
            f.password.clone()
        } else {
            "•".repeat(f.password.chars().count())
        };
        self.ref_box(window, cx, Row::Password, &f.password, &shown);
        let (note, fg) = match self.problem(Row::Password) {
            Some(pr) => (format!("■ {}", pr.text), t.error),
            None if f.password.starts_with(crate::secrets::KEYCHAIN) => (
                "read from the Keychain on first connect, kept in memory only".to_string(),
                muted,
            ),
            None if op => (
                "read with op on first connect, kept in memory only".to_string(),
                muted,
            ),
            None if f.plain_password() => (
                "saving stores it in the Keychain or 1Password (you pick)".to_string(),
                muted,
            ),
            None => (
                "⌘O picks from 1Password; or empty for ~/.pgpass / PGPASSWORD".to_string(),
                muted,
            ),
        };
        self.note(window, cx, row_y(Row::Password) + 1, NOTE_X, &note, fg);
    }
}
