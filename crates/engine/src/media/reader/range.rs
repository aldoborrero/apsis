//! Parent-bounded positional reads. All views share one observation budget.
use std::cell::Cell;
use std::fs::File;
use std::os::unix::fs::FileExt;

use super::{NotProven, ReadStats, Result};

pub(super) struct Reader<'a> {
    file: &'a File,
    cancelled: &'a dyn Fn() -> bool,
    stats: Cell<ReadStats>,
    previous_page: Cell<Option<usize>>,
}

impl<'a> Reader<'a> {
    pub(super) fn new(file: &'a File, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            file,
            cancelled,
            stats: Cell::default(),
            previous_page: Cell::default(),
        }
    }

    pub(super) fn root(&self, len: usize) -> View<'_> {
        View {
            reader: self,
            start: 0,
            len,
        }
    }

    pub(super) fn stats(&self) -> ReadStats {
        self.stats.get()
    }

    pub(super) fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            Err(NotProven::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    reader: &'a Reader<'a>,
    start: usize,
    len: usize,
}

impl View<'_> {
    pub(super) fn start(self) -> usize {
        self.start
    }

    pub(super) fn len(self) -> usize {
        self.len
    }

    pub(super) fn split(self, n: usize) -> Result<(Self, Self)> {
        let len = self
            .len
            .checked_sub(n)
            .ok_or(NotProven::UnsupportedLayout)?;
        // Every end offset is bounded by the addressable root length.
        Ok((
            Self { len: n, ..self },
            Self {
                start: self.start + n,
                len,
                ..self
            },
        ))
    }

    pub(super) fn nested(self) -> Result<()> {
        self.reader.check()?;
        let mut stats = self.reader.stats();
        if stats.nested_elements >= 32_768 {
            return Err(NotProven::NestedLimit);
        }
        stats.nested_elements += 1;
        self.reader.stats.set(stats);
        Ok(())
    }

    pub(super) fn retain(self, n: usize) -> Result<()> {
        let mut stats = self.reader.stats();
        if n > (1 << 20) - stats.text_bytes {
            return Err(NotProven::TextLimit);
        }
        stats.text_bytes += n;
        self.reader.stats.set(stats);
        Ok(())
    }

    pub(super) fn peek(self, buf: &mut [u8]) -> Result<&[u8]> {
        self.reader.check()?;
        let dst = buf
            .get_mut(..self.len)
            .ok_or(NotProven::UnsupportedLayout)?;
        if dst.is_empty() {
            return Ok(dst);
        }
        let mut stats = self.reader.stats();
        if dst.len() > (2 << 20) - stats.bytes {
            return Err(NotProven::ReadLimit);
        }
        stats.bytes += dst.len();
        stats.requests += 1;
        let page = self.start / 4096;
        if self
            .reader
            .previous_page
            .replace(Some(page))
            .is_some_and(|p| page.abs_diff(p) >= 256)
        {
            stats.large_jumps += 1;
        }
        self.reader.stats.set(stats);
        self.reader
            .file
            .read_exact_at(dst, self.start as u64)
            .map_err(|_| NotProven::NoContentEvidence)?;
        Ok(dst)
    }
}
