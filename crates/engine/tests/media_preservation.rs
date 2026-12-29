use apsis_engine::media::{model::*, preservation::*};
use serde_json::{Value, json};
fn uid(n: u64) -> TrackUid {
    TrackUid(n.try_into().unwrap())
}
fn inventory() -> Inventory {
    let mut inv = Inventory {
        source: SourceIdentity {
            device: 1,
            inode: 1,
            size: 100,
            mtime_ns: 0,
            ctime_ns: 0,
        },
        tracks: vec![],
        streams: vec![],
        blockers: vec![],
        mkvmerge: Metadata::default(),
        ffprobe: Metadata::default(),
    };
    inv.mkvmerge
        .0
        .insert("attachments".into(), json!([{"file_name":"font.ttf"}]));
    inv.ffprobe
        .0
        .insert("format".into(), json!({"filename":"input"}));
    inv.ffprobe.0.insert("chapters".into(), json!([1]));
    for (i, kind, ty, role) in [
        (0, TrackKind::Audio, "audio", "original"),
        (1, TrackKind::Audio, "audio", "commentary"),
        (2, TrackKind::Subtitle, "subtitle", "forced"),
    ] {
        let mut mkvmerge = Metadata::default();
        mkvmerge
            .0
            .insert("type".into(), json!(if i == 2 { "subtitles" } else { ty }));
        mkvmerge.0.insert("id".into(), json!(i));
        mkvmerge.0.insert(
            "properties".into(),
            json!({"uid":i+1,"language_ietf":"es-MX",role:true}),
        );
        let mut ffprobe = Metadata::default();
        ffprobe.0.insert("index".into(), json!(i));
        ffprobe.0.insert("codec_type".into(), json!(ty));
        ffprobe.0.insert("disposition".into(), json!({role:1}));
        inv.tracks.push(Track {
            uid: Some(uid(u64::from(i) + 1)),
            kind,
            mkvmerge_id: Some(i),
            mapping: Mapping::Unique {
                global_index: i,
                type_index: i % 2,
            },
            mkvmerge,
        });
        inv.streams.push(Stream {
            global_index: Some(i),
            kind,
            ffprobe,
        });
    }
    inv
}
#[test]
fn exact_losses_and_paths() {
    let a = inventory();
    let mut b = a.clone();
    b.source.inode = 2;
    b.ffprobe.0["format"]["filename"] = json!("copy");
    b.mkvmerge.0.insert("file_name".into(), json!("copy"));
    let clean = compare(&a, &b);
    assert_eq!(clean.state, DiffState::NoObservedDifference);
    assert_ne!(clean.before.inventory.source, clean.after.inventory.source);
    assert_eq!(clean.before.gaps().len(), 5);
    b.tracks.remove(1);
    b.streams.remove(1);
    b.tracks[1].mkvmerge.0["properties"]["forced"] = json!(false);
    b.streams[1].ffprobe.0["disposition"]["forced"] = json!(0);
    b.ffprobe.0["chapters"] = json!([]);
    b.mkvmerge.0["attachments"][0]["file_name"] = json!("");
    b.mkvmerge.0.insert("a.b[0]".into(), Value::Null);
    let result = compare(&a, &b);
    assert_eq!(result.state, DiffState::Different);
    for (subject, key, change) in [
        (Subject::Track(uid(2)), None, Change::Removed),
        (Subject::Track(uid(3)), Some("forced"), Change::Changed),
        (Subject::Stream(uid(3)), Some("forced"), Change::Changed),
        (Subject::Ffprobe, Some("chapters"), Change::Removed),
        (Subject::Mkvmerge, Some("file_name"), Change::Changed),
        (Subject::Mkvmerge, Some("a.b[0]"), Change::Added),
    ] {
        assert!(result.differences.iter().any(|d| d.subject == subject
            && d.change == change
            && key.is_none_or(|k| d.path.contains(&Part::Field(k)))));
    }
}
#[test]
fn replacement_order_displaced_stream_and_ambiguity() {
    let a = inventory();
    let mut b = a.clone();
    b.tracks[0].uid = Some(uid(4));
    b.tracks[0].mkvmerge.0["properties"]["uid"] = json!(4);
    let r = compare(&a, &b);
    assert_eq!(r.state, DiffState::Different);
    assert_eq!(r.differences.len(), 2);
    assert_eq!(r.differences[0].change, Change::Removed);
    assert_eq!(r.differences[1].change, Change::Added);
    b = a.clone();
    b.tracks.swap(0, 1);
    assert_eq!(compare(&a, &b).differences[0].subject, Subject::TrackOrder);
    b.streams.swap(0, 1);
    b.streams[0].ffprobe.0.insert("title".into(), json!(""));
    assert!(
        compare(&a, &b)
            .differences
            .iter()
            .any(|d| d.subject == Subject::Stream(uid(2)))
    );
    for missing in [None, Some(uid(1))] {
        b.tracks[0].uid = missing;
        assert_eq!(compare(&b, &b).state, DiffState::Indeterminate);
        if missing.is_none() {
            assert!(
                !compare(&a, &b)
                    .differences
                    .iter()
                    .any(|d| d.change == Change::Removed)
            );
        }
    }
}

#[test]
fn inclusive_budgets() {
    for n in [DEPTH - 1, DEPTH, DEPTH + 1] {
        let mut a = inventory();
        let mut v = Value::Null;
        for _ in 1..n {
            v = Value::Array(vec![v]);
        }
        a.mkvmerge.0.insert("deep".into(), v);
        assert_eq!(compare(&a, &a).cutoff, (n > DEPTH).then_some(Cutoff::Depth));
    }
    for n in [NODES - 1, NODES, NODES + 1] {
        let a = inventory();
        let mut b = a.clone(); // Two 45-node inventories plus the array node.
        b.mkvmerge
            .0
            .insert("wide".into(), Value::Array(vec![Value::Null; n - 91]));
        assert_eq!(compare(&a, &b).cutoff, (n > NODES).then_some(Cutoff::Nodes));
    }
    for n in [DIFFERENCES - 1, DIFFERENCES, DIFFERENCES + 1] {
        let a = inventory();
        let mut b = a.clone();
        for i in 0..n {
            b.mkvmerge.0.insert(i.to_string(), Value::Null);
        }
        let r = compare(&a, &b);
        assert_eq!(r.differences.len(), n.min(DIFFERENCES));
        assert_eq!(r.cutoff, (n > DIFFERENCES).then_some(Cutoff::Differences));
    }
    for n in [BYTES - 1, BYTES, BYTES + 1] {
        let a = inventory();
        let mut b = a.clone();
        b.mkvmerge.0.insert("x".repeat(n), json!(false));
        let r = compare(&a, &b);
        assert_eq!(r.cutoff, (n > BYTES).then_some(Cutoff::Bytes));
        if n > BYTES {
            assert!(r.truncated && r.differences.is_empty());
            assert_eq!(r.state, DiffState::Indeterminate);
        }
    }
}
#[test]
fn blocked_auxiliary_and_missing_values() {
    let mut a = inventory();
    a.streams.push(Stream {
        global_index: Some(3),
        kind: TrackKind::Attachment,
        ffprobe: Metadata(
            json!({"codec_type":"attachment"})
                .as_object()
                .unwrap()
                .clone(),
        ),
    });
    let mut b = a.clone();
    b.streams[3].ffprobe.0.insert("title".into(), json!(""));
    let r = compare(&a, &b);
    assert_eq!(r.differences[0].subject, Subject::Unattributed);
    for v in [json!(""), json!(false), json!(0), Value::Null] {
        let mut b = a.clone();
        b.mkvmerge.0.insert("x".into(), v.clone());
        let r = compare(&a, &b);
        assert_eq!(
            (r.differences[0].old, r.differences[0].new),
            (None, Some(&v))
        );
    }
    a.blockers.push(Blocker {
        code: BlockerCode::MissingEvidence,
        field: "chapters".into(),
        uid: None,
    });
    assert_eq!(compare(&a, &a).state, DiffState::Indeterminate);
    a.blockers.clear();
    a.tracks[0].mapping = Mapping::Unique {
        global_index: 0,
        type_index: 1,
    };
    assert_eq!(compare(&a, &a).state, DiffState::Indeterminate);
}

#[test]
fn diagnostics_share_the_path_budget_and_raw_identity_matters() {
    let a = inventory();
    let mut b = a.clone();
    b.blockers.push(Blocker {
        code: BlockerCode::MissingEvidence,
        field: "x".repeat(BYTES - 1),
        uid: None,
    });
    b.mkvmerge.0.insert("a".into(), json!(1));
    assert_eq!(compare(&a, &b).cutoff, None);
    b.blockers[0].field.push('x');
    let r = compare(&a, &b);
    assert_eq!(r.cutoff, Some(Cutoff::Bytes));
    assert!(r.truncated && r.differences.is_empty());
    let mut invalid = a.clone();
    invalid.tracks[0].mkvmerge.0["properties"]["uid"] = json!(2);
    assert_eq!(compare(&invalid, &invalid).state, DiffState::Indeterminate);
    let mut shifted = a.clone();
    shifted.streams[0].global_index = Some(4);
    shifted.streams[0].ffprobe.0["index"] = json!(4);
    shifted.tracks[0].mapping = Mapping::Unique {
        global_index: 4,
        type_index: 1,
    };
    shifted.tracks[1].mapping = Mapping::Unique {
        global_index: 1,
        type_index: 0,
    };
    let r = compare(&a, &shifted);
    assert_eq!(r.state, DiffState::Different);
    assert!(
        r.differences
            .iter()
            .any(|d| d.subject == Subject::Selector(uid(1)))
    );
}
