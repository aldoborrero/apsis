//! Physical Matroska declarations, not a demuxer or a preservation verdict.
//! Only supported finite outer envelopes are walked. Cluster payloads, codec
//! data, checksums and index targets are opaque to the public 008 observation.
//! A separate internal 009 visitor records bounded ranges; it never seeks via an index.
mod ebml;
pub(super) mod layout;
mod range;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

use super::model::{Inventory, SourceIdentity, TrackKind, TrackUid};

/// No partial observations on error. Reasons carry no input paths or titles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotProven {
    SourceMismatch,
    NoContentEvidence,
    UnsupportedLayout,
    Cancelled,
    /// Per-file, per-list, per-entry or individual string limit.
    Limit,
    TotalLimit,
    ClusterLimit,
    MetadataLimit,
    HeaderByteLimit,
    NestedLimit,
    ReadLimit,
    TextLimit,
}

type Result<T> = std::result::Result<T, NotProven>;

/// Logical observations, not physical storage operations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadStats {
    pub requests: usize,
    pub bytes: usize,
    /// Successive starting pages separated by at least 256 logical 4 KiB pages.
    pub large_jumps: usize,
    pub nested_elements: usize,
    pub text_bytes: usize,
}
use NotProven::UnsupportedLayout;
use ebml::{
    CRC, ENTRY, Elem, IETF, ISO, NAME, UID, VOID, document, elements, elements_with_limit,
    entry_uid, one, tracks_element, uint,
};
use range::{Reader, View};

const MAX_TRACKS: usize = 256;
const MAX_CHILDREN: usize = 256; // per TrackEntry
const MAX_TEXT: usize = 4096; // per physical string, bytes including any EBML padding
const MAX_FILE: u64 = 1 << 40; // logical bytes, not a budget for reading the payload
const TRACK_NUMBER: u32 = 0xd7;

/// `None` means no such child in this `TrackEntry`. No defaults, precedence,
/// normalization, role inference or tool projections have been applied.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PhysicalTrack {
    pub enabled: Option<bool>,
    pub default: Option<bool>,
    pub forced: Option<bool>,
    pub lacing: Option<bool>,
    pub hearing_impaired: Option<bool>,
    pub visual_impaired: Option<bool>,
    pub text_descriptions: Option<bool>,
    pub original: Option<bool>,
    pub commentary: Option<bool>,
    pub language: Option<String>,
    /// True only for a physically present `Language` with zero payload bytes,
    /// not an omitted field or a nonempty payload of NUL padding.
    pub language_empty_element: bool,
    /// At least one of `Name`, `Language` or `LanguageBCP47` has trailing NUL bytes.
    /// Its decoded spelling is not evidence for a byte-literal normalization.
    pub text_padded: bool,
    pub language_bcp47: Option<String>,
    pub name: Option<String>,
}

fn text(data: View<'_>, ascii: bool) -> Result<String> {
    if data.len() > MAX_TEXT {
        return Err(NotProven::Limit);
    }
    let mut buffer = [0; MAX_TEXT];
    let bytes = data.peek(&mut buffer)?;
    // EBML strings permit trailing NUL padding. Do not truncate at an embedded
    // NUL and silently discard non-padding bytes. Preserve even an empty value.
    let end = bytes.iter().rposition(|b| *b != 0).map_or(0, |p| p + 1);
    let value = &bytes[..end];
    if value.contains(&0) || (ascii && !value.iter().all(|b| (0x20..=0x7e).contains(b))) {
        return Err(UnsupportedLayout);
    }
    data.retain(value.len())?;
    std::str::from_utf8(value)
        .map(str::to_owned)
        .map_err(|_| UnsupportedLayout)
}

fn flag(data: View<'_>) -> Result<Option<bool>> {
    match uint(data)? {
        0 => Ok(Some(false)),
        1 => Ok(Some(true)),
        _ => Err(UnsupportedLayout),
    }
}

fn check_header(fields: &[Elem<'_>]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for e in fields {
        if e.id != VOID && !seen.insert(e.id) {
            return Err(UnsupportedLayout);
        }
        match e.id {
            VOID | 0x4282 => (), // DocType already checked by document()
            CRC if e.data.len() == 4 && e.pos == 0 => (),
            0x4286 | 0x42f7 if uint(e.data)? == 1 => (), // EBML version/read version
            0x42f2 if uint(e.data)? == 4 => (),          // max ID width
            0x42f3 if uint(e.data)? == 8 => (),          // narrower size profiles not implemented
            0x4287 | 0x4285 if (1..=4).contains(&uint(e.data)?) => (), // DocType versions
            _ => return Err(UnsupportedLayout),
        }
    }
    Ok(())
}

/// Exact Matroska addressing, independent of probe IDs and stream order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalEntry {
    pub number: u64,
    pub track_type: u64,
    pub fields: PhysicalTrack,
}

/// The identity and complete UID set travel together from the bracketed FD read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackObservation {
    /// Original `TrackEntry` sequence. Not an identity mapping or sorted UID list.
    order: Vec<TrackUid>,
    source: SourceIdentity,
    stats: ReadStats,
    entries: BTreeMap<TrackUid, PhysicalEntry>,
}

impl TrackObservation {
    #[must_use]
    pub fn order(&self) -> &[TrackUid] {
        &self.order
    }
    #[must_use]
    pub fn entries(&self) -> &BTreeMap<TrackUid, PhysicalEntry> {
        &self.entries
    }
    #[must_use]
    pub fn source(&self) -> &SourceIdentity {
        &self.source
    }
    #[must_use]
    pub fn stats(&self) -> ReadStats {
        self.stats
    }

    /// Check the full set of Matroska addresses, not equivalence of payloads
    /// or agreement on tags. Neither tool order nor a stream index is a UID.
    #[must_use]
    pub fn matches_inventory(&self, inventory: &Inventory) -> bool {
        if self.source != inventory.source
            || !inventory.blockers.is_empty()
            || self.entries.len() != inventory.tracks.len()
        {
            return false;
        }
        let mut seen = BTreeSet::new();
        inventory.tracks.iter().all(|track| {
            let Some(uid) = track.uid else { return false };
            let Some(entry) = self.entries.get(&uid) else {
                return false;
            };
            let Some(props) = track.mkvmerge.0.get("properties") else {
                return false;
            };
            seen.insert(uid)
                && super::inventory::uid(props.get("uid")) == Some(uid)
                && props
                    .get("number")
                    .is_none_or(|v| v.as_u64() == Some(entry.number))
                && super::inventory::kind(track.mkvmerge.0.get("type"), true) == track.kind
                && matches!(
                    (entry.track_type, track.kind),
                    (1, TrackKind::Video)
                        | (2, TrackKind::Audio)
                        | (17, TrackKind::Subtitle)
                        | (33, TrackKind::Data)
                )
        })
    }
}

/// Presentation semantics, kept separate from physical evidence. Never fall
/// back to a legacy language when an unsupported modern field is present.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectiveLanguage<'a> {
    DefaultEnglish,
    Legacy(&'a str),
    Bcp47(&'a str),
    Uninterpreted(&'a str),
}

impl PhysicalTrack {
    #[must_use]
    pub fn effective_language(&self) -> EffectiveLanguage<'_> {
        use super::languages::understood_tag;
        if let Some(tag) = self.language_bcp47.as_deref() {
            if understood_tag(tag, false) {
                EffectiveLanguage::Bcp47(tag)
            } else {
                EffectiveLanguage::Uninterpreted(tag)
            }
        } else if let Some(tag) = self
            .language
            .as_deref()
            .filter(|_| !self.language_empty_element)
        {
            if understood_tag(tag, true) {
                EffectiveLanguage::Legacy(tag)
            } else {
                EffectiveLanguage::Uninterpreted(tag)
            }
        } else {
            EffectiveLanguage::DefaultEnglish
        }
    }
}

fn track(
    entry: View<'_>,
    mut layout: Option<&mut layout::Layout>,
) -> Result<(TrackUid, PhysicalEntry)> {
    let fields = elements_with_limit(entry, MAX_CHILDREN)?;
    let uid = entry_uid(&fields)?;
    let number = uint(one(&fields, TRACK_NUMBER)?.data)?;
    let track_type = uint(one(&fields, 0x83)?.data)?;
    if number == 0 || track_type == 0 {
        return Err(UnsupportedLayout);
    }
    let mut out = PhysicalTrack::default();
    let mut seen = BTreeSet::new();
    for e in fields {
        if let Some(l) = layout.as_deref_mut() {
            l.field(uid, e)?;
        }
        match e.id {
            // Known repeatable children not used as evidence.
            VOID | 0x41e4 | 0x003b_4040 | 0x0026_b240 | 0x6fab | 0x6624 => (),
            id if !seen.insert(id) => return Err(UnsupportedLayout),
            CRC if e.pos == 0 && e.data.len() == 4 => (),
            UID | TRACK_NUMBER | 0x83 => (),
            0xb9 => out.enabled = flag(e.data)?,
            0x88 => out.default = flag(e.data)?,
            0x55aa => out.forced = flag(e.data)?,
            0x9c => out.lacing = flag(e.data)?,
            0x55ab => out.hearing_impaired = flag(e.data)?,
            0x55ac => out.visual_impaired = flag(e.data)?,
            0x55ad => out.text_descriptions = flag(e.data)?,
            0x55ae => out.original = flag(e.data)?,
            0x55af => out.commentary = flag(e.data)?,
            ISO | IETF | NAME => {
                let value = text(e.data, e.id != NAME)?;
                out.text_padded |= value.len() != e.data.len();
                let slot = match e.id {
                    ISO => {
                        out.language_empty_element = e.data.len() == 0;
                        &mut out.language
                    }
                    IETF => &mut out.language_bcp47,
                    _ => &mut out.name,
                };
                *slot = Some(value);
            }
            // Known opaque TrackEntry singleton children (Matroska schema).
            0x6de7 | 0x6df8 | 0x0023_e383 | 0x0023_4e7a | 0x0023_314f | 0x537f | 0x55ee | 0x86
            | 0x63a2 | 0x0025_8688 | 0x7446 | 0x003a_9697 | 0xaa | 0x56aa | 0x56bb | 0xe0
            | 0xe1 | 0xe2 | 0xc0 | 0xc1 | 0xc6 | 0xc7 | 0xc4 | 0x6d80 => (),
            _ => return Err(UnsupportedLayout),
        }
    }
    Ok((
        uid,
        PhysicalEntry {
            number,
            track_type,
            fields: out,
        },
    ))
}

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    // Only the lab's own thread can register an anonymous identity, for the
    // lifetime of its descriptor. Production always requires exactly one link.
    pub(super) static ANONYMOUS: std::cell::RefCell<BTreeSet<(u64,u64)>> = std::cell::RefCell::default();
}

pub(super) fn stable(file: &File, source: &SourceIdentity) -> Result<()> {
    let m = file.metadata().map_err(|_| NotProven::SourceMismatch)?;
    let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
    let links = 1;
    #[cfg(all(test, target_os = "linux"))]
    let links = if ANONYMOUS.with_borrow(|ids| ids.contains(&(m.dev(), m.ino()))) {
        0
    } else {
        links
    };
    if !m.is_file()
        || m.nlink() != links
        || m.dev() != source.device
        || m.ino() != source.inode
        || m.len() != source.size
        || ns(m.mtime(), m.mtime_nsec()) != source.mtime_ns
        || ns(m.ctime(), m.ctime_nsec()) != source.ctime_ns
    {
        return Err(NotProven::SourceMismatch);
    }
    Ok(())
}

/// Observe a caller-pinned, single-link regular file without changing its cursor.
/// The caller controls access mode, locality and path checks. Stat comparisons
/// are not a snapshot. Cancellation is cooperative; it cannot interrupt a blocked
/// filesystem call. No ownership of the descriptor or authorization to write.
///
/// # Errors
/// Returns no evidence on cancellation, changed identity, short reads, unsupported
/// envelopes, ambiguous identities or budget exhaustion (spec 008).
pub fn read_observation(
    file: &File,
    source: &SourceIdentity,
    cancelled: impl Fn() -> bool,
) -> Result<TrackObservation> {
    observe(file, source, &cancelled, None)
}

pub(super) fn observe(
    file: &File,
    source: &SourceIdentity,
    cancelled: &dyn Fn() -> bool,
    mut layout: Option<&mut layout::Layout>,
) -> Result<TrackObservation> {
    let reader = Reader::new(file, cancelled);
    reader.check()?;
    stable(file, source)?;
    if !(1..=MAX_FILE).contains(&source.size) {
        return Err(NotProven::Limit);
    }
    let len = usize::try_from(source.size).map_err(|_| NotProven::Limit)?;
    let (header, segment) = document(reader.root(len))?;
    check_header(&header)?;
    let tracks = tracks_element(segment.data, layout.as_deref_mut())?;
    let mut numbers = BTreeSet::new();
    let mut order = Vec::new();
    let mut out = BTreeMap::new();
    for e in elements(tracks.data)? {
        reader.check()?;
        match e.id {
            VOID => continue,
            CRC if layout.is_none() && e.pos == 0 && e.data.len() == 4 => continue,
            ENTRY => (),
            _ => return Err(UnsupportedLayout),
        }
        if out.len() == MAX_TRACKS {
            return Err(NotProven::Limit);
        }
        let (uid, entry) = track(e.data, layout.as_deref_mut())?;
        if !numbers.insert(entry.number) || out.insert(uid, entry).is_some() {
            return Err(UnsupportedLayout);
        }
        order.push(uid);
    }
    if out.is_empty() {
        return Err(UnsupportedLayout);
    }
    reader.check()?;
    stable(file, source)?;
    Ok(TrackObservation {
        source: source.clone(),
        entries: out,
        order,
        stats: reader.stats(),
    })
}
