//! The first serial port (COM1): the kernel's console and its test report. Everything it says
//! is also kept (log.rs, mejora 14), for a PC with nobody at the other end of the port.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::{inb, outb, without_interrupts};

const COM1: u16 = 0x3f8;

/// 115200 baud, 8 bits, no parity, one stop bit, FIFO on.
pub fn init() {
    outb(COM1 + 1, 0x00); // no interrupts from the port
    outb(COM1 + 3, 0x80); // divisor follows
    outb(COM1, 0x01);
    outb(COM1 + 1, 0x00);
    outb(COM1 + 3, 0x03);
    outb(COM1 + 2, 0xc7);
    outb(COM1 + 4, 0x03);
}

struct Port;

impl Write for Port {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        crate::log::keep(s); // mejora 14: kept, for the stick and the screen
        for b in s.bytes() {
            if b == b'\n' {
                send(b'\r');
            }
            send(b);
        }
        Ok(())
    }
}

fn send(b: u8) {
    while inb(COM1 + 5) & 0x20 == 0 {}
    outb(COM1, b);
}

/// The CPU writing a line (its local APIC id + 1), or 0: mejora 13's other CPUs write too.
static WRITER: AtomicU32 = AtomicU32::new(0);

/// A whole line at a time: an interrupt in the middle does not cut it, and another CPU waits for
/// the end of it. A CPU that faults in the middle of its own line (a panic while formatting) goes
/// on writing, so that it still says why.
pub fn print(args: fmt::Arguments) {
    without_interrupts(|| {
        let me = crate::apic::id() + 1;
        let nested = WRITER.load(Ordering::Relaxed) == me;
        while !nested && WRITER.compare_exchange_weak(0, me, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        let _ = Port.write_fmt(args);
        if !nested {
            WRITER.store(0, Ordering::Release);
        }
    });
}

macro_rules! kprintln {
    ($($t:tt)*) => { $crate::serial::print(format_args!("{}\n", format_args!($($t)*))) };
}
