//! The control connection (docs/ampliacion.md, C1): $XDG_RUNTIME_DIR/helix-display.ctl, a line
//! protocol for whoever is the session (ui/serve.py): list the windows of programs, bring one to
//! the front, minimize, maximize or close it, say the work area and the desktop's regions that
//! go over the windows, and hear when the list changes. This is its text: what an order says,
//! and how a window is written. `helix-display ctl ORDER...` is the client.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use crate::wm::{Entry, Rect};

/// The longest line, and the most connections at once.
pub const MAX_LINE: usize = 4096;
pub const MAX_CONNECTIONS: usize = 16;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Order {
    List,
    Focus(u32),
    Minimize(u32),
    Maximize(u32),
    Close(u32),
    Area(Rect),
    Top(Vec<Rect>),
    Watch,
    /// W2 (listen.rs): a display socket of the session's, its descriptor beside the line: whether
    /// its programs draw their own frame, and the app_id of their windows ("" for none).
    Listen {
        program_frame: bool,
        app_id: String,
    },
}

fn number<T: std::str::FromStr>(word: Option<&str>) -> Result<T, String> {
    let w = word.ok_or("a number is missing")?;
    w.parse().map_err(|_| format!("not a number: {w}"))
}

/// An order, from its line.
pub fn parse(line: &str) -> Result<Order, String> {
    let mut words = line.split_ascii_whitespace();
    let order = words.next().ok_or("an empty line")?;
    let out = match order {
        "list" => Order::List,
        "watch" => Order::Watch,
        "focus" => Order::Focus(number(words.next())?),
        "minimize" => Order::Minimize(number(words.next())?),
        "maximize" => Order::Maximize(number(words.next())?),
        "close" => Order::Close(number(words.next())?),
        "area" => {
            let (x, y, w, h) =
                (number(words.next())?, number(words.next())?, number(words.next())?, number(words.next())?);
            Order::Area(Rect::new(x, y, w, h))
        }
        "top" => {
            let n: Vec<&str> = words.by_ref().collect();
            if !n.len().is_multiple_of(4) || n.len() > 16 * 4 {
                return Err("top takes up to 16 rectangles of four numbers".into());
            }
            let mut rects = Vec::new();
            for r in n.chunks(4) {
                rects.push(Rect::new(
                    number(Some(r[0]))?,
                    number(Some(r[1]))?,
                    number(Some(r[2]))?,
                    number(Some(r[3]))?,
                ));
            }
            Order::Top(rects)
        }
        "listen" => {
            let program_frame = match words.next() {
                Some("program") => true,
                Some("helix") => false,
                _ => return Err("listen takes the frame, program or helix, and an app_id or -".into()),
            };
            let app = words.next().ok_or("listen takes an app_id, or -")?;
            let fine = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
            if app.len() > 255 || !app.chars().all(fine) {
                return Err(format!("not an app_id: {}", encode(app)));
            }
            Order::Listen { program_frame, app_id: if app == "-" { String::new() } else { app.to_string() } }
        }
        other => return Err(format!("unknown order: {}", encode(other))),
    };
    if words.next().is_some() {
        return Err(format!("{order}: too many words"));
    }
    Ok(out)
}

/// `%XX` for the control bytes, the space, `%` and 0x7f: one word, whatever the text.
pub fn encode(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b <= b' ' || b == b'%' || b == 0x7f {
            out.extend_from_slice(format!("%{b:02X}").as_bytes());
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// The words back as they were (ui/serve_windows.py does the same).
#[cfg(test)]
pub fn decode(word: &str) -> String {
    let b = word.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A line of `list`.
pub fn window_line(e: &Entry) -> String {
    let app = if e.app_id.is_empty() { "-".to_string() } else { encode(&e.app_id) };
    let title = if e.title.is_empty() { "-".to_string() } else { encode(&e.title) };
    format!("window {} {} {} {app} {title}\n", e.id, e.state, if e.focused { "focused" } else { "-" })
}

/// `helix-display ctl ORDER...`: sends the order, writes what comes back, and says whether it
/// went well (`ok` or `end`). With `watch`, it writes until the server ends.
pub fn client(words: &[String]) -> i32 {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = format!("{dir}/helix-display.ctl");
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("helix-display ctl: {path}: {e}");
            return 2;
        }
    };
    let line = words.join(" ");
    if stream.write_all(format!("{line}\n").as_bytes()).is_err() {
        eprintln!("helix-display ctl: the server went");
        return 2;
    }
    let watching = words.first().is_some_and(|w| w == "watch");
    let reader = BufReader::new(stream);
    let mut out = std::io::stdout();
    for l in reader.lines() {
        let Ok(l) = l else { break };
        let _ = writeln!(out, "{l}");
        let _ = out.flush();
        if watching && l != "error" {
            continue;
        }
        if l == "ok" || l.starts_with("end") {
            return 0;
        }
        if l.starts_with("error") {
            return 1;
        }
    }
    if watching { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders() {
        assert_eq!(parse("list"), Ok(Order::List));
        assert_eq!(parse("  focus 7 "), Ok(Order::Focus(7)));
        assert_eq!(parse("close 3"), Ok(Order::Close(3)));
        assert_eq!(parse("area 0 32 1280 700"), Ok(Order::Area(Rect::new(0, 32, 1280, 700))));
        assert_eq!(parse("top"), Ok(Order::Top(vec![])));
        assert_eq!(
            parse("top 0 0 1280 32 400 700 480 100"),
            Ok(Order::Top(vec![Rect::new(0, 0, 1280, 32), Rect::new(400, 700, 480, 100)]))
        );
        assert!(parse("top 1 2 3").is_err());
        assert!(parse("focus").is_err());
        assert!(parse("focus x").is_err());
        assert!(parse("focus 1 2").is_err());
        assert!(parse("").is_err());
        assert!(parse("rm -rf").unwrap_err().starts_with("unknown order"));
        // W2: a display socket handed over.
        assert_eq!(
            parse("listen program helix-notepad"),
            Ok(Order::Listen { program_frame: true, app_id: "helix-notepad".into() })
        );
        assert_eq!(parse("listen helix -"), Ok(Order::Listen { program_frame: false, app_id: String::new() }));
        assert!(parse("listen").is_err());
        assert!(parse("listen own x").is_err());
        assert!(parse("listen program").is_err());
        assert!(parse("listen program a/b").is_err());
        assert!(parse("listen program a b").is_err());
    }

    #[test]
    fn words() {
        assert_eq!(encode("Nota rápida 100%\n"), "Nota%20rápida%20100%25%0A");
        assert_eq!(decode(&encode("Nota rápida 100%\n")), "Nota rápida 100%\n");
        assert_eq!(decode("a%2"), "a%2");
        let e = Entry { id: 4, state: "normal", focused: true, app_id: "wev".into(), title: "wev de prueba".into() };
        assert_eq!(window_line(&e), "window 4 normal focused wev wev%20de%20prueba\n");
        let e = Entry { id: 5, state: "minimized", focused: false, app_id: String::new(), title: String::new() };
        assert_eq!(window_line(&e), "window 5 minimized - - -\n");
    }
}
