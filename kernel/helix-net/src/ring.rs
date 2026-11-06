//! A byte queue with a fixed limit, for the TCP send and receive buffers. It grows on demand up to
//! its limit, so an idle connection does not hold its full buffers.

use alloc::vec;
use alloc::vec::Vec;

pub(crate) struct Ring {
    buf: Vec<u8>,
    head: usize,
    len: usize,
    limit: usize,
}

impl Ring {
    pub(crate) fn new(limit: usize) -> Ring {
        Ring { buf: Vec::new(), head: 0, len: 0, limit }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn free(&self) -> usize {
        self.limit - self.len
    }

    /// Appends as much of `data` as fits and says how much that was.
    pub(crate) fn push(&mut self, data: &[u8]) -> usize {
        let n = data.len().min(self.free());
        if n == 0 {
            return 0;
        }
        if self.len + n > self.buf.len() {
            self.grow(self.len + n);
        }
        let cap = self.buf.len();
        let tail = (self.head + self.len) % cap;
        let first = n.min(cap - tail);
        self.buf[tail..tail + first].copy_from_slice(&data[..first]);
        self.buf[..n - first].copy_from_slice(&data[first..n]);
        self.len += n;
        n
    }

    // Doubling keeps the cost of growing linear in what was pushed; the copy also straightens
    // the contents, so the new buffer starts at its head.
    fn grow(&mut self, needed: usize) {
        let mut cap = self.buf.len().max(4096);
        while cap < needed {
            cap *= 2;
        }
        let cap = cap.min(self.limit).max(needed);
        let mut next = vec![0u8; cap];
        let len = self.len;
        self.peek(0, &mut next[..len]);
        self.buf = next;
        self.head = 0;
    }

    /// Copies bytes starting `offset` bytes after the head, without taking them.
    pub(crate) fn peek(&self, offset: usize, out: &mut [u8]) -> usize {
        if offset >= self.len {
            return 0;
        }
        let n = out.len().min(self.len - offset);
        let cap = self.buf.len();
        let start = (self.head + offset) % cap;
        let first = n.min(cap - start);
        out[..first].copy_from_slice(&self.buf[start..start + first]);
        out[first..n].copy_from_slice(&self.buf[..n - first]);
        n
    }

    /// Drops `n` bytes from the head.
    pub(crate) fn consume(&mut self, n: usize) {
        let n = n.min(self.len);
        if n == 0 {
            return;
        }
        self.head = (self.head + n) % self.buf.len();
        self.len -= n;
        if self.len == 0 {
            self.head = 0;
        }
    }

    pub(crate) fn pop(&mut self, out: &mut [u8]) -> usize {
        let n = self.peek(0, out);
        self.consume(n);
        n
    }

    /// Empties the queue and gives its memory back.
    pub(crate) fn clear(&mut self) {
        self.buf = Vec::new();
        self.head = 0;
        self.len = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::Ring;

    #[test]
    fn wraps_and_grows_without_losing_order() {
        let mut ring = Ring::new(10_000);
        let mut expected = std::collections::VecDeque::new();
        let mut next = 0u8;
        for round in 0..200 {
            let chunk: Vec<u8> = (0..(round * 37 % 900))
                .map(|_| {
                    next = next.wrapping_add(1);
                    next
                })
                .collect();
            let n = ring.push(&chunk);
            expected.extend(&chunk[..n]);
            let mut out = vec![0u8; round * 53 % 700];
            let got = ring.pop(&mut out);
            for byte in &out[..got] {
                assert_eq!(Some(*byte), expected.pop_front());
            }
            assert_eq!(ring.len(), expected.len());
        }
    }

    #[test]
    fn stops_at_its_limit() {
        let mut ring = Ring::new(100);
        assert_eq!(ring.push(&[1; 70]), 70);
        assert_eq!(ring.push(&[2; 70]), 30);
        assert_eq!(ring.free(), 0);
        let mut out = [0u8; 5];
        assert_eq!(ring.peek(68, &mut out), 5);
        assert_eq!(out, [1, 1, 2, 2, 2]);
        ring.consume(100);
        assert!(ring.is_empty());
    }
}
