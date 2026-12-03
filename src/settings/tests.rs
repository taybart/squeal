use super::*;

fn map(kv: Vec<(&str, Value)>) -> Value {
    Value::Map(kv.into_iter().map(|(k, v)| (Value::from(k), v)).collect())
}

#[test]
fn font_shapes() {
    let f = |v: Value| parse_font(&v);
    let fs = |fam: &[&str], size| FontSetting {
        families: fam.iter().map(|s| s.to_string()).collect(),
        size,
        ligatures: None,
    };
    assert_eq!(
        f(map(vec![
            ("name", "JetBrainsMono".into()),
            ("size", 16.into())
        ])),
        Ok(fs(&["JetBrainsMono"], Some(16.0)))
    );
    let list = Value::Array(vec!["Iosevka".into(), "Menlo".into()]);
    assert_eq!(
        f(map(vec![("name", list), ("size", Value::F64(13.5))])),
        Ok(fs(&["Iosevka", "Menlo"], Some(13.5)))
    );
    assert_eq!(f(map(vec![("size", 18.into())])), Ok(fs(&[], Some(18.0))));
    assert_eq!(f("Menlo:h12".into()), Ok(fs(&["Menlo"], Some(12.0))));
    assert_eq!(f("Menlo".into()), Ok(fs(&["Menlo"], None)));
    assert_eq!(
        f(map(vec![("ligatures", true.into())])),
        Ok(FontSetting {
            ligatures: Some(true),
            ..Default::default()
        })
    );
    assert!(f(map(vec![("ligatures", "yes".into())]))
        .unwrap_err()
        .contains("font.ligatures"));
    assert!(f(map(vec![("size", "big".into())]))
        .unwrap_err()
        .contains("font.size"));
    // Missing parts come from guifont.
    let base = FontSpec::parse("Menlo:h11");
    assert_eq!(
        fs(&[], Some(18.0)).over(base.clone()),
        FontSpec {
            families: vec!["Menlo".into()],
            size: 18.0
        }
    );
    assert_eq!(
        fs(&["X"], None).over(base),
        FontSpec {
            families: vec!["X".into()],
            size: 11.0
        }
    );
}

#[test]
fn parses_users_shape_and_extras() {
    let home = std::env::var("HOME").unwrap_or_default();
    let payload = map(vec![
        ("path", "/x/config.lua".into()),
        (
            "settings",
            map(vec![
                ("default_connection", "acme local".into()),
                (
                    "ui",
                    map(vec![
                        ("cmdline", "bottom".into()),
                        ("window_picker", "labels".into()),
                    ]),
                ),
                ("max_rows", 0.into()),
                (
                    "scratch",
                    map(vec![("autosave", true.into()), ("dir", "~/pads".into())]),
                ),
                (
                    "connections",
                    map(vec![
                        (
                            "acme local",
                            map(vec![("type", "sqlite".into()), ("path", "~/h.db".into())]),
                        ),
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
                                (
                                    "ssh",
                                    map(vec![("host", "box".into()), ("port", 2222.into())]),
                                ),
                            ]),
                        ),
                        ("bad", map(vec![("type", "mysql".into())])),
                    ]),
                ),
            ]),
        ),
    ]);
    let Loaded::Ok(s) = parse(&[payload]) else {
        panic!()
    };
    assert_eq!(s.cmdline, Some(CmdlinePos::Bottom));
    assert_eq!(s.window_picker, WindowPicker::Labels);
    assert_eq!(Settings::default().window_picker, WindowPicker::Fuzzy);
    assert_eq!(s.row_cap(), None, "max_rows = 0 turns the cap off");
    assert_eq!(Settings::default().row_cap(), Some(DEFAULT_MAX_ROWS));
    assert_eq!(s.connections.len(), 3);
    let h = s.connection("acme local").unwrap();
    assert_eq!(h.path.as_deref(), Some(format!("{home}/h.db").as_str()));
    // Remote paths are not expanded locally.
    let r = s.connection("remote").unwrap();
    assert_eq!(r.path.as_deref(), Some("~/srv.db"));
    assert_eq!(r.ssh.as_ref().unwrap().port, Some(2222));
    let pg = s.connection("pg").unwrap();
    assert_eq!(pg.summary(), "postgres · postgres://u:***@h/db");
    assert_eq!(
        (pg.label.as_deref(), pg.color.as_deref()),
        (Some("PROD"), Some("error"))
    );
    assert!(pg.production && !h.production);
    assert!(s.scratch_autosave);
    assert_eq!(
        s.scratch_dir,
        Some(std::path::PathBuf::from(format!("{home}/pads")))
    );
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
    let payload = map(vec![(
        "settings",
        map(vec![("connections", Value::Array(vec![]))]),
    )]);
    let Loaded::Ok(s) = parse(&[payload]) else {
        panic!()
    };
    assert!(s.connections.is_empty());
}

#[test]
fn connections_lua_merges_and_settings_wins() {
    let conn = |path: &str| map(vec![("type", "sqlite".into()), ("path", path.into())]);
    let payload = |settings: Option<Value>, conns: Value| {
        let mut kv = vec![
            ("path", Value::from("/x/config.lua")),
            ("connections", conns),
        ];
        match settings {
            Some(s) => kv.push(("settings", s)),
            None => kv.push(("missing", true.into())),
        }
        vec![map(kv)]
    };
    let squeal = map(vec![
        ("mine", conn("/a.db")),
        ("both", conn("/squeal.db")),
        ("bad", map(vec![("path", "/b.db".into())])),
    ]);
    let settings = map(vec![(
        "connections",
        map(vec![("both", conn("/settings.db"))]),
    )]);
    let Loaded::Ok(s) = parse(&payload(Some(settings), squeal.clone())) else {
        panic!()
    };
    let got: Vec<(&str, Source, Option<&str>)> = s
        .connections
        .iter()
        .map(|c| (c.name.as_str(), c.source, c.path.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            ("both", Source::Settings, Some("/settings.db")),
            ("mine", Source::Squeal, Some("/a.db"))
        ]
    );
    assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings); // the clash and the bad entry
    assert!(s.warnings.iter().any(|w| w.contains("using config.lua")));
    // connections.lua alone (no config.lua) still loads.
    let Loaded::Ok(s) = parse(&payload(None, squeal)) else {
        panic!()
    };
    assert_eq!(s.connections.len(), 2);
    assert!(matches!(
        parse(&[map(vec![("path", "/x".into()), ("missing", true.into())])]),
        Loaded::Missing(_)
    ));
}

#[test]
fn connections_nest_in_folders() {
    let conn = |path: &str| map(vec![("type", "sqlite".into()), ("path", path.into())]);
    let tree = map(vec![
        (
            "work",
            map(vec![
                ("prod", map(vec![("api prod", conn("/p.db"))])),
                ("api dev", conn("/d.db")),
            ]),
        ),
        ("loose", conn("/l.db")),
        ("empty", map(vec![])),
        // Same name in another folder: its folder tells them apart.
        ("home", map(vec![("api dev", conn("/other.db"))])),
        // A secret marker is a value, not a folder.
        (
            "pw",
            map(vec![("password", map(vec![("__op", "op://v/i/f".into())]))]),
        ),
        // A `:` in a name can repeat a full one: the first wins, with a warning.
        ("work:api dev", conn("/dup.db")),
    ]);
    let payload = vec![map(vec![
        ("path", "/x/config.lua".into()),
        ("settings", map(vec![("connections", tree)])),
    ])];
    let Loaded::Ok(s) = parse(&payload) else {
        panic!()
    };
    let mut got: Vec<(&str, &str, String)> = s
        .connections
        .iter()
        .map(|c| (c.name.as_str(), c.leaf(), c.folder.join("/")))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("home:api dev", "api dev", "home".into()),
            ("loose", "loose", String::new()),
            ("work:api dev", "api dev", "work".into()),
            ("work:prod:api prod", "api prod", "work/prod".into())
        ]
    );
    assert_eq!(
        s.connection("work:api dev").unwrap().path.as_deref(),
        Some("/d.db")
    );
    // By its own name alone only when that's unambiguous.
    assert_eq!(s.connection("api prod").unwrap().name, "work:prod:api prod");
    assert!(s.connection("api dev").is_none(), "in two folders");
    assert!(
        s.warnings
            .iter()
            .any(|w| w.contains("'work:api dev' is there twice")),
        "{:?}",
        s.warnings
    );
    assert!(
        s.warnings.iter().any(|w| w.contains("'pw': missing type")),
        "{:?}",
        s.warnings
    );
}

#[test]
fn colorscheme_setting() {
    let payload = |root: Value| {
        vec![map(vec![
            ("path", "/x/config.lua".into()),
            ("settings", root),
        ])]
    };
    let Loaded::Ok(s) = parse(&payload(map(vec![("colorscheme", "gruvbox".into())]))) else {
        panic!()
    };
    assert_eq!(s.look.resolve(true).colorscheme, Some("gruvbox"));
    let Loaded::Ok(s) = parse(&payload(map(vec![("colorscheme", "".into())]))) else {
        panic!()
    };
    assert!(s.look.is_empty());
    // Bad values warn through the usual settings warnings.
    let Loaded::Ok(s) = parse(&payload(map(vec![("background", "dim".into())]))) else {
        panic!()
    };
    assert!(
        s.warnings.iter().any(|w| w.starts_with("background:")),
        "{:?}",
        s.warnings
    );
}

#[test]
fn key_remaps() {
    assert_eq!(norm_key("<c-f>"), "<C-f>");
    assert_eq!(norm_key("<s-tab>"), "<S-Tab>");
    assert_eq!(norm_key("<cr>"), "<CR>");
    assert_eq!(norm_key("<C-w>"), "<C-w>");
    assert_eq!(norm_key("x"), "x");
    assert_eq!(norm_key("<C-f>h"), "<C-f>h", "sequences stay as written");
    let payload = |root: Value| {
        vec![map(vec![
            ("path", "/x/config.lua".into()),
            ("settings", root),
        ])]
    };
    let keys = map(vec![("<c-f>", "<C-w>".into()), ("Q", 3.into())]);
    let Loaded::Ok(s) = parse(&payload(map(vec![("keys", keys)]))) else {
        panic!()
    };
    assert_eq!(s.keys, vec![("<C-f>".to_string(), "<C-w>".to_string())]);
    assert!(
        s.warnings.iter().any(|w| w.starts_with("keys:")),
        "{:?}",
        s.warnings
    );
    assert_eq!(s.pane_key("<C-f>"), "<C-w>");
    assert_eq!(s.pane_key("j"), "j");
}

#[test]
fn proxy_setting() {
    let p = |s: &str| Proxy::parse(s);
    assert_eq!(
        p("socks5://localhost:1055"),
        Ok(Proxy {
            host: "localhost".into(),
            port: 1055,
            ..Default::default()
        })
    );
    assert_eq!(p("socks5h://localhost:1055/").unwrap().port, 1055);
    assert_eq!(p("127.0.0.1:1055").unwrap().host, "127.0.0.1");
    assert_eq!(p("socks5://[::1]:1055").unwrap().host, "::1");
    let a = p("socks5://me:p@ss@h:1").unwrap();
    assert_eq!(
        (a.user.as_deref(), a.password.as_deref(), a.host.as_str()),
        (Some("me"), Some("p@ss"), "h")
    );
    assert_eq!(p(&a.url()), Ok(a));
    assert!(p("http://h:1").unwrap_err().contains("socks5:// only"));
    assert!(p("socks5://h").is_err() && p("socks5://:1").is_err());

    let pg = |extra: Vec<(&str, Value)>| {
        let mut kv = vec![
            ("type", "postgres".into()),
            ("url", "postgres://u@db.rds.amazonaws.com/app".into()),
        ];
        kv.extend(extra);
        parse_connection_for_test("work", &map(kv))
    };
    let c = pg(vec![("proxy", "socks5://localhost:1055".into())]).unwrap();
    assert_eq!(c.proxy.as_ref().unwrap().port, 1055);
    assert_eq!(
        c.summary(),
        "postgres · postgres://u@db.rds.amazonaws.com/app via proxy localhost:1055"
    );
    assert!(pg(vec![("proxy", "".into())]).unwrap().proxy.is_none());
    assert_eq!(
        pg(vec![("proxy", "nope".into())]).unwrap_err(),
        "'work': proxy: expected socks5://host:port, got 'nope'"
    );
    let both = pg(vec![
        ("proxy", "localhost:1055".into()),
        ("ssh", "box".into()),
    ]);
    assert_eq!(
        both.unwrap_err(),
        "'work': proxy is for postgres without ssh"
    );
}

#[test]
fn config_file_name() {
    let dir = std::env::temp_dir().join(format!("squeal-cfg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (config, legacy) = (dir.join("config.lua"), dir.join("settings.lua"));
    assert_eq!(
        resolve(None, &dir),
        config,
        "neither exists: config.lua (for the starter)"
    );
    std::fs::write(&legacy, "return {}").unwrap();
    assert_eq!(
        resolve(None, &dir),
        legacy,
        "only the old name: still loaded"
    );
    std::fs::write(&config, "return {}").unwrap();
    assert_eq!(resolve(None, &dir), config, "both: config.lua wins");
    assert_eq!(
        resolve(Some("/x/mine.lua"), &dir),
        std::path::PathBuf::from("/x/mine.lua")
    );
    std::fs::remove_dir_all(&dir).unwrap();

    let w = legacy_warning("/h/.config/squeal/settings.lua").unwrap();
    assert_eq!(
        w,
        "settings.lua is now config.lua: rename /h/.config/squeal/settings.lua"
    );
    assert_eq!(legacy_warning("/h/.config/squeal/config.lua"), None);
    let payload = vec![map(vec![
        ("path", "/x/settings.lua".into()),
        ("settings", map(vec![])),
    ])];
    let Loaded::Ok(s) = parse(&payload) else {
        panic!()
    };
    assert!(
        s.warnings
            .iter()
            .any(|w| w.starts_with("settings.lua is now config.lua")),
        "{:?}",
        s.warnings
    );
}

#[test]
fn folders_and_folder_paths() {
    assert_eq!(folder_path(" work:prod "), ["work", "prod"]);
    assert_eq!(folder_path("work/prod/"), ["work", "prod"]);
    assert!(folder_path("").is_empty());
    let c = |folder: &[&str]| Connection {
        folder: folder.iter().map(|s| s.to_string()).collect(),
        ..crate::db::driver_tests::conn("m", DbKind::Sqlite)
    };
    let all = folders(&[c(&["work", "prod"]), c(&["work"]), c(&[]), c(&["home"])]);
    let all: Vec<String> = all.iter().map(|f| f.join(":")).collect();
    assert_eq!(all, ["home", "work", "work:prod"]);
}
