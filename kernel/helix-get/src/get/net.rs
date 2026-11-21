//! HTTP/1.1 GET, with the standard library's sockets: what the archive is served by. Nothing but
//! what is asked goes out (R9): the request names only the file, and the User-Agent is only
//! `helix-get`.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use helix_get::Fail;
use helix_get::sources::split_url;

/// What to say when the network cannot be reached (ampliacion.md, R1: it is off until the person
/// turns it on).
pub const NETWORK_OFF: &str = "is the network on? It is off until the person turns it on: `helix-launchctl network on` proposes it, \
     and the person approves it with Ctrl+Alt+H";

/// The body of `url`, following redirections to other http:// URLs.
pub fn get(url: &str) -> Result<Vec<u8>, Fail> {
    let mut url = url.to_string();
    for _ in 0..5 {
        let (host, port, path) = split_url(&url)?;
        let addresses: Vec<_> = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| format!("{url}: cannot find {host}: {e}; {NETWORK_OFF}"))?
            .collect();
        let mut stream = None;
        let mut last = String::new();
        for a in &addresses {
            match TcpStream::connect_timeout(a, Duration::from_secs(30)) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last = e.to_string(),
            }
        }
        let mut stream = stream.ok_or_else(|| format!("{url}: cannot reach {host}:{port}: {last}; {NETWORK_OFF}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(120))).ok();
        let authority = if port == 80 { host.clone() } else { format!("{host}:{port}") };
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: helix-get\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).map_err(|e| format!("{url}: {e}"))?;
        let mut all = Vec::new();
        stream.read_to_end(&mut all).map_err(|e| format!("{url}: {e}"))?;
        let end = all.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| format!("{url}: no HTTP answer"))?;
        let head = String::from_utf8_lossy(&all[..end]).into_owned();
        let body = &all[end + 4..];
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap_or("");
        let code: u16 = status
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("{url}: not HTTP: {status:?}"))?;
        let header = |name: &str| {
            head.split("\r\n").skip(1).find_map(|l| {
                let (n, v) = l.split_once(':')?;
                n.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
            })
        };
        match code {
            200 => {}
            301 | 302 | 303 | 307 | 308 => {
                let to = header("Location").ok_or_else(|| format!("{url}: HTTP {code} with no Location"))?;
                url = if to.starts_with("http://") {
                    to
                } else if to.starts_with('/') {
                    format!("http://{authority}{to}")
                } else {
                    return Err(format!("{url}: redirected to {to}, which is not http://"));
                };
                continue;
            }
            _ => return Err(format!("{url}: HTTP {code} ({})", status.splitn(3, ' ').nth(2).unwrap_or(""))),
        }
        if header("Transfer-Encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
            return dechunk(body).ok_or_else(|| format!("{url}: a chunked answer cut short"));
        }
        if let Some(length) = header("Content-Length").and_then(|l| l.parse::<usize>().ok()) {
            if body.len() < length {
                return Err(format!("{url}: cut short ({} of {length} bytes)", body.len()));
            }
            return Ok(body[..length].to_vec());
        }
        return Ok(body.to_vec());
    }
    Err(format!("{url}: too many redirections"))
}

/// A chunked body (RFC 9112, 7.1), put together.
fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = body.windows(2).position(|w| w == b"\r\n")?;
        let size = usize::from_str_radix(String::from_utf8_lossy(&body[..end]).split(';').next()?.trim(), 16).ok()?;
        body = &body[end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(body.get(..size)?);
        body = body.get(size + 2..)?;
    }
}
