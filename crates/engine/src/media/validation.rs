//! Postcondition for a metadata-only edit of an independent, disposable copy.
//! No commands, paths, output installation, user JSON or serialized plans. This is
//! a relational preservation check, not certification that the source is playable.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::fs::MetadataExt;

use serde_json::{Map, Value};

use super::execution::{MAX_TRIAL_BYTES, MetadataEdit};
use super::model::{
    Capture, DiffState, EvidenceState, Inventory, Manifest, Mapping, Metadata, SourceIdentity,
    TrackUid,
};
use super::{inventory, languages, preservation};

mod content;
mod ebml;
pub mod physical;
mod range;
#[cfg(test)]
mod test_support;

/// The only success is `Ok(())`; no partial result is safe to use as success.
/// Reasons carry no paths, media text, payload, tool output or packet data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotProven {
    InventoryBlocked,
    SourceMismatch,
    NoContentEvidence,
    Limit,
    UnsupportedLayout,
    ContentDifference,
    InvalidEdits,
    MetadataDifference,
    LanguageOrRoleChanged,
    ProjectionUnavailable,
    NotIdempotent,
}

type Result<T> = std::result::Result<T, NotProven>;
type Edits<'a> = BTreeMap<TrackUid, &'a MetadataEdit>;

fn document<'a>(
    root: &Metadata,
    key: &str,
    rows: impl Iterator<Item = &'a Metadata>,
) -> Result<String> {
    let mut obj = root.0.clone();
    if obj
        .insert(
            key.to_owned(),
            Value::Array(rows.map(|r| Value::Object(r.0.clone())).collect()),
        )
        .is_some()
    {
        return Err(NotProven::InventoryBlocked);
    }
    serde_json::to_string(&obj).map_err(|_| NotProven::InventoryBlocked)
}

// Both untrusted exchange JSON and hand-built manifests are outside the API
// contract. Still don't trust an accidentally cleared blocker list or a stale
// derived UID/mapping: replay the existing inventory checks on its retained
// observations, including when a required section is absent on *both* sides.
fn corroborate(inv: &Inventory, limit: SizeLimit) -> Result<()> {
    limit.length(inv.source.size)?;
    if inv.tracks.len() > 256 || inv.streams.len() > 512 {
        return Err(NotProven::Limit);
    }
    if !inv.blockers.is_empty() || inv.tracks.is_empty() {
        return Err(NotProven::InventoryBlocked);
    }
    let (mk, ff) = documents(inv)?;
    let rebuilt = inventory::build_inventory(
        Capture {
            source: &inv.source,
            json: &mk,
        },
        Capture {
            source: &inv.source,
            json: &ff,
        },
    )
    .map_err(|_| NotProven::InventoryBlocked)?;
    if rebuilt != *inv {
        return Err(NotProven::InventoryBlocked);
    }
    Ok(())
}

pub(super) fn documents(inv: &Inventory) -> Result<(String, String)> {
    let mk = document(
        &inv.mkvmerge,
        "tracks",
        inv.tracks.iter().map(|t| &t.mkvmerge),
    )?;
    let ff = document(
        &inv.ffprobe,
        "streams",
        inv.streams.iter().map(|s| &s.ffprobe),
    )?;
    Ok((mk, ff))
}

fn index(edits: &[MetadataEdit]) -> Result<Edits<'_>> {
    let mut result = BTreeMap::new();
    for e in edits {
        let fields = [&e.name, &e.language, &e.language_ietf];
        if fields.iter().all(|v| v.is_none())
            || fields.into_iter().flatten().any(String::is_empty)
            || result.insert(e.uid, e).is_some()
        {
            return Err(NotProven::InvalidEdits);
        }
    }
    Ok(result)
}

// Exact expected manifest, not an allowlist of difference *paths*. Rewriting
// an authorized field to the wrong value is just as bad as editing another UID.
fn expect_edit(expected: &mut Manifest, e: &MetadataEdit) -> Result<()> {
    let inv = &mut expected.inventory;
    let t = inv
        .tracks
        .iter_mut()
        .find(|t| t.uid == Some(e.uid))
        .ok_or(NotProven::InvalidEdits)?;
    let Mapping::Unique { global_index, .. } = t.mapping else {
        return Err(NotProven::InventoryBlocked);
    };
    let s = inv
        .streams
        .iter_mut()
        .find(|s| s.global_index == Some(global_index))
        .ok_or(NotProven::InventoryBlocked)?;
    let props = t
        .mkvmerge
        .0
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .ok_or(NotProven::InventoryBlocked)?;
    for (field, mirror, value) in [
        ("track_name", Some("title"), &e.name),
        ("language", Some("language"), &e.language),
        ("language_ietf", None, &e.language_ietf),
    ] {
        let Some(value) = value else { continue };
        if props.get(field).is_some_and(|v| {
            // Never replace an existing language declaration (even with a
            // shorter spelling whose inferred base/region happens to agree).
            field != "track_name" || !v.is_string() || v.as_str() == Some(value)
        }) {
            return Err(NotProven::InvalidEdits);
        }
        props.insert(field.to_owned(), Value::String(value.clone()));
        if let Some(key) = mirror {
            // Fixed capture dialect: only ffprobe's canonical Matroska tag keys.
            let tags = s
                .ffprobe
                .0
                .entry("tags")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or(NotProven::InventoryBlocked)?;
            if tags.keys().any(|k| k != key && k.eq_ignore_ascii_case(key)) {
                return Err(NotProven::InventoryBlocked);
            }
            tags.insert(key.to_owned(), Value::String(value.clone()));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Side {
    Source,
    Copy,
    #[cfg(all(target_os = "linux", feature = "disposable-joint-lab"))]
    Anonymous,
}

pub(super) fn stable(file: &File, source: &SourceIdentity, side: Side) -> Result<()> {
    let m = file.metadata().map_err(|_| NotProven::SourceMismatch)?;
    let nanos = |s: i64, ns: i64| i128::from(s) * 1_000_000_000 + i128::from(ns);
    if !m.is_file()
        || !match side {
            Side::Source => m.nlink() == 1,
            Side::Copy => m.nlink() <= 1,
            #[cfg(all(target_os = "linux", feature = "disposable-joint-lab"))]
            Side::Anonymous => m.nlink() == 0,
        }
        || m.dev() != source.device
        || m.ino() != source.inode
        || m.len() != source.size
        || nanos(m.mtime(), m.mtime_nsec()) != source.mtime_ns
        || nanos(m.ctime(), m.ctime_nsec()) != source.ctime_ns
    {
        return Err(NotProven::SourceMismatch);
    }
    Ok(())
}

// Not a runtime setting. The public validator always uses the writer's
// existing trial ceiling; only engine unit tests compile the larger case.
#[derive(Clone, Copy)]
enum SizeLimit {
    Trial,
    #[cfg(test)]
    Synthetic,
}

impl SizeLimit {
    fn length(self, size: u64) -> Result<usize> {
        let max = match self {
            Self::Trial => MAX_TRIAL_BYTES,
            #[cfg(test)]
            Self::Synthetic => 64 << 20,
        };
        if !(1..=max).contains(&size) {
            return Err(NotProven::Limit);
        }
        usize::try_from(size).map_err(|_| NotProven::Limit)
    }
}

/// Trust boundary: both manifests must be fresh results of the existing pinned
/// probe pipeline, never client-supplied values. `project` is the same trusted
/// strict projection and settings used for the edit; return `None` on failure,
/// not an empty vector. It is called on *both* manifests (not on cached advice).
/// Files are read-only borrows of the original pinned descriptors on local
/// storage. No paths are opened. Without both descriptors no success is possible.
///
/// The proof covers byte-preservation of the protected sections in a finite,
/// small Matroska layout using bounded positional reads. Size changes,
/// unsupported rewrite patterns or lack of evidence fail closed, even for an
/// otherwise valid copy. No remux support.
pub fn validate_copy(
    before: &Manifest,
    after: &Manifest,
    edits: &[MetadataEdit],
    files: Option<(&File, &File)>,
    project: impl Fn(&Manifest) -> Option<Vec<MetadataEdit>>,
) -> Result<()> {
    validate(before, after, edits, files, project, SizeLimit::Trial)
}

fn validate(
    before: &Manifest,
    after: &Manifest,
    edits: &[MetadataEdit],
    files: Option<(&File, &File)>,
    project: impl Fn(&Manifest) -> Option<Vec<MetadataEdit>>,
    limit: SizeLimit,
) -> Result<()> {
    let (a, b) = (&before.inventory.source, &after.inventory.source);
    if (a.device, a.inode) == (b.device, b.inode) {
        return Err(NotProven::SourceMismatch);
    }
    corroborate(&before.inventory, limit)?;
    corroborate(&after.inventory, limit)?;
    let requested = index(edits)?;
    let first = project(before).ok_or(NotProven::ProjectionUnavailable)?;
    if requested.is_empty() || requested != index(&first)? {
        return Err(NotProven::InvalidEdits);
    }
    let mut expected = before.clone();
    for e in edits {
        expect_edit(&mut expected, e)?;
    }
    let diff = preservation::compare(&expected, after);
    // Only the canonical observations; dropping the declared proof limits is
    // not evidence that some other validator has discharged them.
    if diff.unverified != before.unverified || diff.unverified != after.unverified {
        return Err(NotProven::InventoryBlocked);
    }
    match diff.state {
        DiffState::Indeterminate => return Err(NotProven::InventoryBlocked),
        DiffState::Different => return Err(NotProven::MetadataDifference),
        DiffState::NoObservedDifference => (),
    }
    let src = languages::analyze_languages(&before.inventory);
    let dst = languages::analyze_languages(&after.inventory);
    for uid in requested.keys() {
        let (Some(x), Some(y)) = (src.by_uid.get(uid), dst.by_uid.get(uid)) else {
            return Err(NotProven::InventoryBlocked);
        };
        if x.state != EvidenceState::Consistent
            || y.state != EvidenceState::Consistent
            || x.language != y.language
            || x.region != y.region
            || x.flag_roles != y.flag_roles
            || x.title_roles != y.title_roles
            || !x
                .title_regions
                .iter()
                .all(|region| y.title_regions.contains(region))
        {
            return Err(NotProven::LanguageOrRoleChanged);
        }
    }
    if !project(after)
        .ok_or(NotProven::ProjectionUnavailable)?
        .is_empty()
    {
        return Err(NotProven::NotIdempotent);
    }
    let (left, right) = files.ok_or(NotProven::NoContentEvidence)?;
    stable(left, a, Side::Source)?;
    stable(right, b, Side::Copy)?;
    content::compare(
        (left, limit.length(a.size)?),
        (right, limit.length(b.size)?),
        &requested,
        &before.inventory.tracks,
    )?;
    stable(left, a, Side::Source)?;
    stable(right, b, Side::Copy)
}
