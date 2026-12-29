use std::{collections::BTreeMap, fmt::Display, num::NonZeroU64, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value};

// Strings on the wire, integers in Rust. Reject aliases so UID map keys have
// one spelling and survive clients whose JSON numbers are doubles.
mod decimal {
    use super::*;

    pub(super) fn serialize<T: Display, S: Serializer>(n: &T, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(n)
    }

    pub(super) fn deserialize<'de, T, D>(d: D) -> Result<T, D::Error>
    where
        T: FromStr + Display,
        D: Deserializer<'de>,
    {
        let text = String::deserialize(d)?;
        text.parse::<T>()
            .ok()
            .filter(|n| n.to_string() == text)
            .ok_or_else(|| D::Error::custom("expected canonical in-range decimal string"))
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrackUid(#[serde(with = "decimal")] pub NonZeroU64);

/// Unix descriptor stat before and after the probes. Not a content fingerprint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceIdentity {
    #[serde(with = "decimal")]
    pub device: u64,
    #[serde(with = "decimal")]
    pub inode: u64,
    #[serde(with = "decimal")]
    pub size: u64,
    #[serde(with = "decimal")]
    pub mtime_ns: i128,
    #[serde(with = "decimal")]
    pub ctime_ns: i128,
}

/// Borrowed metadata-only JSON from one bounded probe of a pinned source.
#[derive(Clone, Copy, Debug)]
pub struct Capture<'a> {
    pub source: &'a SourceIdentity,
    pub json: &'a str,
}

/// Each original metadata object retains nested fields, nulls and ordering of
/// arrays. Encode it as JSON *text* so opaque vendor-specific integers (not
/// just known UIDs) never pass through a client's floating point decoder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Metadata(#[serde(with = "object_text")] pub Map<String, Value>);

mod object_text {
    use super::*;

    pub(super) fn serialize<S: Serializer>(
        v: &Map<String, Value>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.serialize_str(&serde_json::to_string(v).map_err(serde::ser::Error::custom)?)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Map<String, Value>, D::Error> {
        serde_json::from_str(&String::deserialize(d)?).map_err(D::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
    Attachment,
    Data,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Mapping {
    Unique { global_index: u32, type_index: u32 },
    Missing,
    Ambiguous { global_indices: Vec<u32> },
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub uid: Option<TrackUid>,
    pub mkvmerge_id: Option<u32>,
    pub kind: TrackKind,
    pub mapping: Mapping,
    /// Original mkvmerge track object, including properties and unknown flags.
    pub mkvmerge: Metadata,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    pub global_index: Option<u32>,
    pub kind: TrackKind,
    /// Original ffprobe stream, including disposition, tags and `side_data_list`.
    pub ffprobe: Metadata,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerCode {
    MissingEvidence,
    InvalidIdentity,
    UnprovenMapping,
    Conflict,
    Unsupported,
    SourceMismatch,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Blocker {
    pub code: BlockerCode,
    pub uid: Option<TrackUid>,
    /// Diagnostic field or section, not raw stderr or media text.
    pub field: String,
}

/// No usable inventory can be returned. Partial metadata that can safely be
/// described instead goes in an Inventory with nonempty blockers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum InventoryError {
    #[error("probe source identities differ")]
    SourceMismatch,
    #[error("invalid mkvmerge metadata")]
    InvalidMkvmerge,
    #[error("invalid ffprobe metadata")]
    InvalidFfprobe,
    #[error("not supported Matroska metadata")]
    OutOfScope,
    #[error("non-metadata input")]
    ForbiddenPayload,
    #[error("track and stream candidate budget exceeded")]
    CandidateLimit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Inventory {
    pub source: SourceIdentity,
    pub tracks: Vec<Track>,
    pub streams: Vec<Stream>,
    /// Original roots minus only the tracks/streams arrays, respectively.
    pub mkvmerge: Metadata,
    pub ffprobe: Metadata,
    pub blockers: Vec<Blocker>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Full,
    Forced,
    Sdh,
    ClosedCaptions,
    Commentary,
    SignsSongs,
    Descriptive,
    Original,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceState {
    Consistent,
    Uncertain,
    Conflict,
}

/// Inputs stay separate from the normalized reading. None means no conclusion.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TrackLanguage {
    pub iso639: Option<String>,
    pub ietf: Option<String>,
    pub probe_language: Option<String>,
    pub language: Option<String>,
    pub region: Option<String>,
    /// Unconfirmed title evidence, never a declared regional tag.
    pub inferred_variant: Option<String>,
    pub title_sources: Vec<String>,
    pub title_regions: Vec<String>,
    pub title_roles: Vec<Role>,
    pub flag_roles: Vec<Role>,
    pub state: EvidenceState,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LanguageReport {
    pub source: SourceIdentity,
    pub by_uid: BTreeMap<TrackUid, TrackLanguage>,
    pub blockers: Vec<Blocker>,
}

/// Metadata scope only. Keep even blocked rows and both original sources by reference.
#[derive(Clone, Copy)]
pub struct Manifest<'a> {
    pub inventory: &'a Inventory,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofGap {
    PacketPayloads,
    TimingAndCues,
    AttachmentBytes,
    ChapterAndTagTrees,
    DynamicHdrMetadata,
}
impl Manifest<'_> {
    #[must_use]
    pub const fn gaps(&self) -> [ProofGap; 5] {
        use ProofGap::{
            AttachmentBytes, ChapterAndTagTrees, DynamicHdrMetadata, PacketPayloads, TimingAndCues,
        };
        [
            PacketPayloads,
            TimingAndCues,
            AttachmentBytes,
            ChapterAndTagTrees,
            DynamicHdrMetadata,
        ]
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffState {
    Indeterminate,
    Different,
    NoObservedDifference,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cutoff {
    Depth,
    Nodes,
    Differences,
    Bytes,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Subject {
    Mkvmerge,
    Ffprobe,
    TrackOrder,
    StreamOrder,
    Unattributed,
    Track(TrackUid),
    Stream(TrackUid),
    Selector(TrackUid),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part<'a> {
    Field(&'a str),
    Index(usize),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Added,
    Removed,
    Changed,
}
/// Resolve non-JSON subjects (including entire rows) in the immutable pair.
pub struct Difference<'a> {
    pub subject: Subject,
    pub path: Vec<Part<'a>>,
    pub change: Change,
    pub old: Option<&'a Value>,
    pub new: Option<&'a Value>,
}
pub struct Comparison<'a> {
    pub before: Manifest<'a>,
    pub after: Manifest<'a>,
    pub differences: Vec<Difference<'a>>,
    pub state: DiffState,
    pub truncated: bool,
    pub cutoff: Option<Cutoff>,
    pub blockers: Vec<(Side, BlockerCode, Option<TrackUid>, &'a str)>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Before,
    After,
}
