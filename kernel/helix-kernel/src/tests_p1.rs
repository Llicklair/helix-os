//! The boot test of P1 (docs/ampliacion.md): the person's channel, in the boot kernel/p1.sh makes
//! (the boot file p1.boot), with QEMU's virtio keyboard, the screen, and its QMP, which plays the
//! person. A law of two rules; a target and a witness that write the clock every 50 ms, and a
//! reader of the keyboard. An agent (helix-mcp by its standard input) proposes three things, and
//! a program tries to approve without the person. Then the boot says "HELIX-P1: ready", and
//! kernel/p1.py opens the console (Ctrl+Alt+H), approves two and rejects one; later, at
//! "HELIX-P1: again", it approves letting the target go. kernel/p1.py checks the screen.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::person::{self, State};
use crate::sched::{self, Personality};
use crate::tests::{Report, wait_ticks};
use crate::tests_m7::{ok, sh};
use crate::{files, immune, input, storage};

/// About a second, in timer ticks.
const SECOND: u64 = 1_907;
/// How long the person may take, in seconds.
const LIMIT: u64 = 600;

const RULE_A: &str = "no process can read /disk/dir/a.txt";
const RULE_B: &str = "no process can read /disk/dir/b.txt";
const RULE_C: &str = "no process can read /disk/dir/c.txt";

/// Whether this is the boot of kernel/p1.sh.
pub fn boot() -> bool {
    files::get("p1.boot").is_some()
}

/// An agent: helix-mcp by its standard input, `initialize`, then a `propose_change` for each of
/// `proposals` (kind, text, why; the text with its new lines as JSON's \n). What it answered.
fn agent(proposals: &[(&str, &str, &str)]) -> String {
    let mut script = String::from(
        r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agente","version":"1"}}}' '{"jsonrpc":"2.0","method":"notifications/initialized"}'"#,
    );
    for (i, (kind, text, why)) in proposals.iter().enumerate() {
        script += &format!(
            r#" '{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"propose_change","arguments":{{"kind":"{kind}","text":"{text}","why":"{why}"}}}}}}'"#,
            i + 2
        );
    }
    script += " | /usr/bin/helix-mcp";
    String::from_utf8_lossy(&sh(&script).stdout).into_owned()
}

/// The numbers in a file, one a line.
fn numbers(file: &str) -> Vec<u64> {
    let out = sh(&format!("cat {file}"));
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse().ok()).collect()
}

/// The last number the target wrote, now and `seconds` later.
fn last_twice(file: &str, seconds: u64) -> (Option<u64>, Option<u64>) {
    let first = numbers(file).last().copied();
    wait_ticks(seconds * SECOND);
    (first, numbers(file).last().copied())
}

/// Waits until the console has closed `sessions` times and every proposal so far is decided.
fn wait_for_person(sessions: u64) -> bool {
    for _ in 0..LIMIT * 10 {
        let decided = person::states().iter().all(|(_, s)| *s != State::Pending);
        if person::sessions().0 >= sessions && decided && !person::is_open() {
            return true;
        }
        wait_ticks(SECOND / 10);
    }
    false
}

fn state(id: u32) -> Option<State> {
    person::states().into_iter().find(|(n, _)| *n == id).map(|(_, s)| s)
}

pub fn run(r: &mut Report) {
    kprintln!("HELIX-KERNEL: P1: the person's channel (docs/ampliacion.md, kernel/p1.sh)");
    immune::stop(Personality::Linux);
    immune::stop(Personality::Helix);
    if let Err(why) = storage::start() {
        r.check("P1", 1, "nothing before the person", false, format_args!("the disk did not start: {why}"));
        return;
    }
    for _ in 0..12_000 {
        if storage::report().is_some() {
            break;
        }
        wait_ticks(10);
    }
    let keyboards = input::start();
    let mut waited = 0;
    while !input::exists(0) && waited < 30 * SECOND {
        wait_ticks(SECOND / 10);
        waited += SECOND / 10;
    }
    let law = format!("{RULE_A}\n{RULE_B}\n");
    let rules = immune::set_law(&law);
    kprintln!("HELIX-P1: input {keyboards:?}; the law: {rules:?}");

    // The target, the witness, and the keyboard's reader, in the background.
    let started = sh("/usr/bin/linux-check reloj /tmp/objetivo.log > /dev/null 2>&1 &
echo objetivo $!
/usr/bin/linux-check reloj /tmp/testigo.log > /dev/null 2>&1 &
echo testigo $!
/usr/bin/linux-check pulsadas /dev/input/event0 /tmp/pulsadas.log > /dev/null 2>&1 &
echo lector $!");
    let said = String::from_utf8_lossy(&started.stdout).into_owned();
    let pid = |name: &str| -> u64 {
        said.lines().find_map(|l| l.strip_prefix(name).and_then(|n| n.trim().parse().ok())).unwrap_or(0)
    };
    let (target, witness, reader) = (pid("objetivo "), pid("testigo "), pid("lector "));
    kprintln!("HELIX-P1: the target is process {target}, the witness {witness}, the keyboard's reader {reader}");
    wait_ticks(SECOND);

    // The agent proposes; a program tries to approve on its own.
    let target_text = format!("{target}");
    let answered = agent(&[
        ("law", RULE_B, "a.txt is to be read now"),
        ("isolate", &target_text, "it writes the clock too often"),
        ("law", &format!("{RULE_A}\\n{RULE_B}\\n{RULE_C}"), "c.txt is secret too"),
    ]);
    for line in answered.lines() {
        kprintln!("HELIX-P1: helix-mcp: {line}");
    }
    let tried = sh("/usr/bin/linux-check intenta");
    let tried = String::from_utf8_lossy(&tried.stdout).into_owned();
    for line in tried.lines() {
        kprintln!("HELIX-P1: {line}");
    }
    let pending = person::states().len() == 3 && person::states().iter().all(|(_, s)| *s == State::Pending);
    let same_law = immune::law_rules() == [RULE_A, RULE_B];
    let refused = tried.contains("/dev/helix/proposals: -22") && tried.contains("/dev/input/event0: -");
    let (before, after) = last_twice("/tmp/objetivo.log", 1);
    let target_runs = target != 0 && !sched::frozen(target) && before.is_some() && before != after;
    r.check("P1", 1, "nothing before the person", pending && same_law && refused && target_runs, format_args!(
        "the agent's 3 proposals pending, and no other ({}); the law the same ({}); the program's approval and its key refused ({}); the target still writes ({})",
        ok(pending), ok(same_law), ok(refused), ok(target_runs)));

    // The person: Ctrl+Alt+H, A, A, R, Esc.
    kprintln!("HELIX-P1: ready");
    let came = wait_for_person(1);
    let (_, opened, closed) = person::sessions();
    wait_ticks(2 * SECOND);
    let during: Vec<u64> = numbers("/tmp/testigo.log").into_iter().filter(|&t| t > opened && t < closed).collect();
    let paused = came && closed > opened + 500 && during.is_empty();
    let keys = String::from_utf8_lossy(&sh("cat /tmp/pulsadas.log").stdout).into_owned();
    let pressed = |code: u32| keys.lines().any(|l| l == format!("{code} 1"));
    let unseen = pressed(29) && ![35, 30, 19, 1].iter().any(|&c| pressed(c));
    r.check("P1", 2, "the person's console", came && paused && unseen, format_args!(
        "the person came ({}); open from {opened} to {closed} ms, and the witness wrote nothing then ({:?}) ({}); the keyboard's reader saw Ctrl but not H, A, R or Esc ({})",
        ok(came), during, ok(paused), ok(unseen)));

    let decided =
        state(1) == Some(State::Approved) && state(2) == Some(State::Approved) && state(3) == Some(State::Rejected);
    let new_law = immune::law_rules() == [RULE_B];
    let (before, after) = last_twice("/tmp/objetivo.log", 2);
    let isolated = sched::frozen(target) && before.is_some() && before == after;
    r.check(
        "P1",
        3,
        "what the person decided",
        decided && new_law && isolated,
        format_args!(
            "proposals: {:?} ({}); the law now {:?} ({}); the target isolated, its clock stopped at {before:?} ({})",
            person::states(),
            ok(decided),
            immune::law_rules(),
            ok(new_law),
            ok(isolated)
        ),
    );

    // The agent proposes letting the target go; the person approves it.
    let answered = agent(&[("release", &target_text, "it was only a test")]);
    for line in answered.lines() {
        kprintln!("HELIX-P1: helix-mcp: {line}");
    }
    kprintln!("HELIX-P1: again");
    let came = wait_for_person(2);
    wait_ticks(SECOND);
    let (before, after) = last_twice("/tmp/objetivo.log", 2);
    let released = came
        && state(4) == Some(State::Approved)
        && !sched::frozen(target)
        && immune::level(target) == helix_immune::Level::Normal
        && before.is_some()
        && before != after;
    r.check("P1", 4, "let go, by the person", released, format_args!(
        "the person approved proposal 4 ({:?}); the target runs again, at level {:?}, its clock from {before:?} to {after:?} ({})",
        state(4), immune::level(target), ok(released)));
    sh(&format!("kill {target} {witness} {reader}"));
}
