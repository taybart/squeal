use super::*;

fn map(kv: Vec<(&str, Value)>) -> Value {
    Value::Map(kv.into_iter().map(|(k, v)| (Value::from(k), v)).collect())
}

#[test]
fn font_shapes() {
    let f = |v: Value| parse_font(&v);
    let fs = |fam: &[&str], size| FontSetting { families: fam.iter().map(|s| s.to_string()).collect(), size };
    assert_eq!(f(map(vec![("name", "JetBrainsMono".into()), ("size", 16.into())])), Ok(fs(&["JetBrainsMono"], Some(16.0))));
    let list = Value::Array(vec!["Iosevka".into(), "Menlo".into()]);
    assert_eq!(f(map(vec![("name", list), ("size", Value::F64(13.5))])), Ok(fs(&["Iosevka", "Menlo"], Some(13.5))));
    assert_eq!(f(map(vec![("size", 18.into())])), Ok(fs(&[], Some(18.0))));
    assert_eq!(f("Menlo:h12".into()), Ok(fs(&["Menlo"], Some(12.0))));
    assert_eq!(f("Menlo".into()), Ok(fs(&["Menlo"], None)));
    assert!(f(map(vec![("size", "big".into())])).unwrap_err().contains("font.size"));
    // Missing parts come from guifont.
    let base = FontSpec::parse("Menlo:h11");
    assert_eq!(fs(&[], Some(18.0)).over(base.clone()), FontSpec { families: vec!["Menlo".into()], size: 18.0 });
    assert_eq!(fs(&["X"], None).over(base), FontSpec { families: vec!["X".into()], size: 11.0 });
}

#[test]
fn parses_users_shape_and_extras() {
    let home = std::env::var("HOME").unwrap_or_default();
    let payload = map(vec![
        ("path", "/x/settings.lua".into()),
        (
            "settings",
            map(vec![
                ("default_connection", "harmony local".into()),
                ("ui", map(vec![("cmdline", "bottom".into())])),
                ("max_rows", 0.into()),
                ("scratch", map(vec![("autosave", true.into()), ("dir", "~/pads".into())])),
                (
                    "connections",
                    map(vec![
                        ("harmony local", map(vec![("type", "sqlite".into()), ("path", "~/h.db".into())])),
                        (
                            "pg",
                            map(vec![
                                ("type", "postgres".into()),
                                ("url", "postgres://u:pw@h/db".into()),
                                ("label", "PROD".into()),
                                ("color", "error".into()),
                                ("production", true.into()),
                            ]),
                        ),
                        (
                            "remote",
                            map(vec![
                                ("type", "sqlite".into()),
                                ("path", "~/srv.db".into()),
                                ("ssh", map(vec![("host", "box".into()), ("port", 2222.into())])),
                            ]),
                        ),
                        ("bad", map(vec![("type", "mysql".into())])),
                    ]),
                ),
            ]),
        ),
    ]);
    let Loaded::Ok(s) = parse(&[payload]) else { panic!() };
    assert_eq!(s.cmdline, Some(CmdlinePos::Bottom));
    assert_eq!(s.row_cap(), None, "max_rows = 0 turns the cap off");
    assert_eq!(Settings::default().row_cap(), Some(DEFAULT_MAX_ROWS));
    assert_eq!(s.connections.len(), 3);
    let h = s.connection("harmony local").unwrap();
    assert_eq!(h.path.as_deref(), Some(format!("{home}/h.db").as_str()));
    // Remote paths are not expanded locally.
    let r = s.connection("remote").unwrap();
    assert_eq!(r.path.as_deref(), Some("~/srv.db"));
    assert_eq!(r.ssh.as_ref().unwrap().port, Some(2222));
    let pg = s.connection("pg").unwrap();
    assert_eq!(pg.summary(), "postgres · postgres://u:***@h/db");
    assert_eq!((pg.label.as_deref(), pg.color.as_deref()), (Some("PROD"), Some("error")));
    assert!(pg.production && !h.production);
    assert!(s.scratch_autosave);
    assert_eq!(s.scratch_dir, Some(std::path::PathBuf::from(format!("{home}/pads"))));
    assert_eq!(s.warnings, vec!["'bad': unknown type 'mysql'"]);
}

#[test]
fn missing_and_error_payloads() {
    let m = map(vec![("missing", true.into()), ("path", "/x".into())]);
    assert_eq!(parse(&[m]), Loaded::Missing("/x".into()));
    let e = map(vec![("error", "boom".into())]);
    assert_eq!(parse(&[e]), Loaded::Error("boom".into()));
}

#[test]
fn empty_lua_tables_arrive_as_arrays() {
    let payload = map(vec![("settings", map(vec![("connections", Value::Array(vec![]))]))]);
    let Loaded::Ok(s) = parse(&[payload]) else { panic!() };
    assert!(s.connections.is_empty());
}

#[test]
fn connections_lua_merges_and_settings_wins() {
    let conn = |path: &str| map(vec![("type", "sqlite".into()), ("path", path.into())]);
    let payload = |settings: Option<Value>, conns: Value| {
        let mut kv = vec![("path", Value::from("/x/settings.lua")), ("connections", conns)];
        match settings {
            Some(s) => kv.push(("settings", s)),
            None => kv.push(("missing", true.into())),
        }
        vec![map(kv)]
    };
    let squeal = map(vec![("mine", conn("/a.db")), ("both", conn("/squeal.db")), ("bad", map(vec![("path", "/b.db".into())]))]);
    let settings = map(vec![("connections", map(vec![("both", conn("/settings.db"))]))]);
    let Loaded::Ok(s) = parse(&payload(Some(settings), squeal.clone())) else { panic!() };
    let got: Vec<(&str, Source, Option<&str>)> =
        s.connections.iter().map(|c| (c.name.as_str(), c.source, c.path.as_deref())).collect();
    assert_eq!(got, [("both", Source::Settings, Some("/settings.db")), ("mine", Source::Squeal, Some("/a.db"))]);
    assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings); // the clash and the bad entry
    assert!(s.warnings.iter().any(|w| w.contains("using settings.lua")));
    // connections.lua alone (no settings.lua) still loads.
    let Loaded::Ok(s) = parse(&payload(None, squeal)) else { panic!() };
    assert_eq!(s.connections.len(), 2);
    assert!(matches!(parse(&[map(vec![("path", "/x".into()), ("missing", true.into())])]), Loaded::Missing(_)));
}

#[test]
fn connections_nest_in_folders() {
    let conn = |path: &str| map(vec![("type", "sqlite".into()), ("path", path.into())]);
    let tree = map(vec![
        ("work", map(vec![("prod", map(vec![("api prod", conn("/p.db"))])), ("api dev", conn("/d.db"))])),
        ("loose", conn("/l.db")),
        ("empty", map(vec![])),
        // Same name in another folder: the first one wins, with a warning.
        ("home", map(vec![("api dev", conn("/other.db"))])),
        // A secret marker is a value, not a folder.
        ("pw", map(vec![("password", map(vec![("__op", "op://v/i/f".into())]))])),
    ]);
    let payload = vec![map(vec![("path", "/x/settings.lua".into()), ("settings", map(vec![("connections", tree)]))])];
    let Loaded::Ok(s) = parse(&payload) else { panic!() };
    let got: Vec<(&str, String)> = s.connections.iter().map(|c| (c.name.as_str(), c.folder.join("/"))).collect();
    assert_eq!(got, [("api dev", "work".into()), ("api prod", "work/prod".into()), ("loose", String::new())]);
    assert_eq!(s.connection("api dev").unwrap().path.as_deref(), Some("/d.db"));
    assert!(s.warnings.iter().any(|w| w.contains("two folders (work and home)")), "{:?}", s.warnings);
    assert!(s.warnings.iter().any(|w| w.contains("'pw': missing type")), "{:?}", s.warnings);
}

#[test]
fn colorscheme_setting() {
    let payload = |root: Value| vec![map(vec![("path", "/x/settings.lua".into()), ("settings", root)])];
    let Loaded::Ok(s) = parse(&payload(map(vec![("colorscheme", "gruvbox".into())]))) else { panic!() };
    assert_eq!(s.look.resolve(true).colorscheme, Some("gruvbox"));
    let Loaded::Ok(s) = parse(&payload(map(vec![("colorscheme", "".into())]))) else { panic!() };
    assert!(s.look.is_empty());
    // Bad values warn through the usual settings warnings.
    let Loaded::Ok(s) = parse(&payload(map(vec![("background", "dim".into())]))) else { panic!() };
    assert!(s.warnings.iter().any(|w| w.starts_with("background:")), "{:?}", s.warnings);
}

#[test]
fn key_remaps() {
    assert_eq!(norm_key("<c-f>"), "<C-f>");
    assert_eq!(norm_key("<s-tab>"), "<S-Tab>");
    assert_eq!(norm_key("<cr>"), "<CR>");
    assert_eq!(norm_key("<C-w>"), "<C-w>");
    assert_eq!(norm_key("x"), "x");
    assert_eq!(norm_key("<C-f>h"), "<C-f>h", "sequences stay as written");
    let payload = |root: Value| vec![map(vec![("path", "/x/settings.lua".into()), ("settings", root)])];
    let keys = map(vec![("<c-f>", "<C-w>".into()), ("Q", 3.into())]);
    let Loaded::Ok(s) = parse(&payload(map(vec![("keys", keys)]))) else { panic!() };
    assert_eq!(s.keys, vec![("<C-f>".to_string(), "<C-w>".to_string())]);
    assert!(s.warnings.iter().any(|w| w.starts_with("keys:")), "{:?}", s.warnings);
    assert_eq!(s.pane_key("<C-f>"), "<C-w>");
    assert_eq!(s.pane_key("j"), "j");
}
