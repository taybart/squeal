//! Launched as `squeal.app` (Finder, Dock, Spotlight, a launcher), squeal
//! starts with launchd's bare environment: PATH is /usr/bin:/bin:/usr/sbin:/sbin
//! and the working directory is `/`. nvim (and your LSPs, git, ssh) would
//! be missing, so take PATH from your login shell and start in $HOME.
//! Started from a terminal, nothing changes.

use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const MARK: &str = "__SQUEAL_PATH__";

/// Is this binary running from inside a `.app` bundle?
fn in_bundle() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(|s| s.contains(".app/Contents/MacOS/")))
        .unwrap_or(false)
}

/// `$SHELL -l -i -c 'echo $PATH'` (interactive too, since zsh users often
/// set PATH in .zshrc), given a few seconds before giving up on it.
fn login_path() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", &format!("printf '{MARK}%s' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = std::io::Read::read_to_string(&mut { stdout }, &mut out);
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(Duration::from_secs(5)).ok();
    let _ = child.kill();
    let _ = child.wait();
    parse(&out?)
}

/// The PATH after the marker (rc files may print before it).
fn parse(out: &str) -> Option<String> {
    let p = out.rsplit_once(MARK)?.1.trim();
    (!p.is_empty()).then(|| p.to_string())
}

/// Call first thing in `main`, before anything reads PATH or spawns.
pub fn fix_env() {
    if !in_bundle() {
        return;
    }
    let path = login_path().unwrap_or_else(|| {
        // No usable shell: at least where Homebrew puts nvim.
        let base = std::env::var("PATH").unwrap_or_default();
        format!("/opt/homebrew/bin:/usr/local/bin:{base}")
    });
    // Still single-threaded: nothing else is reading the env yet.
    std::env::set_var("PATH", path);
    if std::env::current_dir().is_ok_and(|d| d == std::path::Path::new("/")) {
        if let Ok(home) = std::env::var("HOME") {
            let _ = std::env::set_current_dir(home);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_path_after_rc_noise() {
        assert_eq!(
            parse(&format!("welcome!\n{MARK}/opt/homebrew/bin:/usr/bin\n")),
            Some("/opt/homebrew/bin:/usr/bin".into())
        );
        assert_eq!(parse("no marker"), None);
        assert_eq!(parse(MARK), None);
    }
}
