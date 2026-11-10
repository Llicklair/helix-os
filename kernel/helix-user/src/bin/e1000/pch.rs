//! Mejora 14 (docs/nucleo.md): the I219, the e1000e family's MAC inside Intel's chipsets (here,
//! the 300 series of the Z390: Cannon Point), with its PHY outside it, on MDIO. What changes
//! from the 82574L that QEMU emulates, as Linux's e1000e does it (ich8lan.c), and only that:
//! - Before anything, the PHY leaves Ultra Low Power (ULP), where Windows may have left it: with
//!   the Management Engine there (FWSM.FW_VALID), by asking it (H2ME) and waiting; else, if the
//!   PHY does not answer on MDIO, by toggling LANPHYPC, which powers it again, and taking the MAC
//!   out of SMBus mode.
//! - The reset is of the MAC alone (not the PHY, which keeps what the firmware set up), with
//!   the software flag (EXTCNF_CTRL.SWFLAG) held, as the ME expects; then LAN_INIT_DONE.
//! - The MAC address comes from RAR0 (the hardware loads it from the NVM); there is no EERD. It
//!   is read before the reset too, in case the reset leaves RAR0 empty.
//! - The rings, the legacy descriptors and the rest are the 82574L's.
//! It says what it found at each step: on the PC, this is how the first boot is understood.
//! Not tested anywhere but on the PC itself (QEMU has no I219).

use super::{CTRL, CTRL_RST, RAH_AV, RAH0, RAL0, STATUS, read32, write32, yield_now};
use helix_user::{sleep_until, time};

/// The I219s of the 300 series (Cannon Point): LM and V, (6) and (7), as Linux's e1000e lists them.
pub const CARDS: [u16; 4] = [0x15bb, 0x15bc, 0x15bd, 0x15be];

const CTRL_EXT: u64 = 0x0018;
const MDIC: u64 = 0x0020;
const EXTCNF_CTRL: u64 = 0x0f00;
const H2ME: u64 = 0x5b50;
const FWSM: u64 = 0x5b54;

const CTRL_LANPHYPC_OVERRIDE: u32 = 1 << 16;
const CTRL_LANPHYPC_VALUE: u32 = 1 << 17;
const CTRL_EXT_LPCD: u32 = 1 << 2;
const CTRL_EXT_FORCE_SMBUS: u32 = 1 << 11;
const STATUS_LAN_INIT_DONE: u32 = 1 << 9;
const EXTCNF_SWFLAG: u32 = 1 << 5;
const FWSM_FW_VALID: u32 = 1 << 15;
const FWSM_ULP_CFG_DONE: u32 = 1 << 10;
const H2ME_ULP: u32 = 1 << 11;
const H2ME_ENFORCE_SETTINGS: u32 = 1 << 12;

/// About a millisecond, in timer ticks (a tick is about half a millisecond).
const MS: u64 = 2;

fn wait_ms(ms: u64) {
    sleep_until(time() + ms * MS + 1);
}

/// Waits up to `ms` for `done`: whether it came.
fn wait_for(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = time() + ms * MS;
    while !done() {
        if time() > end {
            return done();
        }
        yield_now();
    }
    true
}

/// The software flag, which says to the ME that the driver is using the PHY or resetting.
fn take_flag(r: u64) -> bool {
    if !wait_for(100, || read32(r + EXTCNF_CTRL) & EXTCNF_SWFLAG == 0) {
        return false;
    }
    write32(r + EXTCNF_CTRL, read32(r + EXTCNF_CTRL) | EXTCNF_SWFLAG);
    wait_for(100, || read32(r + EXTCNF_CTRL) & EXTCNF_SWFLAG != 0)
}

fn drop_flag(r: u64) {
    write32(r + EXTCNF_CTRL, read32(r + EXTCNF_CTRL) & !EXTCNF_SWFLAG);
}

/// A PHY register by MDIC (8254x manual, 13.4.10): its value, or None if the read failed.
fn mdio(r: u64, phy: u32, register: u32) -> Option<u16> {
    write32(r + MDIC, register << 16 | phy << 21 | 2 << 26);
    let mut v = 0;
    let ready = wait_for(10, || {
        v = read32(r + MDIC);
        v & 1 << 28 != 0
    });
    (ready && v & 1 << 30 == 0).then_some(v as u16)
}

/// The PHY's id (registers 2 and 3) at the first address that answers (Linux reads 1, then 2).
fn phy_id(r: u64) -> Option<(u32, u32)> {
    if !take_flag(r) {
        return None;
    }
    let found = [1u32, 2].into_iter().find_map(|phy| {
        let id = (mdio(r, phy, 2)? as u32) << 16 | mdio(r, phy, 3)? as u32;
        (id != 0 && id != 0xffff_ffff).then_some((phy, id))
    });
    drop_flag(r);
    found
}

/// What the card's MAC and PHY were left in, for the log.
fn state(r: u64) -> alloc::string::String {
    alloc::format!(
        "CTRL {:#010x} CTRL_EXT {:#010x} STATUS {:#010x} FWSM {:#010x} H2ME {:#010x} EXTCNF {:#010x}",
        read32(r + CTRL),
        read32(r + CTRL_EXT),
        read32(r + STATUS),
        read32(r + FWSM),
        read32(r + H2ME),
        read32(r + EXTCNF_CTRL)
    )
}

/// The PHY out of ULP, then the MAC reset: what it did, said on its output; the MAC address
/// RAR0 held before the reset, if it held one.
pub fn reset(r: u64, say: impl Fn(&str)) -> Option<[u8; 6]> {
    say(&alloc::format!("e1000: an I219, as the firmware left it: {}", state(r)));
    let (low, high) = (read32(r + RAL0), read32(r + RAH0));
    let before = (high & RAH_AV != 0).then(|| {
        let (l, h) = (low.to_le_bytes(), high.to_le_bytes());
        [l[0], l[1], l[2], l[3], h[0], h[1]]
    });
    if read32(r + FWSM) & FWSM_FW_VALID != 0 {
        // The ME takes the PHY out of ULP when asked, and says so by clearing ULP_CFG_DONE.
        write32(r + H2ME, (read32(r + H2ME) & !H2ME_ULP) | H2ME_ENFORCE_SETTINGS);
        let done = wait_for(2500, || read32(r + FWSM) & FWSM_ULP_CFG_DONE == 0);
        write32(r + H2ME, read32(r + H2ME) & !H2ME_ENFORCE_SETTINGS);
        say(&alloc::format!("e1000: ULP off by the ME: {}", if done { "done" } else { "it did not say so in 2.5 s" }));
    }
    let mut id = phy_id(r);
    if id.is_none() {
        // The PHY does not answer: power it again (LANPHYPC low, then let go), and the MAC out
        // of SMBus mode.
        let ctrl = read32(r + CTRL);
        write32(r + CTRL, (ctrl | CTRL_LANPHYPC_OVERRIDE) & !CTRL_LANPHYPC_VALUE);
        let _ = read32(r + STATUS);
        wait_ms(1);
        write32(r + CTRL, read32(r + CTRL) & !CTRL_LANPHYPC_OVERRIDE);
        let _ = read32(r + STATUS);
        let lpcd = wait_for(100, || read32(r + CTRL_EXT) & CTRL_EXT_LPCD != 0);
        wait_ms(30);
        write32(r + CTRL_EXT, read32(r + CTRL_EXT) & !CTRL_EXT_FORCE_SMBUS);
        id = phy_id(r);
        say(&alloc::format!(
            "e1000: the PHY did not answer; LANPHYPC toggled (LPCD {}), and now it {}",
            if lpcd { "seen" } else { "not seen" },
            if id.is_some() { "answers" } else { "does not" }
        ));
    }
    match id {
        Some((phy, id)) => say(&alloc::format!("e1000: the PHY at MDIO address {phy}, id {id:#010x}")),
        None => say("e1000: the PHY does not answer on MDIO"),
    }
    // The MAC's reset, with the flag (the reset clears it).
    let flag = take_flag(r);
    write32(r + CTRL, read32(r + CTRL) | CTRL_RST);
    wait_ms(20);
    let reset = wait_for(1000, || read32(r + CTRL) & CTRL_RST == 0);
    let init = wait_for(150, || read32(r + STATUS) & STATUS_LAN_INIT_DONE != 0);
    write32(r + STATUS, read32(r + STATUS) & !STATUS_LAN_INIT_DONE);
    if read32(r + EXTCNF_CTRL) & EXTCNF_SWFLAG != 0 {
        drop_flag(r);
    }
    say(&alloc::format!(
        "e1000: the MAC reset (flag {}): {}, LAN_INIT_DONE {}; {}",
        if flag { "taken" } else { "NOT taken" },
        if reset { "done" } else { "NOT done" },
        if init { "seen" } else { "not seen" },
        state(r)
    ));
    before
}
