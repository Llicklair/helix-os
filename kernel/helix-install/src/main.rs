//! helix-install (docs/ampliacion.md, I1): installs Hélix from the running system to a disk.
//!
//! ```text
//! helix-install --list                                   the disks (/dev/helix/disks)
//! helix-install N --user NAME [--full-name TEXT] --password-stdin [--why TEXT]
//! helix-install --serve                                  the on-demand service `instalar` (fd 3)
//! helix-install --image FILE --size BYTES --system-image IMAGE --loader EFI --kernel ELF --release N
//!               --user NAME [--full-name TEXT] [--uid N] --password-stdin [--seed N] [--boot-file NAME=PATH ...]
//! helix-install --image FILE --size BYTES --system-image IMAGE --loader EFI --kernel ELF --release N
//!               --no-person [--seed N]
//! helix-install --check FILE [--system-image IMAGE] [--loader EFI]
//! helix-install --update N [--why TEXT]                  (helix-update) N19: update from disk N
//! helix-install --make-update FILE --release N --kernel ELF --system-image IMAGE   its disk
//!               [--sign KEY --update-key PEM]      N20: its header signed (openssl), and checked
//! helix-install --apply-update DISK UPDATE [--update-key PEM] [--db-cert CRT]   the same update,
//!               onto an installed disk's image on the host, into the slot the good one is not
//!               (N19's development boots; N20: with those keys, as a system that has them)
//! helix-install --sign-kernel ELF --key KEY --cert CRT --out FILE   N20: a signed kernel (openssl),
//!               checked against the certificate
//! helix-install --rescue                                 N21: the rescue (the kernel runs it)
//! helix-install --data-volume FILE --blocks N --user NAME --uid N --accounts FOLDER
//! ```
//!
//! On Hélix, it proposes `install N` (/dev/helix/proposals), waits for the person (Ctrl+Alt+H), and
//! once approved writes the disk through /dev/helix/disk/N, with the running system's sealed image
//! (/dev/helix/system), its loader (/dev/helix/loader), its kernel for slot A (/dev/helix/kernel, and
//! its release in /etc/helix/release: docs/nucleo.md, N19): its order and what it writes are in the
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
//!
//! N20: `--sign-kernel` and `--make-update --sign` run on the machine that builds Hélix, where the
//! person's private keys are: openssl signs (`openssl dgst -sha256 -sign`), and Hélix's code only
//! checks what it made, with the public half. On Hélix, helix-update trusts an update by the keys on
//! the sealed disk (/etc/helix/keys: update.pem and db.crt, update.rs's Keys).

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::process::exit;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use helix_install::install::{self, Disk, Person, Plan, SYSTEM_BOOT, Source};
use helix_install::{Fail, Seeded, check, hex, pbkdf2, update};

/// What the boot file that boots the installed system says.
const SYSTEM_BOOT_TEXT: &[u8] = b"installed\n";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // N19: run as helix-update (a link to this program), it is `--update`.
    let name = std::env::args().next().unwrap_or_default();
    if name.rsplit('/').next() == Some("helix-update") && args.first().map(String::as_str) != Some("--update") {
        args.insert(0, "--update".to_string());
    }
    let code = match args.first().map(String::as_str) {
        Some("--list") => list(),
        Some("--serve") => serve(),
        Some("--image") => image(&args),
        Some("--check") => check_file(&args),
        Some("--data-volume") => data_volume(&args),
        Some("--update") => update_from(&args),
        Some("--make-update") => make_update(&args),
        Some("--apply-update") => apply_update(&args),
        Some("--sign-kernel") => sign_kernel(&args),
        Some("--rescue") => rescue(),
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

// --- N19: helix-update -----------------------------------------------------------------------------

/// `--update N`: proposes `update N`, waits for the person, and once approved applies the update on
/// disk N to the slot not in use (update.rs). Says each step, a line each; 0 if it was written.
fn update_from(args: &[String]) -> i32 {
    let mut say = |line: &str| println!("{line}");
    match try_update(args, &mut say) {
        Ok(Some(release)) => {
            println!("helix-update: done: version {release} boots next, on trial");
            0
        }
        Ok(None) => {
            println!("helix-update: the person rejected it: nothing written");
            1
        }
        Err(e) => {
            println!("helix-update: {e}");
            1
        }
    }
}

fn try_update(args: &[String], say: &mut dyn FnMut(&str)) -> Result<Option<u64>, Fail> {
    let n: usize = args.get(1).and_then(|n| n.parse().ok()).ok_or("--update N: the disk the update is on")?;
    let why = opt(args, "--why").unwrap_or_else(|| "A newer version of Helix, from a disk".to_string());
    let slots = fs::read_to_string("/dev/helix/slots").map_err(|e| format!("cannot read the slots: {e}"))?;
    let field = |name: &str| slots.lines().find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()));
    let booted = field("booted ").filter(|b| b == "A" || b == "B").ok_or("this system does not run from a slot")?;
    let number = |name: &str| field(name).and_then(|v| v.parse::<u64>().ok());
    let running = update::Running {
        release: number(if booted == "A" { "version-a " } else { "version-b " }).unwrap_or(0),
        into: field("into ").and_then(|v| v.chars().next()).unwrap_or('?'),
        slot_bytes: number("slot-bytes ").ok_or("the slots say no room")?,
        kernel_room: number("kernel-room ").ok_or("the slots say no room for a kernel")?,
        at_least: false,
    };
    // N20: what this system trusts an update by, read before asking the person anything.
    let keys = keys_from(Some(SYSTEM_UPDATE_KEY), Some(SYSTEM_DB_CERT), false)?;
    // The disks the kernel knows (it takes the proposal only of a free one it has listed): disk N's
    // line, said.
    let disks = fs::read_to_string("/dev/helix/disks").map_err(|e| format!("cannot list the disks: {e}"))?;
    let line = disks
        .lines()
        .find(|l| l.split_whitespace().next() == Some(&n.to_string()))
        .ok_or_else(|| format!("there is no disk {n}"))?;
    if line.split_whitespace().nth(1) != Some("free") {
        return Err(format!("disk {n} is not a free disk: {line}"));
    }
    say(&format!("helix-update: disk {n}: {line}"));
    say(&format!("helix-update: version {} runs from slot {booted}; asking the person", running.release));
    let id = propose_kind("update", n, &why)?;
    say(&format!("helix-update: proposal {id} pending"));
    match decision(id)? {
        Decision::Approved => say("helix-update: approved"),
        Decision::Rejected => return Ok(None),
        Decision::Failed(why) => return Err(format!("the proposal failed: {why}")),
    }
    let mut disk =
        Device(File::open(format!("/dev/helix/disk/{n}")).map_err(|e| format!("cannot open disk {n}: {e}"))?);
    let open = |path: &str| {
        OpenOptions::new().read(true).write(true).open(path).map_err(|e| format!("cannot open {path}: {e}"))
    };
    let mut slot = SlotDevices {
        image: open("/dev/helix/slot")?,
        kernel: open("/dev/helix/slot-kernel")?,
        state: OpenOptions::new()
            .write(true)
            .open("/dev/helix/slots")
            .map_err(|e| format!("cannot open the slots: {e}"))?,
    };
    update::apply(&mut disk, &running, &keys, &mut slot, say).map(Some)
}

/// N20: where the sealed disk has the person's public keys (kernel/sign.sh puts them there).
const SYSTEM_UPDATE_KEY: &str = helix_install::rescue::UPDATE_KEY;
const SYSTEM_DB_CERT: &str = helix_install::rescue::DB_CERT;

/// N21: this program, for the boot partition (\HELIX\PROGRAMS\helix-install): the rescue's, which the
/// kernel runs only if it is the one it was built with (its SHA-256).
fn rescue_program() -> Result<(String, Vec<u8>), Fail> {
    let path = std::env::current_exe().map_err(|e| format!("where this program is: {e}"))?;
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(("helix-install".to_string(), bytes))
}

/// N21: `--rescue`, which the kernel runs when no slot can boot (helix-kernel/src/rescue.rs). It says
/// what each slot has, finds an update disk that can go in, and once the person approves it, writes
/// it into a slot as helix-update would: exit 0 then, and the kernel restarts into it. Every line it
/// writes goes to the screen.
fn rescue() -> i32 {
    let mut say = |line: &str| println!("{line}");
    match try_rescue(&mut say) {
        Ok(Some(release)) => {
            say(&format!("rescue: version {release} written: the machine restarts into it"));
            0
        }
        Ok(None) => 1,
        Err(e) => {
            say(&format!("rescue: {e}"));
            1
        }
    }
}

fn try_rescue(say: &mut dyn FnMut(&str)) -> Result<Option<u64>, Fail> {
    use helix_install::rescue::{self as r, Slot};
    use helix_install::sealed;
    let text = fs::read_to_string("/dev/helix/slots").map_err(|e| format!("cannot read the slots: {e}"))?;
    let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name).map(|v| v.trim().to_string()));
    let number = |name: &str| field(name).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    if field("rescue ").as_deref() != Some("yes") {
        return Err("this is not the rescue: the kernel did not start it".into());
    }
    say("rescue: no slot has a try left, or a kernel the loader could start. What each slot has:");
    let open = |path: &str| File::open(path).map_err(|e| format!("cannot open {path}: {e}"));
    let mut slots = Vec::new();
    for (i, l) in ['a', 'b'].into_iter().enumerate() {
        let letter = helix_install::slots::letter(i as u8);
        let version = number(&format!("version-{l} "));
        let signed = match field(&format!("kernel-{l} ")).as_deref() {
            Some("signed") => Some(true),
            Some("refused") => Some(false),
            _ => None,
        };
        let mut slot = Slot {
            letter,
            version,
            tries: number(&format!("tries-{l} ")) as u8,
            well: number(&format!("well-{l} ")),
            signed,
            seal: None,
            verdict: None,
        };
        let bytes = number(&format!("kernel-bytes-{l} "));
        if version > 0 && bytes > 0 {
            let mut kernel = vec![0u8; bytes.div_ceil(512) as usize * 512];
            Device(open(&format!("/dev/helix/kernel-{l}"))?).read_at(0, &mut kernel)?;
            kernel.truncate(bytes as usize);
            slot.seal = sealed::seal_of_kernel(&kernel);
            if let Some(Some(seal)) = slot.seal {
                say(&format!("rescue: reading slot {letter} whole, against the seal its kernel carries..."));
                let mut image = Device(open(&format!("/dev/helix/slot-{l}"))?);
                slot.verdict = Some(sealed::check(&mut |at, out| image.read_at(at, out), &seal)?);
            }
        }
        for line in slot.said() {
            say(&format!("rescue: {line}"));
        }
        slots.push(slot);
    }
    let slots: [Slot; 2] = slots.try_into().map_err(|_| "two slots")?;
    // The keys the installed system trusted: from a slot whose seal counts.
    let mut keys = None;
    for (i, slot) in slots.iter().enumerate() {
        let Some(Some(seal)) = slot.seal.filter(|_| slot.trusted()) else { continue };
        let l = ['a', 'b'][i];
        let mut image = Device(open(&format!("/dev/helix/slot-{l}"))?);
        let mut read = |at: u64, out: &mut [u8]| image.read_at(at, out);
        let update = sealed::read_file(&mut read, &seal, r::UPDATE_KEY)?.ok();
        let db = sealed::read_file(&mut read, &seal, r::DB_CERT)?.ok();
        if update.is_some() || db.is_some() || keys.is_none() {
            keys = Some((update::Keys::from_pem(update.as_deref(), db.as_deref())?, slot.letter));
        }
        if update.is_some() {
            break;
        }
    }
    let secure = slots.iter().any(|s| s.signed.is_some());
    let keys = match keys {
        Some((keys, from)) if keys.update.is_some() => {
            say(&format!("rescue: updates are checked with the person's keys, as slot {from} has them"));
            keys
        }
        _ if secure => {
            return Err("no slot has the person's keys whole, and Secure Boot is on: no update can be checked".into());
        }
        Some((keys, _)) => {
            say("rescue: this system has no update key: updates are checked by their SHA-256s only");
            keys
        }
        None => update::Keys::default(),
    };
    // Where to write, and from which disk.
    let into = r::target(&slots);
    let newest = slots[0].version.max(slots[1].version);
    let disks = fs::read_to_string("/dev/helix/disks").map_err(|e| format!("cannot list the disks: {e}"))?;
    let mut offer: Option<(usize, u64)> = None;
    for line in disks.lines() {
        let mut w = line.split_whitespace();
        let (Some(n), Some("free")) = (w.next().and_then(|n| n.parse::<usize>().ok()), w.next()) else { continue };
        let mut head = vec![0u8; update::HEADER];
        let judged = Device(open(&format!("/dev/helix/disk/{n}"))?)
            .read_at(0, &mut head)
            .and_then(|_| r::judge(&head, &keys, newest));
        match judged {
            Ok(release) => {
                say(&format!("rescue: disk {n}: version {release}, which can go into slot {}", slots[into].letter));
                if offer.is_none_or(|(_, best)| release > best) {
                    offer = Some((n, release));
                }
            }
            Err(why) => say(&format!("rescue: disk {n}: not an update that can go in: {why}")),
        }
    }
    let Some((n, release)) = offer else {
        say("rescue: no update disk that can go in: connect one, and restart the machine");
        return Ok(None);
    };
    OpenOptions::new()
        .write(true)
        .open("/dev/helix/slots")
        .and_then(|mut f| f.write_all(format!("into {}\n", slots[into].letter).as_bytes()))
        .map_err(|e| format!("the kernel did not take the slot to write: {e}"))?;
    let why = format!("The rescue: version {release} from disk {n}, into slot {}", slots[into].letter);
    let id = propose_kind("update", n, &why)?;
    say(&format!(
        "rescue: to write version {release} into slot {}, approve proposal {id} in the person's console (Ctrl+Alt+H)",
        slots[into].letter
    ));
    match decision(id)? {
        Decision::Approved => say("rescue: approved"),
        Decision::Rejected => {
            say("rescue: the person did not approve it: nothing written");
            return Ok(None);
        }
        Decision::Failed(why) => return Err(format!("the proposal failed: {why}")),
    }
    let running = update::Running {
        release: newest,
        into: slots[into].letter,
        slot_bytes: number(&format!("slot-bytes-{} ", ['a', 'b'][into])),
        kernel_room: helix_install::slots::KERNEL_SECTORS * 512,
        at_least: true,
    };
    let mut disk =
        Device(File::open(format!("/dev/helix/disk/{n}")).map_err(|e| format!("cannot open disk {n}: {e}"))?);
    let rw = |path: &str| {
        OpenOptions::new().read(true).write(true).open(path).map_err(|e| format!("cannot open {path}: {e}"))
    };
    let mut slot = SlotDevices {
        image: rw("/dev/helix/slot")?,
        kernel: rw("/dev/helix/slot-kernel")?,
        state: OpenOptions::new()
            .write(true)
            .open("/dev/helix/slots")
            .map_err(|e| format!("cannot open the slots: {e}"))?,
    };
    update::apply(&mut disk, &running, &keys, &mut slot, say).map(Some)
}

/// N20: the keys of these files (update.rs's Keys). A file that is not there is no key, unless
/// `needed`: a system built without keys has none.
fn keys_from(update_key: Option<&str>, db_cert: Option<&str>, needed: bool) -> Result<update::Keys, Fail> {
    let read = |path: Option<&str>| -> Result<Option<Vec<u8>>, Fail> {
        let Some(path) = path else { return Ok(None) };
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !needed => Ok(None),
            Err(e) => Err(format!("{path}: {e}")),
        }
    };
    update::Keys::from_pem(read(update_key)?.as_deref(), read(db_cert)?.as_deref())
}

/// N20, on the machine that builds Hélix: the signature of `data` with the private key in the file
/// `key` (PKCS #1 v1.5, SHA-256), by openssl: Hélix's own code never reads a private key.
fn openssl_sign(key: &str, data: &[u8]) -> Result<Vec<u8>, Fail> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("openssl")
        .args(["dgst", "-sha256", "-sign", key])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("openssl: {e}"))?;
    // openssl reads all of it before it writes the signature: nothing waits on the other end.
    child.stdin.take().ok_or("openssl's input")?.write_all(data).map_err(|e| format!("openssl's input: {e}"))?;
    let out = child.wait_with_output().map_err(|e| format!("openssl: {e}"))?;
    if !out.status.success() {
        return Err(format!("openssl did not sign with {key}: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// `--sign-kernel ELF --key KEY --cert CRT --out FILE`: the kernel signed with db's private key
/// (helix-sign's signed kernel), and checked against db's certificate before it is written.
fn sign_kernel(args: &[String]) -> i32 {
    let made = (|| -> Result<String, Fail> {
        let need = |name: &str| opt(args, name).ok_or_else(|| format!("{name} is needed"));
        let elf_path = args.get(1).ok_or("--sign-kernel ELF")?;
        let (key, cert, out) = (need("--key")?, need("--cert")?, need("--out")?);
        let elf = fs::read(elf_path).map_err(|e| format!("{elf_path}: {e}"))?;
        if helix_sign::kernel::split(&elf).is_some() {
            return Err(format!("{elf_path} is signed already"));
        }
        let signature = openssl_sign(&key, &elf)?;
        let mut signed = elf.clone();
        signed.extend_from_slice(&signature);
        signed.extend_from_slice(&helix_sign::kernel::footer(elf.len(), signature.len()));
        let keys = keys_from(None, Some(&cert), true)?;
        if !update::kernel_signed(&signed, &keys.boot) {
            return Err(format!("the signature with {key} is not of {cert}'s key"));
        }
        fs::write(&out, &signed).map_err(|e| format!("{out}: {e}"))?;
        Ok(format!(
            "{out}: {} bytes of kernel, its signature ({} bytes), checked against {cert}",
            elf.len(),
            signature.len()
        ))
    })();
    match made {
        Ok(said) => {
            println!("helix-sign: {said}");
            0
        }
        Err(e) => {
            println!("helix-sign: {e}");
            1
        }
    }
}

/// N19: the slot not in use, its kernel's room and the slots' state, as Hélix gives them to the
/// process the person approved.
struct SlotDevices {
    image: File,
    kernel: File,
    state: File,
}

impl update::Slot for SlotDevices {
    fn write_image(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
        positioned::write_all_at(&self.image, data, offset)
            .map_err(|e| format!("cannot write the slot at {offset}: {e}"))
    }
    fn read_image(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail> {
        positioned::read_exact_at(&self.image, out, offset)
            .map_err(|e| format!("cannot read the slot at {offset}: {e}"))
    }
    fn write_kernel(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
        positioned::write_all_at(&self.kernel, data, offset).map_err(|e| format!("cannot write the slot's kernel: {e}"))
    }
    fn flush(&mut self) -> Result<(), Fail> {
        self.image.sync_all().and_then(|_| self.kernel.sync_all()).map_err(|e| format!("the slot did not flush: {e}"))
    }
    fn written(&mut self, release: u64, kernel_bytes: u64) -> Result<(), Fail> {
        self.state
            .write_all(format!("written {release} {kernel_bytes}\n").as_bytes())
            .map_err(|e| format!("the kernel did not take the slots' new state: {e}"))
    }
}

/// `--apply-update DISK UPDATE`: update.rs's apply, onto an installed disk's image on the host: into
/// the slot that is not the good one, the slots' state written as the kernel would.
fn apply_update(args: &[String]) -> i32 {
    let applied = (|| -> Result<u64, Fail> {
        let (Some(disk_path), Some(update_path)) = (args.get(1), args.get(2)) else {
            return Err("--apply-update DISK UPDATE".into());
        };
        let open = |p: &str| OpenOptions::new().read(true).write(true).open(p).map_err(|e| format!("{p}: {e}"));
        let mut disk = ImageFile(open(disk_path)?);
        let bytes = disk.0.metadata().map_err(|e| e.to_string())?.len();
        let found = check::check(&mut disk, bytes)?;
        let state = found.slots.ok_or("the disk has no slots' state")?;
        let good = if state.good <= 1 { state.good } else { 0 };
        let into = helix_install::slots::State::other(good);
        let parts = [found.system, found.system_b];
        let running = update::Running {
            release: state.versions[good as usize],
            into: helix_install::slots::letter(into),
            slot_bytes: parts[into as usize].1 * 512,
            kernel_room: state.kernels[into as usize].sectors * 512,
            at_least: false,
        };
        let keys = keys_from(opt(args, "--update-key").as_deref(), opt(args, "--db-cert").as_deref(), true)?;
        let mut source = ImageFile(File::open(update_path).map_err(|e| format!("{update_path}: {e}"))?);
        let mut slot = OnImage {
            disk,
            slot_at: parts[into as usize].0 * 512,
            kernel_at: (found.esp.0 + state.kernels[into as usize].first) * 512,
            state_at: (found.esp.0 + helix_install::slots::STATE_SECTOR) * 512,
            state,
            into,
        };
        let mut say = |line: &str| println!("{line}");
        update::apply(&mut source, &running, &keys, &mut slot, &mut say)
    })();
    match applied {
        Ok(release) => {
            println!("helix-update: version {release} applied to the image");
            0
        }
        Err(e) => {
            println!("helix-update: {e}");
            1
        }
    }
}

/// An installed disk's image, as update.rs's slot (`--apply-update`).
struct OnImage {
    disk: ImageFile,
    slot_at: u64,
    kernel_at: u64,
    state_at: u64,
    state: helix_install::slots::State,
    into: u8,
}

impl update::Slot for OnImage {
    fn write_image(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
        self.disk.write_at(self.slot_at + offset, data)
    }
    fn read_image(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Fail> {
        self.disk.read_at(self.slot_at + offset, out)
    }
    fn write_kernel(&mut self, offset: u64, data: &[u8]) -> Result<(), Fail> {
        self.disk.write_at(self.kernel_at + offset, data)
    }
    fn flush(&mut self) -> Result<(), Fail> {
        self.disk.flush()
    }
    fn written(&mut self, release: u64, kernel_bytes: u64) -> Result<(), Fail> {
        self.state.written(self.into, release, kernel_bytes);
        let state_at = self.state_at;
        let encoded = self.state.encode();
        self.disk.write_at(state_at, &encoded)
    }
}

/// `--make-update FILE --release N --kernel ELF --system-image IMAGE`: an update's disk (update.rs),
/// for N19's test.
fn make_update(args: &[String]) -> i32 {
    let made = (|| -> Result<(), Fail> {
        let need = |name: &str| opt(args, name).ok_or_else(|| format!("{name} is needed"));
        let path = args.get(1).ok_or("--make-update FILE")?.clone();
        let release: u64 = need("--release")?.parse().map_err(|_| "--release is a number")?;
        let kernel = fs::read(need("--kernel")?).map_err(|e| format!("the kernel: {e}"))?;
        let image = fs::read(need("--system-image")?).map_err(|e| format!("the image: {e}"))?;
        let mut h = update::Header::new(
            release,
            (kernel.len() as u64, helix_install::sha256::hash(&kernel)),
            (image.len() as u64, helix_install::sha256::hash(&image)),
        );
        // N20: signed with the person's update key, and checked with its public half.
        if let Some(key) = opt(args, "--sign") {
            let public = keys_from(Some(&need("--update-key")?), None, true)?.update.ok_or("--update-key")?;
            let signature = openssl_sign(&key, h.text().as_bytes())?;
            if !public.verify(&helix_install::sha256::hash(h.text().as_bytes()), &signature) {
                return Err(format!("the signature with {key} is not of --update-key's"));
            }
            h = h.signed(signature);
        }
        let mut out = File::create(&path).map_err(|e| format!("{path}: {e}"))?;
        let mut write = |at: u64, data: &[u8]| -> Result<(), Fail> {
            out.seek(SeekFrom::Start(at)).and_then(|_| out.write_all(data)).map_err(|e| format!("{path}: {e}"))
        };
        write(0, &h.encode())?;
        write(h.kernel.offset, &kernel)?;
        write(h.image.offset, &image)?;
        let end = (h.image.offset + h.image.bytes).div_ceil(1 << 20) * (1 << 20);
        out.set_len(end).map_err(|e| format!("{path}: {e}"))?;
        println!(
            "helix-update: made {path}: version {release}, kernel {} bytes, image {} bytes{}",
            kernel.len(),
            image.len(),
            if h.signature.is_some() { ", signed" } else { "" }
        );
        Ok(())
    })();
    match made {
        Ok(()) => 0,
        Err(e) => {
            println!("helix-update: {e}");
            1
        }
    }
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
    let mut randomness = [0u8; 84];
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
    let kernel = fs::read("/dev/helix/kernel").map_err(|e| format!("cannot read the kernel: {e}"))?;
    let mut head = vec![0u8; 8192];
    let got = system.read_at(0, &mut head)?;
    let image_bytes = install::image_bytes(&head[..got])?;
    let plan = Plan {
        disk_bytes: bytes,
        image_bytes,
        loader: &loader,
        kernel: &kernel,
        release: release(),
        boot_files: vec![(SYSTEM_BOOT.to_string(), SYSTEM_BOOT_TEXT.to_vec()), rescue_program()?],
        person: Some(Person { user: user.into(), full_name: full_name.into(), uid, entry, day: today() }),
        random: randomness,
    };
    let done = install::install(&plan, &mut disk, &mut system, say)?;
    say(&format!("I1 image {} {}", image_bytes, hex(&done.image_sha256)));
    Ok(true)
}

/// N19: the running system's release (/etc/helix/release, a number; 1 if it says none).
fn release() -> u64 {
    fs::read_to_string("/etc/helix/release").ok().and_then(|t| t.trim().parse().ok()).unwrap_or(1)
}

/// Proposes `install n` (P1's channel): the proposal's number, as the kernel kept it.
fn propose(n: usize, why: &str) -> Result<u32, Fail> {
    propose_kind("install", n, why)
}

/// Proposes `KIND n` (install, or N19's update): the proposal's number, as the kernel kept it.
fn propose_kind(kind: &str, n: usize, why: &str) -> Result<u32, Fail> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/helix/proposals")
        .map_err(|e| format!("cannot propose: {e}"))?;
    let why = why.replace('\n', " ");
    f.write_all(format!("{kind} {n}\n{why}\n").as_bytes())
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
    let mut randomness = [0u8; 84 + pbkdf2::SALT];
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
        let salt: [u8; pbkdf2::SALT] = randomness[84..].try_into().unwrap();
        let entry = pbkdf2::entry(password.as_bytes(), &salt);
        Some(Person { user, full_name, uid, entry, day: today() })
    };
    let loader = fs::read(need("--loader")?).map_err(|e| format!("the loader: {e}"))?;
    let kernel = fs::read(need("--kernel")?).map_err(|e| format!("the kernel: {e}"))?;
    let release: u64 = need("--release")?.parse().map_err(|_| "--release is a number")?;
    let mut boot_files = vec![(SYSTEM_BOOT.to_string(), SYSTEM_BOOT_TEXT.to_vec()), rescue_program()?];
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
        kernel: &kernel,
        release,
        boot_files,
        person,
        random: randomness[..84].try_into().unwrap(),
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
        // N19: slot B, and the slots' state.
        println!("I1 check: slot B at {} ({})", found.system_b.0, found.system_b.1);
        match &found.slots {
            Some(s) => println!(
                "I1 check: slots boot {} good {} tries {} {} versions {} {} last {} from {} well {} {} rescued {}",
                helix_install::slots::letter(s.boot),
                helix_install::slots::letter(s.good),
                s.tries[0],
                s.tries[1],
                s.versions[0],
                s.versions[1],
                s.last,
                helix_install::slots::letter(s.from),
                s.well[0],
                s.well[1],
                helix_install::slots::letter(s.rescued)
            ),
            None => println!("I1 check: slots none"),
        }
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
