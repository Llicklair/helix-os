//! The first serial port (COM1): the kernel's console and its test report. Everything it says
//! is also kept (log.rs, mejora 14), for a PC with nobody at the other end of the port.

use core::fmt::{self, Write};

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

/// A whole line at a time: an interrupt in the middle does not cut it.
pub fn print(args: fmt::Arguments) {
    without_interrupts(|| {
        let _ = Port.write_fmt(args);
    });
}

macro_rules! kprintln {
    ($($t:tt)*) => { $crate::serial::print(format_args!("{}\n", format_args!($($t)*))) };
}
