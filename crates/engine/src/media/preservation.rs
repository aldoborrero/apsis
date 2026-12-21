//! Compare metadata observations, not files. Only an unambiguous `TrackUID`
//! supplies cross-snapshot identity; stream indexes are local to one capture.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

#[cfg(test)]
use super::model::{Blocker, BlockerCode, Stream, TrackKind};
use super::model::{
    Change, DiffState, Difference, Inventory, Manifest, ManifestDiff, Mapping, ProofLimit, Track,
    TrackUid,
};

fn proof_limits() -> Vec<ProofLimit> {
    vec![
        ProofLimit::PacketPayloads,
        ProofLimit::TimingAndCues,
        ProofLimit::AttachmentBytes,
        ProofLimit::ChapterAndTagTrees,
        ProofLimit::DynamicHdrMetadata,
    ]
}

/// Retain the complete observation, even if its blockers preclude a comparison.
#[must_use]
pub fn manifest(inventory: Inventory) -> Manifest {
    Manifest {
        inventory,
        unverified: proof_limits(),
    }
}

fn child_path(parent: &str, key: &str) -> String {
    // Vendor fields and arbitrary tag keys can themselves contain '.' or '['.
    if !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        format!("{parent}.{key}")
    } else {
        format!("{parent}[{}]", Value::String(key.into()))
    }
}

/// Paths within metadata arrays address *reported positions*, not entities.
struct Fields<'a> {
    uid: Option<TrackUid>,
    out: &'a mut Vec<Difference>,
}

impl Fields<'_> {
    fn record(&mut self, field: &str, change: Change) {
        self.out.push(Difference {
            uid: self.uid,
            field: field.into(),
            change,
        });
    }

    fn changed<T: PartialEq>(&mut self, field: &str, a: &T, b: &T) {
        if a != b {
            self.record(field, Change::Changed);
        }
    }

    fn object(&mut self, field: &str, a: &Map<String, Value>, b: &Map<String, Value>) {
        for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
            if self.uid.is_none()
                && matches!(
                    (field, key.as_str()),
                    ("mkvmerge", "file_name") | ("ffprobe.format", "filename")
                )
            {
                continue; // input path observed by the tool, *not* a segment title or attachment name
            }
            self.value(&child_path(field, key), a.get(key), b.get(key));
        }
    }

    fn value(&mut self, field: &str, a: Option<&Value>, b: Option<&Value>) {
        match (a, b) {
            (None, Some(_)) => self.record(field, Change::Added),
            (Some(_), None) => self.record(field, Change::Removed),
            (Some(Value::Object(a)), Some(Value::Object(b))) => self.object(field, a, b),
            (Some(Value::Array(a)), Some(Value::Array(b))) => {
                for i in 0..a.len().max(b.len()) {
                    self.value(&format!("{field}[{i}]"), a.get(i), b.get(i));
                }
            }
            _ => self.changed(field, &a, &b),
        }
    }

    fn track(&mut self, a: &Track, b: &Track) {
        self.changed("kind", &a.kind, &b.kind);
        self.changed("mkvmerge_id", &a.mkvmerge_id, &b.mkvmerge_id);
        match (&a.mapping, &b.mapping) {
            (
                Mapping::Unique {
                    global_index: old_global,
                    type_index: old_type,
                },
                Mapping::Unique {
                    global_index: new_global,
                    type_index: new_type,
                },
            ) => {
                self.changed("mapping.global_index", old_global, new_global);
                self.changed("mapping.type_index", old_type, new_type);
            }
            _ => self.changed("mapping", &a.mapping, &b.mapping),
        }
        self.object("mkvmerge", &a.mkvmerge.0, &b.mkvmerge.0);
    }
}

/// Compare two deliberately paired snapshots. `NoObservedDifference` only
/// describes comparable metadata; it never certifies a remux or its timing.
#[must_use]
pub fn compare(before: &Manifest, after: &Manifest) -> ManifestDiff {
    let (a, b) = (&before.inventory, &after.inventory);
    let mut blockers = a.blockers.clone();
    blockers.extend_from_slice(&b.blockers);
    let left = super::bindings::Bindings::new(a, &mut blockers);
    let right = super::bindings::Bindings::new(b, &mut blockers);
    let mut differences = Vec::new();
    let mut root = Fields {
        uid: None,
        out: &mut differences,
    };
    root.object("mkvmerge", &a.mkvmerge.0, &b.mkvmerge.0);
    root.object("ffprobe", &a.ffprobe.0, &b.ffprobe.0);
    // Compare the order of common, uniquely identifiable tracks; additions
    // and removals are reported separately and are not evidence of reordering.
    let common_uid = |uid: &TrackUid| {
        matches!(
            (left.tracks.get(uid), right.tracks.get(uid)),
            (Some(Some(_)), Some(Some(_)))
        )
    };
    if a.tracks
        .iter()
        .filter_map(|t| t.uid)
        .filter(common_uid)
        .ne(b.tracks.iter().filter_map(|t| t.uid).filter(common_uid))
    {
        root.record("tracks.order", Change::Changed);
    }
    if a.streams
        .iter()
        .map(|s| s.global_index)
        .ne(b.streams.iter().map(|s| s.global_index))
    {
        root.record("streams.global_index_sequence", Change::Changed);
    }
    // No TrackUID ties auxiliary/unresolved streams across snapshots. Compare
    // the complete ordered evidence as a section, never pair them by index.
    root.changed(
        "streams.unattributed",
        &left.unattributed,
        &right.unattributed,
    );
    for uid in left
        .tracks
        .keys()
        .chain(right.tracks.keys())
        .collect::<BTreeSet<_>>()
    {
        let mut fields = Fields {
            uid: Some(*uid),
            out: &mut differences,
        };
        match (left.tracks.get(uid), right.tracks.get(uid)) {
            (Some(Some(i)), Some(Some(j))) => {
                fields.track(&a.tracks[*i], &b.tracks[*j]);
                if let (Some(s), Some(t)) = (left.streams.get(uid), right.streams.get(uid)) {
                    fields.changed("stream.kind", &s.kind, &t.kind);
                    fields.object("ffprobe", &s.ffprobe.0, &t.ffprobe.0);
                }
            }
            (Some(Some(_)), None) if !right.has_anonymous_tracks => {
                fields.record("tracks", Change::Removed);
            }
            (None, Some(Some(_))) if !left.has_anonymous_tracks => {
                fields.record("tracks", Change::Added);
            }
            _ => {} // Missing or duplicated identity: blocked, not a match.
        }
    }
    let state = if !blockers.is_empty() {
        DiffState::Indeterminate
    } else if differences.is_empty() {
        DiffState::NoObservedDifference
    } else {
        DiffState::Different
    };
    ManifestDiff {
        before: a.source.clone(),
        after: b.source.clone(),
        state,
        differences,
        blockers,
        unverified: proof_limits(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::model::{Metadata, SourceIdentity};
    use serde_json::json;

    const FIRST: u64 = 9_007_199_254_740_992;
    const SECOND: u64 = FIRST + 1;

    fn uid(n: u64) -> TrackUid {
        TrackUid(n.try_into().unwrap())
    }

    fn meta(v: Value) -> Metadata {
        let Value::Object(object) = v else {
            panic!("expected fixture object")
        };
        Metadata(object)
    }

    fn video(n: u64, id: u32, global_index: u32, type_index: u32) -> Track {
        Track {
            uid: Some(uid(n)),
            mkvmerge_id: Some(id),
            kind: TrackKind::Video,
            mapping: Mapping::Unique {
                global_index,
                type_index,
            },
            mkvmerge: meta(
                json!({"id": id, "type": "video", "properties": {"uid": n, "forced_track": false, "codec_id": "V_MPEGH/ISO/HEVC"}}),
            ),
        }
    }

    fn inventory() -> Inventory {
        Inventory {
            source: SourceIdentity {
                device: 1,
                inode: 2,
                size: 3,
                mtime_ns: 4,
                ctime_ns: 5,
            },
            tracks: vec![video(FIRST, 0, 3, 1), video(SECOND, 1, 4, 2)],
            streams: vec![
                Stream {
                    global_index: Some(0),
                    kind: TrackKind::Video,
                    ffprobe: meta(
                        json!({"codec_type":"video","index":0,"codec_name":"mjpeg","disposition":{"attached_pic":1}}),
                    ),
                },
                Stream {
                    global_index: Some(3),
                    kind: TrackKind::Video,
                    ffprobe: meta(
                        json!({"codec_type":"video","index":3,"codec_name":"hevc","width":1920,"disposition":{"forced":0}}),
                    ),
                },
                Stream {
                    global_index: Some(4),
                    kind: TrackKind::Video,
                    ffprobe: meta(
                        json!({"codec_type":"video","index":4,"codec_name":"hevc","width":3840,"color_transfer":"smpte2084","side_data_list":[{"side_data_type":"DOVI configuration record","dv_profile":8},{"side_data_type":"Mastering display metadata","max_luminance":"1000/1"}]}),
                    ),
                },
                Stream {
                    global_index: Some(5),
                    kind: TrackKind::Attachment,
                    ffprobe: meta(
                        json!({"codec_type":"attachment","index":5,"tags":{"filename":"font.ttf"}}),
                    ),
                },
            ],
            mkvmerge: meta(
                json!({"file_name":"a.mkv","container":{"properties":{"title":"Synthetic","segment_uid":"aa"}},"attachments":[{"id":1,"file_name":"font.ttf","properties":{"uid":u64::MAX}}],"chapters":[{"num_entries":2}],"global_tags":[],"track_tags":[{"track_id":1,"num_entries":3}]}),
            ),
            ffprobe: meta(
                json!({"format":{"filename":"a.mkv","tags":{"title":"Synthetic"}},"chapters":[{"id":1,"start":0,"end":25,"tags":{"title":"I"}}]}),
            ),
            blockers: vec![],
        }
    }

    fn diff(a: Inventory, b: Inventory) -> ManifestDiff {
        compare(&manifest(a), &manifest(b))
    }

    fn has(d: &ManifestDiff, n: Option<u64>, path: &str, change: Change) {
        let expected = Difference {
            uid: n.map(uid),
            field: path.into(),
            change,
        };
        assert!(
            d.differences.contains(&expected),
            "missing {expected:?} in {d:?}"
        );
    }

    fn assert_limits(limits: &[ProofLimit]) {
        for limit in [
            ProofLimit::PacketPayloads,
            ProofLimit::TimingAndCues,
            ProofLimit::AttachmentBytes,
            ProofLimit::ChapterAndTagTrees,
            ProofLimit::DynamicHdrMetadata,
        ] {
            assert!(limits.contains(&limit));
        }
    }

    #[test]
    fn manifest_retains_even_blocked_evidence_and_diff_keeps_both_sources() {
        let mut a = inventory();
        let blocker = Blocker {
            code: BlockerCode::MissingEvidence,
            uid: None,
            field: "ffprobe.chapters".into(),
        };
        a.blockers.push(blocker.clone());
        a.ffprobe.0.remove("chapters");
        let mut b = inventory();
        b.source.inode += 1;
        let snap = manifest(a.clone());
        assert_eq!(snap.inventory, a);
        assert_limits(&snap.unverified);
        let other = manifest(b.clone());
        for (lhs, rhs) in [(&snap, &other), (&other, &snap)] {
            let d = compare(lhs, rhs);
            assert_eq!(d.before, lhs.inventory.source);
            assert_eq!(d.after, rhs.inventory.source);
            assert_eq!(d.state, DiffState::Indeterminate);
            assert!(d.blockers.contains(&blocker));
            assert_limits(&d.unverified);
        }
        has(
            &compare(&snap, &other),
            None,
            "ffprobe.chapters",
            Change::Added,
        );
    }

    #[test]
    fn input_names_and_stat_are_not_segment_metadata_or_proof() {
        let a = inventory();
        let mut b = a.clone();
        b.source.size += 100;
        b.mkvmerge.0.insert("file_name".into(), json!("b.mkv"));
        b.ffprobe.0.get_mut("format").unwrap()["filename"] = json!("b.mkv");
        let d = diff(a.clone(), b.clone());
        assert_eq!(d.state, DiffState::NoObservedDifference);
        assert_eq!(d.differences, []);
        assert_limits(&d.unverified);
        b.mkvmerge.0.get_mut("container").unwrap()["properties"]["title"] = json!("B");
        b.ffprobe.0.get_mut("format").unwrap()["tags"]["title"] = json!("B");
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Different);
        has(
            &d,
            None,
            "mkvmerge.container.properties.title",
            Change::Changed,
        );
        has(&d, None, "ffprobe.format.tags.title", Change::Changed);
    }

    #[test]
    fn equal_count_and_reused_selectors_do_not_hide_uid_replacement() {
        let a = inventory();
        let mut b = a.clone();
        b.tracks[0] = video(u64::MAX, 0, 3, 1);
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Different);
        assert_eq!(d.differences.len(), 2);
        has(&d, Some(FIRST), "tracks", Change::Removed);
        has(&d, Some(u64::MAX), "tracks", Change::Added);
    }

    #[test]
    fn order_and_selectors_are_not_identity() {
        let a = inventory();
        let mut b = a.clone();
        // Both video rows change order; update the numbering but leave their
        // different resolutions and metadata with their original UIDs.
        b.tracks.swap(0, 1);
        b.streams.swap(1, 2);
        for (i, t) in b.tracks.iter_mut().enumerate() {
            let id = u32::try_from(i).unwrap();
            t.mkvmerge_id = Some(id);
            t.mkvmerge.0.insert("id".into(), json!(id));
            t.mapping = Mapping::Unique {
                global_index: id + 3,
                type_index: id + 1,
            };
            let s = &mut b.streams[i + 1];
            s.global_index = Some(id + 3);
            s.ffprobe.0.insert("index".into(), json!(id + 3));
        }
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Different);
        has(&d, None, "tracks.order", Change::Changed);
        for n in [FIRST, SECOND] {
            for field in [
                "mkvmerge_id",
                "mapping.global_index",
                "mapping.type_index",
                "ffprobe.index",
            ] {
                has(&d, Some(n), field, Change::Changed);
            }
        }
        assert!(
            !d.differences
                .iter()
                .any(|d| d.field == "ffprobe.width" || d.field == "ffprobe.side_data_list")
        );
    }

    #[test]
    fn presence_is_not_a_default_and_extension_paths_do_not_alias() {
        let a = inventory();
        let mut b = a.clone();
        let props = b.tracks[0]
            .mkvmerge
            .0
            .get_mut("properties")
            .unwrap()
            .as_object_mut()
            .unwrap();
        props.remove("forced_track");
        props.insert("flag.future".into(), Value::Null);
        props.insert("flag".into(), json!({"future":false}));
        b.streams[1].ffprobe.0.get_mut("disposition").unwrap()["forced"] = Value::Null;
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Different);
        has(
            &d,
            Some(FIRST),
            "mkvmerge.properties.forced_track",
            Change::Removed,
        );
        has(
            &d,
            Some(FIRST),
            r#"mkvmerge.properties["flag.future"]"#,
            Change::Added,
        );
        has(&d, Some(FIRST), "mkvmerge.properties.flag", Change::Added);
        has(
            &d,
            Some(FIRST),
            "ffprobe.disposition.forced",
            Change::Changed,
        );
    }

    #[test]
    fn secondary_hdr_dv_side_data_is_observed_not_verified() {
        let a = inventory();
        let mut b = a.clone();
        let ff = &mut b.streams[2].ffprobe.0;
        ff.insert("color_transfer".into(), json!("arib-std-b67"));
        ff.get_mut("side_data_list").unwrap()[0]["dv_profile"] = json!(5);
        ff.get_mut("side_data_list").unwrap()[1]["max_luminance"] = json!("500/1");
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Different);
        for path in [
            "ffprobe.color_transfer",
            "ffprobe.side_data_list[0].dv_profile",
            "ffprobe.side_data_list[1].max_luminance",
        ] {
            has(&d, Some(SECOND), path, Change::Changed);
        }
        assert_limits(&d.unverified);
    }

    #[test]
    fn compare_auxiliary_streams_attachments_chapters_and_targets_not_counts() {
        let a = inventory();
        let mut b = a.clone();
        b.streams[0]
            .ffprobe
            .0
            .insert("codec_name".into(), json!("png"));
        let d = diff(a.clone(), b);
        assert_eq!(d.state, DiffState::Different);
        assert_eq!(d.differences.len(), 1);
        has(&d, None, "streams.unattributed", Change::Changed);
        let mut b = a.clone();
        b.streams[3].ffprobe.0.get_mut("tags").unwrap()["filename"] = json!("else.ttf");
        let at = &mut b.mkvmerge.0.get_mut("attachments").unwrap()[0];
        at["file_name"] = json!("else.ttf");
        at["properties"]["uid"] = json!(u64::MAX - 1);
        b.mkvmerge.0.get_mut("chapters").unwrap()[0]["edition_uid"] = json!(9);
        b.mkvmerge.0.get_mut("track_tags").unwrap()[0]["track_id"] = json!(0);
        b.ffprobe.0.get_mut("chapters").unwrap()[0]["tags"]["title"] = json!("II");
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Different);
        for path in [
            "streams.unattributed",
            "mkvmerge.attachments[0].file_name",
            "mkvmerge.attachments[0].properties.uid",
            "mkvmerge.track_tags[0].track_id",
            "ffprobe.chapters[0].tags.title",
        ] {
            has(&d, None, path, Change::Changed);
        }
        has(&d, None, "mkvmerge.chapters[0].edition_uid", Change::Added);
        assert_limits(&d.unverified);
    }

    #[test]
    fn ambiguous_and_disputed_indices_never_assign_ffprobe_fields_to_a_uid() {
        let mut a = inventory();
        a.tracks[0].mapping = Mapping::Ambiguous {
            global_indices: vec![3, 4],
        };
        // Even the other row marked unique cannot claim disputed stream 4.
        let mut b = a.clone();
        b.streams[2].ffprobe.0.insert("width".into(), json!(640));
        let d = diff(a, b);
        assert_eq!(d.state, DiffState::Indeterminate);
        assert_ne!(d.blockers, []);
        has(&d, None, "streams.unattributed", Change::Changed);
        assert!(!d.differences.iter().any(|d| d.uid.is_some()));
    }

    #[test]
    fn missing_or_duplicate_uids_do_not_create_matches_or_fake_removals() {
        for replacement in [Some(uid(SECOND)), None] {
            let a = inventory();
            let mut b = a.clone();
            b.tracks[0].uid = replacement;
            b.streams[1].ffprobe.0.insert("width".into(), json!(640));
            let d = diff(a, b);
            assert_eq!(d.state, DiffState::Indeterminate);
            assert!(!d.differences.iter().any(|d| d.uid == Some(uid(SECOND))));
            if replacement.is_none() {
                assert!(!d.differences.iter().any(|d| d.field == "tracks"));
            }
            assert!(
                d.blockers
                    .iter()
                    .any(|b| b.code == BlockerCode::InvalidIdentity && b.uid.is_none())
            );
        }
    }

    #[test]
    fn unresolved_missing_or_doubly_claimed_selectors_block_even_self_comparison() {
        for mapping in [
            Mapping::Conflict,
            Mapping::Missing,
            Mapping::Unique {
                global_index: 99,
                type_index: 0,
            },
            Mapping::Unique {
                global_index: 4,
                type_index: 2,
            },
        ] {
            let mut a = inventory();
            a.tracks[0].mapping = mapping;
            let snap = manifest(a);
            let d = compare(&snap, &snap);
            assert_eq!(d.state, DiffState::Indeterminate);
            assert_eq!(d.differences, []);
        }
        let mut a = inventory();
        a.streams[1].global_index = a.streams[2].global_index;
        let snap = manifest(a);
        assert_eq!(compare(&snap, &snap).state, DiffState::Indeterminate);
    }
}
