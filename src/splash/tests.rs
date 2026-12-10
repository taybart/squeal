use super::*;
use crate::mcp::{Activity, Exposed, Snapshot};

fn splash(mcp: Snapshot) -> Splash {
    let mut s = Splash::new(None, mcp);
    s.rect = (30, 1, 100, 40);
    s
}

fn on() -> Snapshot {
    Snapshot {
        on: true,
        socket: "~/.local/state/squeal/mcp/squeal.sock".into(),
        exposed: vec![
            Exposed {
                name: "pg dev".into(),
                access: "write",
                production: false,
                label: None,
                color: None,
            },
            Exposed {
                name: "pg prod".into(),
                access: "read",
                production: true,
                label: Some("PROD".into()),
                color: Some("error".into()),
            },
        ],
        clients: vec![("claude-code 2.1".into(), "14:02:11".into())],
        recent: vec![Activity {
            when: "14:03:00".into(),
            client: "claude-code 2.1".into(),
            tool: "query".into(),
            conn: "pg dev".into(),
            what: "select count(*) from orders".into(),
            outcome: "1 row · 2 ms".into(),
            ok: true,
        }],
        error: None,
    }
}

fn text(l: &Line) -> String {
    l.iter().map(|(t, _)| t.as_str()).collect()
}

#[test]
fn keys_press_and_move_between_buttons() {
    let mut s = splash(Snapshot::default());
    assert_eq!(s.key("c"), SplashOutcome::Connect);
    assert_eq!(s.key("m"), SplashOutcome::ToggleMcp);
    assert_eq!(s.key("<CR>"), SplashOutcome::Connect);
    assert_eq!(s.key("<Right>"), SplashOutcome::None);
    assert_eq!(s.selected, Button::Mcp);
    assert_eq!(s.key("<CR>"), SplashOutcome::ToggleMcp);
    assert_eq!(s.key("<Esc>"), SplashOutcome::Dismiss);
    assert_eq!(s.key(":"), SplashOutcome::Cmdline);
    assert_eq!(s.key("x"), SplashOutcome::None);
}

#[test]
fn editor_cmd_keys_close_it_others_dont() {
    for k in ["<D-e>", "<D-i>", "<D-k>", "<D-S-k>"] {
        assert!(Splash::opens_editor(k), "{k}");
    }
    for k in ["<D-o>", "<D-n>", "<D-CR>", "e"] {
        assert!(!Splash::opens_editor(k), "{k}");
    }
}

#[test]
fn clicks_hit_the_buttons_where_theyre_drawn() {
    let mut s = splash(Snapshot::default());
    let g = s.geometry();
    let (rc, rr, _, _) = s.rect;
    let y = rr + g.buttons_y + 1;
    assert_eq!(s.click(rc + g.mcp.0 + 1, y), SplashOutcome::ToggleMcp);
    assert_eq!(s.selected, Button::Mcp);
    assert_eq!(
        s.click(rc + g.connect.0, rr + g.buttons_y),
        SplashOutcome::Connect
    );
    assert_eq!(
        s.click(rc + g.connect.0 + g.connect.1, y),
        SplashOutcome::None,
        "the gap"
    );
    assert_eq!(
        s.click(rc + g.connect.0, rr + g.buttons_y + 3),
        SplashOutcome::None
    );
    assert_eq!(s.click(0, 0), SplashOutcome::None, "left of the editor");
    // Side by side, centered, inside the rect.
    assert!(g.connect.0 + g.connect.1 < g.mcp.0);
    assert!(g.mcp.0 + g.mcp.1 <= s.rect.2);
}

#[test]
fn off_is_empty_and_on_shows_status() {
    let off = splash(Snapshot::default());
    assert!(off.body(76).is_empty());
    assert_eq!(off.mcp_label(), "mcp  off   m");

    let failed = splash(Snapshot {
        error: Some("another squeal is already serving mcp".into()),
        ..Default::default()
    });
    assert!(text(&failed.body(76)[0]).contains("couldn't start: another squeal"));

    let s = splash(on());
    let body: Vec<String> = s.body(76).iter().map(text).collect();
    assert!(body[0].starts_with("listening   ~/"), "{body:?}");
    assert_eq!(body[1], "exposed     pg dev (write)  pg prod PROD (read)");
    assert!(body[2].starts_with("clients     claude-code 2.1  last call 14:02:11"));
    assert_eq!(body[3], "");
    assert!(
        body[4].starts_with("14:03:00  query      pg dev         select count(*) from orde…"),
        "{}",
        body[4]
    );
    assert!(body[4].ends_with("1 row · 2 ms"));
    assert!(body[4].chars().count() <= 76, "{}", body[4]);
    // Production's badge is red whatever its color.
    let badge = s.body(76)[1]
        .iter()
        .find(|(t, _)| t == " PROD")
        .unwrap()
        .1
        .clone();
    assert_eq!(badge, Tone::Badge(Some("error".into()), true));
}

#[test]
fn exposed_wraps_under_its_label() {
    let mut snap = on();
    snap.exposed = (0..6)
        .map(|i| Exposed {
            name: format!("connection number {i}"),
            access: "saved",
            production: false,
            label: None,
            color: None,
        })
        .collect();
    let s = splash(snap);
    let body: Vec<String> = s.body(60).iter().map(text).collect();
    let exposed: Vec<&String> = body
        .iter()
        .skip(1)
        .take_while(|l| !l.starts_with("clients"))
        .collect();
    assert!(exposed.len() > 1, "{body:?}");
    for l in &exposed {
        assert!(l.chars().count() <= 60, "{l}");
    }
    assert!(exposed[1].starts_with(&" ".repeat(12)));
}
