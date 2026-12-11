//! SHA-256 (FIPS 180-4), written here: nothing from outside the repository runs in ring 3
//! either. The driver hashes the disk with it, and the file server what it reads.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    filled: usize,
    length: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub const fn new() -> Self {
        Sha256 {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            block: [0; 64],
            filled: 0,
            length: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.length += data.len() as u64;
        if self.filled > 0 {
            let n = (64 - self.filled).min(data.len());
            self.block[self.filled..self.filled + n].copy_from_slice(&data[..n]);
            self.filled += n;
            data = &data[n..];
            if self.filled < 64 {
                return;
            }
            let block = self.block;
            self.compress(&block);
            self.filled = 0;
        }
        let whole = data.len() / 64 * 64;
        if whole > 0 {
            self.compress_blocks(&data[..whole]);
            data = &data[whole..];
        }
        self.block[..data.len()].copy_from_slice(data);
        self.filled = data.len();
    }

    pub fn finish(mut self) -> [u8; 32] {
        let bits = self.length.wrapping_mul(8);
        let mut tail = [0u8; 72];
        tail[0] = 0x80;
        let pad = if self.filled < 56 { 56 - self.filled } else { 120 - self.filled };
        tail[pad..pad + 8].copy_from_slice(&bits.to_be_bytes());
        let length = self.length;
        self.update(&tail[..pad + 8]);
        self.length = length;
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    /// Whole blocks (`data.len()` a multiple of 64): with the CPU's SHA instructions if it has
    /// them, or one at a time in plain Rust.
    fn compress_blocks(&mut self, data: &[u8]) {
        if sha_ni::usable() {
            unsafe { sha_ni::compress(&mut self.state, data) };
            return;
        }
        for block in data.as_chunks::<64>().0 {
            self.compress_plain(block.try_into().unwrap());
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        self.compress_blocks(block);
    }

    fn compress_plain(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
}

/// SHA-256 with the CPU's SHA extensions (Intel SDM: SHA256RNDS2, SHA256MSG1, SHA256MSG2), when
/// CPUID says it has them and SSSE3. Hito N13 (2026-11-14): the file server checks every content
/// of the sealed disk the first time it reads it, and loading the desktop reads hundreds of MiB;
/// under QEMU's emulation the hash in plain Rust was about a fifth of the whole machine's time,
/// and QEMU (TCG) emulates these instructions as a whole. The register layout is the SDM's: one
/// register holds the state words A, B, E, F (A in the highest lane), another C, D, G, H, and
/// xmm0 the next two message words with their round constants. Before the first use, a known
/// answer (FIPS 180-4's "abc") is checked against the plain code; if it differs, the plain code
/// is used. Ring 3 has the SSE registers as its own (the kernel gives them at first use), and no
/// Rust code of this target uses them, so the assembly may.
#[cfg(target_arch = "x86_64")]
mod sha_ni {
    use core::sync::atomic::{AtomicU8, Ordering};

    /// 0: not known yet; 1: no; 2: yes.
    static USABLE: AtomicU8 = AtomicU8::new(0);

    #[repr(C, align(16))]
    struct Aligned<T>(T);

    static K16: Aligned<[u32; 64]> = Aligned(super::K);
    /// pshufb: each 32-bit word's bytes reversed (the message is big-endian).
    static SWAP: Aligned<[u8; 16]> = Aligned([3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12]);

    /// Never the CPU's instructions from now on (the kernel's: see `plain_only`).
    pub fn refuse() {
        USABLE.store(1, Ordering::Relaxed);
    }

    pub fn usable() -> bool {
        match USABLE.load(Ordering::Relaxed) {
            1 => false,
            2 => true,
            _ => {
                let yes = has_it() && agrees();
                USABLE.store(if yes { 2 } else { 1 }, Ordering::Relaxed);
                yes
            }
        }
    }

    fn has_it() -> bool {
        // CPUID.7.0:EBX bit 29 is SHA; CPUID.1:ECX bit 9 is SSSE3 (pshufb, palignr).
        let (max, _) = cpuid(0, 0);
        if max < 7 {
            return false;
        }
        let (_, ecx1) = cpuid(1, 0);
        let (ebx7, _) = cpuid(7, 0);
        ebx7 & (1 << 29) != 0 && ecx1 & (1 << 9) != 0
    }

    /// (eax, ecx) of leaf 0 and 1 as asked, (ebx, ecx) of leaf 7: what is needed here.
    fn cpuid(leaf: u32, sub: u32) -> (u32, u32) {
        let r = core::arch::x86_64::__cpuid_count(leaf, sub);
        if leaf == 7 { (r.ebx, r.ecx) } else { (r.eax, r.ecx) }
    }

    /// The hash of "abc" both ways.
    fn agrees() -> bool {
        let mut block = [0u8; 64];
        block[..3].copy_from_slice(b"abc");
        block[3] = 0x80;
        block[63] = 24;
        let mut plain = super::Sha256::new();
        plain.compress_plain(&block);
        let mut fast = super::Sha256::new().state;
        unsafe { compress(&mut fast, &block) };
        plain.state == fast && fast[0] == 0xba7816bf && fast[7] == 0xf20015ad
    }

    /// One group of four rounds: the message words in `$m` plus their constants at `$k` bytes
    /// into the table, two rounds into the C, D, G, H register (which becomes A, B, E, F), and
    /// two more back.
    macro_rules! rounds {
        ($m:literal, $k:literal) => {
            concat!(
                "movdqa xmm0, ",
                $m,
                "\n",
                "paddd xmm0, [{k} + ",
                $k,
                "]\n",
                "sha256rnds2 xmm2, xmm1, xmm0\n",
                "pshufd xmm0, xmm0, 0x0E\n",
                "sha256rnds2 xmm1, xmm2, xmm0\n",
            )
        };
    }

    /// The next four message words into `$w` (which holds those of 16 before): σ0 of the next
    /// ones (MSG1, with `$w1`, those of 12 before), those of 7 before (from `$w2` and `$w3`,
    /// 8 and 4 before), and σ1 of the last two (MSG2, with `$w3`).
    macro_rules! schedule {
        ($w:literal, $w1:literal, $w2:literal, $w3:literal) => {
            concat!(
                "sha256msg1 ",
                $w,
                ", ",
                $w1,
                "\n",
                "movdqa xmm10, ",
                $w3,
                "\n",
                "palignr xmm10, ",
                $w2,
                ", 4\n",
                "paddd ",
                $w,
                ", xmm10\n",
                "sha256msg2 ",
                $w,
                ", ",
                $w3,
                "\n",
            )
        };
    }

    /// Hashes `data` (whole 64-byte blocks) into `state`. The caller knows the CPU has SHA and
    /// SSSE3.
    pub unsafe fn compress(state: &mut [u32; 8], data: &[u8]) {
        let blocks = data.len() / 64;
        if blocks == 0 {
            return;
        }
        unsafe {
            core::arch::asm!(
                // The state, as the SDM's layout: xmm1 = [F, E, B, A], xmm2 = [H, G, D, C] (lane 0 first).
                "movdqu xmm10, [{s}]",
                "movdqu xmm2, [{s} + 16]",
                "pshufd xmm10, xmm10, 0x1B",
                "pshufd xmm2, xmm2, 0x1B",
                "movdqa xmm1, xmm2",
                "punpckhqdq xmm1, xmm10",
                "punpcklqdq xmm2, xmm10",
                "movdqa xmm7, [{swap}]",
                "2:",
                "movdqa xmm8, xmm1",
                "movdqa xmm9, xmm2",
                "movdqu xmm3, [{d}]",
                "pshufb xmm3, xmm7",
                "movdqu xmm4, [{d} + 16]",
                "pshufb xmm4, xmm7",
                "movdqu xmm5, [{d} + 32]",
                "pshufb xmm5, xmm7",
                "movdqu xmm6, [{d} + 48]",
                "pshufb xmm6, xmm7",
                rounds!("xmm3", "0"),
                rounds!("xmm4", "16"),
                rounds!("xmm5", "32"),
                rounds!("xmm6", "48"),
                schedule!("xmm3", "xmm4", "xmm5", "xmm6"),
                rounds!("xmm3", "64"),
                schedule!("xmm4", "xmm5", "xmm6", "xmm3"),
                rounds!("xmm4", "80"),
                schedule!("xmm5", "xmm6", "xmm3", "xmm4"),
                rounds!("xmm5", "96"),
                schedule!("xmm6", "xmm3", "xmm4", "xmm5"),
                rounds!("xmm6", "112"),
                schedule!("xmm3", "xmm4", "xmm5", "xmm6"),
                rounds!("xmm3", "128"),
                schedule!("xmm4", "xmm5", "xmm6", "xmm3"),
                rounds!("xmm4", "144"),
                schedule!("xmm5", "xmm6", "xmm3", "xmm4"),
                rounds!("xmm5", "160"),
                schedule!("xmm6", "xmm3", "xmm4", "xmm5"),
                rounds!("xmm6", "176"),
                schedule!("xmm3", "xmm4", "xmm5", "xmm6"),
                rounds!("xmm3", "192"),
                schedule!("xmm4", "xmm5", "xmm6", "xmm3"),
                rounds!("xmm4", "208"),
                schedule!("xmm5", "xmm6", "xmm3", "xmm4"),
                rounds!("xmm5", "224"),
                schedule!("xmm6", "xmm3", "xmm4", "xmm5"),
                rounds!("xmm6", "240"),
                "paddd xmm1, xmm8",
                "paddd xmm2, xmm9",
                "add {d}, 64",
                "dec {n}",
                "jnz 2b",
                // Back to a, b, c, d, e, f, g, h.
                "movdqa xmm10, xmm1",
                "punpckhqdq xmm10, xmm2",
                "pshufd xmm10, xmm10, 0xB1",
                "movdqu [{s}], xmm10",
                "punpcklqdq xmm1, xmm2",
                "pshufd xmm1, xmm1, 0xB1",
                "movdqu [{s} + 16], xmm1",
                s = in(reg) state.as_mut_ptr(),
                d = inout(reg) data.as_ptr() => _,
                n = inout(reg) blocks => _,
                k = in(reg) K16.0.as_ptr(),
                swap = in(reg) SWAP.0.as_ptr(),
                options(nostack),
            );
        }
    }
}

/// Off x86_64 there are no such instructions: the host tests of the programs that include this
/// file (helix-get, helix-install, fat), on an ARM machine, always hash in plain Rust.
#[cfg(not(target_arch = "x86_64"))]
mod sha_ni {
    pub fn refuse() {}

    pub fn usable() -> bool {
        false
    }

    pub unsafe fn compress(_: &mut [u32; 8], _: &[u8]) {
        unreachable!("usable() is false off x86_64")
    }
}

/// The SHA-256 of `data`.
/// The kernel's own copy of this file (helix-kernel includes it): ring 0 does not have the SSE
/// registers to itself (they hold a task's, and CR0.TS may be set for the next one), so the
/// kernel calls this before its first hash and hashes in plain Rust. The first system boot with
/// the CPU's instructions here stopped on #NM in the login thread's PBKDF2.
pub fn plain_only() {
    sha_ni::refuse();
}

pub fn hash(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finish()
}

/// `digest` in hexadecimal, as sha256sum writes it.
pub fn hex(digest: &[u8; 32]) -> [u8; 64] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 64];
    for (i, b) in digest.iter().enumerate() {
        out[i * 2] = DIGITS[(b >> 4) as usize];
        out[i * 2 + 1] = DIGITS[(b & 15) as usize];
    }
    out
}
