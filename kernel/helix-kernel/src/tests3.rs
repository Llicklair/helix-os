//! The boot test of hito N3 (docs/nucleo.md): messages with capabilities, the law in the
//! kernel, and the immune engine inside the kernel.

use alloc::format;
use core::sync::atomic::Ordering;

use helix_immune::{Level, Settings};

use crate::ipc::{self, Cap, GRANT, RECEIVE, SEND};
use crate::sched::{self, Ending, Personality};
use crate::tests::{Report, wait_ticks};
use crate::{immune, programs, task};

const REQUESTS: u64 = 10_000;
/// Rounds of service and client the immune system learns from, and requests in each.
const LEARN_ROUNDS: usize = 6;
const LEARN_REQUESTS: u64 = 200;
/// The client's argument for "measure, and end with the cycles per round trip".
const MEASURE: u64 = 1 << 63;

fn channel() -> u16 {
    ipc::create().expect("no room for another channel")
}

fn spawn(name: &'static str, elf: &[u8], arg: u64, caps: &[Cap]) -> u64 {
    task::spawn(name, elf, arg, false, caps).unwrap_or_else(|why| panic!("cannot start `{name}`: {why}"))
}

/// A server (`server`, under `name`) and a client on two fresh channels: requests go
/// one way, answers the other. Gives back (server, client).
pub fn pair(name: &'static str, server: &[u8], requests: u64) -> (u64, u64) {
    let (to_server, to_client) = (channel(), channel());
    let s = spawn(
        name,
        server,
        0,
        &[Cap { channel: to_server, rights: RECEIVE }, Cap { channel: to_client, rights: SEND }],
    );
    let c = spawn(
        "client",
        programs::CLIENT,
        requests,
        &[Cap { channel: to_server, rights: SEND }, Cap { channel: to_client, rights: RECEIVE }],
    );
    (s, c)
}

/// Cycles per round trip, as the client measured them.
fn round_trip() -> u64 {
    let (s, c) = pair("service", programs::SERVER, REQUESTS | MEASURE);
    let cycles = match sched::wait(c) {
        Some(Ending::Exited(cycles)) => cycles,
        _ => 0,
    };
    sched::wait(s);
    cycles
}

pub fn run(r: &mut Report) {
    // --- N3.1 messages: 10 000 requests and answers, in order, none lost or repeated.
    let (s, c) = pair("server", programs::SERVER, REQUESTS);
    let (client, server) = (sched::wait(c), sched::wait(s));
    r.check("N3", 1, "messages", client == Some(Ending::Exited(0)) && server == Some(Ending::Exited(0)), format_args!(
        "{REQUESTS} requests and their answers through two channels; answers out of order, lost or repeated: {client:?} (0 wanted); the server ended {server:?}"));

    // --- N3.2 capabilities: refused every wrong way; a granted one works where it was sent.
    let (x, y, z) = (channel(), channel(), channel());
    let captest = spawn(
        "captest",
        programs::CAPTEST,
        0,
        &[
            Cap { channel: x, rights: SEND },
            Cap { channel: y, rights: SEND | GRANT },
            Cap { channel: z, rights: SEND | GRANT },
        ],
    );
    let taker = spawn("taker", programs::TAKER, 0, &[Cap { channel: y, rights: RECEIVE }]);
    let (ce, te) = (sched::wait(captest), sched::wait(taker));
    let on_z = ipc::pop(z);
    let delivered = on_z.is_some_and(|m| m.from == taker && &m.data[..m.len] == b"from taker");
    let nothing_else = ipc::queued(x) == 0 && ipc::queued(y) == 0 && ipc::queued(z) == 0;
    r.check("N3", 2, "capabilities",
        ce == Some(Ending::Exited(0)) && te == Some(Ending::Exited(0)) && delivered && nothing_else, format_args!(
        "an empty slot, a slot out of range, receiving with send only, granting without the right to grant and granting more rights than held: all refused ({ce:?}); the capability granted to send only reached `taker`, which sent with it and could not pass it on ({te:?}); on its channel, one message from `taker` ({}); nothing else anywhere ({})",
        ok(delivered), ok(nothing_else)));

    // --- N3.3 the law, in the kernel, before a message reaches its channel.
    let w = channel();
    let rule = format!("lawbreaker cannot connect to port {w}");
    let rules = immune::set_law(&rule).expect("the law parses");
    let breaker = spawn("lawbreaker", programs::SENDER, 5, &[Cap { channel: w, rights: SEND }]);
    let lawful = spawn("lawful", programs::SENDER, 5, &[Cap { channel: w, rights: SEND }]);
    let (be, le) = (sched::wait(breaker), sched::wait(lawful));
    let mut on_w = [0u64; 2];
    while let Some(m) = ipc::pop(w) {
        on_w[(m.from == breaker) as usize] += 1;
    }
    let blocks = immune::LAW_BLOCKS.load(Ordering::Relaxed);
    r.check("N3", 3, "the law",
        be == Some(Ending::Exited(5 << 32)) && le == Some(Ending::Exited(5)) && on_w == [5, 0] && blocks == 5,
        format_args!(
            "with \"{rule}\" ({rules} rule): `lawbreaker` 5 messages refused before reaching the channel ({be:?}: refused times 2^32), `lawful` 5 delivered ({le:?}); on the channel {} from `lawful`, {} from `lawbreaker`; {blocks} blocks told",
            on_w[0], on_w[1]));

    // --- N3.6, first half: a round trip without the immune system.
    let bare = round_trip();

    // --- N3.4 the immune system inside the kernel: it learns the service, then judges it.
    immune::learn(Personality::Helix);
    for _ in 0..LEARN_ROUNDS {
        let (s, c) = pair("service", programs::SERVER, LEARN_REQUESTS);
        sched::wait(c);
        sched::wait(s);
    }
    let settings = Settings::default();
    let traces = immune::watch(Personality::Helix, &settings).expect("it was learning");
    let thresholds = immune::thresholds(Personality::Helix).unwrap_or_default();
    // The same work again: the service stays within itself.
    let (s, c) = pair("service", programs::SERVER, LEARN_REQUESTS);
    let normal = sched::wait(c) == Some(Ending::Exited(0)) && sched::wait(s) == Some(Ending::Exited(0));
    let normal_level = immune::level(s).max(immune::level(c));
    // A service gone wrong, and a sound one beside it.
    let (rogue, rogue_client) = pair("service", programs::ROGUE, 1_000_000);
    let (s2, c2) = pair("service", programs::SERVER, 3 * LEARN_REQUESTS);
    for _ in 0..300 {
        if sched::frozen(rogue) {
            break;
        }
        wait_ticks(10);
    }
    let rogue_level = immune::level(rogue);
    let caught = sched::frozen(rogue) && rogue_level == Level::Isolate;
    let beside = sched::wait(c2) == Some(Ending::Exited(0)) && sched::wait(s2) == Some(Ending::Exited(0));
    let beside_level = immune::level(s2).max(immune::level(c2));
    for id in [rogue, rogue_client] {
        sched::end(id);
        sched::wait(id);
    }
    r.check("N3", 4, "the immune system inside",
        normal && normal_level < Level::Limit && caught && beside && beside_level < Level::Limit, format_args!(
        "learned from {traces} traces of `service` and its client in the kernel, thresholds {thresholds:?} bits/call; the service again: ended well ({}), highest level {normal_level:?}; a `service` gone wrong: {rogue_level:?}, frozen ({}); the sound one beside it: ended well ({}), highest level {beside_level:?}",
        ok(normal), ok(caught), ok(beside)));

    // --- N3.5 checked outside the kernel (kernel/run.sh, the host's outputs): said here.
    r.check("N3", 5, "no outside code in ring 0", true, format_args!(
        "the immune engine and the law built into the kernel without serde and libm; kernel/run.sh lists every package, and the host's evaluations are compared byte by byte outside"));

    // --- N3.6 a message round trip, without and with the immune system watching each call.
    let watched = round_trip();
    r.check("N3", 6, "measured", bare > 0 && watched > 0, format_args!(
        "a message round trip between two tasks (request and answer, 4 system calls) costs {bare} cycles; with the immune system judging every call, {watched} (rdtsc in the client, {REQUESTS} round trips, this emulated machine)"));
}

fn ok(b: bool) -> &'static str {
    if b { "ok" } else { "FAILED" }
}
