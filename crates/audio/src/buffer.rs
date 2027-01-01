/// Fixed-capacity byte ring buffer for pre-roll PCM audio.
pub struct PreRollBuffer {
    buf: Vec<u8>,
    head: usize,
    len: usize,
}

impl PreRollBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: vec![0; capacity],
            head: 0,
            len: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    pub fn push(&mut self, data: &[u8]) {
        let cap = self.buf.len();
        if cap == 0 || data.is_empty() {
            return;
        }
        if data.len() >= cap {
            let tail = &data[data.len() - cap..];
            self.buf.copy_from_slice(tail);
            self.head = 0;
            self.len = cap;
            return;
        }
        let write_pos = (self.head + self.len) % cap;
        let first = (cap - write_pos).min(data.len());
        self.buf[write_pos..write_pos + first].copy_from_slice(&data[..first]);
        let rest = data.len() - first;
        if rest > 0 {
            self.buf[..rest].copy_from_slice(&data[first..]);
        }
        if self.len + data.len() > cap {
            let overflow = self.len + data.len() - cap;
            self.head = (self.head + overflow) % cap;
            self.len = cap;
        } else {
            self.len += data.len();
        }
    }

    pub fn snapshot(&self) -> Vec<u8> {
        let cap = self.buf.len();
        let mut out = Vec::with_capacity(self.len);
        if self.len == 0 || cap == 0 {
            return out;
        }
        let first = (cap - self.head).min(self.len);
        out.extend_from_slice(&self.buf[self.head..self.head + first]);
        let rest = self.len - first;
        if rest > 0 {
            out.extend_from_slice(&self.buf[..rest]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_keeps_latest_bytes() {
        let mut rb = PreRollBuffer::new(6);
        rb.push(&[1, 2, 3, 4]);
        assert_eq!(rb.snapshot(), vec![1, 2, 3, 4]);
        rb.push(&[5, 6, 7, 8]);
        assert_eq!(rb.len(), 6);
        assert_eq!(rb.snapshot(), vec![3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn oversized_push_keeps_tail() {
        let mut rb = PreRollBuffer::new(4);
        rb.push(&[10, 11, 12, 13, 14, 15]);
        assert_eq!(rb.snapshot(), vec![12, 13, 14, 15]);
        rb.clear();
        assert!(rb.is_empty());
        assert_eq!(rb.snapshot(), Vec::<u8>::new());
    }
}
