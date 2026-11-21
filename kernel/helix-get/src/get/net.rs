//! HTTP/1.1 GET, with the standard library's sockets: what the archive is served by. Nothing but
//! what is asked goes out (R9): the request names only the file, and the User-Agent is only
//! `helix-get`.
//!
//! The answer is read without waiting on the kernel's socket timeouts (Hélix takes SO_RCVTIMEO and
//! does nothing with it) nor on the other end closing: it ends where its headers say
//! (`Content-Length`, or the last chunk). If nothing comes for a while, the GET is asked again: a
//! GET changes nothing on the server, and what comes is checked by its SHA-256 anyway.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use helix_get::Fail;
use helix_get::sources::split_url;

/// What to say when the network cannot be reached (ampliacion.md, R1: it is off until the person
/// turns it on).
pub const NETWORK_OFF: &str = "is the network on? It is off until the person turns it on: `helix-launchctl network on` proposes it, \
     and the person approves it with Ctrl+Alt+H";

/// How long nothing may come before the GET is asked again, and how many times.
const STALL: Duration = Duration::from_secs(60);
const TRIES: usize = 3;

/// Why one try failed: the network could not be reached (said at once), or the answer stalled
/// (tried again).
enum Failed {
    Unreachable(Fail),
    Stalled(Fail),
    Other(Fail),
}

/// The body of `url`, following redirections to other http:// URLs.
pub fn get(url: &str) -> Result<Vec<u8>, Fail> {
    let mut url = url.to_string();
    for _ in 0..5 {
        let mut tries = 0;
        let (head, body) = loop {
            tries += 1;
            match once(&url) {
                Ok(answer) => break answer,
                Err(Failed::Stalled(why)) if tries < TRIES => println!("helix-get: {why}; asking again"),
                Err(Failed::Stalled(why) | Failed::Unreachable(why) | Failed::Other(why)) => return Err(why),
            }
        };
        let status = head.split("\r\n").next().unwrap_or("").to_string();
        let code: u16 = status
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("{url}: not HTTP: {status:?}"))?;
        match code {
            200 => return Ok(body),
            301 | 302 | 303 | 307 | 308 => {
                let (host, port, _) = split_url(&url)?;
                let authority = if port == 80 { host } else { format!("{host}:{port}") };
                let to = header(&head, "Location").ok_or_else(|| format!("{url}: HTTP {code} with no Location"))?;
                url = if to.starts_with("http://") {
                    to
                } else if to.starts_with('/') {
                    format!("http://{authority}{to}")
                } else {
                    return Err(format!("{url}: redirected to {to}, which is not http://"));
                };
            }
            _ => return Err(format!("{url}: HTTP {code} ({})", status.splitn(3, ' ').nth(2).unwrap_or(""))),
        }
    }
    Err(format!("{url}: too many redirections"))
}

/// A header's value.
fn header(head: &str, name: &str) -> Option<String> {
    head.split("\r\n").skip(1).find_map(|l| {
        let (n, v) = l.split_once(':')?;
        n.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
    })
}

/// One GET: the answer's headers and its body.
fn once(url: &str) -> Result<(String, Vec<u8>), Failed> {
    let (host, port, path) = split_url(url).map_err(Failed::Other)?;
    let addresses: Vec<_> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| Failed::Unreachable(format!("{url}: cannot find {host}: {e}; {NETWORK_OFF}")))?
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
    let mut stream = stream
        .ok_or_else(|| Failed::Unreachable(format!("{url}: cannot reach {host}:{port}: {last}; {NETWORK_OFF}")))?;
    let authority = if port == 80 { host.clone() } else { format!("{host}:{port}") };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: helix-get\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).map_err(|e| Failed::Other(format!("{url}: {e}")))?;
    stream.set_nonblocking(true).map_err(|e| Failed::Other(format!("{url}: {e}")))?;
    let mut all = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut heard = Instant::now();
    loop {
        if let Some(answer) = complete(&all) {
            return Ok(answer);
        }
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                all.extend_from_slice(&buffer[..n]);
                heard = Instant::now();
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if heard.elapsed() > STALL {
                    return Err(Failed::Stalled(format!(
                        "{url}: nothing more came for {} s ({} bytes so far)",
                        STALL.as_secs(),
                        all.len()
                    )));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if all.is_empty() => return Err(Failed::Stalled(format!("{url}: {e}"))),
            Err(e) => return Err(Failed::Other(format!("{url}: {e}"))),
        }
    }
    // Closed by the other end: what came is all there is.
    let end = all
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| Failed::Stalled(format!("{url}: no HTTP answer")))?;
    let head = String::from_utf8_lossy(&all[..end]).into_owned();
    if let Some(length) = header(&head, "Content-Length").and_then(|l| l.parse::<usize>().ok()) {
        return Err(Failed::Stalled(format!("{url}: cut short ({} of {length} bytes)", all.len() - end - 4)));
    }
    if header(&head, "Transfer-Encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        return Err(Failed::Stalled(format!("{url}: a chunked answer cut short")));
    }
    Ok((head, all[end + 4..].to_vec()))
}

/// The answer, if what came is all of it by its headers: its headers and its body.
fn complete(all: &[u8]) -> Option<(String, Vec<u8>)> {
    let end = all.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&all[..end]).into_owned();
    let body = &all[end + 4..];
    if header(&head, "Transfer-Encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        return dechunk(body).map(|b| (head, b));
    }
    let length: usize = header(&head, "Content-Length")?.parse().ok()?;
    (body.len() >= length).then(|| (head, body[..length].to_vec()))
}

/// A chunked body (RFC 9112, 7.1), put together, once its last chunk came.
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
