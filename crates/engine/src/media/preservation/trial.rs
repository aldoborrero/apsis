//! Local, read-only trial evidence. No deserialized verdict, collector or edit plan.
#[cfg(all(test, target_os = "linux"))]
mod normalization;

use super::compare;
use crate::media::{
    model::{Comparison, DiffState, Inventory, Part, SourceIdentity, Subject, TrackUid},
    reader::{self, NotProven, PhysicalTrack, TrackObservation, layout::Layout},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    ops::Range,
    os::unix::fs::FileExt,
};

/// The observation and packet collector must use the same pinned source.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub file: &'a File,
    pub inventory: &'a Inventory,
    pub packets: Option<&'a Packets>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Field {
    Name,
    Language,
    LanguageIetf,
    Forced,
}
impl Field {
    fn key(self) -> (&'static str, u32) {
        match self {
            Self::Name => ("track_name", 0x536e),
            Self::Language => ("language", 0x0022_b59c),
            Self::LanguageIetf => ("language_ietf", 0x0022_b59d),
            Self::Forced => ("forced_track", 0x55aa),
        }
    }
    fn agrees(self, p: &PhysicalTrack, v: Option<&Value>) -> bool {
        let text = match self {
            Self::Name => &p.name,
            Self::Language => &p.language,
            Self::LanguageIetf => &p.language_bcp47,
            Self::Forced => return matches!((p.forced,v),(Some(b),Some(Value::Bool(x))) if b==*x),
        };
        !p.text_padded && matches!((text,v),(Some(s),Some(Value::String(t))) if s==t)
    }
}
/// `None` means absent, not a wildcard. Unsupported physical transitions veto.
pub struct Expected<'a> {
    pub source: &'a SourceIdentity,
    pub uid: TrackUid,
    pub field: Field,
    pub previous: Option<&'a Value>,
    pub target: Option<&'a Value>,
}

pub struct Packets {
    pub source: SourceIdentity,
    pub tracks: BTreeMap<TrackUid, Lane>,
}
/// Count and endpoints are independent collector observations, in this lane's ticks.
pub struct Lane {
    pub count: usize,
    pub first: i128,
    pub end: i128,
    pub base: (u64, u64),
    pub rows: Vec<Packet>,
}
#[derive(Clone)]
pub struct Packet {
    pub ordinal: usize,
    pub payload: Vec<u8>,
    pub pts: Option<i128>,
    pub dts: Option<i128>,
    pub duration: Option<i128>,
}
#[derive(Debug, Eq, PartialEq, Ord, PartialOrd, Clone, Copy)]
pub enum Veto {
    Source,
    Cancelled,
    Metadata,
    Expectation,
    Physical,
    PacketCoverage,
    Order,
    Payload,
    Timing,
    ContainerDuration,
    Structure,
    StaleIndex,
    Opaque,
    Limit,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Structural {
    Padding {
        before: Vec<Range<usize>>,
        after: Vec<Range<usize>>,
    },
    Relocated {
        target: u32,
        before: usize,
        after: usize,
    },
    Unresolved(u32),
    OpaqueMismatch,
}
/// Empty vetoes describe only the supplied evidence; never a write capability.
pub struct Assessment<'a> {
    pub metadata: Comparison<'a>,
    pub requested: BTreeSet<usize>,
    pub vetoes: BTreeSet<Veto>,
    pub structural: Vec<Structural>,
    pub duration_delta_ns: Option<i128>,
    pub changed_packets: BTreeMap<TrackUid, usize>,
}
const CONTENT_LIMIT: usize = 16 * 1024 * 1024;
const ROW_LIMIT: usize = 100_000;
type Check<T> = Result<T, Veto>;
fn interrupted(cancel: &dyn Fn() -> bool) -> Check<()> {
    if cancel() {
        Err(Veto::Cancelled)
    } else {
        Ok(())
    }
}
fn pinned(a: Input<'_>, b: Input<'_>) -> Check<()> {
    let (x, y) = (&a.inventory.source, &b.inventory.source);
    if (x.device, x.inode) == (y.device, y.inode) {
        return Err(Veto::Source);
    }
    for i in [a, b] {
        reader::stable(i.file, &i.inventory.source).map_err(|_| Veto::Source)?;
    }
    Ok(())
}
fn read(i: Input<'_>, cancel: &dyn Fn() -> bool) -> Check<(TrackObservation, Layout)> {
    if i.inventory.source.size > CONTENT_LIMIT as u64 {
        return Err(Veto::Limit);
    }
    let mut layout = Layout::default();
    let obs = reader::observe(i.file, &i.inventory.source, cancel, Some(&mut layout)).map_err(
        |e| match e {
            NotProven::Cancelled => Veto::Cancelled,
            NotProven::SourceMismatch => Veto::Source,
            _ => Veto::Structure,
        },
    )?;
    if !obs.matches_inventory(i.inventory)
        || obs
            .order()
            .iter()
            .copied()
            .ne(i.inventory.tracks.iter().filter_map(|t| t.uid))
    {
        return Err(Veto::Physical);
    }
    Ok((obs, layout))
}
fn expected(
    report: &mut Assessment<'_>,
    changes: &[Expected<'_>],
    x: &TrackObservation,
    y: &TrackObservation,
) -> BTreeSet<(TrackUid, u32)> {
    let mut keys = BTreeSet::new();
    if changes.is_empty() || changes.len() != report.metadata.differences.len() {
        report.vetoes.insert(Veto::Expectation);
    }
    for e in changes {
        let (name, id) = e.field.key();
        let uid = e.uid;
        let Some((index, d)) = report
            .metadata
            .differences
            .iter()
            .enumerate()
            .find(|(_, d)| {
                d.subject == Subject::Track(uid)
                    && d.path == [Part::Field("properties"), Part::Field(name)]
            })
        else {
            report.vetoes.insert(Veto::Expectation);
            continue;
        };
        if e.source != x.source()
            || !x
                .entries()
                .get(&uid)
                .is_some_and(|p| e.field.agrees(&p.fields, e.previous))
            || !y
                .entries()
                .get(&uid)
                .is_some_and(|p| e.field.agrees(&p.fields, e.target))
            || d.old != e.previous
            || d.new != e.target
            || !keys.insert((uid, id))
        {
            report.vetoes.insert(Veto::Expectation);
            continue;
        }
        report.requested.insert(index);
    }
    keys
}
fn declared(i: &Inventory) -> Option<i128> {
    let ns = i
        .mkvmerge
        .0
        .get("container")
        .and_then(|v| v.get("properties"))
        .and_then(|p| p.get("duration"))
        .map(|v| v.as_u64().map(i128::from));
    let Some(value) = i.ffprobe.0.get("format").and_then(|v| v.get("duration")) else {
        return ns.flatten();
    };
    let s = value.as_str()?;
    let (seconds, fraction) = s.split_once('.').unwrap_or((s, ""));
    if fraction.len() > 9 || !s.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return None;
    }
    let frac = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<i128>()
            .ok()?
            .checked_mul(10_i128.pow(9 - u32::try_from(fraction.len()).ok()?))?
    };
    let parsed = seconds
        .parse::<i128>()
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(frac)?;
    ns.is_none_or(|n| n == Some(parsed)).then_some(parsed)
}
fn ticks(p: &Packet) -> Check<[i128; 3]> {
    match (p.pts, p.dts, p.duration) {
        (Some(pts), Some(dts), Some(len)) if len > 0 => Ok([pts, dts, len]),
        _ => Err(Veto::Timing),
    }
}
fn scaled(t: i128, num: u64, den: u64) -> Check<i128> {
    t.checked_mul(i128::from(num))
        .and_then(|v| v.checked_mul(i128::from(den)))
        .ok_or(Veto::Timing)
}
fn complete(l: &Lane) -> Check<()> {
    if l.count == 0 || l.count != l.rows.len() {
        return Err(Veto::PacketCoverage);
    }
    if l.base.0 == 0 || l.base.1 == 0 {
        return Err(Veto::Timing);
    }
    let mut end = i128::MIN;
    for (i, p) in l.rows.iter().enumerate() {
        if p.ordinal != i {
            return Err(Veto::Order);
        }
        if p.payload.is_empty() {
            return Err(Veto::PacketCoverage);
        }
        let [pts, _, duration] = ticks(p)?;
        if i == 0 && pts != l.first {
            return Err(Veto::PacketCoverage);
        }
        end = end.max(pts.checked_add(duration).ok_or(Veto::Timing)?);
    }
    if end != l.end {
        return Err(Veto::PacketCoverage);
    }
    Ok(())
}
fn packets(
    report: &mut Assessment<'_>,
    original: Input<'_>,
    copy: Input<'_>,
    cancel: &dyn Fn() -> bool,
) -> Check<()> {
    let mut rows = ROW_LIMIT;
    let mut bytes = CONTENT_LIMIT;
    let mut lanes = |i: Input<'_>| -> Check<()> {
        let p = i.packets.ok_or(Veto::PacketCoverage)?;
        if p.source != i.inventory.source
            || p.tracks.len() != i.inventory.tracks.len()
            || p.tracks.len() > 256
            || i.inventory
                .tracks
                .iter()
                .any(|t| t.uid.is_none_or(|u| !p.tracks.contains_key(&u)))
        {
            return Err(Veto::PacketCoverage);
        }
        for before in p.tracks.values() {
            rows = rows.checked_sub(before.rows.len()).ok_or(Veto::Limit)?;
            for p in &before.rows {
                bytes = bytes.checked_sub(p.payload.len()).ok_or(Veto::Limit)?;
            }
            complete(before)?;
        }
        Ok(())
    };
    lanes(original)?;
    lanes(copy)?;
    let (Some(old), Some(new)) = (original.packets, copy.packets) else {
        return Err(Veto::PacketCoverage);
    };
    for (uid, before) in &old.tracks {
        let after = new.tracks.get(uid).ok_or(Veto::PacketCoverage)?;
        if before.count != after.count {
            report.vetoes.insert(Veto::PacketCoverage);
        }
        let mut changed = before.count.abs_diff(after.count);
        for (p, q) in before.rows.iter().zip(&after.rows) {
            interrupted(cancel)?;
            let mut diff = false;
            if p.payload != q.payload {
                report.vetoes.insert(Veto::Payload);
                diff = true;
            }
            for (s, t) in ticks(p)?.into_iter().zip(ticks(q)?) {
                if scaled(s, before.base.0, after.base.1)?
                    != scaled(t, after.base.0, before.base.1)?
                {
                    report.vetoes.insert(Veto::Timing);
                    diff = true;
                }
            }
            changed += usize::from(diff);
        }
        report.changed_packets.insert(*uid, changed);
    }
    Ok(())
}

// Compare the entire complement of the independently located exceptions.
// Fixed scratch space, positional I/O, no content-sized allocation.
fn equal(
    original: &File,
    copy: &File,
    mut left: Vec<Range<usize>>,
    mut right: Vec<Range<usize>>,
    cancel: &dyn Fn() -> bool,
) -> Check<bool> {
    let mut lhs = [0; 8192];
    let mut rhs = [0; 8192];
    while let (Some(l), Some(r)) = (left.last_mut(), right.last_mut()) {
        interrupted(cancel)?;
        let n = l.len().min(r.len()).min(lhs.len());
        original
            .read_exact_at(&mut lhs[..n], l.start as u64)
            .map_err(|_| Veto::Opaque)?;
        copy.read_exact_at(&mut rhs[..n], r.start as u64)
            .map_err(|_| Veto::Opaque)?;
        if lhs[..n] != rhs[..n] {
            return Ok(false);
        }
        l.start += n;
        r.start += n;
        if l.start == l.end {
            left.pop();
        }
        if r.start == r.end {
            right.pop();
        }
    }
    Ok(left.is_empty() && right.is_empty())
}
fn complement(
    layout: &Layout,
    keys: &BTreeSet<(TrackUid, u32)>,
    size: u64,
) -> Check<Vec<Range<usize>>> {
    let mut excluded = layout.padding.clone();
    for k in keys {
        excluded.push(layout.fields.get(k).ok_or(Veto::Physical)?.clone());
    }
    excluded.extend(layout.positions.values().map(|(_, r)| r.clone()));
    excluded.sort_unstable_by_key(|r| r.start);
    let mut cursor = 0;
    let mut ranges = vec![];
    for r in excluded {
        if cursor > r.start {
            return Err(Veto::Structure);
        }
        if cursor < r.start {
            ranges.push(cursor..r.start);
        }
        cursor = r.end;
    }
    let end = usize::try_from(size).map_err(|_| Veto::Limit)?;
    if cursor < end {
        ranges.push(cursor..end);
    }
    ranges.reverse();
    Ok(ranges)
}
fn structure(
    report: &mut Assessment<'_>,
    original: Input<'_>,
    copy: Input<'_>,
    changes: &[Expected<'_>],
    cancel: &dyn Fn() -> bool,
) -> Check<()> {
    let (old, left) = read(original, cancel)?;
    let (new, right) = read(copy, cancel)?;
    if old.order() != new.order() {
        report.vetoes.insert(Veto::Physical);
    }
    let keys = expected(report, changes, &old, &new);
    for layout in [&left, &right] {
        if let Some(id) = layout.unresolved() {
            report.structural.push(Structural::Unresolved(id));
            return Err(Veto::StaleIndex);
        }
    }
    if left.positions.keys().ne(right.positions.keys()) {
        return Err(Veto::Structure);
    }
    for (&target, (before, p)) in &left.positions {
        let (after, q) = &right.positions[&target];
        if p.len() != q.len() {
            return Err(Veto::Structure);
        }
        if before != after {
            report.structural.push(Structural::Relocated {
                target,
                before: *before,
                after: *after,
            });
        }
    }
    if left.padding != right.padding
        || !equal(
            original.file,
            copy.file,
            left.padding.clone(),
            right.padding.clone(),
            cancel,
        )?
    {
        report.structural.push(Structural::Padding {
            before: left.padding.clone(),
            after: right.padding.clone(),
        });
    }
    if left.padding_by_gap != right.padding_by_gap {
        return Err(Veto::Structure);
    }
    let lhs = complement(&left, &keys, old.source().size)?;
    let rhs = complement(&right, &keys, new.source().size)?;
    if !equal(original.file, copy.file, lhs, rhs, cancel)? {
        report.structural.push(Structural::OpaqueMismatch);
        return Err(Veto::Opaque);
    }
    Ok(())
}
/// Evaluate an explicit delta; preserve the immutable metadata report on every failure.
#[must_use]
pub fn assess<'a>(
    a: Input<'a>,
    b: Input<'a>,
    changes: &[Expected<'_>],
    cancel: impl Fn() -> bool,
) -> Assessment<'a> {
    assess_with(a, b, changes.len(), cancel, |report, cancel| {
        structure(report, a, b, changes, cancel)
    })
}

// Keep the evidence gates common even for a test-only, exact-layout witness.
fn assess_with<'a>(
    a: Input<'a>,
    b: Input<'a>,
    count: usize,
    cancel: impl Fn() -> bool,
    verify: impl FnOnce(&mut Assessment<'a>, &dyn Fn() -> bool) -> Check<()>,
) -> Assessment<'a> {
    let metadata = compare(a.inventory, b.inventory);
    let mut r = Assessment {
        metadata,
        requested: BTreeSet::new(),
        vetoes: BTreeSet::new(),
        structural: vec![],
        duration_delta_ns: None,
        changed_packets: BTreeMap::new(),
    };
    if r.metadata.state == DiffState::Indeterminate {
        r.vetoes.insert(Veto::Metadata);
    }
    if r.metadata.truncated || count > super::DIFFERENCES {
        r.vetoes.insert(Veto::Limit);
        return r;
    }
    if let Err(v) = interrupted(&cancel).and_then(|()| pinned(a, b)) {
        r.vetoes.insert(v);
        return r;
    }
    r.duration_delta_ns = declared(a.inventory)
        .zip(declared(b.inventory))
        .and_then(|(x, y)| y.checked_sub(x));
    if r.duration_delta_ns != Some(0) {
        r.vetoes.insert(Veto::ContainerDuration);
    }
    if let Err(v) = packets(&mut r, a, b, &cancel) {
        r.vetoes.insert(v);
    }
    if let Err(v) = verify(&mut r, &cancel) {
        r.vetoes.insert(v);
    }
    if let Err(v) = pinned(a, b).and_then(|()| interrupted(&cancel)) {
        r.vetoes.insert(v);
    }
    r
}
