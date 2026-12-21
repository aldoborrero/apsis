//! Linux-only local Matroska observation. Neither tool reopens the input name.
use std::fs::{File, Metadata, OpenOptions};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use apsis_engine::media::{
    coverage, inventory, languages,
    model::{
        BlockerCode, Capture, Inventory, InventoryError, LibraryKind, SourceIdentity, TrackKind,
    },
    policy, preservation,
    validation::{
        NotProven,
        physical::{TrackObservation, read_observation},
    },
};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::{Error, input, probe};

// The writer prototype is deliberately absent from every non-test binary.
#[cfg(test)]
#[path = "copy_trial.rs"]
mod copy_trial;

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
    diagnostic_max: usize,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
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
    probe::capture(cmd, Some(diagnostic_max))
        .await
        .map_err(|e| match e {
            Error::ProbeUnavailable => Error::MediaTool(
                "media_unavailable",
                "Cannot start the required metadata tool.",
            ),
            Error::ProbeFailed => Error::MediaFailed,
            Error::ProbeTimeout => {
                Error::MediaTool("media_timeout", "A metadata tool exceeded its deadline.")
            }
            Error::ProbeLimit => {
                Error::MediaTool("media_limit", "A metadata tool exceeded its output limit.")
            }
            _ => e,
        })
}

// Entire byte string: no trimming, lossy UTF-8 conversion, substring match,
// repeated line, tool name from stderr, or unbounded pointer spelling.
const MP3_PREFIX: &[u8] = b"[mp3float @ 0x";
const MP3_SUFFIX: &[u8] = b"] Header missing";
const DIAGNOSTIC_MAX: usize = MP3_PREFIX.len() + 16 + MP3_SUFFIX.len() + 2;

fn mp3_header_missing(stderr: &[u8]) -> bool {
    let line = stderr
        .strip_suffix(b"\r\n")
        .or_else(|| stderr.strip_suffix(b"\n"))
        .unwrap_or(stderr);
    line.strip_prefix(MP3_PREFIX)
        .and_then(|v| v.strip_suffix(MP3_SUFFIX))
        .is_some_and(|addr| {
            (1..=16).contains(&addr.len()) && addr.iter().all(u8::is_ascii_hexdigit)
        })
}

// Translate a *specific existing engine blocker*, never classify the streams
// again (especially covers and attachments). The integer in this provenance
// path is the array row, not ffprobe's global stream index.
fn unknown_stream_codec(inventory: &Inventory) -> bool {
    inventory.blockers.iter().any(|b| {
        if b.code != BlockerCode::MissingEvidence {
            return false;
        }
        let Some(row) = b
            .field
            .strip_prefix("ffprobe.streams[")
            .and_then(|s| s.strip_suffix("].codec_name"))
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|i| inventory.streams.get(i))
        else {
            return false;
        };
        // Missing or explicitly unidentified is not the same as a malformed
        // numeric/object codec name. Leave the latter as generic missing evidence.
        matches!(
            row.ffprobe.0.get("codec_name"),
            None | Some(Value::Null | Value::String(_))
        )
    })
}

#[derive(Clone, Copy)]
struct Pinned<'a> {
    file: &'a File,
    source: &'a SourceIdentity,
    names: [&'a Path; 2],
}

/// Open once and observe the same local inode on both channels. The consumer
/// runs only after the final identity check and the diagnostic gate.
async fn observe<T>(
    path: &Path,
    consume: impl FnOnce(Pinned<'_>, Capture<'_>, Capture<'_>) -> Result<T, Error>,
) -> Result<(PathBuf, T), Error> {
    if !input::local(path) {
        return Err(Error::Input);
    }
    let resolved = path.canonicalize().map_err(|_| Error::Input)?;
    resolved.to_str().ok_or(Error::Input)?;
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
    let pin = Pinned {
        file: &file,
        source: &source,
        names: [path, &resolved],
    };
    let result = observe_pinned(
        &file,
        &source,
        || validate(pin.source, pin.file, pin.names),
        |mkv, ff| consume(pin, mkv, ff),
    )
    .await?;
    Ok((resolved, result))
}

pub(super) async fn observe_policy<T>(
    path: &Path,
    consume: impl FnOnce(Capture<'_>, Capture<'_>, &TrackObservation) -> Result<T, Error>,
) -> Result<T, Error> {
    let (_, value) = observe(path, |pin, mkv, ff| {
        let native = read_observation(pin.file, pin.source);
        // Both pathnames must still designate the same source, including on
        // a native layout error. No reopen and no capture-only retry.
        validate(pin.source, pin.file, pin.names)?;
        let obs = native.map_err(|e| match e {
            NotProven::SourceMismatch if pin.file.metadata().is_ok_and(|m| m.nlink() != 1) => {
                Error::MediaTool(
                    "media_metadata",
                    "Native track evidence requires a single-link source.",
                )
            }
            NotProven::SourceMismatch => Error::SourceChanged,
            NotProven::Limit => Error::MediaTool(
                "media_limit",
                "Native track metadata exceeds the supported limit.",
            ),
            _ => Error::MediaTool(
                "media_metadata",
                "Native track metadata is unavailable for this layout.",
            ),
        })?;
        consume(mkv, ff, &obs)
    })
    .await?;
    Ok(value)
}

pub(super) async fn inspect(path: &Path, library: LibraryKind) -> Result<Value, Error> {
    let (resolved, inventory) = observe(path, |_, m, f| build_inventory(m, f)).await?;
    Ok(report(
        inventory,
        library,
        resolved.to_str().ok_or(Error::Input)?,
    ))
}

#[cfg(test)]
async fn inspect_pinned(
    file: &File,
    source: &SourceIdentity,
    check: impl Fn() -> Result<(), Error>,
) -> Result<Inventory, Error> {
    observe_pinned(file, source, check, build_inventory).await
}

async fn observe_pinned<T>(
    file: &File,
    source: &SourceIdentity,
    check: impl Fn() -> Result<(), Error>,
    consume: impl FnOnce(Capture<'_>, Capture<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    check()?;
    matroska(file).ok_or(Error::MediaType)?;
    let (mkv, _) = capture("mkvmerge", &["--output-charset", "UTF-8", "-J"], file, 0).await?;
    let mkv = std::str::from_utf8(&mkv).map_err(|_| Error::MediaMetadata)?;
    check()?;
    let (ff, stderr) = capture(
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
        file,
        DIAGNOSTIC_MAX,
    )
    .await?;
    check()?;
    let mp3 = mp3_header_missing(&stderr);
    if !stderr.is_empty() && !mp3 {
        return Err(Error::MediaFailed);
    }
    let mkv = Capture { source, json: mkv };
    let ff = Capture {
        source,
        json: std::str::from_utf8(&ff).map_err(|_| {
            if mp3 {
                Error::MediaFailed
            } else {
                Error::MediaMetadata
            }
        })?,
    };
    if mp3 {
        // Do not turn malformed/mixed evidence into a cacheable terminal
        // outcome. A failed probe never produces an advisory or partial result.
        let inventory = build_inventory(mkv, ff).map_err(|_| Error::MediaFailed)?;
        let has_mp3 = inventory.streams.iter().any(|s| {
            s.kind == TrackKind::Audio
                && s.ffprobe.0.get("codec_name").and_then(Value::as_str) == Some("mp3")
        });
        return Err(if inventory.blockers.is_empty() && has_mp3 {
            Error::Mp3HeaderMissing(source.clone())
        } else {
            Error::MediaFailed
        });
    }
    consume(mkv, ff)
}

fn build_inventory(mkv: Capture<'_>, ff: Capture<'_>) -> Result<Inventory, Error> {
    inventory::build_inventory(mkv, ff).map_err(|e| match e {
        InventoryError::SourceMismatch => Error::SourceChanged,
        InventoryError::OutOfScope => Error::MediaType,
        _ => Error::MediaMetadata,
    })
}

fn report(inventory: Inventory, library: LibraryKind, name: &str) -> Value {
    let unknown_codec = unknown_stream_codec(&inventory);
    let labels = languages::analyze_languages(&inventory);
    let advice = policy::advise(&inventory, &labels, library);
    let coverage = coverage::analyze_coverage(&inventory, &labels, &advice);
    let manifest = preservation::manifest(inventory);
    let mut result = json!({
        "input": name, "mode": "media_v1", "manifest": manifest,
        "languages": labels, "policy": advice, "coverage": coverage
    });
    if unknown_codec {
        result["probe_blocker"] = json!("unknown_stream_codec");
    }
    result
}
