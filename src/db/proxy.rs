//! `proxy = 'socks5://host:port'`: a local port that forwards each
//! connection through a SOCKS5 proxy to the database. The hostname goes to
//! the proxy unresolved, so the proxy's DNS and routes apply (a userspace
//! `tailscaled` on another tailnet: MagicDNS, split DNS, subnet routes).
//! sqlx can't dial through a proxy itself, so it connects to the local port,
//! like an ssh tunnel.

use crate::settings::Proxy;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const CONNECT_TIMEOUT_SECS: u64 = 10;

/// A local port forwarding to `target` through the proxy, alive as long as
/// this value.
pub struct Forward {
    task: tokio::task::JoinHandle<()>,
    pub port: u16,
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Forward {
    /// Check the proxy can reach `host:port` once (so a wrong proxy or an
    /// unreachable host fails here, with the reason), then listen.
    pub async fn open(proxy: &Proxy, host: &str, port: u16) -> Result<Forward, String> {
        drop(connect(proxy, host, port).await?);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("no free local port: {e}"))?;
        let local = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (proxy, host) = (proxy.clone(), host.to_string());
        let task = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let (proxy, host) = (proxy.clone(), host.clone());
                tokio::spawn(async move {
                    // A failure here closes the socket; sqlx reports it as
                    // a dropped connection, and open() already checked once.
                    if let Ok(mut upstream) = connect(&proxy, &host, port).await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                    }
                });
            }
        });
        Ok(Forward { task, port: local })
    }
}

/// A stream to `host:port` through the proxy (SOCKS5 CONNECT, no auth or
/// username/password).
pub async fn connect(proxy: &Proxy, host: &str, port: u16) -> Result<TcpStream, String> {
    let what = format!("proxy {}:{}", proxy.host, proxy.port);
    let fut = async {
        let mut s = TcpStream::connect((proxy.host.as_str(), proxy.port))
            .await
            .map_err(|e| format!("{what}: {e}"))?;
        handshake(&mut s, proxy, host, port)
            .await
            .map_err(|e| format!("{what}: {e}"))?;
        Ok(s)
    };
    tokio::time::timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS), fut)
        .await
        .unwrap_or_else(|_| Err(format!("{what}: no answer after {CONNECT_TIMEOUT_SECS} s")))
}

async fn handshake(s: &mut TcpStream, proxy: &Proxy, host: &str, port: u16) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let auth = proxy.user.is_some();
    // Greeting: version 5, the methods we offer.
    let methods: &[u8] = if auth { &[0x00, 0x02] } else { &[0x00] };
    let mut hello = vec![5, methods.len() as u8];
    hello.extend_from_slice(methods);
    s.write_all(&hello).await.map_err(io)?;
    let mut chosen = [0u8; 2];
    s.read_exact(&mut chosen).await.map_err(io)?;
    if chosen[0] != 5 {
        return Err("not a SOCKS5 proxy".into());
    }
    match chosen[1] {
        0x00 => {}
        0x02 if auth => {
            // RFC 1929.
            let (u, p) = (
                proxy.user.as_deref().unwrap_or(""),
                proxy.password.as_deref().unwrap_or(""),
            );
            if u.len() > 255 || p.len() > 255 {
                return Err("username or password too long".into());
            }
            let mut req = vec![1, u.len() as u8];
            req.extend_from_slice(u.as_bytes());
            req.push(p.len() as u8);
            req.extend_from_slice(p.as_bytes());
            s.write_all(&req).await.map_err(io)?;
            let mut ok = [0u8; 2];
            s.read_exact(&mut ok).await.map_err(io)?;
            if ok[1] != 0 {
                return Err("username/password rejected".into());
            }
        }
        0xff | 0x02 => {
            return Err("needs a username and password (socks5://user:pass@host:port)".into())
        }
        m => return Err(format!("asked for unsupported auth method {m}")),
    }
    // CONNECT: an IP literal as an address, anything else as a name for
    // the proxy to resolve.
    let mut req = vec![5, 1, 0];
    match host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
    {
        Ok(std::net::IpAddr::V4(ip)) => {
            req.push(1);
            req.extend_from_slice(&ip.octets());
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            req.push(4);
            req.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            if host.len() > 255 {
                return Err("hostname too long".into());
            }
            req.push(3);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await.map_err(io)?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await.map_err(io)?;
    if head[1] != 0 {
        return Err(format!("{host}:{port}: {}", reply_error(head[1])));
    }
    // The bound address, unused: skip it.
    let len = match head[3] {
        1 => 4,
        4 => 16,
        3 => s.read_u8().await.map_err(io)? as usize,
        t => return Err(format!("bad reply address type {t}")),
    };
    let mut skip = vec![0u8; len + 2];
    s.read_exact(&mut skip).await.map_err(io)?;
    Ok(())
}

fn reply_error(code: u8) -> &'static str {
    match code {
        1 => "proxy failure",
        2 => "not allowed by the proxy",
        3 => "network unreachable",
        4 => "host unreachable (or its name didn't resolve)",
        5 => "connection refused",
        6 => "timed out",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "proxy error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-connection-at-a-time SOCKS5 server: no auth, or user `me`
    /// password `pw` when `auth`; CONNECT to `db.tailnet` goes to `upstream`,
    /// anything else is "host unreachable". Returns its port.
    async fn fake_proxy(upstream: u16, auth: bool) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut h = [0u8; 2];
                    c.read_exact(&mut h).await.unwrap();
                    let mut m = vec![0u8; h[1] as usize];
                    c.read_exact(&mut m).await.unwrap();
                    if auth {
                        if !m.contains(&2) {
                            c.write_all(&[5, 0xff]).await.unwrap();
                            return;
                        }
                        c.write_all(&[5, 2]).await.unwrap();
                        let mut v = [0u8; 2];
                        c.read_exact(&mut v).await.unwrap();
                        let mut u = vec![0u8; v[1] as usize];
                        c.read_exact(&mut u).await.unwrap();
                        let mut pl = vec![0u8; c.read_u8().await.unwrap() as usize];
                        c.read_exact(&mut pl).await.unwrap();
                        let ok = u == b"me" && pl == b"pw";
                        c.write_all(&[1, if ok { 0 } else { 1 }]).await.unwrap();
                        if !ok {
                            return;
                        }
                    } else {
                        c.write_all(&[5, 0]).await.unwrap();
                    }
                    let mut r = [0u8; 4];
                    c.read_exact(&mut r).await.unwrap();
                    assert_eq!(r[3], 3, "names go to the proxy unresolved");
                    let mut name = vec![0u8; c.read_u8().await.unwrap() as usize];
                    c.read_exact(&mut name).await.unwrap();
                    let _port = c.read_u16().await.unwrap();
                    if name != b"db.tailnet" {
                        c.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                        return;
                    }
                    let mut up = TcpStream::connect(("127.0.0.1", upstream)).await.unwrap();
                    c.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                        .await
                        .unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
                });
            }
        });
        port
    }

    /// Echoes whatever it gets.
    async fn echo() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = c.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        port
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    async fn roundtrip(port: u16) -> Vec<u8> {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(b"ping").await.unwrap();
        let mut buf = [0u8; 4];
        s.read_exact(&mut buf).await.unwrap();
        buf.to_vec()
    }

    #[test]
    fn forwards_by_name() {
        rt().block_on(async {
            let p = Proxy {
                host: "127.0.0.1".into(),
                port: fake_proxy(echo().await, false).await,
                ..Default::default()
            };
            let f = Forward::open(&p, "db.tailnet", 5432).await.unwrap();
            assert_eq!(roundtrip(f.port).await, b"ping");
            assert_eq!(
                roundtrip(f.port).await,
                b"ping",
                "each connection gets its own hop"
            );
        });
    }

    #[test]
    fn auth_and_errors() {
        rt().block_on(async {
            let up = echo().await;
            let port = fake_proxy(up, true).await;
            let p = Proxy { host: "127.0.0.1".into(), port, user: Some("me".into()), password: Some("pw".into()) };
            let f = Forward::open(&p, "db.tailnet", 5432).await.unwrap();
            assert_eq!(roundtrip(f.port).await, b"ping");

            let e = Forward::open(&Proxy { user: None, password: None, ..p.clone() }, "db.tailnet", 5432).await.err().unwrap();
            assert!(e.contains("needs a username and password"), "{e}");
            let e = Forward::open(&Proxy { password: Some("nope".into()), ..p.clone() }, "db.tailnet", 5432).await.err().unwrap();
            assert!(e.contains("rejected"), "{e}");
            let e = Forward::open(&p, "elsewhere", 5432).await.err().unwrap();
            assert_eq!(e, format!("proxy 127.0.0.1:{port}: elsewhere:5432: host unreachable (or its name didn't resolve)"));
            let e = Forward::open(&Proxy { port: 1, ..p }, "db.tailnet", 5432).await.err().unwrap();
            assert!(e.starts_with("proxy 127.0.0.1:1: "), "{e}");
        });
    }
}
