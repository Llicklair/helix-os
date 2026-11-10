//! helix-launchctl (docs/ampliacion.md, S1): asks helix-launch, Hélix's service manager, as
//! launchctl asks launchd. One request a run, on the manager's control socket:
//!
//! ```text
//! helix-launchctl list             every service: name, state, process, starts, last code, how
//! helix-launchctl status NAME      the same, for one
//! helix-launchctl start NAME       starts it now, and as before from then on
//! helix-launchctl stop NAME        SIGTERM, and not started again until `start`
//! ```
//!
//! It ends with 0 if the manager said `ok` (or answered a list), 1 if it said `error`, and 2 if
//! there is no manager to ask.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

const CONTROL: &str = "/tmp/helix/launch.sock";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let request = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["list"] => String::from("list\n"),
        [verb @ ("status" | "start" | "stop"), name] => format!("{verb} {name}\n"),
        // ampliacion.md, E1: every service stopped, then the machine powers off or starts again.
        [verb @ ("poweroff" | "reboot")] => format!("{verb}\n"),
        _ => {
            eprintln!("helix-launchctl: list, status NAME, start NAME, stop NAME, poweroff or reboot");
            std::process::exit(2);
        }
    };
    let mut stream = match UnixStream::connect(CONTROL) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("helix-launchctl: {CONTROL}: {e} (is helix-launch running?)");
            std::process::exit(2);
        }
    };
    let mut answer = String::new();
    if stream.write_all(request.as_bytes()).is_err() || stream.read_to_string(&mut answer).is_err() {
        eprintln!("helix-launchctl: the manager did not answer");
        std::process::exit(2);
    }
    print!("{answer}");
    std::process::exit(if answer.starts_with("error:") { 1 } else { 0 });
}
