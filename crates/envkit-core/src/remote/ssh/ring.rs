//! A terminal's scrollback in the daemon: the last `cap` bytes of its output, so a window that
//! was reloaded or rebuilt (unload.rs) attaches again and sees what was on screen.

use std::collections::VecDeque;

#[derive(Debug)]
pub struct Scrollback {
    buf: VecDeque<u8>,
    cap: usize,
    /// Bytes ever pushed.
    total: u64,
}

impl Scrollback {
    pub fn new(cap: usize) -> Self {
        Self { buf: VecDeque::with_capacity(cap.min(64 * 1024)), cap: cap.max(1), total: 0 }
    }

    pub fn push(&mut self, data: &[u8]) {
        self.total += data.len() as u64;
        let data = if data.len() > self.cap { &data[data.len() - self.cap..] } else { data };
        let over = (self.buf.len() + data.len()).saturating_sub(self.cap);
        self.buf.drain(..over);
        self.buf.extend(data);
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    /// What to replay. When older output fell off, the replay starts after the first line break
    /// (never in the middle of an escape sequence or a UTF-8 character), with the screen reset
    /// to plain attributes first.
    pub fn snapshot(&self) -> Vec<u8> {
        let (a, b) = self.buf.as_slices();
        let mut v = Vec::with_capacity(self.buf.len() + 8);
        v.extend_from_slice(a);
        v.extend_from_slice(b);
        if self.total > self.buf.len() as u64 {
            if let Some(nl) = v.iter().position(|&c| c == b'\n') {
                v.drain(..=nl);
            } else {
                v.clear();
            }
            let mut out = b"\x1b[0m".to_vec();
            out.extend(v);
            return out;
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_everything_under_cap() {
        let mut r = Scrollback::new(100);
        r.push(b"hello ");
        r.push(b"world");
        assert_eq!(r.snapshot(), b"hello world");
        assert_eq!(r.total(), 11);
    }

    #[test]
    fn drops_oldest_and_starts_at_a_line() {
        let mut r = Scrollback::new(16);
        r.push(b"line one\nline two\nline 3\n");
        // Kept: the last 16 bytes ("line two\nline 3\n"); whether they start a line is unknown,
        // so the replay starts after the first newline.
        assert_eq!(r.snapshot(), b"\x1b[0mline 3\n");
        assert_eq!(r.total(), 25);
    }

    #[test]
    fn chunk_bigger_than_cap() {
        let mut r = Scrollback::new(4);
        r.push(b"abcdefgh");
        assert_eq!(r.buf.len(), 4);
        // No newline in what's kept: nothing safe to replay but the reset.
        assert_eq!(r.snapshot(), b"\x1b[0m");
    }
}
