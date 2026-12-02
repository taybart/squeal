//! squeal.complete (sql completion from the schema) in a headless nvim:
//! nvim/tests/complete_spec.lua holds the cases.

use std::process::Command;

#[test]
fn completion_contexts() {
    let dir = env!("CARGO_MANIFEST_DIR");
    let bin = std::env::var("SQUEAL_NVIM").unwrap_or_else(|_| "nvim".into());
    let Ok(out) = Command::new(bin)
        .args([
            "--headless",
            "--clean",
            "-l",
            "nvim/tests/complete_spec.lua",
        ])
        .current_dir(dir)
        .output()
    else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "complete_spec.lua failed:\n{err}");
}
