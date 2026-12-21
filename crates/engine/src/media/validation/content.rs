//! Small, read-only EBML equality proof. Descend only into the envelopes where
//! a metadata editor may change bytes. Never decode, log or extract payloads.
//! Every other Segment child is compared in full at its original offset, so
//! block/lacing/timestamp bytes, codec config, HDR/DV payloads, trees, targets,
//! and attachment bytes cannot change unnoticed. Not a general Matroska parser.

mod range;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;

use range::{Buffers, View};

use super::super::model::{Track, TrackUid};
use super::{Edits, NotProven, Result};
use NotProven::{ContentDifference, UnsupportedLayout};

const HEADER: u32 = 0x1a45_dfa3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_a966;
const CLUSTER: u32 = 0x1f43_b675;
const TRACKS: u32 = 0x1654_ae6b;
const SEEK_HEAD: u32 = 0x114d_9b74;
const VOID: u32 = 0xec;
const CRC: u32 = 0xbf;
const UID: u32 = 0x73c5;
const NAME: u32 = 0x536e;
const ISO: u32 = 0x0022_b59c;
const IETF: u32 = 0x0022_b59d;

#[derive(Clone, Copy)]
struct Elem<'a> {
    pos: usize, // relative to start of parent's payload
    id: u32,
    raw: View<'a>,
    data: View<'a>,
}

fn integer(bytes: &[u8]) -> Result<u64> {
    if !(1..=8).contains(&bytes.len()) {
        return Err(UnsupportedLayout);
    }
    Ok(bytes.iter().fold(0, |v, b| (v << 8) | u64::from(*b)))
}

fn vint(input: &mut &[u8], id: bool) -> Result<u64> {
    let n = 1 + input.first().ok_or(UnsupportedLayout)?.leading_zeros() as usize;
    if n > if id { 4 } else { 8 } {
        return Err(UnsupportedLayout);
    }
    let (head, rest) = input.split_at_checked(n).ok_or(UnsupportedLayout)?;
    *input = rest;
    let raw = integer(head)?;
    let mask = (1_u64 << (7 * n)) - 1;
    if !id && raw & mask == mask {
        return Err(UnsupportedLayout);
    } // no unknown sizes
    Ok(if id { raw } else { raw & mask })
}

fn uint(data: View<'_>) -> Result<u64> {
    if data.len() > 8 {
        return Err(UnsupportedLayout);
    }
    integer(data.peek(&mut [0; 8])?)
}

fn elements(data: View<'_>) -> Result<Vec<Elem<'_>>> {
    let mut rest = data;
    let mut out = Vec::new();
    while rest.len() != 0 {
        if out.len() == 4096 {
            return Err(NotProven::Limit);
        }
        // At most a 4-byte ID and an 8-byte finite size. Each split is
        // checked against *this parent*, not just against the file size.
        let mut buf = [0; 12];
        let header = rest.peek(&mut buf)?;
        let mut cursor = header;
        let id = u32::try_from(vint(&mut cursor, true)?).map_err(|_| UnsupportedLayout)?;
        let len = usize::try_from(vint(&mut cursor, false)?).map_err(|_| UnsupportedLayout)?;
        let (_, after_header) = rest.split(header.len() - cursor.len())?;
        let (payload, tail) = after_header.split(len)?;
        out.push(Elem {
            pos: data.len() - rest.len(),
            id,
            raw: rest.split(rest.len() - tail.len())?.0,
            data: payload,
        });
        rest = tail;
    }
    Ok(out)
}

fn one<'a>(elems: &[Elem<'a>], id: u32) -> Result<Elem<'a>> {
    let mut matches = elems.iter().filter(|e| e.id == id);
    let elem = matches.next().ok_or(UnsupportedLayout)?;
    if matches.next().is_some() {
        return Err(UnsupportedLayout);
    }
    Ok(*elem)
}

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
        let target = one(&pair, 0x53ab)?.data;
        if target.len() > 4 {
            return Err(UnsupportedLayout);
        }
        let mut buf = [0; 4];
        let mut raw = target.peek(&mut buf)?;
        let id = u32::try_from(vint(&mut raw, true)?).map_err(|_| UnsupportedLayout)?;
        let pos =
            usize::try_from(uint(one(&pair, 0x53ac)?.data)?).map_err(|_| UnsupportedLayout)?;
        if !raw.is_empty() || matches!(id, SEEK_HEAD | VOID) || positions.get(&pos) != Some(&id) {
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
    let roots = elements(bytes)?;
    let [header, segment] = roots.as_slice() else {
        return Err(UnsupportedLayout);
    };
    if header.id != HEADER
        || segment.id != SEGMENT
        || !io.matches(one(&elements(header.data)?, 0x4282)?.data, b"matroska")?
    {
        return Err(UnsupportedLayout);
    }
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
        || !entries.iter().all(|e| e.id == 0xae)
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

fn entry_uid(children: &[Elem<'_>]) -> Result<TrackUid> {
    let uid = uint(one(children, UID)?.data)?;
    Ok(TrackUid(uid.try_into().map_err(|_| UnsupportedLayout)?))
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
