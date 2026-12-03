//! helix-install (docs/ampliacion.md, I1): installs Hélix from the running system to a disk.
//!
//! ```text
//! helix-install --list                                   the disks (/dev/helix/disks)
//! helix-install N --user NAME [--full-name TEXT] --password-stdin [--why TEXT]
//! helix-install --serve                                  the on-demand service `instalar` (fd 3)
//! helix-install --image FILE --size BYTES --system-image IMAGE --loader EFI --user NAME
//!               [--full-name TEXT] [--uid N] --password-stdin [--seed N] [--boot-file NAME=PATH ...]
//! helix-install --image FILE --size BYTES --system-image IMAGE --loader EFI --no-person [--seed N]
//! helix-install --check FILE [--system-image IMAGE] [--loader EFI]
//! helix-install --data-volume FILE --blocks N --user NAME --uid N --accounts FOLDER
//! ```
//!
//! On Hélix, it proposes `install N` (/dev/helix/proposals), waits for the person (Ctrl+Alt+H), and
//! once approved writes the disk through /dev/helix/disk/N, with the running system's sealed image
//! (/dev/helix/system) and its loader (/dev/helix/loader): its order and what it writes are in the
//! library (install.rs). It says where it is, a line each step (`I1 ...`), on its output, or on the
//! connection of the desktop's app (`--serve`). The password is read, hashed (PBKDF2) and dropped:
//! only its entry is written, and nothing logs it.
//!
//! `--image` does the same in a file, with no proposal: for the host's tests, or to make an
//! installed disk without booting. With `--no-person` its data volume has nobody: the image a
//! person boots (docs/nucleo.md, N14.1), whose first boot makes the first person (N14.2); with
//! `--seed` too, the same bytes every time. `--check` reads an installed disk with the library's own code.
//! `--data-volume` writes only a data volume of N blocks, with FOLDER's passwd, group and shadow,
//! for the host to set beside what kernel/helixfs.py makes of the same.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::process::exit;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use helix_install::install::{self, Disk, Person, Plan, SYSTEM_BOOT, Source};
use helix_install::{Fail, Seeded, check, hex, pbkdf2};

/// What the boot file that boots the installed system says.
const SYSTEM_BOOT_TEXT: &[u8] = b"installed\n";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("--list") => list(),
        Some("--serve") => serve(),
        Some("--image") => image(&args),
        Some("--check") => check_file(&args),
        Some("--data-volume") => data_volume(&args),
        Some(n) if n.parse::<usize>().is_ok() => from_terminal(&args),
        _ => {
            eprintln!(
                "usage: helix-install --list | N --user NAME [--full-name TEXT] --password-stdin [--why TEXT] | --serve | --image FILE ... | --check FILE"
            );
            2
        }
    };
    exit(code);
}

/// The value after `name` in `args`.
fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// One line of standard input: the password, without its new line.
fn password_from_stdin() -> Result<String, Fail> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| format!("cannot read the password: {e}"))?;
    let password = line.trim_end_matches(['\n', '\r']).to_string();
    line.clear();
    if password.is_empty() {
        return Err("an empty password".into());
    }
    Ok(password)
}

/// `n` random bytes: /dev/urandom (Hélix's, the getrandom of its personality).
fn random(out: &mut [u8]) -> Result<(), Fail> {
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(out)).map_err(|e| format!("no random bytes: {e}"))
}

fn today() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400)
}

/// A disk of /dev/helix/disks: (its size in bytes, its role, what it has, its model).
fn disk_of(n: usize) -> Result<(u64, String, String, String), Fail> {
    let listed = fs::read_to_string("/dev/helix/disks").map_err(|e| format!("cannot read /dev/helix/disks: {e}"))?;
    for line in listed.lines() {
        let mut fields = line.splitn(5, ' ');
        if fields.next().and_then(|f| f.parse::<usize>().ok()) != Some(n) {
            continue;
        }
        let role = fields.next().unwrap_or("").to_string();
        let bytes = fields.next().and_then(|b| b.parse().ok()).unwrap_or(0);
        let found = fields.next().unwrap_or("").to_string();
        let model = fields.next().unwrap_or("").to_string();
        return Ok((bytes, role, found, model));
    }
    Err(format!("there is no disk {n}"))
}

fn list() -> i32 {
    match fs::read_to_string("/dev/helix/disks") {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(e) => {
            eprintln!("helix-install: cannot read /dev/helix/disks: {e}");
            1
        }
    }
}

/// How an installation ended for whoever asked: done, rejected by the person, or an error.
enum Ended {
    Done,
    Rejected,
    Failed(Fail),
}

fn from_terminal(args: &[String]) -> i32 {
    let n: usize = args[0].parse().unwrap_or(usize::MAX);
    let mut say = |line: &str| {
        println!("{line}");
        let _ = std::io::stdout().flush();
    };
    let (Some(user), true) = (opt(args, "--user"), has(args, "--password-stdin")) else {
        say("I1 error usage: helix-install N --user NAME [--full-name TEXT] --password-stdin [--why TEXT]");
        return 2;
    };
    let password = match password_from_stdin() {
        Ok(p) => p,
        Err(e) => {
            say(&format!("I1 error {e}"));
            return 1;
        }
    };
    let full_name = opt(args, "--full-name").unwrap_or_else(|| user.clone());
    let why = opt(args, "--why").unwrap_or_else(|| format!("install Helix for {user}"));
    match install_on(n, &user, &full_name, password, &why, &mut say) {
        Ended::Done => 0,
        Ended::Rejected => 1,
        Ended::Failed(e) => {
            say(&format!("I1 error {e}"));
            1
        }
    }
}

/// The installation on Hélix: disk `n`, for `user`, with `password` (dropped once hashed).
fn install_on(n: usize, user: &str, full_name: &str, password: String, why: &str, say: &mut dyn FnMut(&str)) -> Ended {
    match prepare_and_install(n, user, full_name, password, why, say) {
        Ok(true) => {
            say("I1 done");
            Ended::Done
        }
        Ok(false) => {
            say("I1 rejected");
            Ended::Rejected
        }
        Err(e) => Ended::Failed(e),
    }
}

/// Ok(false): the person rejected it.
fn prepare_and_install(
    n: usize,
    user: &str,
    full_name: &str,
    password: String,
    why: &str,
    say: &mut dyn FnMut(&str),
) -> Result<bool, Fail> {
    let (bytes, role, found, model) = disk_of(n)?;
    say(&format!("I1 disk {n} {bytes} {found} {model}"));
    if role != "free" {
        return Err(format!("disk {n} is the running system's ({role})"));
    }
    if !install::valid_user(user) {
        return Err(format!("{user:?}: a name is [a-z_][a-z0-9_-]*, 32 letters at most"));
    }
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let group = fs::read_to_string("/etc/group").unwrap_or_default();
    if install::has_user(&passwd, user) {
        return Err(format!("{user} is an account of the system already"));
    }
    let uid = install::free_uid(&passwd, &group);
    // The password's entry, now; the password goes.
    let mut salt = [0u8; pbkdf2::SALT];
    random(&mut salt)?;
    let mut password = password.into_bytes();
    let entry = pbkdf2::entry(&password, &salt);
    password.fill(0);
    let mut randomness = [0u8; 68];
    random(&mut randomness)?;
    // The person decides. (Whether it all fits is known once approved: only then may this process
    // read the system's image, and its size; nothing is written before.)
    let id = propose(n, why)?;
    say(&format!("I1 proposal {id} pending"));
    match decision(id)? {
        Decision::Approved => say("I1 approved"),
        Decision::Rejected => return Ok(false),
        Decision::Failed(why) => return Err(format!("the proposal failed: {why}")),
    }
    let mut disk = Device(
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!("/dev/helix/disk/{n}"))
            .map_err(|e| format!("cannot open disk {n}: {e}"))?,
    );
    let mut system =
        DeviceSource(File::open("/dev/helix/system").map_err(|e| format!("cannot open the system's image: {e}"))?);
    let loader = fs::read("/dev/helix/loader").map_err(|e| format!("cannot read the loader: {e}"))?;
    let mut head = vec![0u8; 8192];
    let got = system.read_at(0, &mut head)?;
    let image_bytes = install::image_bytes(&head[..got])?;
    let plan = Plan {
        disk_bytes: bytes,
        image_bytes,
        loader: &loader,
        boot_files: vec![(SYSTEM_BOOT.to_string(), SYSTEM_BOOT_TEXT.to_vec())],
        person: Some(Person { user: user.into(), full_name: full_name.into(), uid, entry, day: today() }),
        random: randomness,
    };
    let done = install::install(&plan, &mut disk, &mut system, say)?;
    say(&format!("I1 image {} {}", image_bytes, hex(&done.image_sha256)));
    Ok(true)
}

/// Proposes `install n` (P1's channel): the proposal's number, as the kernel kept it.
fn propose(n: usize, why: &str) -> Result<u32, Fail> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/helix/proposals")
        .map_err(|e| format!("cannot propose: {e}"))?;
    let why = why.replace('\n', " ");
    f.write_all(format!("install {n}\n{why}\n").as_bytes())
        .map_err(|e| format!("the kernel did not take the proposal: {e}"))?;
    let mut kept = String::new();
    f.read_to_string(&mut kept).map_err(|e| format!("cannot read the proposal back: {e}"))?;
    kept.lines()
        .find_map(|l| l.strip_prefix("proposal ")?.split(' ').next()?.parse().ok())
        .ok_or_else(|| format!("the kernel kept no proposal: {kept:?}"))
}

enum Decision {
    Approved,
    Rejected,
    Failed(String),
}

/// Waits for the person to decide proposal `id`, reading /dev/helix/proposals every second.
fn decision(id: u32) -> Result<Decision, Fail> {
    let head = format!("proposal {id} ");
    loop {
        let listed =
            fs::read_to_string("/dev/helix/proposals").map_err(|e| format!("cannot read the proposals: {e}"))?;
        if let Some(line) = listed.lines().find(|l| l.starts_with(&head)) {
            // "proposal ID install N STATE..."
            let state: Vec<&str> = line.splitn(5, ' ').collect();
            match state.get(4).copied().unwrap_or("") {
                "pending" => {}
                "approved" => return Ok(Decision::Approved),
                "rejected" => return Ok(Decision::Rejected),
                other => return Ok(Decision::Failed(other.trim_start_matches("failed: ").to_string())),
            }
        } else {
            return Err(format!("proposal {id} is not there"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

// --- Hélix's devices ------------------------------------------------------------------------------

/// /dev/helix/disk/N: pread and pwrite (CHUNK at most, multiples of 512), and fsync (FLUSH).
struct Device(File);

impl Disk for Device {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail> {
        positioned::read_exact_at(&self.0, out, offset).map_err(|e| format!("cannot read the disk at {offset}: {e}"))
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
        positioned::write_all_at(&self.0, data, offset).map_err(|e| format!("cannot write the disk at {offset}: {e}"))
    }
    fn flush(&mut self) -> Result<(), Fail> {
        self.0.sync_all().map_err(|e| format!("the disk did not flush: {e}"))
    }
}

/// /dev/helix/system: pread (CHUNK at most, multiples of 4096).
struct DeviceSource(File);

impl Source for DeviceSource {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize, Fail> {
        let mut done = 0;
        while done < out.len() {
            let n = positioned::read_at(&self.0, &mut out[done..], offset + done as u64)
                .map_err(|e| format!("cannot read the system's image at {offset}: {e}"))?;
            if n == 0 {
                break;
            }
            done += n;
        }
        Ok(done)
    }
}

/// pread and pwrite where the host has them (Linux, and so Hélix); elsewhere, seek and read.
mod positioned {
    use std::fs::File;
    use std::io;

    #[cfg(unix)]
    pub fn read_at(f: &File, out: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(f, out, offset)
    }
    #[cfg(unix)]
    pub fn read_exact_at(f: &File, out: &mut [u8], offset: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(f, out, offset)
    }
    #[cfg(unix)]
    pub fn write_all_at(f: &File, data: &[u8], offset: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(f, data, offset)
    }

    #[cfg(not(unix))]
    pub fn read_at(f: &File, out: &mut [u8], offset: u64) -> io::Result<usize> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = f;
        f.seek(SeekFrom::Start(offset))?;
        f.read(out)
    }
    #[cfg(not(unix))]
    pub fn read_exact_at(f: &File, out: &mut [u8], offset: u64) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = f;
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(out)
    }
    #[cfg(not(unix))]
    pub fn write_all_at(f: &File, data: &[u8], offset: u64) -> io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = f;
        f.seek(SeekFrom::Start(offset))?;
        f.write_all(data)
    }
}

// --- The desktop's service ------------------------------------------------------------------------

/// The on-demand service `instalar` (kernel/services.d/instalar): helix-launch hands it its socket
/// as systemd does (LISTEN_FDS=1, descriptor 3). Each connection asks one thing, a line each and
/// an empty line at the end: `list`; or `install N`, `user NAME`, `name FULL NAME`, `password
/// PASSWORD`. It answers with the lines of `--list`, or those of an installation; then closes.
#[cfg(unix)]
fn serve() -> i32 {
    use std::io::BufReader;
    use std::net::TcpListener;
    use std::os::fd::FromRawFd;
    if std::env::var("LISTEN_FDS").ok().as_deref() != Some("1") {
        eprintln!("helix-install: --serve is started by helix-launch, with its socket (LISTEN_FDS=1)");
        return 2;
    }
    let listener = unsafe { TcpListener::from_raw_fd(3) };
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let Ok(mut out) = stream.try_clone() else { continue };
        let mut fields: Vec<(String, String)> = Vec::new();
        let mut reader = BufReader::new(stream);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                break;
            }
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            fields.push((key.to_string(), value.to_string()));
        }
        let field = |k: &str| fields.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        let mut say = |line: &str| {
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
            println!("{line}"); // to its log (/tmp/helix/log/instalar.log); never the password
        };
        if field("list").is_some() {
            match fs::read_to_string("/dev/helix/disks") {
                Ok(text) => text.lines().for_each(|l| say(&format!("I1 listed {l}"))),
                Err(e) => say(&format!("I1 error cannot read /dev/helix/disks: {e}")),
            }
            continue;
        }
        let (Some(n), Some(user), Some(password)) =
            (field("install").and_then(|n| n.trim().parse::<usize>().ok()), field("user"), field("password"))
        else {
            say("I1 error a request is `install N`, `user NAME`, `name FULL NAME` and `password PASSWORD`");
            continue;
        };
        let full_name = field("name").filter(|n| !n.trim().is_empty()).unwrap_or_else(|| user.clone());
        // The request's own copy of the password goes now; install_on drops its own once hashed.
        for (k, v) in fields.iter_mut() {
            if k == "password" {
                // Only zeros are written over the string: it stays valid UTF-8.
                unsafe { v.as_bytes_mut().fill(0) }
            }
        }
        if let Ended::Failed(e) = install_on(n, &user, &full_name, password, "Install Helix from the desktop", &mut say)
        {
            say(&format!("I1 error {e}"));
        }
    }
    0
}

#[cfg(not(unix))]
fn serve() -> i32 {
    eprintln!("helix-install: --serve runs on Hélix");
    2
}

// --- The host: an installed disk in a file, and its check -----------------------------------------

/// An image file as a disk.
struct ImageFile(File);

impl Disk for ImageFile {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail> {
        self.0.seek(SeekFrom::Start(offset)).and_then(|_| self.0.read_exact(out)).map_err(|e| e.to_string())
    }
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
        self.0.seek(SeekFrom::Start(offset)).and_then(|_| self.0.write_all(data)).map_err(|e| e.to_string())
    }
    fn flush(&mut self) -> Result<(), Fail> {
        self.0.sync_all().map_err(|e| e.to_string())
    }
}

struct ImageSource(File);

impl Source for ImageSource {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize, Fail> {
        self.0.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        let mut done = 0;
        while done < out.len() {
            let n = self.0.read(&mut out[done..]).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            done += n;
        }
        Ok(done)
    }
}

fn image(args: &[String]) -> i32 {
    match make_image(args) {
        Ok(()) => 0,
        Err(e) => {
            println!("I1 error {e}");
            1
        }
    }
}

fn make_image(args: &[String]) -> Result<(), Fail> {
    let need = |name: &str| opt(args, name).ok_or_else(|| format!("{name} is needed"));
    let path = need("--image")?;
    let size: u64 = need("--size")?.parse().map_err(|_| "--size is a number of bytes")?;
    let mut randomness = [0u8; 68 + pbkdf2::SALT];
    match opt(args, "--seed") {
        Some(seed) => Seeded(seed.parse::<u64>().map_err(|_| "--seed is a number")?.max(1)).fill(&mut randomness),
        None => random(&mut randomness)?,
    }
    let person = if has(args, "--no-person") {
        None
    } else {
        let user = need("--user")?;
        if !install::valid_user(&user) {
            return Err(format!("{user:?}: a name is [a-z_][a-z0-9_-]*, 32 letters at most"));
        }
        let full_name = opt(args, "--full-name").unwrap_or_else(|| user.clone());
        let uid: u32 = opt(args, "--uid").map_or(Ok(1002), |u| u.parse()).map_err(|_| "--uid is a number")?;
        if !has(args, "--password-stdin") {
            return Err("--password-stdin is needed".into());
        }
        let password = password_from_stdin()?;
        let salt: [u8; pbkdf2::SALT] = randomness[68..].try_into().unwrap();
        let entry = pbkdf2::entry(password.as_bytes(), &salt);
        Some(Person { user, full_name, uid, entry, day: today() })
    };
    let loader = fs::read(need("--loader")?).map_err(|e| format!("the loader: {e}"))?;
    let mut boot_files = vec![(SYSTEM_BOOT.to_string(), SYSTEM_BOOT_TEXT.to_vec())];
    for (i, a) in args.iter().enumerate() {
        if a == "--boot-file"
            && let Some((name, from)) = args.get(i + 1).and_then(|s| s.split_once('='))
        {
            boot_files.push((name.to_string(), fs::read(from).map_err(|e| format!("{from}: {e}"))?));
        }
    }
    let mut source = ImageSource(File::open(need("--system-image")?).map_err(|e| format!("the system's image: {e}"))?);
    let mut head = vec![0u8; 8192];
    let got = source.read_at(0, &mut head)?;
    let image_bytes = install::image_bytes(&head[..got])?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .map_err(|e| format!("{path}: {e}"))?;
    file.set_len(size).map_err(|e| format!("{path}: {e}"))?;
    let plan = Plan {
        disk_bytes: size,
        image_bytes,
        loader: &loader,
        boot_files,
        person,
        random: randomness[..68].try_into().unwrap(),
    };
    let mut say = |line: &str| println!("{line}");
    let done = install::install(&plan, &mut ImageFile(file), &mut source, &mut say)?;
    println!("I1 image {image_bytes} {}", hex(&done.image_sha256));
    println!("I1 done");
    Ok(())
}

fn check_file(args: &[String]) -> i32 {
    let Some(path) = args.get(1) else {
        eprintln!("usage: helix-install --check FILE [--system-image IMAGE] [--loader EFI]");
        return 2;
    };
    let run = || -> Result<(), Fail> {
        let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
        let bytes = file.metadata().map_err(|e| e.to_string())?.len();
        let found = check::check(&mut ImageFile(file), bytes)?;
        println!(
            "I1 check: {} sectors; ESP at {} ({} sectors), system at {} ({}), data at {} ({})",
            found.sectors, found.esp.0, found.esp.1, found.system.0, found.system.1, found.data.0, found.data.1
        );
        for (name, size) in &found.esp_files {
            println!("I1 check: ESP file {name} {size}");
        }
        println!("I1 check: loader SHA-256 {}", hex(&found.loader_sha256));
        println!("I1 check: system image {} bytes, SHA-256 {}", found.image_bytes, hex(&found.image_sha256));
        println!("I1 check: data volume {} blocks, {} inodes", found.data_blocks, found.data_inodes);
        let file_sha = |p: &str| -> Result<[u8; 32], Fail> {
            let mut f = File::open(p).map_err(|e| format!("{p}: {e}"))?;
            let mut sha = helix_install::sha256::Sha256::new();
            let mut buffer = vec![0u8; 1 << 20];
            loop {
                let n = f.read(&mut buffer).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                sha.update(&buffer[..n]);
            }
            Ok(sha.finish())
        };
        if let Some(image) = opt(args, "--system-image") {
            if file_sha(&image)? != found.image_sha256 {
                return Err(format!("the system's partition is not {image}, byte for byte"));
            }
            println!("I1 check: the system's partition is {image}, byte for byte");
        }
        if let Some(loader) = opt(args, "--loader") {
            if file_sha(&loader)? != found.loader_sha256 {
                return Err(format!("the ESP's loader is not {loader}"));
            }
            println!("I1 check: the ESP's loader is {loader}");
        }
        Ok(())
    };
    match run() {
        Ok(()) => {
            println!("I1 check: good");
            0
        }
        Err(e) => {
            println!("I1 check: BAD: {e}");
            1
        }
    }
}

/// Only a data volume, of `--blocks` blocks, in a file: for the host to set beside helixfs.py's.
fn data_volume(args: &[String]) -> i32 {
    let run = || -> Result<(), Fail> {
        let need = |name: &str| opt(args, name).ok_or_else(|| format!("{name} is needed"));
        let path = need("--data-volume")?;
        let blocks: u64 = need("--blocks")?.parse().map_err(|_| "--blocks is a number")?;
        let uid: u32 = need("--uid")?.parse().map_err(|_| "--uid is a number")?;
        let folder = need("--accounts")?;
        let read = |name: &str| fs::read(format!("{folder}/{name}")).map_err(|e| format!("{folder}/{name}: {e}"));
        let volume = helix_install::helixfs::data_volume(
            &need("--user")?,
            uid,
            &read("passwd")?,
            &read("group")?,
            &read("shadow")?,
            blocks,
        )?;
        let mut file = ImageFile(File::create(&path).map_err(|e| format!("{path}: {e}"))?);
        file.0.set_len(blocks * helix_install::helixfs::BLOCK).map_err(|e| e.to_string())?;
        for (block, bytes) in &volume.regions {
            file.write_at(block * helix_install::helixfs::BLOCK, bytes)?;
        }
        println!(
            "I1 data volume: {blocks} blocks, {} used, {} inodes, table SHA-256 {}",
            volume.used,
            volume.inodes,
            hex(&volume.table_sha256)
        );
        Ok(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            println!("I1 error {e}");
            1
        }
    }
}
