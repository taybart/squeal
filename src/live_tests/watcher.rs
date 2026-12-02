//! config.lua / connections.lua edited outside squeal reload; squeal's own
//! loads don't reload a second time.

use super::Live;
use crate::settings::{self, Loaded};
use std::time::Duration;

#[test]
fn edits_from_elsewhere_reload_settings() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-watch-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.lua");
    let conns = settings::connections_path_for(&path);
    std::fs::write(
        &path,
        "return { connections = { a = { type = 'sqlite', path = '/tmp/a.db' } } }\n",
    )
    .unwrap();

    nv.bootstrap();
    settings::load_from(&nv.nvim, &path);
    let recv = || {
        nv.settings
            .recv_timeout(Duration::from_secs(5))
            .expect("settings notification")
    };
    let count = |l: Loaded| match l {
        Loaded::Ok(s) => s.connections.len(),
        other => panic!("expected settings, got {other:?}"),
    };
    assert_eq!(count(recv()), 1);
    // Nothing changed: no reload.
    assert!(nv
        .settings
        .recv_timeout(Duration::from_millis(600))
        .is_err());

    // Another editor writes config.lua in place.
    std::fs::write(&path, "return { connections = { a = { type = 'sqlite', path = '/tmp/a.db' }, b = { type = 'sqlite', path = '/tmp/b.db' } } }\n")
        .unwrap();
    assert_eq!(count(recv()), 2);

    // ...or saves by renaming a new file over it (and connections.lua appears).
    let tmp = dir.join("conns.tmp");
    std::fs::write(
        &tmp,
        "return { c = { type = 'sqlite', path = '/tmp/c.db' } }\n",
    )
    .unwrap();
    std::fs::rename(&tmp, &conns).unwrap();
    assert_eq!(count(recv()), 3);

    // squeal's own write + explicit reload (the form saving): one load only.
    std::fs::write(&conns, "return {}\n").unwrap();
    settings::reload(&nv.nvim);
    assert_eq!(count(recv()), 2);
    assert!(
        nv.settings
            .recv_timeout(Duration::from_millis(800))
            .is_err(),
        "no second reload"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
