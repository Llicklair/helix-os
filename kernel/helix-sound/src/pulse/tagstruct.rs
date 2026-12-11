//! PulseAudio's tagstruct (pulsecore/tagstruct.c, 16.1): each value a tag byte and its bytes,
//! numbers big-endian. What a packet of the native protocol carries.

pub const STRING: u8 = b't';
pub const STRING_NULL: u8 = b'N';
pub const U32: u8 = b'L';
pub const U8: u8 = b'B';
pub const U64: u8 = b'R';
pub const S64: u8 = b'r';
pub const SAMPLE_SPEC: u8 = b'a';
pub const ARBITRARY: u8 = b'x';
pub const TRUE: u8 = b'1';
pub const FALSE: u8 = b'0';
pub const TIMEVAL: u8 = b'T';
pub const USEC: u8 = b'U';
pub const CHANNEL_MAP: u8 = b'm';
pub const CVOLUME: u8 = b'v';
pub const PROPLIST: u8 = b'P';
pub const VOLUME: u8 = b'V';
pub const FORMAT_INFO: u8 = b'f';

/// A sample spec as the protocol carries it: format (pa_sample_format_t), channels, rate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SampleSpec {
    pub format: u8,
    pub channels: u8,
    pub rate: u32,
}

/// A tagstruct being written.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.push(U32);
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.extend_from_slice(&[U8, v]);
        self
    }
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.0.push(U64);
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn s64(&mut self, v: i64) -> &mut Self {
        self.0.push(S64);
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn usec(&mut self, v: u64) -> &mut Self {
        self.0.push(USEC);
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn boolean(&mut self, v: bool) -> &mut Self {
        self.0.push(if v { TRUE } else { FALSE });
        self
    }
    /// A string, or the null string.
    pub fn string(&mut self, s: Option<&str>) -> &mut Self {
        match s {
            Some(s) => {
                self.0.push(STRING);
                self.0.extend_from_slice(s.as_bytes());
                self.0.push(0);
            }
            None => self.0.push(STRING_NULL),
        }
        self
    }
    pub fn arbitrary(&mut self, b: &[u8]) -> &mut Self {
        self.0.push(ARBITRARY);
        self.0.extend_from_slice(&(b.len() as u32).to_be_bytes());
        self.0.extend_from_slice(b);
        self
    }
    pub fn sample_spec(&mut self, s: SampleSpec) -> &mut Self {
        self.0.extend_from_slice(&[SAMPLE_SPEC, s.format, s.channels]);
        self.0.extend_from_slice(&s.rate.to_be_bytes());
        self
    }
    pub fn channel_map(&mut self, map: &[u8]) -> &mut Self {
        self.0.extend_from_slice(&[CHANNEL_MAP, map.len() as u8]);
        self.0.extend_from_slice(map);
        self
    }
    pub fn cvolume(&mut self, volumes: &[u32]) -> &mut Self {
        self.0.extend_from_slice(&[CVOLUME, volumes.len() as u8]);
        for v in volumes {
            self.0.extend_from_slice(&v.to_be_bytes());
        }
        self
    }
    pub fn volume(&mut self, v: u32) -> &mut Self {
        self.0.push(VOLUME);
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn timeval(&mut self, sec: u32, usec: u32) -> &mut Self {
        self.0.push(TIMEVAL);
        self.0.extend_from_slice(&sec.to_be_bytes());
        self.0.extend_from_slice(&usec.to_be_bytes());
        self
    }
    /// A proplist: each key, its value's length and its value (strings end in their 0), then the
    /// null string.
    pub fn proplist(&mut self, props: &[(&str, &[u8])]) -> &mut Self {
        self.0.push(PROPLIST);
        for (key, value) in props {
            self.string(Some(key));
            self.u32(value.len() as u32);
            self.arbitrary(value);
        }
        self.string(None)
    }
    /// A format info of PCM (PA_ENCODING_PCM), with no properties.
    pub fn format_info_pcm(&mut self) -> &mut Self {
        self.0.push(FORMAT_INFO);
        self.u8(1);
        self.proplist(&[])
    }
}

/// A tagstruct being read. Every getter says None for a value that is not there or not of its tag.
pub struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8]) -> Reader<'a> {
        Reader { b, at: 0 }
    }

    pub fn eof(&self) -> bool {
        self.at >= self.b.len()
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len())?;
        let out = &self.b[self.at..end];
        self.at = end;
        Some(out)
    }

    fn tag(&mut self, tag: u8) -> Option<()> {
        (*self.b.get(self.at)? == tag).then(|| self.at += 1)
    }

    fn be32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn be64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.tag(U32)?;
        self.be32()
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.tag(U8)?;
        Some(self.take(1)?[0])
    }
    pub fn u64(&mut self) -> Option<u64> {
        self.tag(U64)?;
        self.be64()
    }
    pub fn s64(&mut self) -> Option<i64> {
        self.tag(S64)?;
        Some(self.be64()? as i64)
    }
    pub fn usec(&mut self) -> Option<u64> {
        self.tag(USEC)?;
        self.be64()
    }
    pub fn boolean(&mut self) -> Option<bool> {
        match *self.b.get(self.at)? {
            TRUE => {
                self.at += 1;
                Some(true)
            }
            FALSE => {
                self.at += 1;
                Some(false)
            }
            _ => None,
        }
    }
    /// A string (Some(None) for the null string).
    pub fn string(&mut self) -> Option<Option<&'a str>> {
        if self.tag(STRING_NULL).is_some() {
            return Some(None);
        }
        self.tag(STRING)?;
        let len = self.b[self.at..].iter().position(|&c| c == 0)?;
        let s = core::str::from_utf8(self.take(len)?).ok()?;
        self.at += 1;
        Some(Some(s))
    }
    pub fn arbitrary(&mut self) -> Option<&'a [u8]> {
        self.tag(ARBITRARY)?;
        let len = self.be32()? as usize;
        self.take(len)
    }
    pub fn sample_spec(&mut self) -> Option<SampleSpec> {
        self.tag(SAMPLE_SPEC)?;
        let b = self.take(2)?;
        Some(SampleSpec { format: b[0], channels: b[1], rate: self.be32()? })
    }
    pub fn channel_map(&mut self) -> Option<Vec<u8>> {
        self.tag(CHANNEL_MAP)?;
        let n = self.take(1)?[0] as usize;
        Some(self.take(n)?.to_vec())
    }
    pub fn cvolume(&mut self) -> Option<Vec<u32>> {
        self.tag(CVOLUME)?;
        let n = self.take(1)?[0] as usize;
        (0..n).map(|_| self.be32()).collect()
    }
    pub fn volume(&mut self) -> Option<u32> {
        self.tag(VOLUME)?;
        self.be32()
    }
    pub fn timeval(&mut self) -> Option<(u32, u32)> {
        self.tag(TIMEVAL)?;
        Some((self.be32()?, self.be32()?))
    }
    /// A proplist: its keys and values.
    pub fn proplist(&mut self) -> Option<Vec<(&'a str, &'a [u8])>> {
        self.tag(PROPLIST)?;
        let mut out = Vec::new();
        loop {
            let Some(key) = self.string()? else { return Some(out) };
            let len = self.u32()? as usize;
            let value = self.arbitrary()?;
            if value.len() != len {
                return None;
            }
            out.push((key, value));
        }
    }
    /// A format info: its encoding (and its properties, read past).
    pub fn format_info(&mut self) -> Option<u8> {
        self.tag(FORMAT_INFO)?;
        let encoding = self.u8()?;
        self.proplist()?;
        Some(encoding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let mut w = Writer::default();
        w.u32(7)
            .string(Some("helix"))
            .string(None)
            .boolean(true)
            .sample_spec(SampleSpec { format: 5, channels: 2, rate: 48000 })
            .channel_map(&[1, 2])
            .cvolume(&[0x10000, 0x8000])
            .usec(1234)
            .s64(-5)
            .timeval(1, 2)
            .proplist(&[("application.name", b"wine\0")])
            .format_info_pcm();
        let mut r = Reader::new(&w.0);
        assert_eq!(r.u32(), Some(7));
        assert_eq!(r.string(), Some(Some("helix")));
        assert_eq!(r.string(), Some(None));
        assert_eq!(r.boolean(), Some(true));
        assert_eq!(r.sample_spec(), Some(SampleSpec { format: 5, channels: 2, rate: 48000 }));
        assert_eq!(r.channel_map(), Some(vec![1, 2]));
        assert_eq!(r.cvolume(), Some(vec![0x10000, 0x8000]));
        assert_eq!(r.usec(), Some(1234));
        assert_eq!(r.s64(), Some(-5));
        assert_eq!(r.timeval(), Some((1, 2)));
        assert_eq!(r.proplist(), Some(vec![("application.name", &b"wine\0"[..])]));
        assert_eq!(r.format_info(), Some(1));
        assert!(r.eof());
    }

    #[test]
    fn bytes_as_libpulse_writes_them() {
        // pa_tagstruct_putu32(t, 8); pa_tagstruct_puts(t, "a"); pa_tagstruct_put_boolean(t, false)
        let mut w = Writer::default();
        w.u32(8).string(Some("a")).boolean(false);
        assert_eq!(w.0, [b'L', 0, 0, 0, 8, b't', b'a', 0, b'0']);
        // A sample spec: 'a', S16LE (3), 2 channels, 44100 big-endian.
        let mut w = Writer::default();
        w.sample_spec(SampleSpec { format: 3, channels: 2, rate: 44100 });
        assert_eq!(w.0, [b'a', 3, 2, 0, 0, 0xac, 0x44]);
        // A wrong tag is None, and nothing is taken.
        let mut r = Reader::new(&[b'B', 1]);
        assert_eq!(r.u32(), None);
        assert_eq!(r.u8(), Some(1));
    }
}
