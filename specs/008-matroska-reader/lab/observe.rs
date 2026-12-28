//! Standalone Linux measurement driver. Compiled with the pinned reader modules
//! by measure.py, never linked into the CLI. Keep this independent of Cargo.
#![allow(dead_code)]
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

#[cfg(engine)]
use apsis_engine::media;

#[cfg(not(engine))]
mod media {
    // Same field widths as the exchange model; no JSON, policy or editor.
    pub mod model {
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub struct SourceIdentity {
            pub device: u64,
            pub inode: u64,
            pub size: u64,
            pub mtime_ns: i128,
            pub ctime_ns: i128,
        }
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
        pub struct TrackUid(pub std::num::NonZeroU64);
    }
    pub mod validation;
}

#[derive(Default)]
struct Reads {
    calls: u64,
    bytes: u64,
    jumps: u64,
    previous: Option<usize>,
}
thread_local!(static READS: std::cell::RefCell<Reads> = Default::default());

fn count(start: usize, n: usize) {
    READS.with_borrow_mut(|r| {
        r.calls += 1;
        r.bytes += n as u64;
        let page = start / 4096;
        if r.previous
            .replace(page)
            .is_some_and(|p| page.abs_diff(p) >= 256)
        {
            r.jumps += 1;
        }
    });
}

// Linux accounting for storage-layer bytes charged to this process. This
// excludes cache hits and is not a measurement of remote or physical reads.
fn storage_bytes() -> u64 {
    std::fs::read_to_string("/proc/self/io")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("read_bytes: "))
        .unwrap()
        .parse()
        .unwrap()
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let file = File::open(args.next().unwrap()).unwrap();
    let meta = file.metadata().unwrap();
    let nanos = |s, ns| i128::from(s) * 1_000_000_000 + i128::from(ns);
    let mut source = media::model::SourceIdentity {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.size(),
        mtime_ns: nanos(meta.mtime(), meta.mtime_nsec()),
        ctime_ns: nanos(meta.ctime(), meta.ctime_nsec()),
    };
    if args.next().is_some() {
        source.inode ^= 1;
    }
    let before = storage_bytes();
    let start = Instant::now();
    #[cfg(not(engine))]
    let result = media::validation::physical::read_observation(&file, &source);
    #[cfg(engine)]
    let result = media::reader::read_observation(&file, &source, || false);
    let elapsed = start.elapsed().as_nanos();
    let storage = storage_bytes().saturating_sub(before);
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let peak = status
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    #[cfg(not(engine))]
    READS.with_borrow(|r| {
        println!(
            "{elapsed} {peak} {} {} {} {storage}",
            r.calls, r.bytes, r.jumps
        )
    });
    #[cfg(engine)]
    match &result {
        Ok(o) => {
            let stats = o.stats();
            println!(
                "{elapsed} {peak} {} {} {} {storage}",
                stats.requests, stats.bytes, stats.large_jumps
            );
        }
        Err(_) => println!("{elapsed} {peak} -1 -1 -1 {storage}"),
    }
    // Compare all fields and exact UIDs outside the timed region. The caller
    // hashes this line and never includes raw titles in the results.
    match result {
        #[cfg(not(engine))]
        Ok(o) => println!("ok {:?} {:?}", o.order, o.entries),
        #[cfg(engine)]
        Ok(o) => println!("ok {:?} {:?}", o.order(), o.entries()),
        Err(reason) => println!("{reason:?}"),
    }
}
