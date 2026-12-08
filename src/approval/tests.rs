use super::*;
use crate::mcp::approvals::{Answer, Ask, Request};
use crate::settings::mcp::Access;

fn req(ask: Ask) -> Request {
    Request {
        id: 1,
        client: "claude-code".into(),
        ask,
        when: "14:03:12".into(),
        dry: None,
    }
}

fn text(l: &Line) -> String {
    l.iter().map(|(t, _)| t.as_str()).collect()
}

fn write(statements: &[&str]) -> ApprovalView {
    let mut v = ApprovalView::new(
        req(Ask::Write {
            conn: "pg dev".into(),
            statements: statements.iter().map(|s| s.to_string()).collect(),
            saved: Some("refund".into()),
        }),
        2,
        None,
    );
    v.place(120, 40);
    v
}

#[test]
fn a_write_shows_what_it_changes_and_its_sql() {
    let v = write(&[
        "update orders\n   set status = 'refunded'\n where id = 4",
        "delete from t",
    ]);
    let head: Vec<String> = v.head().iter().map(text).collect();
    assert_eq!(head[0], "on  pg dev   update · orders, delete · t");
    assert_eq!(head[1], "saved query  refund");
    assert_eq!(
        v.sql_lines(),
        [
            "update orders",
            "   set status = 'refunded'",
            " where id = 4;",
            "",
            "delete from t;"
        ]
    );
    assert_eq!(v.title(), " claude-code wants to change data ");
    // Everything fits: no scroll hint.
    assert!(!v.hints().iter().any(|(k, _)| *k == "j/k"));
}

#[test]
fn keys_answer_and_esc_is_no() {
    let mut v = write(&["delete from t"]);
    assert_eq!(v.key("y"), Some(Press::Answer(Answer::Allow)));
    assert_eq!(v.key("n"), Some(Press::Answer(Answer::Deny)));
    assert_eq!(v.key("<Esc>"), Some(Press::Answer(Answer::Deny)));
    assert_eq!(v.key("e"), Some(Press::Answer(Answer::Edit)));
    assert_eq!(v.key("d"), Some(Press::DryRun));
    assert_eq!(v.key("x"), None);
    // Not again while one's running.
    v.req.dry = Some(crate::mcp::approvals::Dry::Running);
    assert_eq!(v.key("d"), None);
    // `e` is only for writes.
    let mut c = ApprovalView::new(
        req(Ask::Connect {
            conn: "a".into(),
            access: Access::Read,
        }),
        1,
        None,
    );
    assert_eq!(c.key("e"), None);
    assert_eq!(c.key("d"), None);
}

#[test]
fn long_sql_scrolls_within_the_window() {
    let long: String = (0..80)
        .map(|i| format!("select {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut v = write(&[&long]);
    let (_, _, _, h) = v.rect;
    assert!(h <= 36, "{h}");
    assert!(v.hints().iter().any(|(k, _)| *k == "j/k"));
    for _ in 0..500 {
        v.key("j");
    }
    // The last line at the bottom: 27 shown (one row for the note).
    assert_eq!(v.sql_rows(), 28);
    assert_eq!(v.scroll, 80 - 27, "stops with the last line at the bottom");
    v.key("k");
    assert_eq!(v.scroll, 80 - 28);
}

#[test]
fn raises_and_production() {
    let conn = crate::settings::Connection {
        production: true,
        label: Some("PROD".into()),
        ..crate::db::driver_tests::conn("pg prod", crate::settings::DbKind::Postgres)
    };
    let v = ApprovalView::new(
        req(Ask::Raise {
            conn: "pg prod".into(),
            from: Some(Access::Saved),
            to: Access::Read,
        }),
        1,
        Some(&conn),
    );
    assert!(v.production);
    assert_eq!(text(&v.head()[0]), "pg prod PROD:  saved  →  read");
    assert_eq!(v.hints()[1].1, "keep saved");
}

#[test]
fn highlighting() {
    let l = highlight("update t set note = 'it''s' -- why");
    let tones: Vec<(&str, &Tone)> = l.iter().map(|(s, t)| (s.as_str(), t)).collect();
    assert_eq!(tones[0], ("update", &Tone::Accent));
    assert!(tones.contains(&("'it''s'", &Tone::Ok)));
    assert_eq!(tones.last().unwrap(), &("-- why", &Tone::Muted));
    assert_eq!(text(&l), "update t set note = 'it''s' -- why");
}

#[test]
fn the_dry_run_shows_under_the_summary() {
    use crate::mcp::approvals::Dry;
    let mut v = write(&["delete from t"]);
    let line = |v: &ApprovalView| v.head().iter().map(text).find(|l| l.starts_with("dry run"));
    assert_eq!(line(&v), None);
    v.req.dry = Some(Dry::Running);
    assert_eq!(line(&v).unwrap(), "dry run      running…");
    assert!(!v.hints().iter().any(|(k, _)| *k == "d"));
    v.req.dry = Some(Dry::Done(Ok("delete · t: 3 rows".into())));
    assert_eq!(
        line(&v).unwrap(),
        "dry run      delete · t: 3 rows  (rolled back)"
    );
    assert!(v.hints().iter().any(|(k, _)| *k == "d"), "can run again");
}
