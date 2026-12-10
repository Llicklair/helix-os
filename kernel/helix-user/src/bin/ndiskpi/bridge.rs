//! ndiskpi and `net` (docs/nucleo.md, hito N17, W4): to the network stack, ndiskpi is a network
//! card like virtio-net, by the same protocol (net-protocol.rs): it shares its control page and its
//! buffers with `net`, says READY, and from then on:
//! - a frame `net` sends (TX_READY) goes to the driver as it is, in place: a NET_BUFFER_LIST of
//!   ndiskpi's, its one NET_BUFFER and its MDL describing the send buffer, which is DMA memory, so
//!   that the scatter-gather list the driver asks for is the buffer's own physical address. The
//!   buffer goes back to `net` (TX_FREE) when the driver completes the list;
//! - a frame the driver indicates is copied into a receive buffer, after a zero header, and goes to
//!   `net` in RX_READY; `net` gives the buffer back in RX_FREE; the driver's lists are given back to
//!   it on the next pass (MiniportReturnNetBufferLists), never from inside its indication;
//! - the counters and the link are on the control page.
//!
//! With FAIL_AFTER (R1 of N15), it stops after so many frames handed to the driver, as virtio-net
//! does, and the kernel starts it again.

use alloc::vec::Vec;

use helix_user::net::{self, FRAME_MAX, HEADER, RX_BUFFERS, SHARED_PAGES, TX_BUFFERS, control};
use ndiskpi::layout::{mdl, net_buffer as nb, net_buffer_list as nbl};

use super::util;
use super::world::{self, fail, r16, r32, r64, w32, w64};

const NET: u64 = 0;
/// The entries of NetBufferListInfo ndiskpi gives each list room for (layout.py).
pub const NBL_INFO: u64 = 64;
/// A NET_BUFFER_LIST of ndiskpi's: the list and room for all its information.
pub const NBL_BYTES: u64 = nbl::NET_BUFFER_LIST_INFO as u64 + NBL_INFO * 8;

/// A list ndiskpi sends: its NET_BUFFER_LIST, NET_BUFFER and MDL, made once for each send buffer.
struct Send {
    nbl: u64,
    nb: u64,
    mdl: u64,
}

pub struct Bridge {
    pub shared: u64,
    sends: Vec<Send>,
    /// The send buffers the driver has now (a bit each).
    with_driver: u64,
    /// The receive buffers ndiskpi holds (not given to `net`), a bit each.
    rx_ours: u64,
    /// The driver's lists to give back on the next pass, and how many.
    to_return: Vec<u64>,
    received: u64,
    sent: u64,
    dropped: u64,
    rx_bytes: u64,
    tx_bytes: u64,
    pub handed: u64,
    pub fail_after: u64,
}

impl Bridge {
    /// The shared pages made (DMA memory: the driver's card reads the send buffers in place), the
    /// card's address and link on them, and given to `net` with READY and the start's number.
    pub fn start(mac: [u8; 6], link: bool, number: u32, fail_after: u64, source: u64) -> Bridge {
        let Some((shared, _)) = world::dma(SHARED_PAGES * world::PAGE) else {
            fail("no memory for the pages shared with net");
        };
        world::zero(shared, SHARED_PAGES * world::PAGE);
        let mut sends = Vec::new();
        for buffer in 0..TX_BUFFERS {
            let at = shared + net::tx_buffer(buffer) as u64 + HEADER as u64;
            let list = world::allocate(NBL_BYTES, 16);
            let one = world::allocate(nb::SIZE as u64, 16);
            let m = world::allocate(mdl::SIZE as u64 + 16, 16);
            if list == 0 || one == 0 || m == 0 {
                fail("no memory for the lists it sends");
            }
            util::describe(m, at, 0);
            w64(one + nb::CURRENT_MDL as u64, m);
            w64(one + nb::MDL_CHAIN as u64, m);
            w64(list + nbl::FIRST_NET_BUFFER as u64, one);
            w64(list + nbl::SOURCE_HANDLE as u64, source);
            // Which send buffer the list is: in what NDIS leaves to the protocol.
            w64(list + nbl::PROTOCOL_RESERVED as u64, buffer as u64);
            sends.push(Send { nbl: list, nb: one, mdl: m });
        }
        let b = Bridge {
            shared,
            sends,
            with_driver: 0,
            rx_ours: (1u64 << RX_BUFFERS) - 1,
            to_return: Vec::new(),
            received: 0,
            sent: 0,
            dropped: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            handed: 0,
            fail_after,
        };
        for (i, byte) in mac.iter().enumerate() {
            world::w8(shared + control::MAC as u64 + i as u64, *byte);
        }
        // The fourth counter, restarts seen: the keeper counts this driver's starts.
        w64(shared + control::COUNTERS as u64 + 24, number as u64);
        // The link before READY: `net` reads it as soon as it has the pages, and a link that seems
        // to go and come back makes it ask DHCP again (N15's R5 saw that, after R1's restart).
        b.link(link);
        for buffer in 0..TX_BUFFERS {
            net::TX_FREE.push(shared as usize, buffer);
        }
        loop {
            match helix_user::share(NET, &net::ready(number), shared, SHARED_PAGES, true) {
                0 => break,
                helix_user::error::AGAIN => helix_user::sleep_until(helix_user::time() + 1),
                e => fail(&alloc::format!("cannot share its pages with net ({e})")),
            }
        }
        b
    }

    /// The frames of the lists the driver indicates: each NET_BUFFER's bytes, from its current MDL
    /// and offset, copied to `net`; the lists kept to give back on the next pass, unless the driver
    /// takes them back itself when the indication returns (NDIS_RECEIVE_FLAGS_RESOURCES).
    pub fn received(&mut self, mut list: u64, give_back: bool) {
        let first = list;
        while list != 0 {
            let mut one = r64(list + nbl::FIRST_NET_BUFFER as u64);
            while one != 0 {
                self.frame(one);
                one = r64(one + nb::NEXT as u64);
            }
            list = r64(list + nbl::NEXT as u64);
        }
        if give_back {
            self.to_return.push(first);
        }
        self.counters();
    }

    fn frame(&mut self, one: u64) {
        let len = r32(one + nb::DATA_LENGTH as u64) as usize;
        self.received += 1;
        let buffer = self.rx_ours.trailing_zeros();
        if len > FRAME_MAX || buffer >= RX_BUFFERS {
            self.dropped += 1;
            return;
        }
        let to = self.shared + net::rx_buffer(buffer) as u64;
        world::zero(to, HEADER as u64);
        // The bytes, MDL after MDL from the current one and its offset.
        let mut m = r64(one + nb::CURRENT_MDL as u64);
        let mut offset = r32(one + nb::CURRENT_MDL_OFFSET as u64) as u64;
        let mut copied = 0usize;
        while copied < len && m != 0 {
            let at = r64(m + mdl::MAPPED_SYSTEM_VA as u64) + offset;
            let have = (r32(m + mdl::BYTE_COUNT as u64) as u64).saturating_sub(offset) as usize;
            let n = have.min(len - copied);
            unsafe {
                core::ptr::copy_nonoverlapping(at as *const u8, (to + (HEADER + copied) as u64) as *mut u8, n);
            }
            copied += n;
            offset = 0;
            m = r64(m + mdl::NEXT as u64);
        }
        if copied < len {
            self.dropped += 1;
            return;
        }
        if net::RX_READY.push(self.shared as usize, buffer << 16 | len as u32) {
            self.rx_ours &= !(1 << buffer);
            self.rx_bytes += len as u64;
        } else {
            self.dropped += 1;
        }
    }

    /// The lists to give back to the driver now (after its indication returned).
    pub fn to_give_back(&mut self) -> Vec<u64> {
        core::mem::take(&mut self.to_return)
    }

    /// The driver is done with these lists of ndiskpi's: their send buffers go back to `net`.
    pub fn sent(&mut self, mut list: u64) {
        let base = self.shared as usize;
        while list != 0 {
            let next = r64(list + nbl::NEXT as u64);
            let buffer = r64(list + nbl::PROTOCOL_RESERVED as u64) as u32;
            if buffer < TX_BUFFERS && self.with_driver & (1 << buffer) != 0 {
                self.with_driver &= !(1 << buffer);
                net::TX_FREE.push(base, buffer);
            }
            list = next;
        }
        self.counters();
    }

    /// One look: buffers `net` is done with back, and the frames it sends, each to the driver as a
    /// list of one (`send`). Whether there was anything to do.
    pub fn pass(&mut self, send: &mut dyn FnMut(u64)) -> bool {
        let base = self.shared as usize;
        let mut work = false;
        while let Some(buffer) = net::RX_FREE.pop(base) {
            work = true;
            if buffer < RX_BUFFERS {
                self.rx_ours |= 1 << buffer;
            }
        }
        while let Some(entry) = net::TX_READY.pop(base) {
            work = true;
            let (buffer, length) = (entry >> 16, entry & 0xffff);
            if buffer >= TX_BUFFERS || self.with_driver & (1 << buffer) != 0 {
                continue; // not `net`'s to send
            }
            if length == 0 || length as usize > FRAME_MAX {
                net::TX_FREE.push(base, buffer);
                continue;
            }
            let s = &self.sends[buffer as usize];
            let at = self.shared + net::tx_buffer(buffer) as u64 + HEADER as u64;
            util::describe(s.mdl, at, length);
            w64(s.nb + nb::NEXT as u64, 0);
            w64(s.nb + nb::CURRENT_MDL as u64, s.mdl);
            w32(s.nb + nb::CURRENT_MDL_OFFSET as u64, 0);
            w64(s.nb + nb::DATA_LENGTH as u64, length as u64);
            w64(s.nb + nb::MDL_CHAIN as u64, s.mdl);
            w32(s.nb + nb::DATA_OFFSET as u64, 0);
            w64(s.nbl + nbl::NEXT as u64, 0);
            w32(s.nbl + nbl::STATUS as u64, 0);
            world::zero(s.nbl + nbl::NET_BUFFER_LIST_INFO as u64, NBL_INFO * 8); // no offloads asked
            self.with_driver |= 1 << buffer;
            self.handed += 1;
            self.sent += 1;
            self.tx_bytes += length as u64;
            send(s.nbl);
            if self.handed == self.fail_after {
                super::trespass("FAIL_AFTER: stopped in the middle of traffic");
            }
        }
        if work {
            self.counters();
        }
        work
    }

    fn counters(&self) {
        let at = self.shared + control::COUNTERS as u64;
        for (i, v) in [self.received, self.sent, self.dropped].into_iter().enumerate() {
            w64(at + i as u64 * 8, v);
        }
        w64(self.shared + control::RX_BYTES as u64, self.rx_bytes);
        w64(self.shared + control::TX_BYTES as u64, self.tx_bytes);
    }

    /// Whether the card has its link, on the control page.
    pub fn link(&self, up: bool) {
        w32(self.shared + control::LINK as u64, up as u32);
    }
}

/// The frame's first bytes, for what ndiskpi says of the first few: its EtherType.
pub fn ether_type(one: u64) -> u16 {
    let m = r64(one + nb::CURRENT_MDL as u64);
    if m == 0 {
        return 0;
    }
    let at = r64(m + mdl::MAPPED_SYSTEM_VA as u64) + r32(one + nb::CURRENT_MDL_OFFSET as u64) as u64;
    r16(at + 12).swap_bytes()
}
