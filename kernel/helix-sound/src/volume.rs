//! The volume the sound server applies (docs/ampliacion.md, S2), and how it is asked for and kept.
//!
//! The volume is linear in amplitude, from 0 to 100: at 50, half. Each sample of the mix (the sum of
//! every client's) becomes trunc(sum × volume / 100), toward zero as integer division goes, in 64
//! bits, and is then saturated to 16 bits as D4 did; in silence, 0. So at 50 an even sample comes out
//! exactly halved and an odd one halved without its half (7 → 3, −7 → −3); at 100 it is unchanged
//! (D4 and H1 compare samples one by one, and the server starts at 100).
//!
//! The control, on the server's socket: a client that starts with VOLUME_MAGIC instead of
//! helix_sound::MAGIC does not play. It asks for the volume or changes it, and goes:
//!
//! ```text
//! client → server   "HVOL", order (u32: 0 ask, 1 set), volume (u16, 0 to 100), muted (u16, 0 or 1),
//!                   0 (u32): 16 bytes
//! server → client   0 or -EINVAL (i32), volume (u16), muted (u16): 8 bytes
//! ```

pub const VOLUME_MAGIC: &[u8; 4] = b"HVOL";
pub const REQUEST: usize = 16;
pub const ANSWER: usize = 8;
pub const ASK: u32 = 0;
pub const SET: u32 = 1;
pub const FULL: u16 = 100;
/// Where the server keeps it while the machine is on: it ends when idle and starts again on demand.
pub const STATE: &str = "/tmp/helix/sound.state";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Volume {
    pub level: u16,
    pub muted: bool,
}

impl Default for Volume {
    fn default() -> Self {
        Volume { level: FULL, muted: false }
    }
}

impl Volume {
    /// One sample of the mix at this volume.
    #[inline]
    pub fn apply(self, sum: i64) -> i16 {
        if self.muted {
            return 0;
        }
        let scaled = sum * self.level.min(FULL) as i64 / FULL as i64;
        scaled.clamp(i16::MIN as i64, i16::MAX as i64) as i16
    }

    /// As STATE keeps it: "volume N" and "muted 0|1", a line each.
    pub fn to_text(self) -> String {
        format!("volume {}\nmuted {}\n", self.level, self.muted as u8)
    }

    /// What STATE says, or None if it is not that.
    pub fn from_text(text: &str) -> Option<Volume> {
        let (mut level, mut muted) = (None, None);
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("volume", n)) => level = n.trim().parse::<u16>().ok().filter(|&n| n <= FULL),
                Some(("muted", m)) => muted = matches!(m.trim(), "0" | "1").then(|| m.trim() == "1"),
                _ => {}
            }
        }
        Some(Volume { level: level?, muted: muted? })
    }
}

pub fn request(order: u32, v: Volume) -> [u8; REQUEST] {
    let mut r = [0u8; REQUEST];
    r[..4].copy_from_slice(VOLUME_MAGIC);
    r[4..8].copy_from_slice(&order.to_le_bytes());
    r[8..10].copy_from_slice(&v.level.to_le_bytes());
    r[10..12].copy_from_slice(&(v.muted as u16).to_le_bytes());
    r
}

/// (order, volume) of a request; None if it is not one, or asks for what cannot be (a volume over
/// 100, a silence that is not 0 or 1, an order that is not ASK or SET).
pub fn read_request(r: &[u8]) -> Option<(u32, Volume)> {
    if r.len() < REQUEST || &r[..4] != VOLUME_MAGIC {
        return None;
    }
    let order = u32::from_le_bytes(r[4..8].try_into().unwrap());
    let level = u16::from_le_bytes([r[8], r[9]]);
    let muted = u16::from_le_bytes([r[10], r[11]]);
    if order > SET || level > FULL || muted > 1 {
        return None;
    }
    Some((order, Volume { level, muted: muted == 1 }))
}

pub fn answer(status: i32, v: Volume) -> [u8; ANSWER] {
    let mut a = [0u8; ANSWER];
    a[..4].copy_from_slice(&status.to_le_bytes());
    a[4..6].copy_from_slice(&v.level.to_le_bytes());
    a[6..8].copy_from_slice(&(v.muted as u16).to_le_bytes());
    a
}

pub fn read_answer(a: &[u8]) -> Option<(i32, Volume)> {
    if a.len() < ANSWER {
        return None;
    }
    let status = i32::from_le_bytes(a[..4].try_into().unwrap());
    Some((status, Volume { level: u16::from_le_bytes([a[4], a[5]]), muted: u16::from_le_bytes([a[6], a[7]]) == 1 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF: Volume = Volume { level: 50, muted: false };

    /// S2.1: at half volume every sample of the whole range is exactly s / 2, toward zero.
    #[test]
    fn half_halves_every_sample() {
        for s in i16::MIN..=i16::MAX {
            let out = HALF.apply(s as i64);
            assert_eq!(out as i32, s as i32 / 2, "sample {s}");
            if s % 2 == 0 {
                assert_eq!(out as i32 * 2, s as i32, "an even sample {s} is exactly halved");
            }
        }
        assert_eq!(HALF.apply(7), 3);
        assert_eq!(HALF.apply(-7), -3);
    }

    #[test]
    fn full_leaves_them_as_they_are() {
        for s in i16::MIN..=i16::MAX {
            assert_eq!(Volume::default().apply(s as i64), s);
        }
    }

    #[test]
    fn silence_and_zero_are_zero() {
        let muted = Volume { level: 100, muted: true };
        let zero = Volume { level: 0, muted: false };
        for s in [i16::MIN, -1, 0, 1, 12345, i16::MAX] {
            assert_eq!(muted.apply(s as i64), 0);
            assert_eq!(zero.apply(s as i64), 0);
        }
    }

    /// Two clients summed past 16 bits: at full volume it saturates as D4; at half, the sum is
    /// halved first, so it fits.
    #[test]
    fn the_sum_is_scaled_before_it_saturates() {
        let sum = 30_000i64 + 20_000;
        assert_eq!(Volume::default().apply(sum), i16::MAX);
        assert_eq!(Volume::default().apply(-sum), i16::MIN);
        assert_eq!(HALF.apply(sum), 25_000);
        assert_eq!(HALF.apply(-sum), -25_000);
        assert_eq!(Volume { level: 30, muted: false }.apply(-32_768), -9_830);
    }

    #[test]
    fn the_control_goes_and_comes_back() {
        let v = Volume { level: 42, muted: true };
        assert_eq!(read_request(&request(SET, v)), Some((SET, v)));
        assert_eq!(read_request(&request(ASK, Volume::default())), Some((ASK, Volume::default())));
        let mut bad = request(SET, v);
        bad[8] = 101;
        assert_eq!(read_request(&bad), None);
        let mut bad = request(SET, v);
        bad[10] = 2;
        assert_eq!(read_request(&bad), None);
        assert_eq!(read_request(b"HSND\0\0\0\0\0\0\0\0\0\0\0\0"), None);
        assert_eq!(read_answer(&answer(-22, v)), Some((-22, v)));
    }

    #[test]
    fn kept_as_text() {
        let v = Volume { level: 7, muted: true };
        assert_eq!(Volume::from_text(&v.to_text()), Some(v));
        assert_eq!(Volume::from_text("volume 101\nmuted 0\n"), None);
        assert_eq!(Volume::from_text("volume 50\n"), None);
    }
}
