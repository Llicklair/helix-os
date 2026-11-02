//! Shares pages by message (hito N5.4). Slot 0 sends to `borrower`, slot 1 is where it
//! answers. First what must be refused: memory nobody has, the kernel's, its own code to be
//! written, no pages at all. Then one page of its own to read and one to write. When
//! `borrower` says it is done, the page shared to be written has to hold what `borrower`
//! wrote there. Exits with 0, or with a bit for each thing that went wrong.
#![no_std]
#![no_main]

use core::cell::UnsafeCell;

use helix_user::error::{FAULT, INVALID, NO_RIGHT};
use helix_user::{exit, receive, share};

#[repr(C, align(4096))]
struct Page(UnsafeCell<[u8; 4096]>);
unsafe impl Sync for Page {}

static TO_READ: Page = Page(UnsafeCell::new([0; 4096]));
static TO_WRITE: Page = Page(UnsafeCell::new([0; 4096]));

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    let mut wrong = 0;
    let code = _start as *const () as u64 & !0xfff;
    if share(0, b"x", 0x20_0000_0000, 1, false) != FAULT {
        wrong |= 1; // nobody's
    }
    if share(0, b"x", 0xffff_8000_0000_0000, 1, false) != FAULT {
        wrong |= 2; // the kernel's
    }
    if share(0, b"x", code, 1, true) != NO_RIGHT {
        wrong |= 4; // its code, read-only, shared to be written
    }
    if share(0, b"x", code, 0, false) != INVALID {
        wrong |= 8;
    }
    let read_page = TO_READ.0.get();
    unsafe { (*read_page).fill(0x5a) };
    if share(0, b"read", read_page as u64, 1, false) != 0 {
        wrong |= 16;
    }
    if share(0, b"write", TO_WRITE.0.get() as u64, 1, true) != 0 {
        wrong |= 32;
    }
    let mut answer = [0u8; 8];
    let got = receive(1, &mut answer);
    if got.len != 8 || &answer[..4] != b"done" || answer[4] != 1 || answer[5] != 1 {
        wrong |= 64;
    }
    let written = unsafe { &*TO_WRITE.0.get() }[..64].iter().all(|&b| b == 0x77);
    if !written {
        wrong |= 128;
    }
    exit(wrong)
}
