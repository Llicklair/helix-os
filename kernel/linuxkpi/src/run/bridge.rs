//! linuxkpi and `net` (docs/nucleo.md, hito N16, D4): to the network stack, linuxkpi is a network
//! card like virtio-net, by the same protocol (net-protocol.rs): it shares its control page and
//! its buffers with `net`, says READY, and from then on:
//! - a frame the driver received (netif_receive_skb, napi_gro_receive) is copied into a receive
//!   buffer of linuxkpi's, after a zero header, and goes to `net` in RX_READY; `net` gives the
//!   buffer back in RX_FREE;
//! - a frame `net` sends (TX_READY) is copied into an sk_buff of the pool and given to the driver
//!   (its ndo_start_xmit); its buffer goes back to `net` in TX_FREE at once, as it is copied;
//! - the counters and the link are on the control page.
//!
//! The copies are what a driver of Linux costs here: its sk_buffs are its own, and `net`'s buffers
//! are shared pages. With FAIL_AFTER (D3, R1 of N15), it stops after so many frames handed to the
//! driver, as virtio-net does, and the kernel starts it again.

use linuxkpi::layout::{net_device, net_device_ops, netdev_queue, sk_buff};

use super::protocol::{self as net, FRAME_MAX, HEADER, RX_BUFFERS, SHARED_PAGES, TX_BUFFERS, control};
use super::{kpi, sys};

/// Where the pages shared with `net` are.
const SHARED_AT: u64 = 0x2000_0000;
const NET: u64 = 0;
/// The driver says it cannot take the frame now (NETDEV_TX_BUSY).
const TX_BUSY: i32 = 0x10;

pub struct Bridge {
    pub shared: u64,
    /// The receive buffers linuxkpi holds (not given to `net`), a bit each.
    rx_ours: u64,
    received: u64,
    sent: u64,
    dropped: u64,
    rx_bytes: u64,
    tx_bytes: u64,
    pub handed: u64,
    pub fail_after: u64,
    /// A frame of `net`'s the driver could not take yet: its buffer and length.
    waiting: Option<(u32, u32)>,
}

impl Bridge {
    /// The shared pages made and given to `net` with READY and the start's number.
    pub fn start(dev: u64, number: u32, fail_after: u64) -> Bridge {
        if sys::memory(SHARED_AT, SHARED_PAGES) != 0 {
            kpi::fail("no memory for the pages shared with net");
        }
        let b = Bridge {
            shared: SHARED_AT,
            rx_ours: (1u64 << RX_BUFFERS) - 1,
            received: 0,
            sent: 0,
            dropped: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            handed: 0,
            fail_after,
            waiting: None,
        };
        let mac = kpi::r64(dev + net_device::DEV_ADDR as u64);
        for i in 0..6 {
            kpi::w8(SHARED_AT + control::MAC as u64 + i, kpi::r8(mac + i));
        }
        // The fourth counter, restarts seen: the keeper counts this driver's starts.
        kpi::w64(SHARED_AT + control::COUNTERS as u64 + 24, number as u64);
        b.link(dev);
        for buffer in 0..TX_BUFFERS {
            net::TX_FREE.push(SHARED_AT as usize, buffer);
        }
        loop {
            match sys::share(NET, &net::ready(number), SHARED_AT, SHARED_PAGES, true) {
                0 => break,
                sys::AGAIN => sys::sleep_until(sys::time() + 1), // `net` has not taken its messages yet
                e => kpi::fail(&alloc::format!("cannot share its pages with net ({e})")),
            }
        }
        b
    }

    /// A frame the driver received: to `net`, or dropped if `net` has no room for it.
    pub fn rx(&mut self, skb: u64) {
        let head = kpi::r64(skb + sk_buff::HEAD as u64);
        let frame = head + kpi::r16(skb + sk_buff::MAC_HEADER as u64) as u64;
        let data = kpi::r64(skb + sk_buff::DATA as u64);
        let len = kpi::r32(skb + sk_buff::LEN as u64) as u64 + (data - frame);
        self.received += 1;
        let buffer = self.rx_ours.trailing_zeros();
        if len as usize > FRAME_MAX || buffer >= RX_BUFFERS {
            self.dropped += 1;
            return;
        }
        let at = self.shared + net::rx_buffer(buffer) as u64;
        unsafe {
            core::ptr::write_bytes(at as *mut u8, 0, HEADER);
            core::ptr::copy_nonoverlapping(frame as *const u8, (at + HEADER as u64) as *mut u8, len as usize);
        }
        if net::RX_READY.push(self.shared as usize, buffer << 16 | len as u32) {
            self.rx_ours &= !(1 << buffer);
            self.rx_bytes += len;
        } else {
            self.dropped += 1;
        }
        self.counters();
    }

    /// One look: buffers `net` is done with back, and the frames it sends to the driver while the
    /// driver's queue takes them. Whether there was anything to do.
    pub fn pass(&mut self, dev: u64) -> bool {
        let base = self.shared as usize;
        let mut work = false;
        while let Some(buffer) = net::RX_FREE.pop(base) {
            work = true;
            if buffer < RX_BUFFERS {
                self.rx_ours |= 1 << buffer;
            }
        }
        let queue = kpi::r64(dev + net_device::_TX as u64);
        loop {
            if kpi::r64(queue + netdev_queue::STATE as u64) & 1 != 0 {
                break; // the driver stopped its queue (__QUEUE_STATE_DRV_XOFF) until it wakes it
            }
            let Some((buffer, length)) =
                self.waiting.take().or_else(|| net::TX_READY.pop(base).map(|entry| (entry >> 16, entry & 0xffff)))
            else {
                break;
            };
            work = true;
            if buffer >= TX_BUFFERS {
                continue; // not `net`'s to send
            }
            if length == 0 || length as usize > FRAME_MAX {
                net::TX_FREE.push(base, buffer);
                continue;
            }
            let skb = kpi::new_skb(FRAME_MAX);
            let at = self.shared + net::tx_buffer(buffer) as u64 + HEADER as u64;
            let data = kpi::r64(skb + sk_buff::DATA as u64);
            unsafe { core::ptr::copy_nonoverlapping(at as *const u8, data as *mut u8, length as usize) };
            kpi::w32(skb + sk_buff::TAIL as u64, kpi::r32(skb + sk_buff::TAIL as u64) + length);
            kpi::w32(skb + sk_buff::LEN as u64, length);
            kpi::w64(skb + sk_buff::DEV as u64, dev);
            kpi::w16(skb + sk_buff::PROTOCOL as u64, kpi::r16(data + 12));
            let ops = kpi::r64(dev + net_device::NETDEV_OPS as u64);
            let xmit: extern "C" fn(u64, u64) -> i32 =
                unsafe { core::mem::transmute(kpi::r64(ops + net_device_ops::NDO_START_XMIT as u64)) };
            if xmit(skb, dev) == TX_BUSY {
                kpi::free_skb(skb); // not taken: once more when its queue wakes
                self.waiting = Some((buffer, length));
                break;
            }
            net::TX_FREE.push(base, buffer);
            self.handed += 1;
            self.sent += 1;
            self.tx_bytes += length as u64;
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
            kpi::w64(at + i as u64 * 8, v);
        }
        kpi::w64(self.shared + control::RX_BYTES as u64, self.rx_bytes);
        kpi::w64(self.shared + control::TX_BYTES as u64, self.tx_bytes);
    }

    /// Whether the card has its link, on the control page.
    pub fn link(&self, dev: u64) {
        kpi::w32(self.shared + control::LINK as u64, kpi::carrier(dev) as u32);
    }
}
