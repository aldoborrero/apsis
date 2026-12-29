//! Public inventory boundary: exact identifiers, lossless rows and bounded matching.
use apsis_engine::media::{
    inventory::build_inventory,
    languages::analyze_languages,
    model::{Capture, Inventory, InventoryError, Mapping, SourceIdentity},
};
use serde_json::{Value, json};

fn observe(tracks: &Value, streams: &Value) -> Result<Inventory, InventoryError> {
    let source = SourceIdentity {
        device: 1,
        inode: u64::MAX,
        size: 12,
        mtime_ns: 2,
        ctime_ns: 3,
    };
    let mkv = json!({
        "container":{"type":"Matroska","supported":true,"recognized":true},
        "errors":[],"warnings":[],"attachments":[{"id":1,"file_name":"font.ttf"}],
        "chapters":[{"num_entries":1}],"global_tags":[],"track_tags":[],"tracks":tracks
    });
    let ff =
        json!({"format":{"format_name":"matroska,webm"}, "chapters":[{"id":1}],"streams":streams});
    build_inventory(
        Capture {
            source: &source,
            json: &mkv.to_string(),
        },
        Capture {
            source: &source,
            json: &ff.to_string(),
        },
    )
}

#[test]
fn mixed_inventory_keeps_unmatched_rows_and_never_promotes_a_tie() {
    let track = |id, uid| {
        json!({"id":id,"type":"audio","properties":{
        "uid":uid,"codec_id":"A_OPUS","audio_channels":2,"language":"spa"}})
    };
    let stream =
        |index| json!({"index":index,"codec_type":"audio","codec_name":"opus","channels":2});
    let first = 9_007_199_254_740_993_u64;
    let inv = observe(
        &json!([track(0, first), track(1, u64::MAX)]),
        &json!([stream(1), stream(0),
            {"index":2,"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
            {"index":3,"codec_type":"attachment","codec_name":"ttf"},
            {"index":4,"codec_type":"unknown","vendor":{"integer":u64::MAX}}]),
    )
    .unwrap();
    assert_eq!((inv.tracks.len(), inv.streams.len()), (2, 5));
    assert!(
        inv.tracks
            .iter()
            .all(|t| matches!(t.mapping, Mapping::Ambiguous { .. }))
    );
    assert_ne!(inv.blockers, []);
    assert_eq!(inv.mkvmerge.0["attachments"][0]["file_name"], "font.ttf");
    assert_eq!(inv.ffprobe.0["chapters"][0]["id"], 1);
    let wire = serde_json::to_value(&inv).unwrap();
    assert_eq!(wire["tracks"][0]["uid"], first.to_string());
    assert_eq!(wire["tracks"][1]["uid"], u64::MAX.to_string());
    assert_eq!(serde_json::from_value::<Inventory>(wire).unwrap(), inv);
    assert!(
        analyze_languages(&inv)
            .by_uid
            .values()
            .all(|l| l.probe_language.is_none())
    );
}

#[test]
fn rejects_over_budget_without_returning_a_truncated_graph() {
    let rows = |n| Value::Array(vec![json!({}); n]);
    for (m, f) in [(255, 257), (256, 256)] {
        let inv = observe(&rows(m), &rows(f)).unwrap();
        assert_eq!((inv.tracks.len(), inv.streams.len()), (m, f));
    }
    assert_eq!(
        observe(&rows(257), &rows(256)),
        Err(InventoryError::CandidateLimit)
    );
}

#[test]
fn duplicate_and_contested_selectors_cannot_supply_language() {
    let mut inv=observe(&json!([{"id":0,"type":"audio","properties":{"uid":1,"codec_id":"A_OPUS","audio_channels":2}}]),&json!([{"index":0,"codec_type":"audio","codec_name":"opus","channels":2,"tags":{"language":"spa"}}])).unwrap();
    assert!(matches!(inv.tracks[0].mapping, Mapping::Unique { .. }));
    for mapping in [
        Mapping::Unique {
            global_index: 0,
            type_index: 0,
        },
        Mapping::Ambiguous {
            global_indices: vec![0],
        },
    ] {
        let mut second = inv.tracks[0].clone();
        second.uid = None;
        second.mapping = mapping;
        inv.tracks.push(second);
        let r = analyze_languages(&inv);
        assert_ne!(r.blockers, []);
        assert!(r.by_uid.values().all(|l| l.probe_language.is_none()));
        inv.tracks.pop();
    }
    inv.streams.push(inv.streams[0].clone());
    assert!(
        analyze_languages(&inv)
            .by_uid
            .values()
            .all(|l| l.probe_language.is_none())
    );
}
