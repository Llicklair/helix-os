//! E1 (docs/ampliacion.md), on Hélix: `apaga`, who may ask reboot(2) for something. Without a
//! terminal of control (a service), EPERM; leading a session with a terminal of Y1 (a person),
//! it may: CAD_OFF, which does nothing, gives 0, and an order without the magic numbers EINVAL.

use crate::syscall;

const OPEN: u64 = 2;
const IOCTL: u64 = 16;
const FORK: u64 = 57;
const EXIT: u64 = 60;
const WAIT4: u64 = 61;
const SETSID: u64 = 112;
const REBOOT: u64 = 169;
const MAGIC1: u64 = 0xfee1_dead;
const MAGIC2: u64 = 672_274_793;
const CAD_OFF: u64 = 0;
const TIOCGPTN: u64 = 0x8004_5430;
const TIOCSPTLCK: u64 = 0x4004_5431;

fn sys(n: u64, a: u64, b: u64, c: u64) -> i64 {
    unsafe { syscall(n, a, b, c, 0, 0, 0) }
}

fn open(path: &str, flags: u64) -> i64 {
    let c = std::ffi::CString::new(path).unwrap();
    sys(OPEN, c.as_ptr() as u64, flags, 0)
}

pub fn apaga() {
    println!("E1 without a terminal, reboot(CAD_OFF): {}", sys(REBOOT, MAGIC1, MAGIC2, CAD_OFF));
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let child = sys(FORK, 0, 0, 0);
    if child == 0 {
        sys(SETSID, 0, 0, 0);
        let m = open("/dev/ptmx", 2 | 0o400);
        let (mut n, zero) = (0u32, 0i32);
        sys(IOCTL, m as u64, TIOCGPTN, &mut n as *mut u32 as u64);
        sys(IOCTL, m as u64, TIOCSPTLCK, &zero as *const i32 as u64);
        let s = open(&format!("/dev/pts/{n}"), 2);
        println!(
            "E1 leading a session with a terminal ({}), reboot(CAD_OFF): {}",
            s >= 0,
            sys(REBOOT, MAGIC1, MAGIC2, CAD_OFF)
        );
        println!("E1 with a terminal, no magic numbers: {}", sys(REBOOT, 1, 2, CAD_OFF));
        let _ = std::io::Write::flush(&mut std::io::stdout());
        sys(EXIT, 0, 0, 0);
    }
    let mut status = 0i32;
    sys(WAIT4, child as u64, &mut status as *mut i32 as u64, 0);
}
