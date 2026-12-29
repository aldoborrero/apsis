//! Finite envelopes for physical track evidence.
//! No recursion, seeks via an index, payload read-ahead or input-sized buffers.

use super::super::model::TrackUid;
use super::range::View;
use super::{NotProven, NotProven::UnsupportedLayout, Result};

pub(super) const HEADER: u32 = 0x1a45_dfa3;
pub(super) const SEGMENT: u32 = 0x1853_8067;
pub(super) const INFO: u32 = 0x1549_a966;
pub(super) const CLUSTER: u32 = 0x1f43_b675;
pub(super) const TRACKS: u32 = 0x1654_ae6b;
pub(super) const SEEK_HEAD: u32 = 0x114d_9b74;
pub(super) const ENTRY: u32 = 0xae;
pub(super) const VOID: u32 = 0xec;
pub(super) const CRC: u32 = 0xbf;
pub(super) const UID: u32 = 0x73c5;
pub(super) const NAME: u32 = 0x536e;
pub(super) const ISO: u32 = 0x0022_b59c;
pub(super) const IETF: u32 = 0x0022_b59d;

#[derive(Clone, Copy)]
pub(super) struct Elem<'a> {
    pub pos: usize, // relative to start of parent's payload
    pub id: u32,
    pub data: View<'a>,
}

fn integer(bytes: &[u8]) -> Result<u64> {
    if !(1..=8).contains(&bytes.len()) {
        return Err(UnsupportedLayout);
    }
    Ok(bytes.iter().fold(0, |v, b| (v << 8) | u64::from(*b)))
}

fn vint_width(first: u8, id: bool) -> Result<usize> {
    let n = 1 + first.leading_zeros() as usize;
    if n > if id { 4 } else { 8 } {
        return Err(UnsupportedLayout);
    }
    Ok(n)
}

// Read strictly the encoded integer, not a prefix of the next payload.
fn take_vint<'a>(view: View<'a>, id: bool, remaining: &mut usize) -> Result<(u64, View<'a>)> {
    let mut bytes = [0; 8];
    let (first, rest) = view.split(1)?;
    *remaining = remaining.checked_sub(1).ok_or(NotProven::HeaderByteLimit)?;
    first.peek(&mut bytes[..1])?;
    let n = vint_width(bytes[0], id)?;
    let (more, tail) = rest.split(n - 1)?;
    if n > 1 {
        *remaining = remaining
            .checked_sub(n - 1)
            .ok_or(NotProven::HeaderByteLimit)?;
        more.peek(&mut bytes[1..n])?;
    }
    let raw = integer(&bytes[..n])?;
    let mask = (1_u64 << (7 * n)) - 1;
    if !id && raw & mask == mask {
        return Err(UnsupportedLayout); // no unknown sizes
    }
    Ok((if id { raw } else { raw & mask }, tail))
}

fn next<'a>(rest: View<'a>, pos: usize, remaining: &mut usize) -> Result<(Elem<'a>, View<'a>)> {
    let (id, size) = take_vint(rest, true, remaining)?;
    let (len, after_header) = take_vint(size, false, remaining)?;
    let (data, tail) = after_header.split(usize::try_from(len).map_err(|_| UnsupportedLayout)?)?;
    Ok((
        Elem {
            pos,
            id: u32::try_from(id).map_err(|_| UnsupportedLayout)?,
            data,
        },
        tail,
    ))
}

/// Traverse every direct child, retaining no row per cluster. Never follow `SeekHead`.
pub(super) fn tracks_element<'a>(
    segment: View<'a>,
    mut layout: Option<&mut super::layout::Layout>,
) -> Result<Elem<'a>> {
    let mut remaining = 720_896;
    let mut clusters = 0;
    let mut metadata = 0;
    let mut heads = 0;
    let mut seen = std::collections::BTreeSet::new();
    let mut tracks = None;
    let mut rest = segment;
    while rest.len() != 0 {
        if clusters + metadata >= 65_536 {
            return Err(NotProven::TotalLimit);
        }
        let (e, tail) = next(rest, segment.len() - rest.len(), &mut remaining)?;
        rest = tail;
        if e.id == CLUSTER {
            if clusters >= 64_000 {
                return Err(NotProven::ClusterLimit);
            }
            clusters += 1;
            continue;
        }
        if metadata >= 4096 {
            return Err(NotProven::MetadataLimit);
        }
        metadata += 1;
        if let Some(l) = layout.as_deref_mut() {
            l.observe(segment, e, clusters)?;
        }
        match e.id {
            SEEK_HEAD if heads < 2 => heads += 1,
            VOID | 0x1254_c367 => (),
            CRC if e.pos == 0 && e.data.len() == 4 => (),
            INFO | TRACKS | 0x1941_a469 | 0x1043_a770 | 0x1c53_bb6b if seen.insert(e.id) => {
                if e.id == TRACKS {
                    tracks = Some(e);
                }
            }
            _ => return Err(UnsupportedLayout),
        }
    }
    if clusters == 0 || !seen.contains(&INFO) {
        return Err(UnsupportedLayout);
    }
    tracks.ok_or(UnsupportedLayout)
}

pub(super) fn uint(data: View<'_>) -> Result<u64> {
    if data.len() > 8 {
        return Err(UnsupportedLayout);
    }
    integer(data.peek(&mut [0; 8])?)
}

pub(super) fn elements(data: View<'_>) -> Result<Vec<Elem<'_>>> {
    elements_with_limit(data, 4096)
}

pub(super) fn elements_with_limit(data: View<'_>, limit: usize) -> Result<Vec<Elem<'_>>> {
    let mut rest = data;
    let mut out = Vec::new();
    let mut remaining = usize::MAX;
    while rest.len() != 0 {
        if out.len() == limit {
            return Err(NotProven::Limit);
        }
        rest.nested()?;
        // Nested reads use the whole-observation budget, not the Segment one.
        let (elem, tail) = next(rest, data.len() - rest.len(), &mut remaining)?;
        out.push(elem);
        rest = tail;
    }
    Ok(out)
}

pub(super) fn one<'a>(elems: &[Elem<'a>], id: u32) -> Result<Elem<'a>> {
    let mut matches = elems.iter().filter(|e| e.id == id);
    let elem = matches.next().ok_or(UnsupportedLayout)?;
    if matches.next().is_some() {
        return Err(UnsupportedLayout);
    }
    Ok(*elem)
}

pub(super) fn document(bytes: View<'_>) -> Result<(Vec<Elem<'_>>, Elem<'_>)> {
    let roots = elements(bytes)?;
    let [header, segment] = roots.as_slice() else {
        return Err(UnsupportedLayout);
    };
    if header.id != HEADER || segment.id != SEGMENT {
        return Err(UnsupportedLayout);
    }
    let fields = elements(header.data)?;
    let doc = one(&fields, 0x4282)?.data;
    if doc.len() != 8 || doc.peek(&mut [0; 8])? != b"matroska" {
        return Err(UnsupportedLayout);
    }
    Ok((fields, *segment))
}

pub(super) fn entry_uid(children: &[Elem<'_>]) -> Result<TrackUid> {
    let uid = uint(one(children, UID)?.data)?;
    Ok(TrackUid(uid.try_into().map_err(|_| UnsupportedLayout)?))
}
