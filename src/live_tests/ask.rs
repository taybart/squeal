//! ⌘I's spinner against a real nvim: it shows while the request runs, even
//! over a selection from line 1 (nvim hides virtual lines above the first
//! line unless the window's scrolled to them).

use super::Live;

#[test]
fn spinner_shows_over_a_selection_from_the_top() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    // An endpoint that never answers: the request stays in flight.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let held: Vec<_> = l.incoming().collect();
        drop(held);
    });
    nv.bootstrap();
    nv.nvim.exec_lua(
        "require('squeal.ask').configure({ url = ..., model = 'probe' })",
        vec![format!("http://127.0.0.1:{port}/v1").into()],
    );
    nv.set_lines(
        0,
        -1,
        &["update t", "   set n = n + 1", " where id = {id:int};"],
        1,
    );
    nv.nvim.input("ggVG");
    nv.sync();
    nv.nvim.exec_lua("require('squeal.ask').open()", vec![]);
    nv.sync();
    nv.nvim.exec_lua(
        "vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'add one' })",
        vec![],
    );
    nv.sync();
    nv.nvim.input("<CR>");
    let f = nv.wait("the spinner", |f| {
        f.rows.iter().any(|r| {
            r.cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
                .contains("asking probe")
        })
    });
    let text: Vec<String> = f
        .rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.text.as_str()).collect())
        .collect();
    let at = text
        .iter()
        .position(|t| t.contains("asking probe"))
        .unwrap();
    assert!(
        text[at + 1].starts_with("update t"),
        "above the selection: {text:#?}"
    );
    nv.nvim.exec_lua("require('squeal.ask').cancel()", vec![]);
}
