//! A view always stays inside its parent and the original, size-checked FD.
//! No shared seek position and no input-sized payload allocations.

use std::fs::File;
use std::os::unix::fs::FileExt;

use super::{NotProven, NotProven::UnsupportedLayout, Result};

pub(super) const CHUNK: usize = 16 * 1024;

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    file: &'a File,
    start: usize,
    len: usize,
}

impl<'a> View<'a> {
    pub(super) fn root((file, len): (&'a File, usize)) -> Self {
        Self {
            file,
            start: 0,
            len,
        }
    }

    pub(super) fn len(self) -> usize {
        self.len
    }

    pub(super) fn split(self, n: usize) -> Result<(Self, Self)> {
        let len = self.len.checked_sub(n).ok_or(UnsupportedLayout)?;
        // start+n <= root length, by construction.
        Ok((
            Self { len: n, ..self },
            Self {
                start: self.start + n,
                len,
                ..self
            },
        ))
    }

    // Return at most buf.len() bytes, never borrowing from a sibling element.
    pub(super) fn peek(self, buf: &mut [u8]) -> Result<&[u8]> {
        let n = self.len.min(buf.len());
        let buf = &mut buf[..n];
        self.file
            .read_exact_at(buf, self.start as u64)
            .map_err(|_| NotProven::NoContentEvidence)?;
        Ok(buf)
    }

    fn chunks(self) -> impl Iterator<Item = Self> {
        (0..self.len).step_by(CHUNK).map(move |pos| Self {
            start: self.start + pos,
            len: (self.len - pos).min(CHUNK),
            ..self
        })
    }
}

// One pair per proof, independent of file size or number of elements.
pub(super) struct Buffers {
    left: [u8; CHUNK],
    right: [u8; CHUNK],
}

impl Default for Buffers {
    fn default() -> Self {
        Self {
            left: [0; CHUNK],
            right: [0; CHUNK],
        }
    }
}

impl Buffers {
    pub(super) fn equal(&mut self, a: View<'_>, b: View<'_>) -> Result<bool> {
        if a.len != b.len {
            return Ok(false);
        }
        for (x, y) in a.chunks().zip(b.chunks()) {
            if x.peek(&mut self.left)? != y.peek(&mut self.right)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn matches(&mut self, a: View<'_>, expected: &[u8]) -> Result<bool> {
        if a.len != expected.len() {
            return Ok(false);
        }
        for (x, y) in a.chunks().zip(expected.chunks(CHUNK)) {
            if x.peek(&mut self.left)? != y {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Segment Void can differ, but a successful proof still requires readable bytes.
    pub(super) fn readable(&mut self, a: View<'_>) -> Result<()> {
        for x in a.chunks() {
            x.peek(&mut self.left)?;
        }
        Ok(())
    }
}
