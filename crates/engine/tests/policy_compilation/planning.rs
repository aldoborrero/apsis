use super::*;
use apsis_engine::{
    config::VideoCodec,
    plan::policy::{Operation, PolicyPlan, Status},
};

const OPT: &str = "video = {kind='encode_if_needed', codec='hevc', skip_codecs=['vp9']}";
fn config(options: &str) -> String {
    format!(
        "policy_version=1\n[libraries]\nx='leaf'\n[profiles.base]\naudio_order=['en','es-MX','ja']\n{options}\n[profiles.leaf]\nextends='base'\n"
    )
}
pub(super) fn plan(p: &CompiledPolicy, lib: &str, pair: &(Value, Value)) -> PolicyPlan {
    p.plan_captures(
        &library(lib),
        Capture {
            source: &SOURCE,
            json: &pair.0.to_string(),
        },
        Capture {
            source: &SOURCE,
            json: &pair.1.to_string(),
        },
    )
    .unwrap()
}
fn simple(options: &str, pair: &(Value, Value)) -> PolicyPlan {
    plan(
        &compile_policy(config(options).as_bytes()).unwrap(),
        "x",
        pair,
    )
}
fn declared_default(mut pair: (Value, Value)) -> (Value, Value) {
    pair.0["properties"]["default_track"] = json!(true);
    pair.1["disposition"]["default"] = json!(1);
    pair
}
fn ordinary_video() -> (Value, Value) {
    let (a, b) = audio(0, 7, "eng", "en");
    let (mut m, mut f) = video(0, 7);
    for (name, value) in a["properties"].as_object().unwrap() {
        if name.starts_with("flag_")
            || matches!(
                name.as_str(),
                "forced_track" | "enabled_track" | "default_track"
            )
        {
            m["properties"][name] = value.clone();
        }
    }
    m["properties"]["flag_original"] = json!(false);
    m["properties"]["color_transfer_characteristics"] = json!(1);
    f["disposition"] = b["disposition"].clone();
    f["disposition"]["attached_pic"] = json!(0);
    f["color_transfer"] = json!("bt709");
    (m, f)
}
#[test]
fn rank_is_not_remux_and_target_or_skipped_codec_is_a_fixed_point() {
    let inputs = roots(vec![
        ordinary_video(),
        audio(2, 92, "jpn", "ja"),
        declared_default(audio(8, 50, "eng", "en")),
    ]);
    let baseline = simple("", &inputs);
    assert_eq!(baseline.report().operation, Some(Operation::Noop));
    assert_eq!(baseline.report().status, Status::Assessed);
    assert_eq!(
        baseline.desired().unwrap().retain_tracks,
        [uid(7), uid(92), uid(50)]
    );
    for opt in [OPT.replace("hevc", "av1"), OPT.replace("vp9", "av1")] {
        let p = simple(&opt, &inputs);
        assert_eq!(p.report().operation, Some(Operation::Noop));
        assert!(
            p.report()
                .reasons
                .iter()
                .any(|r| r.reason == "codec_accepted")
        );
    }
    let remux = simple("reorder_audio=true", &inputs);
    assert_eq!(remux.report().operation, Some(Operation::Remux));
    assert_eq!(
        remux.desired().unwrap().audio_order.as_deref(),
        Some([uid(50), uid(92)].as_slice())
    );
    assert_eq!(
        remux.report().origins["reorder_audio"].as_deref(),
        Some("base")
    );
    let sorted = roots(vec![
        ordinary_video(),
        audio(1, 50, "eng", "en"),
        audio(5, 92, "jpn", "ja"),
    ]);
    assert_eq!(
        simple("reorder_audio=true", &sorted).report().operation,
        Some(Operation::Noop)
    );
}
#[test]
fn single_plan_composes_uid_changes_without_exposing_targets() {
    let options = format!("{OPT}\nreorder_audio=true\naudio_title='style'");
    let doc = format!(
        "{}\n[templates.style]\nscope='audio'\ntext='{{language}}'\n[naming.languages]\nen='Private en'\nja='Private ja'",
        config(&options)
    );
    let p = compile_policy(doc.as_bytes()).unwrap();
    let input = roots(vec![
        ordinary_video(),
        audio(1, 92, "jpn", "ja"),
        declared_default(audio(7, 50, "eng", "en")),
    ]);
    let result = plan(&p, "x", &input);
    let d = result.desired().unwrap();
    assert_eq!(d.source, SOURCE);
    assert_eq!(d.titles[&uid(92)], "Private ja");
    assert_eq!(d.audio_order.as_ref().unwrap(), &[uid(50), uid(92)]);
    assert_eq!(d.video, Some((uid(7), VideoCodec::Hevc)));
    let r = result.report();
    assert_eq!(r.operation, Some(Operation::Transcode));
    assert_eq!(r.status, Status::Review);
    assert_eq!(r.capability, "unverified");
    assert!(
        r.reviews
            .iter()
            .any(|r| r.reason == "output_preservation_unproven")
    );
    assert_eq!(r.revision, p.revision());
    let wire = serde_json::to_string(r).unwrap();
    assert_eq!(
        wire,
        serde_json::to_string(plan(&p, "x", &input).report()).unwrap()
    );
    for s in [
        "Private",
        "never-export",
        "84372",
        "hevc",
        "output_path",
        "command",
        "replace_original",
        "source_index",
    ] {
        assert!(!wire.contains(s));
    }
    let (mut video_m, mut video_f) = ordinary_video();
    video_m["properties"]["codec_id"] = json!("V_MPEGH/ISO/HEVC");
    video_f["codec_name"] = json!("hevc");
    let fixed = roots(vec![
        (video_m, video_f),
        titled(declared_default(audio(1, 50, "eng", "en")), "Private en"),
        titled(audio(7, 92, "jpn", "ja"), "Private ja"),
    ]);
    assert_eq!(
        plan(&p, "x", &fixed).report().operation,
        Some(Operation::Noop)
    );
    let only = compile_policy(doc.replace(&options, "audio_title='style'").as_bytes()).unwrap();
    let metadata = plan(&only, "x", &input);
    assert_eq!(metadata.report().operation, Some(Operation::MetadataOnly));
    assert_eq!(metadata.report().status, Status::Assessed);
    let already = roots(vec![
        titled(audio(1, 92, "jpn", "ja"), "Private ja"),
        titled(audio(7, 50, "eng", "en"), "Private en"),
    ]);
    assert_eq!(
        plan(&only, "x", &already).report().operation,
        Some(Operation::Noop)
    );
}
#[test]
fn opt_in_is_closed_and_overridden_as_a_whole() {
    for invalid in [
        "video=['preserve']",
        "video={kind='preserve',codec='av1'}",
        "video={kind='encode_if_needed',codec='av1'}",
        "video={kind='encode_if_needed',codec='av1',skip_codecs=['vp9','vp9']}",
        "video={kind='encode_if_needed',codec='av1',skip_codecs=['invented']}",
        "video={kind='encode_if_needed',codec='av1',skip_codecs=[],force=true}",
        "reorder_audio='yes'",
    ] {
        assert!(
            compile_policy(config(invalid).as_bytes()).is_err(),
            "{invalid}"
        );
    }
    let doc = format!(
        "{}video={{kind='preserve'}}\nreorder_audio=false",
        config(&format!("{OPT}\nreorder_audio=true"))
    );
    let p = plan(
        &compile_policy(doc.as_bytes()).unwrap(),
        "x",
        &roots(vec![ordinary_video()]),
    );
    assert_eq!(p.report().origins["video"].as_deref(), Some("leaf"));
    assert_eq!(p.report().operation, Some(Operation::Noop));
}
#[test]
fn identity_conflict_and_file_veto_are_terminal() {
    let input = roots(vec![ordinary_video(), audio(1, 71, "eng", "en")]);
    let conflict = format!(
        "{}{}",
        rule("a", "audio", 2, "audio.channels == 2", STYLE),
        rule("b", "audio", 2, "audio.codec == 'aac'", OLD)
    );
    let p = compile_policy(custom(&["a", "b"], &conflict).as_bytes()).unwrap();
    let r = plan(&p, "unit", &input);
    assert_eq!(r.report().blocker, Some(BlockCode::RuleConflict));
    assert!(
        r.desired().is_none() && r.report().operation.is_none() && r.report().reasons.is_empty()
    );
    let other = SourceIdentity { size: 99, ..SOURCE };
    let r = p
        .plan_captures(
            &library("unit"),
            Capture {
                source: &SOURCE,
                json: "{}",
            },
            Capture {
                source: &other,
                json: "{}",
            },
        )
        .unwrap();
    assert_eq!(r.report().blocker, Some(BlockCode::SourceMismatch));
    assert!(r.report().source.is_none());
    let mut broken = input.clone();
    broken.0["tracks"][1]["properties"]["uid"] = json!(7);
    let r = plan(&p, "unit", &broken);
    assert_eq!(r.report().status, Status::Blocked);
    assert!(r.desired().is_none());
    let rules = rule("veto", "file", 1, "true", REVIEW);
    let p =
        compile_policy(format!("{}{rules}", config(&format!("{OPT}\nrules=['veto']"))).as_bytes())
            .unwrap();
    let r = plan(&p, "x", &input);
    assert_eq!(r.report().status, Status::Review);
    assert_eq!(r.report().operation, None);
    assert!(
        r.report()
            .reviews
            .iter()
            .any(|r| r.reason == "manual_check")
    );
}
#[test]
fn protected_video_or_uncertain_audio_order_never_becomes_a_target() {
    let mut two = ordinary_video();
    two.0["properties"]["uid"] = json!(9);
    two.0["id"] = json!(8);
    two.1["index"] = json!(4);
    let mut matroska_only = ordinary_video();
    matroska_only.0["properties"]["stereo_mode"] = json!(1);
    let mut side = ordinary_video();
    side.1["side_data_list"] = json!([{"side_data_type":"DOVI configuration record"}]);
    let inputs = [
        roots(vec![matroska_only]),
        roots(vec![side]),
        roots(vec![]),
        roots(vec![ordinary_video(), titled(two, "Second angle")]),
        roots(vec![video(0, 7)]),
        roots(vec![titled(ordinary_video(), "Private angle")]),
    ];
    for input in inputs {
        let r = simple(OPT, &input);
        assert_ne!(r.report().status, Status::Assessed);
        assert!(r.report().operation.is_none());
    }
    let mut hdr = ordinary_video();
    hdr.0["properties"]["color_transfer_characteristics"] = json!(16);
    hdr.1["color_transfer"] = json!("smpte2084");
    let hdr = roots(vec![hdr]);
    let doc = config(&format!("{OPT}\nrules=['hdr']"))
        + &rule(
            "hdr",
            "video",
            4,
            "video.dynamic_range == 'hdr'",
            "kind='prefer_preserve'",
        );
    let with_rule = plan(&compile_policy(doc.as_bytes()).unwrap(), "x", &hdr);
    assert!(
        with_rule
            .report()
            .reviews
            .iter()
            .any(|r| r.reason == "preserve_preference")
    );
    assert!(with_rule.desired().unwrap().video.is_none());
    let r = simple(OPT, &hdr);
    assert_eq!(r.report().operation, None);
    assert_eq!(r.report().status, Status::Review);
    for (first, second) in [
        (audio(2, 2, "jpn", "ja"), audio(1, 3, "eng", "en")),
        (
            titled(audio(1, 2, "jpn", "ja"), "Commentary"),
            audio(2, 3, "eng", "en"),
        ),
    ] {
        let r = simple("reorder_audio=true", &roots(vec![first, second]));
        assert_eq!(r.report().status, Status::Review);
        assert!(r.desired().unwrap().audio_order.is_none());
    }
}
#[test]
fn physical_permutation_never_selects_an_implicit_default() {
    for (first, second) in [
        (audio(1, 11, "jpn", "ja"), audio(2, 22, "eng", "en")),
        (
            declared_default(audio(1, 11, "jpn", "ja")),
            declared_default(audio(2, 22, "eng", "en")),
        ),
    ] {
        let r = simple("reorder_audio=true", &roots(vec![first, second]));
        assert_eq!(r.report().operation, None);
        assert_eq!(r.report().status, Status::Review);
        assert!(r.desired().unwrap().audio_order.is_none());
    }
}
#[test]
fn auxiliary_content_is_not_a_track_target_or_a_preservation_claim() {
    let large_uid = 9_007_199_254_740_993;
    let mut input = roots(vec![audio(2, large_uid, "eng", "en")]);
    input.0["attachments"] = json!([{"file_name":"PRIVATE_FONT","content_type":"font/ttf"}]);
    input.0["chapters"] = json!([{"num_entries":1}]);
    input.0["global_tags"] = json!([{"private":"PRIVATE_TAG"}]);
    input.1["streams"].as_array_mut().unwrap().push(json!({"index":11,"codec_type":"attachment","codec_name":"ttf","tags":{"filename":"PRIVATE_FONT","mimetype":"font/ttf"}}));
    input.1["chapters"] = json!([{"id":1,"tags":{"title":"PRIVATE_CHAPTER"}}]);
    let cfg = config("audio_title='style'")
        + "\n[templates.style]\nscope='audio'\ntext='{language}'\n[naming.languages]\nen='English'";
    let p = compile_policy(cfg.as_bytes()).unwrap();
    let r = plan(&p, "x", &input);
    assert_eq!(r.report().operation, Some(Operation::MetadataOnly));
    assert_eq!(r.report().status, Status::Review);
    assert_eq!(r.desired().unwrap().retain_tracks, [uid(large_uid)]);
    assert!(
        serde_json::to_string(r.report())
            .unwrap()
            .contains("\"uid\":\"9007199254740993\"")
    );
    assert!(
        r.report()
            .reviews
            .iter()
            .any(|r| r.reason == "auxiliary_preservation_unproven")
    );
    assert!(
        !serde_json::to_string(r.report())
            .unwrap()
            .contains("PRIVATE")
    );
    input.1["chapters"] = json!([]);
    assert!(plan(&p, "x", &input).desired().is_none());
}
#[test]
fn five_profiles_keep_regions_roles_and_every_original_uid() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for (name, reason) in [
        ("Director's notes", "unverified_role"),
        ("Audio Description", "descriptive_evidence"),
        ("Comentarios", "commentary_evidence"),
        ("Non-commentary", "negated_role_hint"),
        ("Director's Commentary", "commentary_evidence"),
    ] {
        let mut mx = audio(8, 83, "spa", "es-MX");
        mx.1["tags"]["language"] = json!("es-MX");
        let mut es = audio(4, 84, "spa", "es-ES");
        es.1["tags"]["language"] = json!("es-ES");
        let input = roots(vec![es, mx, titled(subtitle(2, 71), name)]);
        for lib in ["movies", "tv", "anime", "kids", "documentaries"] {
            let r = plan(&p, lib, &input);
            let d = r.desired().unwrap();
            assert_eq!(d.retain_tracks, [uid(84), uid(83), uid(71)]);
            assert_eq!(d.titles[&uid(84)], "Español (AAC 2.0)");
            assert_eq!(d.titles[&uid(83)], "Español Latino (AAC 2.0)");
            assert!(
                !d.titles.contains_key(&uid(71)) && d.audio_order.is_none() && d.video.is_none()
            );
            assert_eq!(r.report().operation, Some(Operation::MetadataOnly));
            assert_eq!(r.report().status, Status::Review);
            assert!(
                r.report()
                    .reviews
                    .iter()
                    .any(|x| x.uid == Some(uid(71)) && x.reason == reason)
            );
        }
    }
}
