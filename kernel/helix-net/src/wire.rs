//! Byte order helpers, the Internet checksum (RFC 1071), a small random number generator and the
//! IPv4 header (RFC 791).

use crate::Ip;

pub(crate) const ETH_HEADER: usize = 14;
pub(crate) const IP_HEADER: usize = 20;
/// Where the transport header starts in a frame the stack builds (it never sends IP options).
pub(crate) const TRANSPORT: usize = ETH_HEADER + IP_HEADER;
/// Ethernet frames shorter than this (without the FCS) are padded.
pub(crate) const MIN_FRAME: usize = 60;
/// The IP packet that fits in one Ethernet frame.
pub(crate) const MTU: usize = 1500;

pub(crate) const ETHERTYPE_IPV4: u16 = 0x0800;
pub(crate) const ETHERTYPE_ARP: u16 = 0x0806;
pub(crate) const PROTO_ICMP: u8 = 1;
pub(crate) const PROTO_TCP: u8 = 6;
pub(crate) const PROTO_UDP: u8 = 17;

pub(crate) const BROADCAST_MAC: [u8; 6] = [0xff; 6];
pub(crate) const BROADCAST_IP: Ip = [255; 4];
pub(crate) const ZERO_IP: Ip = [0; 4];

pub(crate) fn get16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

pub(crate) fn get32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub(crate) fn put16(b: &mut [u8], at: usize, value: u16) {
    b[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

pub(crate) fn put32(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

pub(crate) fn ip_at(b: &[u8], at: usize) -> Ip {
    [b[at], b[at + 1], b[at + 2], b[at + 3]]
}

pub(crate) fn mac_at(b: &[u8], at: usize) -> [u8; 6] {
    [b[at], b[at + 1], b[at + 2], b[at + 3], b[at + 4], b[at + 5]]
}

/// The one's complement sum of `data` as 16-bit big-endian words, added to `acc` and not yet
/// folded. Summing 32-bit words gives the same folded result with half the additions.
pub(crate) fn sum(data: &[u8], mut acc: u64) -> u64 {
    let (words, rest) = data.as_chunks::<4>();
    for w in words {
        acc += u32::from_be_bytes(*w) as u64;
    }
    let mut i = 0;
    while i + 1 < rest.len() {
        acc += get16(rest, i) as u64;
        i += 2;
    }
    if i < rest.len() {
        acc += (rest[i] as u64) << 8;
    }
    acc
}

/// Folds a sum to 16 bits and complements it: the value that goes in a checksum field. A packet
/// whose sum includes its own checksum folds to 0 when it is intact.
pub(crate) fn fold(mut acc: u64) -> u16 {
    while acc > 0xffff {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    !(acc as u16)
}

pub(crate) fn checksum(data: &[u8]) -> u16 {
    fold(sum(data, 0))
}

/// The sum of the pseudo-header that UDP and TCP checksums cover (RFC 768, RFC 9293 3.1).
pub(crate) fn pseudo(src: Ip, dst: Ip, proto: u8, len: usize) -> u64 {
    sum(&src, 0) + sum(&dst, 0) + proto as u64 + len as u64
}

/// SplitMix64: small and good enough for initial sequence numbers, ports and DHCP transaction
/// ids, all of which only need to be hard to guess from outside, not cryptographic.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }
}

pub(crate) fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A received IPv4 packet that passed the checks of `parse_ipv4`.
pub(crate) struct Ipv4<'a> {
    pub src: Ip,
    pub dst: Ip,
    pub proto: u8,
    /// The whole packet, header included, cut to its total length (Ethernet may pad).
    pub packet: &'a [u8],
    pub payload: &'a [u8],
}

/// Checks version, lengths and header checksum, and drops fragments: the stack never reassembles
/// (docs/nucleo.md, N15). Options are skipped, not interpreted.
pub(crate) fn parse_ipv4(p: &[u8]) -> Option<Ipv4<'_>> {
    if p.len() < IP_HEADER || p[0] >> 4 != 4 {
        return None;
    }
    let ihl = ((p[0] & 0x0f) as usize) * 4;
    let total = get16(p, 2) as usize;
    if ihl < IP_HEADER || total < ihl || total > p.len() {
        return None;
    }
    if checksum(&p[..ihl]) != 0 {
        return None;
    }
    let fragment = get16(p, 6);
    if fragment & 0x2000 != 0 || fragment & 0x1fff != 0 {
        return None;
    }
    Some(Ipv4 { src: ip_at(p, 12), dst: ip_at(p, 16), proto: p[9], packet: &p[..total], payload: &p[ihl..total] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_matches_rfc_1071_example() {
        // RFC 1071 section 3: the words 0001 f203 f4f5 f6f7 sum to ddf2 (complement 220d).
        let data = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
        assert_eq!(checksum(&data), !0xddf2);
        // An odd length pads with a zero byte.
        assert_eq!(checksum(&[0x12]), !0x1200);
    }

    #[test]
    fn a_header_with_its_checksum_folds_to_zero() {
        let mut header = [0x45, 0, 0, 20, 0, 1, 0x40, 0, 64, 6, 0, 0, 10, 0, 2, 15, 10, 0, 2, 2];
        let c = checksum(&header);
        put16(&mut header, 10, c);
        assert_eq!(checksum(&header), 0);
        assert!(parse_ipv4(&header).is_some());
        header[6] = 0x20; // more fragments
        let c = checksum(&{
            let mut h = header;
            put16(&mut h, 10, 0);
            h
        });
        put16(&mut header, 10, c);
        assert!(parse_ipv4(&header).is_none());
    }
}
