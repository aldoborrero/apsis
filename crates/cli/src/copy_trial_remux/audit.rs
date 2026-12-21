//! Preserve every row of the engine diff. Report only known field names of
//! the generated fixture; unknown, unexpected or missing rows fail the trial.
use super::*;
use apsis_engine::media::model::{Difference, ManifestDiff};
#[path = "../../../engine/tests/support/remux.rs"]
mod semantics;
use semantics::{Class, Scope, classify};

fn owner(uid: Option<TrackUid>) -> &'static str {
    match uid {
        None => "container",
        Some(ES) => "audio-es",
        Some(EN) => "audio-en",
        Some(VID) => "video",
        _ => panic!("unknown uid"),
    }
}

pub(super) fn all(before: &Inventory, after: &Inventory, diff: &ManifestDiff, variant: Variant) {
    assert!(diff.blockers.is_empty());
    let scope = Scope::permutation(before, after, &[ES, VID, EN])
        .expect("exact total UID permutation and local address witnesses");
    let mut counts = BTreeMap::new();
    for d in &diff.differences {
        let class = classify(Operation::Remux, &scope, d);
        let label = match class {
            Class::TagAddress(EN) => "TagAddress(audio-en)".to_owned(),
            Class::RequestedOrder
            | Class::LocalAddress
            | Class::SegmentTiming
            | Class::FormatMeasurement
            | Class::AddedStatistic
            | Class::SegmentIdentity => format!("{class:?}"),
            _ => panic!("unexpected or unverified delta; no raw tag/UID logged"),
        };
        println!("delta {} {:?} {label} {}", owner(d.uid), d.change, d.field);
        *counts.entry(class).or_insert(0) += 1;
        assert_eq!(
            classify(Operation::MetadataOnly, &scope, d),
            Class::OutsideIntent
        );
    }
    let mut expected = BTreeMap::from([
        (Class::RequestedOrder, 1),
        (Class::LocalAddress, 12),
        (Class::TagAddress(EN), 1),
        (Class::SegmentTiming, 2),
        (Class::FormatMeasurement, 2),
        (Class::AddedStatistic, 42),
    ]);
    if variant == Variant::Ordinary {
        expected.insert(Class::SegmentIdentity, 4);
    }
    assert_eq!(counts, expected);
    println!(
        "Complete raw manifest: {} rows; counts and scopes checked; tag tree not proven.",
        diff.differences.len()
    );
    // Correct path, wrong target: an ordinal in a tag row is not a UID.
    let mut retargeted = after.clone();
    retargeted.mkvmerge.0["track_tags"][0]["track_id"] = serde_json::json!(0);
    let wrong = Scope::permutation(before, &retargeted, &[ES, VID, EN]).unwrap();
    let tag = Difference {
        uid: None,
        field: "mkvmerge.track_tags[0].track_id".into(),
        change: apsis_engine::media::model::Change::Changed,
    };
    assert_eq!(classify(Operation::Remux, &wrong, &tag), Class::Unverified);
    assert!(Scope::permutation(before, after, &[EN, VID, ES]).is_none());
}
