use super::*;

const SQL: &str = "select o.id, o.total -- 99\n  from orders o\n where o.customer_id = 4821\n   and o.status = 'pending'\n   and o.created_at > '2026-11-01'\n   and o.note like 'it''s%'\n   and o.ref = \"t1\".x and o.v = $1 and o.n = {n:int}\n limit 50;";

fn summary(s: &str) -> Vec<(String, String, &'static str)> {
    literals(s)
        .into_iter()
        .map(|l| (l.text, l.name, l.kind.name()))
        .collect()
}

#[test]
fn finds_values_and_guesses_names_and_types() {
    assert_eq!(
        summary(SQL),
        vec![
            ("4821".into(), "customer_id".into(), "int"),
            ("'pending'".into(), "status".into(), "text"),
            ("'2026-11-01'".into(), "created_at".into(), "date"),
            ("'it''s%'".into(), "note".into(), "text"),
            ("50".into(), "limit".into(), "int"),
        ]
    );
    assert_eq!(
        summary("select 1.5, 2, abc2, t.x3 >= 7"),
        vec![
            ("1.5".into(), "value".into(), "number"),
            ("2".into(), "value_2".into(), "int"),
            ("7".into(), "x3".into(), "int"),
        ]
    );
    assert_eq!(
        summary("where id = '123e4567-e89b-12d3-a456-426614174000'")[0].2,
        "uuid"
    );
}

#[test]
fn writes_the_chosen_values_as_variables() {
    let mut f = SaveForm::new(SQL.into(), vec!["work".into()]);
    f.toggle(0);
    f.toggle(2);
    f.toggle(4);
    f.lits[4].default = true;
    f.lits[2].name = "since".into();
    let text = f.text();
    assert!(
        text.contains("o.customer_id = {customer_id:int}\n"),
        "{text}"
    );
    assert!(text.contains("o.created_at > {since:date}\n"), "{text}");
    assert!(text.contains(" limit {limit:int=50};"), "{text}");
    assert!(text.contains("o.status = 'pending'"), "untouched: {text}");
    // What it writes reads back as the same variables.
    let vars = crate::vars::find(&text).unwrap();
    let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["customer_id", "since", "n", "limit"]);
    // Text with a default spells its type; one holding } can't have one.
    f.toggle(3);
    f.lits[3].default = true;
    assert!(f.text().contains("{note:text=it's%}"), "{}", f.text());
    let mut g = SaveForm::new("select '{x}'".into(), vec![]);
    g.toggle(0);
    g.lits[0].default = true;
    assert_eq!(g.text(), "select {value}");
}

#[test]
fn keys_pick_and_toggle_then_save() {
    let mut f = SaveForm::new(
        "select * from t where a = 1 and b = 'x' limit 5".into(),
        vec![],
    );
    f.rect = (0, 0, 80, f.height());
    assert!(matches!(f.start(), SaveOutcome::OpenField { ref id, .. } if id == "save:name"));
    f.field_done("save:name", "down", Some("by a".into()));
    assert_eq!((f.name.as_str(), f.row), ("by a", SaveRow::Statement));
    f.key("<Tab>");
    f.key(" ");
    assert!(f.lits[1].on);
    f.key("j");
    assert_eq!(f.row, SaveRow::Var(1));
    f.key("t");
    assert_eq!(f.lits[1].kind, Kind::Int);
    let SaveOutcome::Save { name, text, .. } = f.key("<D-CR>") else {
        panic!()
    };
    assert_eq!(
        (name.as_str(), text.as_str()),
        (
            "by a",
            "select * from t where a = 1 and b = {b:int} limit 5"
        )
    );
    // No name: back to it.
    let mut g = SaveForm::new("select 1".into(), vec![]);
    assert!(matches!(g.key("<D-CR>"), SaveOutcome::OpenField { .. }));
    assert!(g.bad_name);
}

#[test]
fn esc_out_of_a_field_cancels() {
    let mut f = SaveForm::new("select 1".into(), vec![]);
    f.rect = (0, 0, 80, f.height());
    f.start();
    // A click elsewhere keeps the form; <Esc> out of the field closes it.
    assert_eq!(f.field_done("save:name", "stay", Some("x".into())), SaveOutcome::None);
    f.start();
    assert_eq!(f.field_done("save:name", "esc", Some("x".into())), SaveOutcome::Cancel);
}

#[test]
fn long_lines_wrap_so_every_value_shows() {
    let stmt = "update t\n  set v = json_set(v, '$.gold', coalesce(json_extract(v, '$.gold'), 0) + 500)\n where id = 7";
    let mut f = SaveForm::new(stmt.into(), vec![]);
    f.rect = (0, 0, 46, 0);
    let rows: Vec<String> = f
        .pieces()
        .iter()
        .map(|r| r.iter().map(|p| p.text.as_str()).collect())
        .collect();
    assert!(rows.iter().all(|r| r.chars().count() <= 40), "{rows:#?}");
    assert_eq!(
        rows.join(" ").split_whitespace().collect::<Vec<_>>(),
        stmt.split_whitespace().collect::<Vec<_>>()
    );
    assert!(
        rows[2].starts_with("    "),
        "hangs past its indent: {rows:#?}"
    );
    // Every value is on screen, and a click on the last one picks it.
    let (y, x) = rows
        .iter()
        .enumerate()
        .find_map(|(y, r)| r.find("500").map(|x| (y, x)))
        .expect("500 shows");
    f.rect.3 = f.height();
    f.click(3 + x, STMT_Y + y);
    assert!(f.lits.iter().find(|l| l.text == "500").unwrap().on);
}

#[test]
fn clicking_a_value_toggles_it() {
    let mut f = SaveForm::new("select 1,\n  'two'".into(), vec![]);
    f.rect = (10, 5, 80, f.height());
    // Line 2 is "  'two'": the value starts 2 cells in, after the box's 3.
    assert_eq!(f.click(10 + 3 + 2, 5 + STMT_Y + 1), SaveOutcome::None);
    assert!(f.lits[1].on && !f.lits[0].on);
    assert_eq!(f.pieces()[1][1].text, "{value_2}");
    // Its row's type box cycles the type.
    f.click(10 + SaveForm::kind_x() + 1, 5 + f.vars_y());
    assert_eq!(f.lits[1].kind, Kind::Int);
}
