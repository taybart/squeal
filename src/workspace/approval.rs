//! The approval dialog in the workspace: showing the oldest MCP request
//! waiting on you, answering it, and opening a write in a tab when you
//! want to look at it yourself.

use super::{Action, Workspace};
use crate::app::App;
use crate::approval::{ApprovalView, Press};
use crate::mcp::approvals::{self, Answer, Ask};

impl Workspace {
    /// Follow the queue: the oldest request, or none. A new one sets
    /// `approval_arrived` (the view brings squeal forward).
    pub(super) fn sync_approval(&mut self, app: &App) {
        // Tests share the queue with the mcp tests: never show theirs.
        if cfg!(test) {
            return;
        }
        let pending = approvals::pending();
        let Some(first) = pending.first() else {
            self.approval = None;
            return;
        };
        match self.approval.as_mut() {
            // Still the same one: take its news (a dry run's result), keep the scroll.
            Some(a) if a.req.id == first.id => a.req = first.clone(),
            _ => {
                let conn = app.settings.connection(first.ask.conn());
                self.approval = Some(ApprovalView::new(first.clone(), pending.len(), conn));
            }
        }
        if pending.iter().any(|r| r.id > self.approval_seen) {
            self.approval_seen = pending.iter().map(|r| r.id).max().unwrap_or(0);
            self.approval_arrived = true;
        }
        if let Some(a) = self.approval.as_mut() {
            a.total = pending.len();
        }
        self.place_approval();
    }

    fn place_approval(&mut self) {
        let (cols, rows) = (self.layout.cols, self.layout.rows);
        if let Some(a) = self.approval.as_mut() {
            a.place(cols, rows);
        }
    }

    pub fn approval_key(&mut self, key: &str, app: &mut App) -> Action {
        let Some(a) = self.approval.as_mut() else {
            return Action::None;
        };
        let answer = match a.key(key) {
            None => return Action::None,
            Some(Press::DryRun) => {
                crate::mcp::dry_run(a.req.id);
                return Action::None;
            }
            Some(Press::Answer(answer)) => answer,
        };
        let id = a.req.id;
        self.approval = None;
        if let Some(req) = approvals::answer(id, answer) {
            if let (
                Answer::Edit,
                Ask::Write {
                    conn, statements, ..
                },
            ) = (answer, &req.ask)
            {
                let label = format!("from {}", req.client.split(' ').next().unwrap_or("mcp"));
                let sql = statements
                    .iter()
                    .map(|s| format!("{};", s.trim_end().trim_end_matches(';')))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                app.open_sql_tab(conn, &label, &sql);
            }
        }
        // The next one, if any.
        self.sync_approval(app);
        Action::None
    }
}
