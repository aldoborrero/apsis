//! No pathname, bytes or file from a caller. The two 335-byte specimens are
//! pinned independently of the write offsets. See 011 research for provenance.
use super::{Fault, Lab, ensure};
use crate::media::{model::SourceIdentity, reader};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
};

const HEADER_INFO: &str = "1a45dfa34016428240086d6174726f736b614287400104428540010218538067412d1549a96640222ad7b140030f42404489400840590000000000004d8040036c6162574140036c6162";
const AUDIO: &str = "d740010173c540010183400102864006415f464c414363a2402a664c61438000002203c003c00000000007950bb800f00000000000000000000000000000000000000000e14010b54004473b80009f400101626440011055ab40010055ac40010055ad40010055af40010022b59c40036a706e";
const CLUSTER: &str = "1f43b6754068e7400100a3401181000080fff87a080003bfcc00000003b2a3401181001480fff87a080103bfa70000009eb3a3401181002880fff87a080203bf1a000000b9b5a3401181003c80fff87a080303bf7100000024b4a3401181005080fff87a080403bf670000009bc1";
const BEFORE: &str = "28b0334209851a54c66d38dccc9fd65f31435f7eb0b36ebef6e162572881635a";
const AFTER: &str = "981c067e9c2b35103a1fc468695570ade3cd93ad28375bbfc5b14b2fbf215a85";
fn image(after: bool) -> Vec<u8> {
    let (sizes, tags) = if after {
        (
            "1654ae6b4089ae4086",
            "536e40084a6170616e65736522b59d40026a61ec40050000000000",
        )
    } else {
        (
            "1654ae6b407eae407b",
            "536e4004464c4143ec401000000000000000000000000000000000",
        )
    };
    let hex = [HEADER_INFO, sizes, AUDIO, tags, CLUSTER].concat();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
fn identity(file: &File) -> Lab<SourceIdentity> {
    let m = file.metadata()?;
    ensure(
        m.is_file() && m.nlink() == 0 && m.mode() & 0o777 == 0o400 && m.len() == 335,
        Fault::Identity,
    )?;
    let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
    Ok(SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        mtime_ns: ns(m.mtime(), m.mtime_nsec()),
        ctime_ns: ns(m.ctime(), m.ctime_nsec()),
    })
}
fn key(id: &SourceIdentity) -> (u64, u64) {
    (id.device, id.inode)
}
fn anonymous() -> Lab<File> {
    // EXCL with TMPFILE forbids linkat publication, even by descriptor.
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        // Keep write access only on the creating descriptor.
        .mode(0o400)
        .custom_flags(libc::O_TMPFILE | libc::O_EXCL)
        .open("/tmp")?)
}
pub(super) struct Pin {
    pub file: File,
    pub id: SourceIdentity,
    after: bool,
}
impl Drop for Pin {
    fn drop(&mut self) {
        reader::ANONYMOUS.with_borrow_mut(|ids| ids.remove(&key(&self.id)));
    }
}
impl Pin {
    fn open(writer: &File, after: bool) -> Lab<Self> {
        let file = File::open(format!("/proc/self/fd/{}", writer.as_raw_fd()))?;
        let id = identity(&file)?;
        ensure(
            id == identity(writer)?
                && reader::ANONYMOUS.with_borrow_mut(|ids| ids.insert(key(&id))),
            Fault::Identity,
        )?;
        let pin = Self { file, id, after };
        pin.check()?;
        Ok(pin)
    }
    pub(super) fn check(&self) -> Lab<()> {
        let mut bytes = [0; 335];
        self.file.read_exact_at(&mut bytes, 0)?;
        ensure(
            identity(&self.file)? == self.id
                && format!("{:x}", Sha256::digest(bytes))
                    == if self.after { AFTER } else { BEFORE },
            Fault::Identity,
        )
    }
    pub(super) fn predict() -> Lab<Self> {
        let w = anonymous()?;
        w.write_all_at(&image(true), 0)?;
        Self::open(&w, true)
    }
}
pub(super) struct Pair {
    pub source: Pin,
    pub copy: Pin,
    writer: Option<File>,
}
impl Pair {
    pub(super) fn new(fault: Fault) -> Lab<Self> {
        let src = anonymous()?;
        src.write_all_at(&image(false), 0)?;
        if fault == Fault::Lookalike {
            src.write_all_at(&[0], 334)?;
        }
        let source = Pin::open(&src, false)?;
        drop(src);
        let writer = anonymous()?;
        let mut bytes = [0; 335];
        source.file.read_exact_at(&mut bytes, 0)?;
        writer.write_all_at(&bytes, 0)?;
        let copy = Pin::open(
            if fault == Fault::Alias {
                &source.file
            } else {
                &writer
            },
            false,
        )?;
        let pair = Self {
            source,
            copy,
            writer: Some(writer),
        };
        pair.check()?;
        Ok(pair)
    }
    pub(super) fn check(&self) -> Lab<()> {
        self.source.check()?;
        self.copy.check()?;
        ensure(key(&self.source.id) != key(&self.copy.id), Fault::Identity)?;
        if let Some(w) = &self.writer {
            ensure(identity(w)? == self.copy.id, Fault::Identity)?;
        }
        Ok(())
    }
    pub(super) fn drift(&mut self) {
        self.source.id.ctime_ns += 1;
    }
    pub(super) fn edit(&mut self, stop: impl FnOnce() -> Lab<()>) -> Lab<()> {
        self.check()?;
        let writer = self.writer.take().ok_or(Fault::Identity)?;
        // Grow Tracks and TrackEntry by eleven bytes; consume exactly eleven
        // bytes of Segment Void. No cluster, codec or legacy field is moved.
        writer.write_all_at(&[0x89, 0xae, 0x40, 0x86], 79)?;
        stop()?;
        self.source.check()?;
        ensure(
            key(&identity(&writer)?) == key(&self.copy.id),
            Fault::Identity,
        )?;
        writer.write_all_at(
            b"\x53\x6e\x40\x08Japanese\x22\xb5\x9d\x40\x02ja\xec\x40\x05\0\0\0\0\0",
            198,
        )?;
        drop(writer);
        let id = identity(&self.copy.file)?;
        ensure(key(&id) == key(&self.copy.id), Fault::Identity)?;
        self.copy.id = id;
        self.copy.after = true;
        self.check()
    }
}
