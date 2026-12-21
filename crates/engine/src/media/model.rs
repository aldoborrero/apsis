//! Exchange types for the four media lanes. The boundaries and invariants are
//! specified in `docs/media-v1.md`; none of these types is an execution plan.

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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryKind {
    Movie,
    Tv,
    Anime,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Advice {
    Keep {
        name: Option<String>,
        language: Option<String>,
        language_ietf: Option<String>,
    },
    Review,
    ProposeExclusion {
        anchor_uid: TrackUid,
    },
}

/// Optional, independently supported display/tag differences. Omitted values do
/// not denote deletions. These observations are not parameters to `Advice`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MetadataSuggestions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_ietf: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub advice: Advice,
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<MetadataSuggestions>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum PolicyResult {
    Advisory {
        by_uid: BTreeMap<TrackUid, Decision>,
    },
    Blocked {
        blockers: Vec<Blocker>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PolicyReport {
    pub source: SourceIdentity,
    pub library: LibraryKind,
    pub result: PolicyResult,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofLimit {
    PacketPayloads,
    TimingAndCues,
    AttachmentBytes,
    ChapterAndTagTrees,
    DynamicHdrMetadata,
}

/// Snapshot of *observations*, not expected output from an edit or a digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub inventory: Inventory,
    pub unverified: Vec<ProofLimit>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffState {
    NoObservedDifference,
    Different,
    Indeterminate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Added,
    Removed,
    Changed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Difference {
    pub uid: Option<TrackUid>,
    pub field: String,
    pub change: Change,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ManifestDiff {
    pub before: SourceIdentity,
    pub after: SourceIdentity,
    pub state: DiffState,
    pub differences: Vec<Difference>,
    pub blockers: Vec<Blocker>,
    pub unverified: Vec<ProofLimit>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn uid_has_one_lossless_nonzero_wire_spelling_even_as_map_key() {
        let uid = TrackUid(NonZeroU64::MAX);
        assert_eq!(to_value(uid).unwrap(), json!("18446744073709551615"));
        let keyed = BTreeMap::from([(uid, Role::Forced)]);
        let wire = to_value(&keyed).unwrap();
        assert_eq!(wire, json!({"18446744073709551615": "forced"}));
        assert_eq!(from_value::<BTreeMap<TrackUid, Role>>(wire).unwrap(), keyed);
        for invalid in [
            json!(0),
            json!(1),
            json!("0"),
            json!("01"),
            json!("+1"),
            json!("-1"),
            json!("18446744073709551616"),
        ] {
            assert!(from_value::<TrackUid>(invalid).is_err());
        }
    }

    #[test]
    fn source_stat_integers_remain_exact() {
        let id = SourceIdentity {
            device: 1,
            inode: u64::MAX,
            size: 9,
            mtime_ns: -1,
            ctime_ns: i128::MAX,
        };
        let wire = to_value(&id).unwrap();
        assert_eq!(wire["mtime_ns"], "-1");
        assert_eq!(wire["ctime_ns"], i128::MAX.to_string());
        assert_eq!(from_value::<SourceIdentity>(wire).unwrap(), id);
    }

    #[test]
    fn inventory_keeps_source_rows_and_unknown_evidence_on_round_trip() {
        let mkvmerge: Metadata = from_value(json!(r#"{"id":7,"properties":{"uid":18446744073709551615,"forced_track":false,"flag_future":null}}"#)).unwrap();
        let ffprobe: Metadata = from_value(json!(r#"{"codec_type":"video","index":9,"side_data_list":[{"side_data_type":"DOVI configuration record"}]}"#)).unwrap();
        let row = Track {
            uid: Some(TrackUid(NonZeroU64::MAX)),
            mkvmerge_id: Some(7),
            kind: TrackKind::Video,
            mapping: Mapping::Unique {
                global_index: 9,
                type_index: 1,
            },
            mkvmerge,
        };
        let inventory = Inventory {
            source: SourceIdentity { device: 1, inode: 2, size: 3, mtime_ns: 4, ctime_ns: 5 },
            tracks: vec![row],
            streams: vec![
                Stream {
                    global_index: Some(2), kind: TrackKind::Video,
                    ffprobe: from_value(json!(r#"{"index":2,"codec_type":"video","disposition":{"attached_pic":1}}"#)).unwrap(),
                },
                Stream { global_index: Some(9), kind: TrackKind::Video, ffprobe },
            ],
            mkvmerge: from_value(json!(r#"{"attachments":[{"id":1,"file_name":"cover.jpg"}],"chapters":[{"num_entries":4}],"track_tags":[],"future":[2,1]}"#)).unwrap(),
            ffprobe: Metadata::default(),
            blockers: vec![],
        };
        let wire = to_value(&inventory).unwrap();
        assert_eq!(
            wire["tracks"][0]["mapping"],
            json!({"status":"unique", "global_index":9,"type_index":1})
        );
        assert_eq!(wire["tracks"][0]["uid"], "18446744073709551615");
        assert!(wire["tracks"][0]["mkvmerge"].is_string());
        let copy: Inventory = from_value(wire).unwrap();
        assert_eq!(copy, inventory);
        let props = &copy.tracks[0].mkvmerge.0["properties"];
        assert_eq!(props["uid"].as_u64(), Some(u64::MAX));
        assert_eq!(props.get("forced_track"), Some(&Value::Bool(false)));
        assert_eq!(props.get("flag_future"), Some(&Value::Null));
        assert!(props.get("default_track").is_none());
    }

    #[test]
    fn contradictory_language_evidence_is_not_a_retag() {
        let wire = json!({
            "iso639": "eng", "ietf": "es-MX", "probe_language": "eng",
            "language": null, "region": null, "title_regions": ["ES"],
            "title_roles": ["forced"], "flag_roles": [],
            "state": "conflict", "reasons": ["language_disagreement"]
        });
        let row: TrackLanguage = from_value(wire.clone()).unwrap();
        assert_eq!(row.state, EvidenceState::Conflict);
        assert_eq!(to_value(row).unwrap(), wire);
        let review = Decision {
            advice: Advice::Review,
            reasons: vec!["language_disagreement".into()],
            suggestions: None,
        };
        assert_eq!(
            to_value(review).unwrap(),
            json!({"advice":{"action":"review"},"reasons":["language_disagreement"]})
        );
    }

    #[test]
    fn metadata_differences_are_optional_and_not_review_arguments() {
        for advice in [
            json!({"action":"review"}),
            json!({"action":"keep","name":null,"language":null,"language_ietf":null}),
            json!({"action":"propose_exclusion","anchor_uid":"8"}),
        ] {
            let old = json!({"advice":advice,"reasons":[]});
            let d: Decision = from_value(old.clone()).unwrap();
            assert!(d.suggestions.is_none());
            assert_eq!(to_value(d).unwrap(), old);
        }
        let wire = json!({"advice":{"action":"review"},"reasons":["existing_title"],
            "suggestions":{"language":"eng"}});
        let d: Decision = from_value(wire.clone()).unwrap();
        assert_eq!(d.advice, Advice::Review);
        assert_eq!(d.suggestions.as_ref().unwrap().name, None);
        assert_eq!(to_value(d).unwrap(), wire);
    }

    #[test]
    fn unresolved_mapping_and_blocked_policy_do_not_supply_a_selector_or_decisions() {
        assert_eq!(
            to_value(Mapping::Ambiguous {
                global_indices: vec![3, 5]
            })
            .unwrap(),
            json!({"status":"ambiguous","global_indices":[3,5]})
        );
        let wire = to_value(PolicyResult::Blocked {
            blockers: vec![Blocker {
                code: BlockerCode::UnprovenMapping,
                uid: None,
                field: "tracks".into(),
            }],
        })
        .unwrap();
        assert_eq!(
            wire,
            json!({"status":"blocked","blockers":[{"code":"unproven_mapping","uid":null,"field":"tracks"}]})
        );
        let mut mixed = wire;
        mixed["by_uid"] = json!({});
        assert!(from_value::<PolicyResult>(mixed).is_err());
    }

    #[test]
    fn unchanged_observations_can_still_leave_payload_unverified() {
        let id = SourceIdentity {
            device: 1,
            inode: 2,
            size: 3,
            mtime_ns: 4,
            ctime_ns: 5,
        };
        let diff = ManifestDiff {
            before: id.clone(),
            after: id,
            state: DiffState::NoObservedDifference,
            differences: vec![],
            blockers: vec![],
            unverified: vec![
                ProofLimit::PacketPayloads,
                ProofLimit::TimingAndCues,
                ProofLimit::AttachmentBytes,
                ProofLimit::ChapterAndTagTrees,
                ProofLimit::DynamicHdrMetadata,
            ],
        };
        let wire = to_value(&diff).unwrap();
        assert_eq!(wire["state"], "no_observed_difference");
        assert_eq!(wire["unverified"][0], "packet_payloads");
        assert_eq!(from_value::<ManifestDiff>(wire).unwrap(), diff);
    }
}
