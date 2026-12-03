//! Multigrid against a real nvim: compositing matches linegrid, clicks land.

use super::{screen, Live};
use crate::grid::Frame;
use std::time::Duration;

/// Frames until nvim has been quiet for 300ms; the last one.
fn settle(nv: &Live) -> Frame {
    let mut last = nv
        .frames
        .recv_timeout(Duration::from_secs(5))
        .expect("a frame");
    while let Ok(f) = nv.frames.recv_timeout(Duration::from_millis(300)) {
        last = f;
    }
    last
}

/// Each cell as (text, resolved highlight), so hl ids needn't match.
fn cells(f: &Frame) -> Vec<Vec<(String, Option<crate::grid::HlAttr>)>> {
    f.rows
        .iter()
        .map(|r| {
            r.cells
                .iter()
                .map(|c| (c.text.clone(), f.hl.get(&c.hl).copied()))
                .collect()
        })
        .collect()
}

/// Multigrid composited must match what nvim draws itself in linegrid mode:
/// splits, statuslines, a tabline, a bordered float and a window-relative
/// float, a scrolled window, and the cursor in a split.
#[test]
fn multigrid_composites_like_linegrid() {
    const SETUP: &str = r#"
        local lines = {}
        for i = 1, 200 do lines[i] = ('line %03d '):format(i) .. string.rep('x', i % 50) end
        vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
        vim.cmd('vsplit | split')
        vim.cmd('normal! 50Gzt')
        vim.cmd('tabnew | tabprev')
        local b = vim.api.nvim_create_buf(false, true)
        vim.api.nvim_buf_set_lines(b, 0, -1, false, { 'float one', 'float two' })
        vim.api.nvim_open_win(b, false, { relative = 'editor', row = 5, col = 20, width = 24, height = 2, border = 'rounded', zindex = 50 })
        vim.api.nvim_open_win(b, false, { relative = 'win', win = 0, row = 1, col = 3, width = 10, height = 1, zindex = 60 })
        vim.cmd('wincmd l')
        vim.api.nvim_win_set_cursor(0, { 120, 7 })
    "#;
    let mut shots = Vec::new();
    for multigrid in [false, true] {
        let Some(nv) = Live::start_with(multigrid) else {
            eprintln!("nvim not found, skipping");
            return;
        };
        nv.bootstrap();
        nv.nvim.exec_lua(SETUP, vec![]);
        nv.sync();
        nv.nvim.input("<C-e><C-e>");
        shots.push(settle(&nv));
    }
    let (line, multi) = (&shots[0], &shots[1]);
    assert!(
        screen(line).contains("float one"),
        "setup ran:\n{}",
        screen(line)
    );
    for (r, (a, b)) in cells(line).iter().zip(cells(multi)).enumerate() {
        assert!(
            *a == b,
            "row {r} differs\nlinegrid:\n{}\nmultigrid:\n{}",
            screen(line),
            screen(multi)
        );
    }
    assert_eq!(line.rows.len(), multi.rows.len());
    assert_eq!(line.cursor, multi.cursor, "cursor");
}

/// Clicks still send screen coordinates with grid 0 and nvim finds the window.
#[test]
fn multigrid_mouse_lands_in_the_right_split() {
    let Some(nv) = Live::start_with(true) else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    nv.nvim.exec_lua("vim.api.nvim_buf_set_lines(0, 0, -1, false, vim.fn['repeat']({ string.rep('a', 70) }, 20)); vim.cmd('vsplit | wincmd h')", vec![]);
    nv.sync();
    settle(&nv);
    nv.nvim.input_mouse("left", "press", "", 4, 50);
    nv.nvim.input_mouse("left", "release", "", 4, 50);
    let f = nv.wait("cursor at the click", |f| f.cursor == (4, 50));
    assert_eq!(f.cursor, (4, 50));
}

/// A field shows just its text, whatever the config says about new
/// windows ('winborder' would leave a one-row window only its top edge).
#[test]
fn field_ignores_winborder_and_winbar() {
    let Some(nv) = Live::start_with(true) else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    nv.nvim.exec_lua(
        "vim.o.winborder = 'single'; vim.o.winbar = '%f'; require('squeal.field').open('t', 'hello', 10, 'n')",
        vec![],
    );
    let f = nv.wait("field grid", |f| f.field.is_some());
    let g = f.field.as_ref().unwrap();
    let text: String = g
        .rows
        .iter()
        .flat_map(|r| r.cells.iter().map(|c| c.text.as_str()))
        .collect();
    assert_eq!((g.rows.len(), text.trim_end()), (1, "hello"));
}

/// A field over a value in the row inspector wraps, and grows (up to its
/// limit) as the text gets longer.
#[test]
fn inspector_field_wraps_and_grows() {
    let Some(nv) = Live::start_with(true) else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    nv.nvim.exec_lua(
        "require('squeal.field').open('t', string.rep('x', 25), 10, 'a', 4)",
        vec![],
    );
    let f = nv.wait("a 3-line field", |f| {
        f.field.as_ref().is_some_and(|g| g.rows.len() == 3)
    });
    let g = f.field.as_ref().unwrap();
    let first: String = g.rows[0].cells.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(first, "x".repeat(10), "wrapped at the field's width");
    // Typing past it grows the window, then stops at max_height.
    nv.nvim.input(&"y".repeat(30));
    nv.wait("a 4-line field", |f| {
        f.field.as_ref().is_some_and(|g| g.rows.len() == 4)
    });
    // Several lines (`:Expand`, a paste) take their own lines; <CR> in
    // insert mode is a new one.
    nv.nvim.input("<CR>z");
    // Taller than its 4 lines, it scrolls by screen line to the cursor.
    nv.wait("still 4 lines, at the cursor", |f| {
        f.field
            .as_ref()
            .is_some_and(|g| g.rows.len() == 4 && g.cursor.is_some_and(|c| c.0 == 3))
    });
    // Out of insert mode, then <Esc> again keeps it: every line comes back.
    nv.nvim.input("<Esc><Esc>");
    let c = std::iter::from_fn(|| nv.cmds.recv_timeout(Duration::from_secs(5)).ok())
        .find(|c| c.sub == "field")
        .expect("the field's value");
    assert_eq!(
        c.lines,
        vec![format!("{}{}", "x".repeat(25), "y".repeat(30)), "z".into()]
    );
}

/// A blank float with `winblend` (snacks' backdrop) shows the text under
/// it instead of painting the screen black; a float's text still covers.
#[test]
fn blended_backdrop_shows_through() {
    let Some(nv) = Live::start_with(true) else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    nv.set_lines(0, -1, &["under the backdrop"], 1);
    nv.nvim.exec_lua(
        "vim.api.nvim_set_hl(0, 'Backdrop', { bg = '#000000' })
         local b = vim.api.nvim_create_buf(false, true)
         local w = vim.api.nvim_open_win(b, false, { relative = 'editor', row = 0, col = 0,
           width = vim.o.columns, height = vim.o.lines - 2, style = 'minimal', focusable = false, zindex = 40 })
         vim.wo[w].winhighlight = 'Normal:Backdrop'
         vim.wo[w].winblend = 60
         local p = vim.api.nvim_create_buf(false, true)
         vim.api.nvim_buf_set_lines(p, 0, -1, false, { 'picker' })
         vim.api.nvim_open_win(p, false, { relative = 'editor', row = 0, col = 30, width = 10, height = 1,
           style = 'minimal', zindex = 50 })",
        vec![],
    );
    let f = nv.wait("the editor through the backdrop", |f| {
        let text = screen(f);
        let row = text.lines().next().unwrap_or_default();
        row.contains("under the backdrop") && row.contains("picker")
    });
    let blended = f.hl.values().any(|a| a.blend == 60);
    assert!(blended, "nvim sends the float's blend");
}
