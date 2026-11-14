//! ampliacion.md, U2: `clave <current> <new>`, on Hélix only: changes this process's own password
//! by /dev/helix/passwd, and says how it went and how long it took ("U2 clave: done in N ms", or
//! "U2 clave: errno N in N ms").

use std::fs::OpenOptions;
use std::io::Write;
use std::time::Instant;

pub fn clave(args: &[String]) -> ! {
    let (current, new) = (args.first().map_or("", |s| s), args.get(1).map_or("", |s| s));
    let began = Instant::now();
    let got = OpenOptions::new()
        .write(true)
        .open("/dev/helix/passwd")
        .and_then(|mut f| f.write_all(format!("{current}\n{new}\n").as_bytes()));
    let said = match got {
        Ok(()) => "done".to_string(),
        Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
    };
    println!("U2 clave: {said} in {} ms", began.elapsed().as_millis());
    std::process::exit(0)
}
