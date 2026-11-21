//! helix-get (docs/ampliacion.md, A3): the person installs programs of Ubuntu's archive.
//!
//!   helix-get [--fuentes FICHERO] instalar <paquete>   install it and what it needs, if the person approves
//!   helix-get quitar <paquete>                         remove it, its approvals, and what only it needed
//!   helix-get buscar <texto>                           packages whose name or description says it
//!   helix-get lista                                    what the person installed
//!   helix-get fuentes                                  the sources, and their keyrings
//!   helix-get desempaquetar <deb> <carpeta>            a package's files into a folder (as dpkg-deb -x)
//!
//! The words of the orders are Spanish, as A3 fixes them (the English ones work too); what it says
//! is English, as all of Hélix's output.

#[cfg(unix)]
#[path = "get/archive.rs"]
mod archive;
#[cfg(unix)]
#[path = "get/channel.rs"]
mod channel;
#[cfg(unix)]
#[path = "get/install.rs"]
mod install;
#[cfg(unix)]
#[path = "get/net.rs"]
mod net;

#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
use helix_get::control::Package;
#[cfg(unix)]
use helix_get::sources::{self, Source};
#[cfg(unix)]
use helix_get::{Fail, version};

#[cfg(unix)]
use install::Me;

#[cfg(unix)]
/// The system's sources, on the sealed disk.
const SYSTEM_SOURCES: &str = "/etc/helix/get/sources";

#[cfg(unix)]
const USAGE: &str = "usage: helix-get [--fuentes FILE] instalar|quitar <package> | buscar <text> | lista | fuentes | desempaquetar <deb> <folder>";

#[cfg(unix)]
/// The sources to use, and whether each is the system's: `--fuentes FILE` alone, or the system's
/// and the person's own.
fn sources(me: &Me, only: Option<&str>) -> Result<(Vec<Source>, Vec<bool>), Fail> {
    let read = |path: &str| -> Result<Vec<Source>, Fail> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        sources::parse(&text, path)
    };
    if let Some(file) = only {
        let s = read(file)?;
        if s.is_empty() {
            return Err(format!("{file}: no source in it"));
        }
        let n = s.len();
        return Ok((s, vec![false; n]));
    }
    let mut all = read(SYSTEM_SOURCES).unwrap_or_default();
    let n = all.len();
    let mine = me.sources();
    if mine.exists() {
        all.extend(read(&mine.display().to_string())?);
    }
    let system = (0..all.len()).map(|i| i < n).collect();
    if all.is_empty() {
        return Err(format!("no sources: neither {SYSTEM_SOURCES} nor {} has one", mine.display()));
    }
    Ok((all, system))
}

#[cfg(unix)]
fn search(me: &Me, all: &[Source], text: &str) -> Result<(), Fail> {
    let (_, index) = install::indexes(me, all)?;
    let needle = text.to_lowercase();
    let mut newest: Vec<&Package> = Vec::new();
    for p in index.iter().filter(|p| p.ours()) {
        if !p.name.to_lowercase().contains(&needle) && !p.summary.to_lowercase().contains(&needle) {
            continue;
        }
        match newest.iter_mut().find(|q| q.name == p.name) {
            Some(q) if version::compare(&q.version, &p.version).is_lt() => *q = p,
            Some(_) => {}
            None => newest.push(p),
        }
    }
    newest.sort_by(|a, b| a.name.cmp(&b.name));
    let system = install::system();
    let mine = install::installed(me);
    for p in &newest {
        let mark = if mine.iter().any(|i| i.name() == p.name) {
            " [installed]"
        } else if system.iter().any(|h| h.name == p.name) {
            " [on the system]"
        } else {
            ""
        };
        println!("{} {} - {}{mark}", p.name, p.version, p.summary);
    }
    println!("helix-get: {} package(s) say {text:?}", newest.len());
    Ok(())
}

#[cfg(unix)]
fn run(args: &[String]) -> Result<(), Fail> {
    let mut args = args.to_vec();
    let mut only = None;
    if args.first().is_some_and(|a| a == "--fuentes" || a == "--sources") {
        if args.len() < 2 {
            return Err(USAGE.to_string());
        }
        only = Some(args.remove(1));
        args.remove(0);
    }
    let order = args.first().map(String::as_str).unwrap_or("");
    let rest = &args[args.len().min(1)..];
    if matches!(order, "desempaquetar" | "unpack") {
        return match rest {
            [deb, folder] => install::unpack_to(Path::new(deb), Path::new(folder)),
            _ => Err(USAGE.to_string()),
        };
    }
    let me = Me::find()?;
    match (order, rest) {
        ("instalar" | "install", names) if !names.is_empty() => {
            let (all, system) = sources(&me, only.as_deref())?;
            for name in names {
                install::install(&me, &all, &system, name)?;
            }
            Ok(())
        }
        ("quitar" | "remove", names) if !names.is_empty() => {
            for name in names {
                install::remove(&me, name)?;
            }
            Ok(())
        }
        ("buscar" | "search", [text]) => {
            let (all, _) = sources(&me, only.as_deref())?;
            search(&me, &all, text)
        }
        ("lista" | "list", []) => {
            for i in install::installed(&me) {
                let auto = if i.auto { " (it came with another)" } else { "" };
                println!("{} {}{auto}", i.name(), i.control.field("Version"));
            }
            Ok(())
        }
        ("fuentes" | "sources", []) => {
            let (all, system) = sources(&me, only.as_deref())?;
            for (s, mine) in all.iter().zip(system) {
                println!(
                    "{} (signed-by {}; {}, {})",
                    s.name(),
                    s.keyring,
                    if mine { "the system's" } else { "not the system's" },
                    s.from
                );
            }
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    }
}

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("helix-get: {e}");
        std::process::exit(1);
    }
}

/// Elsewhere (the host, for its tests), there is nothing to do.
#[cfg(not(unix))]
fn main() {
    eprintln!("helix-get runs on Hélix (and on Linux)");
    std::process::exit(1);
}
