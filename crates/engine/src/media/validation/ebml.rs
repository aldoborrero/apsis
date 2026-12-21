//! Finite EBML envelopes shared by physical observation and byte comparison.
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
    pub raw: View<'a>,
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
fn take_vint(view: View<'_>, id: bool) -> Result<(u64, View<'_>)> {
    let mut bytes = [0; 8];
    let (first, rest) = view.split(1)?;
    first.peek(&mut bytes[..1])?;
    let n = vint_width(bytes[0], id)?;
    let (more, tail) = rest.split(n - 1)?;
    if n > 1 {
        more.peek(&mut bytes[1..n])?;
    }
    let raw = integer(&bytes[..n])?;
    let mask = (1_u64 << (7 * n)) - 1;
    if !id && raw & mask == mask {
        return Err(UnsupportedLayout); // no unknown sizes
    }
    Ok((if id { raw } else { raw & mask }, tail))
}

pub(super) fn element_id(view: View<'_>) -> Result<u32> {
    let (id, rest) = take_vint(view, true)?;
    if rest.len() != 0 {
        return Err(UnsupportedLayout);
    }
    u32::try_from(id).map_err(|_| UnsupportedLayout)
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
    while rest.len() != 0 {
        if out.len() == limit {
            return Err(NotProven::Limit);
        }
        let (id, size) = take_vint(rest, true)?;
        let (len, after_header) = take_vint(size, false)?;
        let (payload, tail) =
            after_header.split(usize::try_from(len).map_err(|_| UnsupportedLayout)?)?;
        out.push(Elem {
            pos: data.len() - rest.len(),
            id: u32::try_from(id).map_err(|_| UnsupportedLayout)?,
            raw: rest.split(rest.len() - tail.len())?.0,
            data: payload,
        });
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
