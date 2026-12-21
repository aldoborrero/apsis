//! Small, read-only EBML equality proof. Descend only into the envelopes where
//! a metadata editor may change bytes. Never decode, log or extract payloads.
//! Every other Segment child is compared in full at its original offset, so
//! block/lacing/timestamp bytes, codec config, HDR/DV payloads, trees, targets,
//! and attachment bytes cannot change unnoticed. Not a general Matroska parser.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;

use super::super::model::Track;
use super::ebml::{
    CLUSTER, CRC, ENTRY, Elem, IETF, INFO, ISO, NAME, SEEK_HEAD, TRACKS, VOID, document,
    element_id, elements, entry_uid, one, uint,
};
use super::range::{Buffers, View};
use super::{Edits, NotProven, Result};
use NotProven::{ContentDifference, UnsupportedLayout};

struct Layout<'a> {
    // The full EBML header and the Segment ID/size encoding cannot change.
    prefix: View<'a>,
    fixed: Vec<(usize, View<'a>)>,
    entries: Vec<Elem<'a>>,
    seeks: BTreeMap<u32, usize>,
}

fn seeks(elems: &[Elem<'_>]) -> Result<BTreeMap<u32, usize>> {
    let head = one(elems, SEEK_HEAD)?;
    let positions: BTreeMap<_, _> = elems.iter().map(|e| (e.pos, e.id)).collect();
    let mut seeks = BTreeMap::new();
    for e in elements(head.data)? {
        if e.id != 0x4dbb {
            return Err(UnsupportedLayout);
        }
        let pair = elements(e.data)?;
        if pair.len() != 2 {
            return Err(UnsupportedLayout);
        }
        let id = element_id(one(&pair, 0x53ab)?.data)?;
        let pos =
            usize::try_from(uint(one(&pair, 0x53ac)?.data)?).map_err(|_| UnsupportedLayout)?;
        if matches!(id, SEEK_HEAD | VOID) || positions.get(&pos) != Some(&id) {
            return Err(UnsupportedLayout);
        }
        // Tracks is unique and may relocate. Every other target must retain
        // its exact relative offset, including a target among multiple Clusters.
        if seeks
            .insert(id, if id == TRACKS { 0 } else { pos })
            .is_some()
        {
            return Err(UnsupportedLayout);
        }
    }
    if !seeks.contains_key(&TRACKS) {
        return Err(UnsupportedLayout);
    }
    // No chained heads, and the head itself must not move.
    seeks.insert(SEEK_HEAD, head.pos);
    Ok(seeks)
}

fn layout<'a>(bytes: View<'a>, io: &mut Buffers) -> Result<Layout<'a>> {
    let (_, segment) = document(bytes)?;
    let elems = elements(segment.data)?;
    let tracks = one(&elems, TRACKS)?;
    let entries = elements(tracks.data)?;
    let seeks = seeks(&elems)?;
    let first_cluster = elems
        .iter()
        .find(|e| e.id == CLUSTER)
        .ok_or(UnsupportedLayout)?;
    if tracks.pos >= first_cluster.pos
        || one(&elems, INFO)?.pos >= first_cluster.pos
        || entries.is_empty()
        || !entries.iter().all(|e| e.id == ENTRY)
    {
        return Err(UnsupportedLayout);
    }
    let mut fixed = Vec::new();
    for e in elems {
        match e.id {
            // Top-level Void has no semantics. Never skip unknown elements,
            // checksum protected edited parents, or padding *inside* payloads.
            VOID => io.readable(e.data)?,
            SEEK_HEAD | TRACKS => (),
            // Info, Clusters, Attachments, Chapters, Tags and Cues.
            INFO | CLUSTER | 0x1941_a469 | 0x1043_a770 | 0x1254_c367 | 0x1c53_bb6b => {
                fixed.push((e.pos, e.raw));
            }
            _ => return Err(UnsupportedLayout),
        }
    }
    Ok(Layout {
        prefix: bytes.split(bytes.len() - segment.data.len())?.0,
        fixed,
        entries,
        seeks,
    })
}

// On either side independently, each authorized slot must have exactly the
// value (or absence) described by the corresponding observation. Do not mask
// an old raw value just because the field will receive a new one.
fn unchanged<'a>(
    elems: &[Elem<'a>],
    changes: &[(u32, Option<&str>)],
    io: &mut Buffers,
) -> Result<Vec<View<'a>>> {
    let mut fixed = Vec::new();
    let mut seen = BTreeSet::new();
    for e in elems {
        if e.id == CRC {
            return Err(UnsupportedLayout);
        } // rewriting this TrackEntry invalidates its CRC
        if let Some((_, value)) = changes.iter().find(|(id, _)| *id == e.id) {
            if !seen.insert(e.id) {
                return Err(UnsupportedLayout);
            }
            let value = value.ok_or(ContentDifference)?;
            if !io.matches(e.data, value.as_bytes())? {
                return Err(ContentDifference);
            }
        } else {
            fixed.push(e.raw);
        }
    }
    if changes
        .iter()
        .any(|(id, v)| v.is_some() && !seen.contains(id))
    {
        return Err(ContentDifference);
    }
    Ok(fixed)
}

pub(super) fn compare(
    a: (&File, usize),
    b: (&File, usize),
    edits: &Edits<'_>,
    observed: &[Track],
) -> Result<()> {
    let mut io = Buffers::default();
    let a = layout(View::root(a), &mut io)?;
    let b = layout(View::root(b), &mut io)?;
    if !io.equal(a.prefix, b.prefix)?
        || a.fixed.len() != b.fixed.len()
        || a.seeks != b.seeks
        || a.entries.len() != b.entries.len()
        || a.entries.len() != observed.len()
    {
        return Err(ContentDifference);
    }
    for ((x_pos, x), (y_pos, y)) in a.fixed.into_iter().zip(b.fixed) {
        if x_pos != y_pos || !io.equal(x, y)? {
            return Err(ContentDifference);
        }
    }
    for ((x, y), t) in a.entries.iter().zip(b.entries).zip(observed) {
        let (xc, yc) = (elements(x.data)?, elements(y.data)?);
        let uid = entry_uid(&xc)?;
        if Some(uid) != t.uid || entry_uid(&yc)? != uid {
            return Err(ContentDifference);
        }
        if let Some(e) = edits.get(&uid) {
            let mut old = Vec::new();
            let mut new = Vec::new();
            let props = t.mkvmerge.0.get("properties").ok_or(UnsupportedLayout)?;
            for (id, key, value) in [
                (NAME, "track_name", &e.name),
                (ISO, "language", &e.language),
                (IETF, "language_ietf", &e.language_ietf),
            ] {
                if let Some(value) = value {
                    old.push((id, props.get(key).and_then(serde_json::Value::as_str)));
                    new.push((id, Some(value.as_str())));
                }
            }
            let left = unchanged(&xc, &old, &mut io)?;
            let right = unchanged(&yc, &new, &mut io)?;
            if left.len() != right.len() {
                return Err(ContentDifference);
            }
            for (p, q) in left.into_iter().zip(right) {
                if !io.equal(p, q)? {
                    return Err(ContentDifference);
                }
            }
        } else if !io.equal(x.raw, y.raw)? {
            return Err(ContentDifference);
        }
    }
    Ok(())
}
