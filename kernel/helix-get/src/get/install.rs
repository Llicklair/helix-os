//! Installing, for the person who asks (ampliacion.md, A3): each package in its folder,
//! `~/.local/share/helix-get/apps/<package>/`, what is known of it in `.../installed/<package>`,
//! and a script in `~/.local/bin` for each of its programs. Its programs and libraries run because
//! the person approved their content, all at once, at the kernel's console (a `package` proposal);
//! rejected, nothing of it stays. Removing it removes its files, its scripts and its approvals
//! (`forget`).

use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use helix_get::control::{Package, Paragraph, paragraphs};
use helix_get::resolve::{self, Have, groups};
use helix_get::sources::Source;
use helix_get::tar::{self, Kind};
use helix_get::{Fail, ar, decompress};

use crate::archive::{self, Signed, set_mode, sha};
use crate::channel;
use crate::net;
use helix_get::proposals::{self, Decided};

/// Where the packages of the sealed disk are listed (n13-tree.sh makes it).
const SYSTEM: &str = "/var/lib/helix-get/system";
/// The folders whose programs get a script in `~/.local/bin`.
const PROGRAM_FOLDERS: &[&str] = &["usr/bin/", "bin/", "usr/sbin/", "sbin/", "usr/games/"];

/// Who asks, and where their things go.
pub struct Me {
    pub uid: u32,
    pub name: String,
    pub home: PathBuf,
}

impl Me {
    /// The process's own user (its real uid, from /proc/self/status) and home: `$HOME` if it is
    /// theirs, or the one /etc/passwd says.
    pub fn find() -> Result<Me, Fail> {
        let status = std::fs::read_to_string("/proc/self/status").map_err(|e| format!("/proc/self/status: {e}"))?;
        let uid: u32 = status
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|u| u.parse().ok())
            .ok_or("/proc/self/status says no Uid")?;
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        let entry =
            passwd.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() >= 6 && f[2] == uid.to_string());
        let name =
            entry.as_ref().map(|f| f[0].to_string()).or_else(|| std::env::var("USER").ok()).unwrap_or(uid.to_string());
        let theirs = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_dir() && m.uid() == uid);
        let home = match std::env::var("HOME") {
            Ok(h) if !h.is_empty() && h != "/" && theirs(Path::new(&h)) => PathBuf::from(h),
            _ => match &entry {
                Some(f) => PathBuf::from(f[5]),
                None => return Err(format!("no home for uid {uid} in /etc/passwd, and $HOME is not theirs")),
            },
        };
        Ok(Me { uid, name, home })
    }

    pub fn state(&self) -> PathBuf {
        self.home.join(".local/share/helix-get")
    }
    pub fn apps(&self) -> PathBuf {
        self.state().join("apps")
    }
    pub fn installed(&self) -> PathBuf {
        self.state().join("installed")
    }
    pub fn bin(&self) -> PathBuf {
        self.home.join(".local/bin")
    }
    pub fn sources(&self) -> PathBuf {
        self.home.join(".config/helix-get/sources")
    }
    /// The person's folder in /tmp: in memory, on no disk.
    pub fn cache(&self) -> Result<PathBuf, Fail> {
        let c = PathBuf::from(format!("/tmp/helix-get-{}", self.uid));
        std::fs::create_dir_all(c.join("debs")).map_err(|e| format!("{}: {e}", c.display()))?;
        let m = std::fs::metadata(&c).map_err(|e| e.to_string())?;
        if m.uid() != self.uid {
            return Err(format!("{} is not yours", c.display()));
        }
        set_mode(&c, 0o700);
        Ok(c)
    }
}

/// The folders made in this run, to take away again if nothing is installed.
#[derive(Default)]
pub struct Made {
    pub dirs: Vec<PathBuf>,
}

impl Made {
    /// `p` and the folders above it that are not there.
    pub fn dir(&mut self, p: &Path) -> Result<(), Fail> {
        let mut missing = Vec::new();
        let mut q = Some(p);
        while let Some(d) = q {
            if d.exists() {
                break;
            }
            missing.push(d.to_path_buf());
            q = d.parent();
        }
        for d in missing.into_iter().rev() {
            std::fs::create_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            self.dirs.push(d);
        }
        Ok(())
    }

    /// Takes away the folders it made that are empty, the deepest first.
    pub fn undo(&self) {
        let mut dirs = self.dirs.clone();
        dirs.sort_by_key(|d| std::cmp::Reverse(d.as_os_str().len()));
        for d in dirs {
            let _ = std::fs::remove_dir(d);
        }
    }
}

/// What is known of an installed package (its file in `installed/`).
pub struct Installed {
    pub control: Paragraph,
    pub auto: bool,
    pub wrappers: Vec<String>,
    pub files: Vec<String>,
}

impl Installed {
    pub fn name(&self) -> &str {
        self.control.field("Package")
    }
    pub fn have(&self) -> Have {
        Have {
            name: self.name().to_string(),
            version: self.control.field("Version").to_string(),
            provides: self.control.field("Provides").to_string(),
        }
    }

    fn read(path: &Path) -> Result<Installed, Fail> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let p = paragraphs(&text)?.into_iter().next().ok_or_else(|| format!("{}: empty", path.display()))?;
        let list = |f: &str| p.field(f).split_whitespace().map(str::to_string).collect::<Vec<_>>();
        Ok(Installed {
            auto: p.field("Helix-Auto") == "yes",
            wrappers: list("Helix-Wrappers"),
            files: p
                .field("Helix-Files")
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
            control: p,
        })
    }
}

/// Every package the person installed.
pub fn installed(me: &Me) -> Vec<Installed> {
    let mut out = Vec::new();
    if let Ok(dir) = std::fs::read_dir(me.installed()) {
        for e in dir.flatten() {
            if let Ok(i) = Installed::read(&e.path()) {
                out.push(i);
            }
        }
    }
    out.sort_by(|a, b| a.name().cmp(b.name()));
    out
}

/// What the sealed disk has (its list, from n13-tree.sh).
pub fn system() -> Vec<Have> {
    #[cfg(feature = "dev")]
    let path = std::env::var("HELIX_GET_SYSTEM").unwrap_or(SYSTEM.to_string());
    #[cfg(not(feature = "dev"))]
    let path = SYSTEM.to_string();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    paragraphs(&text)
        .unwrap_or_default()
        .iter()
        .map(|p| Have {
            name: p.field("Package").to_string(),
            version: p.field("Version").to_string(),
            provides: p.field("Provides").to_string(),
        })
        .collect()
}

/// Every source's packages, each signed and checked; one that cannot be is an error for all
/// (nothing is installed from an index that was not checked).
pub fn indexes(me: &Me, sources: &[Source]) -> Result<(Vec<Signed>, Vec<Package>), Fail> {
    let cache = me.cache()?;
    let mut signed = Vec::new();
    let mut all = Vec::new();
    for (n, s) in sources.iter().enumerate() {
        let (sig, packages) = archive::update(&cache, n, s)?;
        signed.push(sig);
        all.extend(packages);
    }
    Ok((signed, all))
}

/// One package's archive unpacked into `tree`: its control, its files (paths in the tree), and its
/// ELF files with their SHA-256.
fn unpack(deb: &[u8], tree: &Path) -> Result<(Paragraph, Vec<String>, Vec<(String, String)>), Fail> {
    let ((cname, cdata), (dname, ddata)) = ar::deb(deb)?;
    let control_tar = decompress(&cname, cdata)?;
    let control = tar::entries(&control_tar)?
        .into_iter()
        .find(|e| e.path == "control" && e.kind == Kind::File)
        .ok_or("no control file in control.tar")?;
    let control =
        paragraphs(&String::from_utf8_lossy(control.data))?.into_iter().next().ok_or("an empty control file")?;
    let data_tar = decompress(&dname, ddata)?;
    let mut files = Vec::new();
    let mut code = Vec::new();
    let mut links: BTreeSet<String> = BTreeSet::new();
    for e in tar::entries(&data_tar)? {
        if e.path.is_empty() {
            continue;
        }
        // Nothing through a link the package made: a link out of the tree would take it there.
        let mut prefix = String::new();
        for part in e.path.split('/').collect::<Vec<_>>().split_last().map(|(_, rest)| rest).unwrap_or(&[]) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if links.contains(&prefix) {
                return Err(format!("{}: under {prefix}, a link of the package", e.path));
            }
        }
        let to = tree.join(&e.path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        match e.kind {
            Kind::Folder => {
                std::fs::create_dir_all(&to).map_err(|err| format!("{}: {err}", to.display()))?;
                set_mode(&to, (e.mode & 0o755) | 0o700);
            }
            Kind::File => {
                std::fs::write(&to, e.data).map_err(|err| format!("{}: {err}", to.display()))?;
                // No setuid or setgid (as U1 has them: they are ignored), and the person may read
                // and take away what is theirs.
                set_mode(&to, (e.mode & 0o777) | 0o600);
                if e.data.starts_with(b"\x7fELF") {
                    code.push((e.path.clone(), sha(e.data)));
                }
                files.push(e.path.clone());
            }
            Kind::Symlink => {
                std::os::unix::fs::symlink(&e.link, &to).map_err(|err| format!("{}: {err}", to.display()))?;
                links.insert(e.path.clone());
                files.push(e.path.clone());
            }
            Kind::Hardlink => {
                let from = tree.join(&e.link);
                if std::fs::hard_link(&from, &to).is_err() {
                    std::fs::copy(&from, &to).map_err(|err| format!("{}: {err}", to.display()))?;
                }
                if let Some((_, s)) = code.iter().find(|(p, _)| *p == e.link).cloned() {
                    code.push((e.path.clone(), s));
                }
                files.push(e.path.clone());
            }
        }
    }
    Ok((control, files, code))
}

/// A word for a shell, in single quotes.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The folders of a tree that have shared libraries, as paths.
fn library_folders(tree: &Path, files: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in files {
        let base = f.rsplit('/').next().unwrap_or("");
        if base.ends_with(".so") || base.contains(".so.") {
            let dir = f.rsplit_once('/').map_or("", |(d, _)| d);
            let full = tree.join(dir).display().to_string();
            if !out.contains(&full) {
                out.push(full);
            }
        }
    }
    out
}

/// The person's installed packages that `of` needs, it among them, by the names its dependencies
/// give (and what each provides).
fn closure<'a>(of: &'a Installed, all: &'a [Installed]) -> Vec<&'a Installed> {
    let mut out = vec![of];
    let mut at = 0;
    while at < out.len() {
        let p = out[at];
        at += 1;
        let fields = format!("{}, {}", p.control.field("Pre-Depends"), p.control.field("Depends"));
        for w in groups(&fields).into_iter().flatten() {
            for q in all {
                let h = q.have();
                if w.met_by(&h.name, &h.version, &h.provides) && !out.iter().any(|o| o.name() == q.name()) {
                    out.push(q);
                }
            }
        }
    }
    out
}

/// The scripts of `p`'s programs, in `~/.local/bin`: their names.
fn wrappers(me: &Me, p: &Installed, all: &[Installed], made: &mut Made) -> Result<Vec<String>, Fail> {
    let tree = me.apps().join(p.name());
    let mut libraries = Vec::new();
    for q in closure(p, all) {
        for d in library_folders(&me.apps().join(q.name()), &q.files) {
            if !libraries.contains(&d) {
                libraries.push(d);
            }
        }
    }
    let mut out = Vec::new();
    for f in &p.files {
        let Some(name) = PROGRAM_FOLDERS.iter().find_map(|d| f.strip_prefix(d)).filter(|n| !n.contains('/')) else {
            continue;
        };
        let path = tree.join(f);
        let runs = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        if !runs {
            continue;
        }
        made.dir(&me.bin())?;
        let script = me.bin().join(name);
        if let Ok(old) = std::fs::read_to_string(&script)
            && !old.contains("\n# helix-get: ")
        {
            println!("helix-get: {} is there already, and not helix-get's: left as it is", script.display());
            continue;
        }
        let text = format!(
            "#!/bin/sh\n# helix-get: {} {} (docs/ampliacion.md, A3): its program, with its libraries.\nLD_LIBRARY_PATH={}${{LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}}\nexport LD_LIBRARY_PATH\nexec {} \"$@\"\n",
            p.name(),
            p.control.field("Version"),
            quoted(&libraries.join(":")),
            quoted(&path.display().to_string())
        );
        std::fs::write(&script, text).map_err(|e| format!("{}: {e}", script.display()))?;
        set_mode(&script, 0o755);
        out.push(name.to_string());
    }
    Ok(out)
}

/// The state file of an installed package.
fn state_text(
    control: &Paragraph,
    auto: bool,
    source: &str,
    proposal: u32,
    wrappers: &[String],
    files: &[String],
) -> String {
    let mut p = Paragraph::default();
    for f in ["Package", "Version", "Architecture", "Multi-Arch", "Pre-Depends", "Depends", "Provides", "Description"] {
        if let Some(v) = control.get(f) {
            p.fields.push((f.to_string(), v.to_string()));
        }
    }
    p.fields.push(("Helix-Auto".into(), if auto { "yes" } else { "no" }.into()));
    p.fields.push(("Helix-Source".into(), source.to_string()));
    p.fields.push(("Helix-Proposal".into(), proposal.to_string()));
    p.fields.push(("Helix-Wrappers".into(), wrappers.join(" ")));
    let mut list = String::new();
    for f in files {
        list.push_str("\n ");
        list.push_str(f);
    }
    p.fields.push(("Helix-Files".into(), list));
    p.text()
}

/// The folders made by helix-get that are kept (`state/made`), to take away with the last package.
fn keep_made(me: &Me, made: &Made) -> Result<(), Fail> {
    let file = me.state().join("made");
    let mut all: Vec<String> = std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_string).collect();
    for d in &made.dirs {
        let d = d.display().to_string();
        if !all.contains(&d) {
            all.push(d);
        }
    }
    std::fs::write(&file, all.join("\n") + "\n").map_err(|e| format!("{}: {e}", file.display()))
}

/// Takes away the trees in `apps/` that no installed package owns (a run cut short).
fn clean_stale(me: &Me) {
    let Ok(dir) = std::fs::read_dir(me.apps()) else { return };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !me.installed().join(&name).exists() {
            println!("helix-get: taking away {}, from a run that did not finish", e.path().display());
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// What helix-get changed in the person's home, kept: on Hélix the data volume is written when a
/// program asks (fsync of a file or folder of it: V1, mejora 7), as dpkg keeps its database.
fn settle(me: &Me) {
    if let Ok(home) = std::fs::File::open(&me.home) {
        let _ = home.sync_all();
    }
}

/// `helix-get instalar <name>`: or why not. Rejected by the person, nothing of it stays; and what
/// stays, or what goes, is kept on the disk before it ends.
pub fn install(me: &Me, sources: &[Source], system_sources: &[bool], name: &str) -> Result<(), Fail> {
    let done = install_now(me, sources, system_sources, name);
    settle(me);
    done
}

/// `helix-get quitar <name>`, kept on the disk before it ends.
pub fn remove(me: &Me, name: &str) -> Result<(), Fail> {
    let done = remove_now(me, name);
    settle(me);
    done
}

fn install_now(me: &Me, sources: &[Source], system_sources: &[bool], name: &str) -> Result<(), Fail> {
    if me.installed().join(name).exists() {
        return Err(format!("{name} is installed already (helix-get lista)"));
    }
    clean_stale(me);
    let (signed, index) = indexes(me, sources)?;
    let mut have = system();
    let mine = installed(me);
    have.extend(mine.iter().map(Installed::have));
    let plan = resolve::plan(name, &index, &have)?;
    let chosen: Vec<&Package> = plan.install.iter().map(|&i| &index[i]).collect();
    for p in &chosen {
        let s = &sources[p.source];
        println!("helix-get: {} {} from {} ({} bytes)", p.name, p.version, s.name(), p.size);
    }
    if !plan.assumed.is_empty() {
        println!(
            "helix-get: taken as there, since only maintainer scripts need them and helix-get runs none: {}",
            plan.assumed.join(", ")
        );
    }
    // Every archive fetched and checked before anything is unpacked.
    let cache = me.cache()?;
    let mut debs = Vec::new();
    for p in &chosen {
        let file = cache.join("debs").join(p.filename.rsplit('/').next().unwrap_or("x.deb"));
        println!("helix-get: fetching {}", p.filename);
        let bytes = net::get(&sources[p.source].package_url(&p.filename))?;
        let got = sha(&bytes);
        if bytes.len() as u64 != p.size || got != p.sha256 {
            let _ = std::fs::remove_file(&file);
            return Err(format!(
                "{}: {} bytes with SHA-256 {got}, and the signed index says {} bytes with {}: not the package of the index; nothing is installed",
                p.filename,
                bytes.len(),
                p.size,
                p.sha256
            ));
        }
        std::fs::write(&file, &bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        debs.push(bytes);
    }
    println!("helix-get: every package's SHA-256 is the signed index's");
    let mut made = Made::default();
    let mut trees: Vec<PathBuf> = Vec::new();
    let undo = |trees: &[PathBuf], made: &Made| {
        for t in trees {
            let _ = std::fs::remove_dir_all(t);
        }
        made.undo();
    };
    let mut unpacked = Vec::new();
    for (p, deb) in chosen.iter().zip(&debs) {
        let tree = me.apps().join(&p.name);
        let step = made.dir(&tree).and_then(|_| {
            trees.push(tree.clone());
            unpack(deb, &tree)
        });
        match step {
            Ok((control, files, code))
                if control.field("Package") == p.name && control.field("Version") == p.version =>
            {
                unpacked.push((control, files, code));
            }
            Ok((control, ..)) => {
                undo(&trees, &made);
                return Err(format!(
                    "{}: its control says {} {}, not {} {} as the index",
                    p.filename,
                    control.field("Package"),
                    control.field("Version"),
                    p.name,
                    p.version
                ));
            }
            Err(e) => {
                undo(&trees, &made);
                return Err(format!("{}: {e}", p.filename));
            }
        }
    }
    // The proposal: every ELF file of every package, for the person to approve at once.
    let first = chosen[0];
    let mut text = format!(
        "package {} {}\nhelix-get instalar {name}, asked by {} (uid {})\n",
        first.name, first.version, me.name, me.uid
    );
    for (n, s) in sources.iter().enumerate() {
        if chosen.iter().any(|p| p.source == n) {
            let whose = if system_sources[n] { "a source of the system" } else { "not a source of the system" };
            text += &format!("from {} ({whose}), signed by key {} (gpgv: good)\n", s.name(), signed[n].key);
        }
    }
    for p in &chosen[1..] {
        text += &format!("with {} {}\n", p.name, p.version);
    }
    let mut ours = Vec::new();
    for (p, (_, _, code)) in chosen.iter().zip(&unpacked) {
        for (path, hash) in code {
            let full = me.apps().join(&p.name).join(path).display().to_string();
            text += &format!("file {} {full}\n", p.name);
            ours.push((full, hash.clone()));
        }
    }
    if ours.is_empty() {
        println!("helix-get: no program or library in it: nothing to approve");
    }
    let block = match channel::propose(&text) {
        Ok(b) => b,
        Err(e) => {
            undo(&trees, &made);
            return Err(e);
        }
    };
    let Some(id) = proposals::number(&block) else {
        undo(&trees, &made);
        return Err(format!("the kernel's answer is not a proposal: {block:?}"));
    };
    // What the kernel read is what helix-get wrote.
    for line in block.lines().filter_map(|l| l.strip_prefix("text file ")) {
        let mut w = line.splitn(4, ' ');
        let (_, _, hash, path) = (w.next(), w.next(), w.next().unwrap_or(""), w.next().unwrap_or(""));
        if !ours.iter().any(|(p, h)| p == path && h == hash) {
            undo(&trees, &made);
            return Err(format!(
                "the kernel read {path} with SHA-256 {hash}, not what helix-get unpacked: something changed it"
            ));
        }
    }
    println!(
        "helix-get: proposal {id}: {} {}, {} file(s) to run. Waiting for the person: Ctrl+Alt+H at the keyboard, \
         then A to approve it or R to reject it.",
        first.name,
        first.version,
        ours.len()
    );
    match channel::wait(id) {
        Ok(Decided::Approved) => {}
        Ok(Decided::Rejected) => {
            undo(&trees, &made);
            return Err(format!("the person rejected proposal {id}: nothing is installed, and nothing of it stays"));
        }
        Ok(other) => {
            undo(&trees, &made);
            return Err(format!("proposal {id}: {other:?}: nothing is installed"));
        }
        Err(e) => {
            undo(&trees, &made);
            return Err(e);
        }
    }
    // Approved: what is known of each, then their scripts.
    let installed_dir = me.installed();
    made.dir(&installed_dir)?;
    for (p, (control, files, _)) in chosen.iter().zip(&unpacked) {
        let text = state_text(control, p.name != name, &sources[p.source].name(), id, &[], files);
        std::fs::write(installed_dir.join(&p.name), text).map_err(|e| e.to_string())?;
    }
    let all = installed(me);
    let mut programs = Vec::new();
    for p in &chosen {
        let Some(i) = all.iter().find(|i| i.name() == p.name) else { continue };
        let w = wrappers(me, i, &all, &mut made)?;
        let text = state_text(&i.control, i.auto, &sources[p.source].name(), id, &w, &i.files);
        std::fs::write(installed_dir.join(&p.name), text).map_err(|e| e.to_string())?;
        programs.extend(w);
    }
    keep_made(me, &made)?;
    println!(
        "helix-get: installed {} {} for {}, approved by the person (proposal {id}){}",
        first.name,
        first.version,
        me.name,
        if programs.is_empty() {
            String::new()
        } else {
            format!("; its programs, in {}: {}", me.bin().display(), programs.join(" "))
        }
    );
    Ok(())
}

/// `helix-get quitar <name>`: it, its scripts, its approvals, and the dependencies that came with
/// it and nothing needs any more.
fn remove_now(me: &Me, name: &str) -> Result<(), Fail> {
    let all = installed(me);
    if !all.iter().any(|i| i.name() == name) {
        return Err(format!("{name} is not installed (helix-get lista)"));
    }
    let mut going: Vec<String> = vec![name.to_string()];
    loop {
        let staying: Vec<&Installed> = all.iter().filter(|i| !going.iter().any(|g| g == i.name())).collect();
        let orphan = staying.iter().find(|i| {
            i.auto
                && !staying.iter().any(|o| {
                    o.name() != i.name() && {
                        let fields = format!("{}, {}", o.control.field("Pre-Depends"), o.control.field("Depends"));
                        let h = i.have();
                        groups(&fields).into_iter().flatten().any(|w| w.met_by(&h.name, &h.version, &h.provides))
                    }
                })
        });
        match orphan {
            Some(i) => going.push(i.name().to_string()),
            None => break,
        }
    }
    for g in &going {
        let Some(i) = all.iter().find(|i| i.name() == g) else { continue };
        for w in &i.wrappers {
            let script = me.bin().join(w);
            if std::fs::read_to_string(&script).is_ok_and(|t| t.contains(&format!("\n# helix-get: {g} "))) {
                let _ = std::fs::remove_file(&script);
            }
        }
        let tree = me.apps().join(g);
        std::fs::remove_dir_all(&tree)
            .or_else(|e| if tree.exists() { Err(e) } else { Ok(()) })
            .map_err(|e| format!("{}: {e}", tree.display()))?;
        std::fs::remove_file(me.installed().join(g)).map_err(|e| e.to_string())?;
        let forgot =
            channel::propose(&format!("forget {g}\nhelix-get quitar {name}, asked by {} (uid {})\n", me.name, me.uid));
        match forgot {
            Ok(block) => {
                let said = block.lines().filter_map(|l| l.strip_prefix("text ")).collect::<Vec<_>>().join("; ");
                println!("helix-get: {g}: removed; the kernel: {said}");
            }
            Err(e) => println!("helix-get: {g}: removed, but its approvals could not be forgotten: {e}"),
        }
    }
    // The last one: the folders helix-get made go too, if they are empty.
    if installed(me).is_empty() {
        let file = me.state().join("made");
        let made =
            Made { dirs: std::fs::read_to_string(&file).unwrap_or_default().lines().map(PathBuf::from).collect() };
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(me.installed());
        let _ = std::fs::remove_dir(me.apps());
        made.undo();
    }
    println!("helix-get: removed {}", going.join(", "));
    Ok(())
}

/// `helix-get desempaquetar <deb> <folder>`: a package's files into a folder, as `dpkg-deb -x`.
pub fn unpack_to(deb: &Path, folder: &Path) -> Result<(), Fail> {
    let bytes = std::fs::read(deb).map_err(|e| format!("{}: {e}", deb.display()))?;
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let (control, files, code) = unpack(&bytes, folder)?;
    println!(
        "helix-get: {} {}: {} files, {} of them programs or libraries",
        control.field("Package"),
        control.field("Version"),
        files.len(),
        code.len()
    );
    Ok(())
}
