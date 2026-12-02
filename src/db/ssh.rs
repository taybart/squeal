//! SSH through the system `ssh`, so `~/.ssh/config` applies as it does in a
//! terminal: `Include`s, host aliases, `IdentityAgent` (the 1Password SSH
//! agent), `ProxyJump`, known_hosts. Never prompts (`BatchMode`): agent
//! approval dialogs still work, passphrase/host-key prompts fail with ssh's
//! own message instead.

use crate::settings::Ssh;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

pub const CONNECT_TIMEOUT_SECS: u64 = 10;

/// `SQUEAL_SSH` (tests use a fake), else `/usr/bin/ssh`.
pub fn program() -> String {
    std::env::var("SQUEAL_SSH").unwrap_or_else(|_| "/usr/bin/ssh".into())
}

/// Options and destination: `-o …`, then `-l`/`-p`/`-i` when set, then the
/// host (which may be an alias from ~/.ssh/config).
pub fn args(ssh: &Ssh, multiplex: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "BatchMode=yes",
        "ExitOnForwardFailure=yes",
        "ServerAliveInterval=30",
    ]
    .iter()
    .flat_map(|o| ["-o".to_string(), o.to_string()])
    .collect();
    a.extend([
        "-o".into(),
        format!("ConnectTimeout={CONNECT_TIMEOUT_SECS}"),
    ]);
    if multiplex {
        // One connection reused by every query (each is its own `ssh`).
        if let Some(dir) = control_dir() {
            a.extend(["-o".into(), "ControlMaster=auto".into()]);
            a.extend(["-o".into(), format!("ControlPath={}/%C", dir.display())]);
            a.extend(["-o".into(), "ControlPersist=120".into()]);
        }
    }
    if let Some(u) = &ssh.user {
        a.extend(["-l".into(), u.clone()]);
    }
    if let Some(p) = ssh.port {
        a.extend(["-p".into(), p.to_string()]);
    }
    if let Some(k) = &ssh.key {
        a.extend(["-i".into(), crate::settings::expand(k)]);
    }
    a.push(ssh.host.clone());
    a
}

/// `/tmp/squeal-<user>`, private: control sockets must have short paths
/// (macOS's temp dir is too long for `%C`).
fn control_dir() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    let dir = std::path::PathBuf::from(format!("/tmp/squeal-{user}"));
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
    Some(dir)
}

/// Quote for the remote shell (ssh joins its arguments into one command
/// line). A leading `~/` stays unquoted so it still expands.
pub fn shell_quote(s: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    match s.strip_prefix("~/") {
        Some(rest) => format!("~/{}", q(rest)),
        None => q(s),
    }
}

/// ssh's complaint: the last meaningful stderr line ("Permission denied
/// (publickey).", "Could not resolve hostname …").
pub fn ssh_error(stderr: &str, host: &str) -> String {
    let line = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
        .unwrap_or("ssh exited");
    format!("ssh {host}: {line}")
}

/// A local port forward (`ssh -N -L`), alive as long as this value.
pub struct Tunnel {
    child: std::sync::Mutex<Child>,
    pub port: u16,
}

impl Tunnel {
    /// Forward a free local port to `host:port` as seen from the ssh host,
    /// and wait until it accepts connections (or ssh gives up).
    pub async fn open(ssh: &Ssh, host: &str, port: u16) -> Result<Tunnel, String> {
        let local = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|e| format!("no free local port: {e}"))?
            .port();
        let target = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        let mut a = vec![
            "-N".to_string(),
            "-L".into(),
            format!("127.0.0.1:{local}:{target}:{port}"),
        ];
        a.extend(args(ssh, false));
        let mut child = Command::new(program())
            .args(&a)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("couldn't run ssh ({e})"))?;
        let deadline = Instant::now() + Duration::from_secs(CONNECT_TIMEOUT_SECS + 5);
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut err).await;
                }
                return Err(ssh_error(&err, &ssh.host));
            }
            if tokio::net::TcpStream::connect(("127.0.0.1", local))
                .await
                .is_ok()
            {
                return Ok(Tunnel {
                    child: std::sync::Mutex::new(child),
                    port: local,
                });
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "ssh {}: no tunnel after {CONNECT_TIMEOUT_SECS} s",
                    ssh.host
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// ssh is still running.
    pub fn alive(&self) -> bool {
        self.child
            .lock()
            .is_ok_and(|mut c| matches!(c.try_wait(), Ok(None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        let s = Ssh {
            host: "box".into(),
            user: Some("me".into()),
            port: Some(2222),
            key: None,
        };
        let a = args(&s, false);
        assert!(a.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        assert_eq!(&a[a.len() - 5..], ["-l", "me", "-p", "2222", "box"]);
        // An alias alone: everything else comes from ~/.ssh/config.
        let a = args(
            &Ssh {
                host: "prod".into(),
                ..Default::default()
            },
            true,
        );
        assert_eq!(a.last().unwrap(), "prod");
        assert!(a.iter().any(|x| x.starts_with("ControlPath=/tmp/squeal-")));
        assert!(!a.contains(&"-l".to_string()));
    }

    #[test]
    fn quoting_and_errors() {
        assert_eq!(shell_quote("/srv/my app.db"), "'/srv/my app.db'");
        assert_eq!(shell_quote("it's.db"), "'it'\\''s.db'");
        assert_eq!(shell_quote("~/data/a.db"), "~/'data/a.db'");
        let err = "Warning: Permanently added 'box' to known hosts.\nme@box: Permission denied (publickey).\n";
        assert_eq!(
            ssh_error(err, "box"),
            "ssh box: me@box: Permission denied (publickey)."
        );
    }
}
