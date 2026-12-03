//! squeal's Lua modules in a headless nvim: nvim/tests/complete_spec.lua
//! (sql completion), ask_spec.lua (⌘I prompt building) and buffers_spec.lua
//! (a buffer's connection, snacks' buffer picker) hold the cases.

use std::process::Command;

fn spec(file: &str) {
    let dir = env!("CARGO_MANIFEST_DIR");
    let bin = std::env::var("SQUEAL_NVIM").unwrap_or_else(|_| "nvim".into());
    let Ok(out) = Command::new(bin)
        .args(["--headless", "--clean", "-l", file])
        .current_dir(dir)
        .output()
    else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{file} failed:\n{err}");
}

#[test]
fn completion_contexts() {
    spec("nvim/tests/complete_spec.lua");
}

#[test]
fn ask_prompt() {
    spec("nvim/tests/ask_spec.lua");
}

#[test]
fn buffer_connections() {
    spec("nvim/tests/buffers_spec.lua");
}
