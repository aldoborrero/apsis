//! Linux-only local Matroska observation. Neither tool reopens the input name.
use std::fs::{File, Metadata, OpenOptions};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use apsis_engine::media::{
    inventory, languages,
    model::{Capture, InventoryError, SourceIdentity},
    policy::Policy,
    reader::{NotProven, read_observation},
};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::{Error, input, probe};

const HEADER_MAX: usize = 4096;
const FD: &str = "/proc/self/fd/0";

// Read one EBML element ID (marker retained, <=4 bytes) or finite size
// (marker removed, <=8 bytes). Never search for the string in arbitrary bytes.
fn vint(bytes: &mut &[u8], id: bool) -> Option<u64> {
    let first = *bytes.first()?;
    let n = 1 + first.leading_zeros() as usize;
    if n > if id { 4 } else { 8 } {
        return None;
    }
    let (head, rest) = bytes.split_at_checked(n)?;
    *bytes = rest;
    let mut value = u64::from(if id { first } else { first & (0x7f >> (n - 1)) });
    for &b in &head[1..] {
        value = (value << 8) | u64::from(b);
    }
    (id || value != (1_u64 << (7 * n)) - 1).then_some(value)
}

fn matroska(file: &File) -> Option<()> {
    let mut prefix = [0; 12];
    file.read_exact_at(&mut prefix, 0).ok()?;
    let mut bytes = &prefix[..];
    if vint(&mut bytes, true)? != 0x1a45_dfa3 {
        return None;
    }
    let len = usize::try_from(vint(&mut bytes, false)?).ok()?;
    let offset = prefix.len() - bytes.len();
    if len > HEADER_MAX - offset {
        return None;
    }
    let mut header = vec![0; len];
    file.read_exact_at(&mut header, offset as u64).ok()?;
    let mut bytes = &header[..];
    let mut found = false;
    while !bytes.is_empty() {
        let element = vint(&mut bytes, true)?;
        let size = usize::try_from(vint(&mut bytes, false)?).ok()?;
        let (data, rest) = bytes.split_at_checked(size)?;
        if element == 0x4282 {
            if found || data != b"matroska" {
                return None;
            }
            found = true;
        }
        bytes = rest;
    }
    found.then_some(())
}

fn identity(m: &Metadata) -> SourceIdentity {
    let nanos = |s: i64, ns: i64| i128::from(s) * 1_000_000_000 + i128::from(ns);
    SourceIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.size(),
        mtime_ns: nanos(m.mtime(), m.mtime_nsec()),
        ctime_ns: nanos(m.ctime(), m.ctime_nsec()),
    }
}

fn validate(source: &SourceIdentity, file: &File, paths: [&Path; 2]) -> Result<(), Error> {
    for m in [file.metadata(), paths[0].metadata(), paths[1].metadata()] {
        if identity(&m.map_err(|_| Error::SourceChanged)?) != *source {
            return Err(Error::SourceChanged);
        }
    }
    Ok(())
}

async fn capture(
    tool: &str,
    args: &[&str],
    file: &File,
    cancelled: impl Future<Output = ()>,
) -> Result<String, Error> {
    // Only the pinned, read-only descriptor is passed as stdin, never caller
    // input. Opening FD as a file supplies seeking and a fresh file offset.
    let mut cmd = Command::new(tool);
    cmd.args(args)
        .arg(FD)
        .stdin(file.try_clone().map_err(|_| Error::Input)?)
        .current_dir("/")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("LC_ALL", "C")
        .env("HOME", "/dev/null")
        .env("XDG_CONFIG_HOME", "/dev/null");
    let bytes = probe::capture(cmd, true, cancelled)
        .await
        .map_err(|e| match e {
            Error::ProbeUnavailable => Error::MediaTool(
                "media_unavailable",
                "Cannot start the required metadata tool.",
            ),
            Error::ProbeFailed => Error::MediaTool(
                "media_failed",
                "A metadata tool failed or reported diagnostics.",
            ),
            Error::ProbeTimeout => {
                Error::MediaTool("media_timeout", "A metadata tool exceeded its deadline.")
            }
            Error::ProbeLimit => {
                Error::MediaTool("media_limit", "A metadata tool exceeded its output limit.")
            }
            _ => e,
        })?;
    String::from_utf8(bytes).map_err(|_| Error::MediaMetadata)
}

async fn physical(
    file: &File,
    source: &SourceIdentity,
    cancelled: impl Future<Output = ()>,
) -> Result<apsis_engine::media::reader::TrackObservation, Error> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let file = file.try_clone().map_err(|_| Error::Input)?;
    let source = source.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let mut read = tokio::task::spawn_blocking(move || {
        read_observation(&file, &source, || flag.load(Ordering::Relaxed))
    });
    tokio::select! {
        biased;
        () = cancelled => {
            stop.store(true, Ordering::Relaxed);
            let _ = read.await;
            Err(Error::MediaTool("media_cancelled", "Inspection cancelled."))
        }
        result = &mut read => result.map_err(|_| Error::Internal)?.map_err(|e| match e {
            NotProven::SourceMismatch => Error::SourceChanged,
            _ => Error::MediaTool("physical_inspection", "Cannot prove physical track evidence."),
        })
    }
}

pub(super) async fn inspect(path: &Path, policy: Option<&Policy>) -> Result<Value, Error> {
    if !input::local(path) {
        return Err(Error::Input);
    }
    let resolved = path.canonicalize().map_err(|_| Error::Input)?;
    let name = resolved.to_str().ok_or(Error::Input)?;
    if !resolved.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error::Input);
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY)
        .open(&resolved)
        .map_err(|_| Error::Input)?;
    let metadata = file.metadata().map_err(|_| Error::Input)?;
    if !metadata.is_file() {
        return Err(Error::Input);
    }
    let source = identity(&metadata);
    let check = || validate(&source, &file, [path, &resolved]);
    check()?;
    matroska(&file).ok_or(Error::MediaType)?;
    // Subscribe before spawning. Both probes share the subscription so a
    // cancellation between them cannot be lost when a listener is replaced.
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|_| Error::Internal)?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| Error::Internal)?;
    let cancelled = async {
        tokio::select! { _ = interrupt.recv() => (), _ = terminate.recv() => () }
    };
    tokio::pin!(cancelled);
    let mkv = capture(
        "mkvmerge",
        &["--output-charset", "UTF-8", "-J"],
        &file,
        &mut cancelled,
    )
    .await?;
    check()?;
    let ff = capture(
        "ffprobe",
        &[
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "matroska,webm",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
            "-show_chapters",
            "-i",
        ],
        &file,
        &mut cancelled,
    )
    .await?;
    check()?;
    let inventory = inventory::build_inventory(
        Capture {
            source: &source,
            json: &mkv,
        },
        Capture {
            source: &source,
            json: &ff,
        },
    )
    .map_err(|e| match e {
        InventoryError::SourceMismatch => Error::SourceChanged,
        InventoryError::OutOfScope => Error::MediaType,
        InventoryError::CandidateLimit => Error::MediaTool(
            "media_limit",
            "Track matching exceeded its candidate limit.",
        ),
        _ => Error::MediaMetadata,
    })?;
    if let Some(policy) = policy {
        let observation = if inventory.blockers.is_empty() {
            Some(physical(&file, &source, &mut cancelled).await?)
        } else {
            None
        };
        check()?;
        let report = policy
            .explain(&inventory, observation.as_ref())
            .map_err(|_| Error::Override)?;
        let mut result = serde_json::to_value(report).map_err(|_| Error::Internal)?;
        result["mode"] = json!("policy_v1");
        result["input"] = json!(name);
        check()?;
        return Ok(result);
    }
    let labels = languages::analyze_languages(&inventory);
    let result =
        json!({"input":name, "mode":"inventory_v1", "inventory":inventory, "languages":labels});
    check()?;
    Ok(result)
}
