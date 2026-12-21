use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::model::SourceIdentity;

pub(super) fn id_bytes(id: u32) -> Vec<u8> {
    id.to_be_bytes()
        .into_iter()
        .skip_while(|&n| n == 0)
        .collect()
}

pub(super) fn elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut result = id_bytes(id);
    // Fixed two-byte finite size to keep fixture offsets deterministic.
    assert!(payload.len() < 0x3fff);
    result.extend_from_slice(&(u16::try_from(payload.len()).unwrap() | 0x4000).to_be_bytes());
    result.extend_from_slice(payload);
    result
}

// Use real positional I/O in every parser test; no second in-memory parser.
pub(super) struct Scratch(pub(super) PathBuf);
impl Scratch {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "apsis-ranges-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    pub(super) fn file(&self, name: &str, data: &[u8]) -> File {
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join(name))
            .unwrap();
        file.write_all_at(data, 0).unwrap();
        file
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

pub(super) fn identity(file: &File) -> SourceIdentity {
    let m = file.metadata().unwrap();
    let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
    SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mtime_ns: ns(m.mtime(), m.mtime_nsec()),
        ctime_ns: ns(m.ctime(), m.ctime_nsec()),
    }
}
