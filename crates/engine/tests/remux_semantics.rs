//! Laboratory scope only: do not add this classifier to the metadata validator.
#[path = "support/remux.rs"]
mod remux;
use apsis_engine::{media::model::*, plan::policy::Operation};
use remux::{Class, Scope, classify};
use serde_json::json;

fn uid(n: u64) -> TrackUid {
    TrackUid(n.try_into().unwrap())
}
fn inventory(ids: [u64; 3]) -> Inventory {
    let mut inv = Inventory {
        source: SourceIdentity {
            device: 1,
            inode: 1,
            size: 1,
            mtime_ns: 1,
            ctime_ns: 1,
        },
        tracks: vec![],
        streams: vec![],
        blockers: vec![],
        mkvmerge: Metadata::default(),
        ffprobe: Metadata::default(),
    };
    for (i, id) in ids.into_iter().enumerate() {
        let local = u32::try_from(i).unwrap();
        let kind = if id == 2 {
            TrackKind::Video
        } else {
            TrackKind::Audio
        };
        let type_index =
            u32::try_from(inv.tracks.iter().filter(|t| t.kind == kind).count()).unwrap();
        inv.tracks.push(Track {
            uid: Some(uid(id)),
            kind,
            mapping: Mapping::Unique {
                global_index: local,
                type_index,
            },
            mkvmerge_id: Some(local),
            mkvmerge: Metadata(
                json!({"id":i,"properties":{"uid":id,"number":i+1}})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        });
        inv.streams.push(Stream {
            global_index: Some(local),
            kind,
            ffprobe: Metadata(json!({"index":i}).as_object().unwrap().clone()),
        });
    }
    inv
}

#[test]
fn a_local_address_needs_an_exact_total_permutation_and_matching_observations() {
    let a = inventory([1, 2, 3]);
    let b = inventory([3, 2, 1]);
    let order = [uid(3), uid(2), uid(1)];
    assert!(Scope::permutation(&a, &b, &order).is_some());
    for wrong in [[1, 2, 3], [2, 1, 3], [3, 2, 3], [4, 2, 1]] {
        let b = inventory(wrong);
        assert!(Scope::permutation(&a, &b, &wrong.map(uid)).is_none());
    }
    for field in ["uid", "number"] {
        let mut broken = b.clone();
        broken.tracks[0].mkvmerge.0["properties"][field] = json!(2);
        assert!(Scope::permutation(&a, &broken, &order).is_none());
    }
    let mut broken = b.clone();
    broken.streams[0].ffprobe.0.remove("index");
    assert!(Scope::permutation(&a, &broken, &order).is_none());
}

#[test]
fn stream_copy_is_not_permission_to_modify_unmarked_or_unobserved_fields() {
    let scope = Scope::permutation(
        &inventory([1, 2, 3]),
        &inventory([3, 2, 1]),
        &[uid(3), uid(2), uid(1)],
    )
    .unwrap();
    for (owner, change, field, expected) in [
        (
            Some(1),
            Change::Changed,
            "mkvmerge.properties.number",
            Class::LocalAddress,
        ),
        (
            Some(2),
            Change::Changed,
            "mkvmerge.properties.number",
            Class::Unverified,
        ),
        (
            Some(3),
            Change::Changed,
            "mkvmerge.properties.audio_sampling_frequency",
            Class::RequiredStreamCopy,
        ),
        (
            Some(1),
            Change::Removed,
            "mkvmerge.properties.codec_private_data",
            Class::RequiredStreamCopy,
        ),
        (
            Some(1),
            Change::Changed,
            "mkvmerge.properties.language_ietf",
            Class::OutsideIntent,
        ),
        (
            Some(1),
            Change::Changed,
            "ffprobe.tags.BPS",
            Class::Unverified,
        ),
        (
            Some(1),
            Change::Added,
            "ffprobe.tags.BPS",
            Class::AddedStatistic,
        ),
        (None, Change::Added, "ffprobe.tags.BPS", Class::Unverified),
        (
            Some(5),
            Change::Added,
            "ffprobe.tags.BPS",
            Class::Unverified,
        ),
        (
            Some(1),
            Change::Added,
            "ffprobe.tags.NEW",
            Class::Unverified,
        ),
        (
            None,
            Change::Changed,
            "mkvmerge.track_tags[0].track_id",
            Class::Unverified,
        ),
    ] {
        let d = Difference {
            uid: owner.map(uid),
            field: field.into(),
            change,
        };
        assert_eq!(classify(Operation::Remux, &scope, &d), expected);
        for op in [
            Operation::MetadataOnly,
            Operation::Noop,
            Operation::Transcode,
        ] {
            assert_eq!(classify(op, &scope, &d), Class::OutsideIntent);
        }
    }
}
