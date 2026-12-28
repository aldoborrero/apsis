use apsis_engine::media::{
    inventory::build_inventory,
    languages::analyze_languages,
    model::{Capture, EvidenceState, LanguageReport, SourceIdentity},
};
use serde_json::json;

fn evidence(rows: &[(u32, Option<&str>, &str)]) -> LanguageReport {
    let source = SourceIdentity {
        device: 1,
        inode: 2,
        size: 3,
        mtime_ns: 4,
        ctime_ns: 5,
    };
    let mut tracks = Vec::new();
    let mut streams = Vec::new();
    for &(id, tag, title) in rows {
        let mut props =
            json!({"uid": id+10, "codec_id":"A_OPUS", "audio_channels":2, "language":"spa"});
        let mut tags = json!({"language":"spa"});
        if let Some(tag) = tag {
            props["language_ietf"] = json!(tag);
        }
        if !title.is_empty() {
            props["track_name"] = json!(title);
            tags["title"] = json!(title);
        }
        if title == "Original" {
            props["flag_original"] = json!(false);
        }
        tracks.push(json!({"id":id,"type":"audio","properties":props}));
        streams.push(
            json!({"index":id,"codec_type":"audio","codec_name":"opus","channels":2,"tags":tags}),
        );
    }
    let mkv = json!({"container":{"type":"Matroska","supported":true,"recognized":true},
        "errors":[],"warnings":[],"attachments":[],"chapters":[],"global_tags":[],"track_tags":[],"tracks":tracks});
    let ff = json!({"format":{"format_name":"matroska,webm"},"chapters":[],"streams":streams});
    let inv = build_inventory(
        Capture {
            source: &source,
            json: &mkv.to_string(),
        },
        Capture {
            source: &source,
            json: &ff.to_string(),
        },
    )
    .unwrap();
    assert!(inv.blockers.is_empty(), "{:?}", inv.blockers);
    analyze_languages(&inv)
}

#[test]
fn spanish_declaration_inference_and_conflict_are_separate() {
    for (tag, title, region, inferred) in [
        (Some("es-ES"), "", Some("ES"), None),
        (Some("es-419"), "", Some("419"), None),
        (Some("es-MX"), "", Some("MX"), None),
        (None, "", None, None),
        (None, "Castellano", None, Some("es-ES")),
        (None, "Latino", None, Some("es-419")),
        (Some("es-ES"), "Latino", None, None),
        (None, "No Latino", None, None),
        (None, "Dual Audio Castellano", None, None),
    ] {
        let report = evidence(&[(0, tag, title)]);
        let row = report.by_uid.values().next().unwrap();
        assert_eq!(row.ietf.as_deref(), tag);
        assert_eq!(row.region.as_deref(), region, "{title}");
        assert_eq!(row.inferred_variant.as_deref(), inferred, "{title}");
        if inferred.is_some() {
            assert_eq!(row.state, EvidenceState::Uncertain);
            assert_eq!(row.title_sources, ["mkvmerge", "ffprobe"]);
        }
        if tag.is_some() && !title.is_empty() {
            assert_eq!(row.state, EvidenceState::Conflict);
        }
    }
}

#[test]
fn conflicting_original_claim_stays_with_its_uid_after_reordering() {
    let dub = (0, Some("es-ES"), "Castellano");
    let original = (1, None, "Original");
    let report = evidence(&[dub, original]);
    assert_eq!(report, evidence(&[original, dub]));
    assert_eq!(report.by_uid.len(), 2);
    let (_, audio) = report
        .by_uid
        .iter()
        .find(|(uid, _)| uid.0.get() == 11)
        .unwrap();
    assert_eq!(audio.state, EvidenceState::Conflict);
    assert!(audio.reasons.iter().any(|r| r == "title_flag_disagreement"));
}
