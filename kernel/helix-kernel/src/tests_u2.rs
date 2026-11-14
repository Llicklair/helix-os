//! The boot test of U2 (docs/ampliacion.md): passwords and new accounts, in the two system boots
//! (startup.rs) kernel/u2.sh makes of one data volume (with /home/ana), with `system.boot` and the
//! test file u2.boot, which says which; QEMU's virtio keyboard and QMP play the person at the
//! person's console and at the greeter (kernel/u2.py), when this test says so ("HELIX-U2: <step>").
//!
//! Boot 1: ana changes her password wrong (U2.2) and right (U2.1), by /dev/helix/passwd; a
//! proposal `account eva Eva` the person rejects changes nothing in /home/.helix (U2.4); `account
//! luis Luis García`, approved with its password typed at the console, makes luis, who is on the
//! greeter and enters (U2.3). Boot 2: ana's new password, and luis, are still there (U2.1, U2.3).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::person::State;
use crate::tests::Report;
use crate::tests_b1::{SESSIONS_LOG, kernel_text, out, processes_of, relay, until};
use crate::tests_m7::ok;
use crate::{files, person, startup};

/// Which boot of kernel/u2.sh this is, if it is one.
pub fn boot() -> Option<u32> {
    let (text, _) = files::get("u2.boot")?;
    core::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// What `linux-check entra USER PASSWORD [program...]` says, to the serial port too.
fn enter(user: &str, password: &str, then: &str) -> String {
    let said = out(&format!("/usr/bin/linux-check entra {user} {password} {then}"));
    for line in said.lines() {
        kprintln!("HELIX-U2: {line}");
    }
    said
}

/// Whether `user` enters with `password` (U1's login, with the joined accounts).
fn enters(user: &str, password: &str) -> bool {
    enter(user, password, "").contains(&format!("U1 entra {user}: done"))
}

/// The SHA-256 of each file of /home/.helix, as the kernel reads them.
fn helix_files() -> Vec<(String, String)> {
    ["passwd", "group", "shadow", "programs", "network"]
        .iter()
        .map(|f| {
            let text = kernel_text(&format!("/home/.helix/{f}"));
            let sha: String = crate::sha256::hash(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            (String::from(*f), sha)
        })
        .collect()
}

/// Whether `ls -ld` said a folder of `name`'s (owner and group) with rwx------.
fn owned_0700(said: &str, name: &str) -> bool {
    // `ls -ld`'s line, alone or quoted inside what `linux-check entra` says ("... says
    // \"drwx------ 2 luis luis ...\"").
    said.lines().any(|l| {
        let f: Vec<&str> = l.split_whitespace().map(|w| w.trim_matches('"')).collect();
        f.iter()
            .position(|&w| w == "drwx------")
            .is_some_and(|i| f.len() > i + 3 && f[i + 2] == name && f[i + 3] == name)
    })
}

/// The state of the last proposal made.
fn last_state() -> Option<(u32, State)> {
    person::states().last().cloned()
}

pub fn run(r: &mut Report, boot: u32) {
    kprintln!("HELIX-KERNEL: U2: passwords and new accounts, boot {boot} (docs/ampliacion.md, kernel/u2.sh)");
    let up = startup::bring_up();
    let mut s = 0;
    let shown = up && until(2400, || relay(SESSIONS_LOG, &mut s, "HELIX-U2: sesiones: ").contains("greeter shown"));
    kprintln!("HELIX-U2: the system up ({}), the greeter shown ({})", ok(up), ok(shown));
    if boot == 2 {
        let (new, old) = (enters("ana", "nueva-ana"), enters("ana", "puerta-ana"));
        r.check(
            "U2",
            1,
            "the password, in the second boot",
            new && !old,
            format_args!("ana enters with the new one ({}) and not with the old one ({})", ok(new), ok(!old)),
        );
        let luis = enters("luis", "puerta-luis");
        let home = enter("luis", "puerta-luis", "/usr/bin/busybox ls -ld /home/luis");
        let his = owned_0700(&home, "luis");
        r.check(
            "U2",
            3,
            "the new account, in the second boot",
            luis && his,
            format_args!("luis enters ({}), and his home is his and 0700 ({})", ok(luis), ok(his)),
        );
        return;
    }

    // U2.2: the current one wrong: EACCES after 2 s, and the old one still enters.
    let wrong = enter("ana", "puerta-ana", "/usr/bin/linux-check clave mal nueva-ana");
    let ms: u64 =
        wrong.split("U2 clave: errno 13 in ").nth(1).and_then(|t| t.split(' ').next()?.parse().ok()).unwrap_or(0);
    let still = enters("ana", "puerta-ana");
    r.check(
        "U2",
        2,
        "wrong, nothing",
        ms >= 2000 && still,
        format_args!(
            "the current one wrong: EACCES after {ms} ms ({}); the old one still enters ({})",
            ok(ms >= 2000),
            ok(still)
        ),
    );

    // U2.1: ana changes hers.
    let changed =
        enter("ana", "puerta-ana", "/usr/bin/linux-check clave puerta-ana nueva-ana").contains("U2 clave: done");
    let (new, old) = (enters("ana", "nueva-ana"), enters("ana", "puerta-ana"));
    r.check(
        "U2",
        1,
        "the password",
        changed && new && !old,
        format_args!(
            "ana changed hers ({}); the new one enters ({}), the old one not ({})",
            ok(changed),
            ok(new),
            ok(!old)
        ),
    );

    // U2.4: a proposal the person rejects changes nothing.
    let before = helix_files();
    let proposed =
        out("printf 'account eva Eva\\nU2.4: the person says no\\n' > /dev/helix/proposals && echo proposed");
    kprintln!("HELIX-U2: reject");
    let rejected = proposed.contains("proposed") && until(300, || matches!(last_state(), Some((_, State::Rejected))));
    let after = helix_files();
    let same = before == after;
    let no_eva = !out("cat /etc/passwd").contains("eva:") && !enters("eva", "eva");
    for (f, sha) in &after {
        kprintln!("HELIX-U2: /home/.helix/{f}: {sha}");
    }
    r.check(
        "U2",
        4,
        "without the person, nothing",
        rejected && same && no_eva,
        format_args!(
            "`account eva` proposed and rejected ({}); every file of /home/.helix the same ({}); no eva ({})",
            ok(rejected),
            ok(same),
            ok(no_eva)
        ),
    );

    // U2.3: a new account, approved with its password typed at the person's console.
    let proposed =
        out("printf 'account luis Luis García\\nU2.3: a new person\\n' > /dev/helix/proposals && echo proposed");
    kprintln!("HELIX-U2: approve luis");
    let approved = proposed.contains("proposed") && until(600, || matches!(last_state(), Some((_, State::Approved))));
    let made = approved && until(120, || out("cat /etc/passwd").contains("luis:x:"));
    let passwd = out("grep luis /etc/passwd; /usr/bin/busybox ls -ld /home/luis");
    for line in passwd.lines() {
        kprintln!("HELIX-U2: {line}");
    }
    let his = owned_0700(&passwd, "luis");
    let greeter =
        made && until(120, || relay(SESSIONS_LOG, &mut s, "HELIX-U2: sesiones: ").contains("luis (Luis García)"));
    kprintln!("HELIX-U2: luis enters");
    let entered =
        greeter && until(600, || relay(SESSIONS_LOG, &mut s, "HELIX-U2: sesiones: ").contains("session luis started"));
    let uid = passwd.lines().find(|l| l.starts_with("luis:")).and_then(|l| l.split(':').nth(2)?.parse::<u32>().ok());
    let session = entered && uid.is_some_and(|u| until(60, || !processes_of(u).is_empty()));
    r.check("U2", 3, "a new account", made && his && greeter && entered && session, format_args!(
        "approved with its password ({}), and made: {uid:?} ({}); his home, his and 0700 ({}); on the greeter ({}); he entered ({}) and his session is his ({})",
        ok(approved), ok(made), ok(his), ok(greeter), ok(entered), ok(session)));
    kprintln!("HELIX-U2: done");
}
