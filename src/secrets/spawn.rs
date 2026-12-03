//! Running `op` as its own "responsible process".
//!
//! macOS charges a child's privacy (TCC) checks to the app that started it.
//! `op` reads 1Password's group container to find the desktop app; charged
//! to squeal, that's "access data from other apps", denied without a prompt,
//! and `op` reports "No accounts configured". Terminals avoid this by
//! disclaiming responsibility when they spawn; then the check is against
//! `op` itself, signed by 1Password's team, and passes. Same here.

use std::process::Output;

/// Run `program args…` with `input` (or nothing) on stdin and collect its
/// output, like `Command::output`.
pub fn output(program: &str, args: &[&str], input: Option<&[u8]>) -> std::io::Result<Output> {
    #[cfg(target_os = "macos")]
    {
        macos::output(program, args, input)
    }
    #[cfg(not(target_os = "macos"))]
    {
        portable(program, args, input)
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn portable(program: &str, args: &[&str], input: Option<&[u8]>) -> std::io::Result<Output> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let (Some(mut stdin), Some(data)) = (child.stdin.take(), input) {
        stdin.write_all(data)?;
    }
    child.wait_with_output()
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CString;
    use std::fs::File;
    use std::io::{Error, Read, Write};
    use std::os::fd::{FromRawFd, RawFd};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{ExitStatus, Output};

    extern "C" {
        // libSystem; private but stable (Chromium, LLDB and terminals use it).
        fn responsibility_spawnattrs_setdisclaim(
            attrs: *mut libc::posix_spawnattr_t,
            disclaim: libc::c_int,
        ) -> libc::c_int;
    }

    fn check(rc: libc::c_int) -> std::io::Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            Err(Error::from_raw_os_error(rc))
        }
    }

    /// (read end, write end), both close-on-exec. Without that, a process
    /// another thread starts meanwhile (nvim for a new window, ssh, a test's
    /// nvim) inherits the write end of op's stdout, and reading it never
    /// sees EOF until that process exits. (macOS has no pipe2, so there's a
    /// moment before fcntl; std's own pipes have the same one.) The child
    /// still gets its 0–2: dup2 clears the flag on the copy.
    fn pipe() -> std::io::Result<(RawFd, RawFd)> {
        let mut fds = [0; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(Error::last_os_error());
        }
        for fd in fds {
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
                let e = Error::last_os_error();
                unsafe {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                }
                return Err(e);
            }
        }
        Ok((fds[0], fds[1]))
    }

    fn cstr(s: &str) -> std::io::Result<CString> {
        CString::new(s).map_err(|_| Error::other("argument contains a NUL byte"))
    }

    pub fn output(program: &str, args: &[&str], input: Option<&[u8]>) -> std::io::Result<Output> {
        let prog = cstr(program)?;
        let owned: Vec<CString> = std::iter::once(Ok(prog.clone()))
            .chain(args.iter().map(|a| cstr(a)))
            .collect::<std::io::Result<_>>()?;
        let mut argv: Vec<*mut libc::c_char> = owned.iter().map(|a| a.as_ptr() as *mut _).collect();
        argv.push(std::ptr::null_mut());

        let (in_r, in_w) = pipe()?;
        let (out_r, out_w) = pipe()?;
        let (err_r, err_w) = pipe()?;
        // Take ownership now so every fd is closed on any early return.
        let (in_r, in_w, out_r, out_w, err_r, err_w) = unsafe {
            (
                File::from_raw_fd(in_r),
                File::from_raw_fd(in_w),
                File::from_raw_fd(out_r),
                File::from_raw_fd(out_w),
                File::from_raw_fd(err_r),
                File::from_raw_fd(err_w),
            )
        };

        let pid = unsafe {
            use std::os::fd::AsRawFd;
            let mut actions: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
            let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
            check(libc::posix_spawn_file_actions_init(&mut actions))?;
            check(libc::posix_spawnattr_init(&mut attr)).inspect_err(|_| {
                libc::posix_spawn_file_actions_destroy(&mut actions);
            })?;
            let spawned = (|| {
                check(libc::posix_spawn_file_actions_adddup2(
                    &mut actions,
                    in_r.as_raw_fd(),
                    0,
                ))?;
                check(libc::posix_spawn_file_actions_adddup2(
                    &mut actions,
                    out_w.as_raw_fd(),
                    1,
                ))?;
                check(libc::posix_spawn_file_actions_adddup2(
                    &mut actions,
                    err_w.as_raw_fd(),
                    2,
                ))?;
                // Only 0–2 reach the child: none of squeal's other fds leak.
                check(libc::posix_spawnattr_setflags(
                    &mut attr,
                    libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short,
                ))?;
                check(responsibility_spawnattrs_setdisclaim(&mut attr, 1))?;
                let mut pid: libc::pid_t = 0;
                check(libc::posix_spawnp(
                    &mut pid,
                    prog.as_ptr(),
                    &actions,
                    &attr,
                    argv.as_ptr(),
                    *libc::_NSGetEnviron() as *const *mut libc::c_char,
                ))?;
                Ok::<_, Error>(pid)
            })();
            libc::posix_spawn_file_actions_destroy(&mut actions);
            libc::posix_spawnattr_destroy(&mut attr);
            spawned?
        };
        // The child's ends: closed here so reads see EOF when it exits.
        drop((in_r, out_w, err_w));

        let writer = {
            let data = input.map(<[u8]>::to_vec);
            let mut in_w = in_w;
            std::thread::spawn(move || {
                if let Some(d) = data {
                    let _ = in_w.write_all(&d);
                }
                // Dropped: op sees end of input.
            })
        };
        let err_reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut err_r = err_r;
            let _ = err_r.read_to_end(&mut buf);
            buf
        });
        let mut stdout = Vec::new();
        let mut out_r = out_r;
        out_r.read_to_end(&mut stdout)?;
        let stderr = err_reader.join().unwrap_or_default();
        let _ = writer.join();

        let mut status = 0;
        loop {
            if unsafe { libc::waitpid(pid, &mut status, 0) } != -1 {
                break;
            }
            let e = Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        Ok(Output {
            status: ExitStatus::from_raw(status),
            stdout,
            stderr,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::output;

    #[test]
    fn captures_stdout_stderr_and_status() {
        let out = output("/bin/sh", &["-c", "echo hi; echo oops >&2; exit 3"], None).unwrap();
        assert_eq!(out.stdout, b"hi\n");
        assert_eq!(out.stderr, b"oops\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn feeds_stdin() {
        let out = output("cat", &[], Some(b"secret")).unwrap();
        assert_eq!(out.stdout, b"secret");
        assert!(out.status.success());
    }

    #[test]
    fn missing_program_is_an_error() {
        assert!(output("/nonexistent/op", &["read"], None).is_err());
    }
}
