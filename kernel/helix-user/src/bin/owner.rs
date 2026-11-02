//! Keeps a page of its own (the kernel maps it at OWNER_PAGE, filled with a pattern) and
//! checks it over and over: if another program could write there, it would see it, and
//! would end with 1.
#![no_std]
#![no_main]

use helix_user::OWNER_PAGE;

#[unsafe(no_mangle)]
pub extern "C" fn _start(_arg: u64) -> ! {
    helix_user::write("owner: started\n");
    let page = OWNER_PAGE as *const u64;
    loop {
        for i in 0..512 {
            if unsafe { page.add(i).read_volatile() } != 0x4845_4c49_5800_0000 + i as u64 {
                helix_user::write("owner: my page was changed\n");
                helix_user::exit(1);
            }
        }
        helix_user::time();
    }
}
