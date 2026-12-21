//! Synthetic metadata only. No executable, files or host adapter.
#[path = "policy_compilation/planning.rs"]
mod planning;
use apsis_engine::{
    media::{
        coverage::Presence,
        model::{Capture, SourceIdentity, TrackUid},
    },
    policy::{predicates::Limit, *},
};
use serde_json::{Value, json};
use std::num::NonZeroU64;

const CONFIG: &str = include_str!("../../../examples/unmanic/apsis.toml");
const SOURCE: SourceIdentity = SourceIdentity {
    device: 84372,
    inode: 4_859_261,
    size: 4096,
    mtime_ns: -123,
    ctime_ns: 48_595_678,
};
fn uid(n: u64) -> TrackUid {
    TrackUid(NonZeroU64::new(n).unwrap())
}
fn library(id: &str) -> LibraryId {
    id.to_owned().try_into().unwrap()
}
fn audio(id: u32, uid: u64, iso: &str, tag: &str) -> (Value, Value) {
    (
        json!({"id":id,"type":"audio","properties":{"uid":uid,"codec_id":"A_AAC","audio_channels":2,"language":iso,"language_ietf":tag,"default_track":false,"enabled_track":true,"forced_track":false,"flag_commentary":false,"flag_hearing_impaired":false,"flag_visual_impaired":false,"flag_text_descriptions":false}}),
        json!({"index":id,"codec_type":"audio","codec_name":"aac","channels":2,"channel_layout":"stereo","tags":{"language":iso},"disposition":{"default":0,"forced":0,"original":0,"comment":0,"hearing_impaired":0,"visual_impaired":0,"descriptions":0,"dub":0,"karaoke":0,"lyrics":0,"captions":0}}),
    )
}
fn subtitle(id: u32, uid: u64) -> (Value, Value) {
    let (mut m, mut f) = audio(id, uid, "eng", "en");
    m["type"] = json!("subtitles");
    m["properties"]["codec_id"] = json!("S_TEXT/UTF8");
    m["properties"]["flag_original"] = json!(false);
    f["codec_type"] = json!("subtitle");
    f["codec_name"] = json!("subrip");
    (m, f)
}
fn video(id: u32, uid: u64) -> (Value, Value) {
    (
        json!({"id":id,"type":"video","properties":{"uid":uid,"codec_id":"V_AV1"}}),
        json!({"index":id,"codec_type":"video","codec_name":"av1","height":720,"disposition":{"attached_pic":0}}),
    )
}
fn titled(mut pair: (Value, Value), title: &str) -> (Value, Value) {
    pair.0["properties"]["track_name"] = json!(title);
    pair.1["tags"]["title"] = json!(title);
    pair
}
fn roots(pairs: Vec<(Value, Value)>) -> (Value, Value) {
    let (m, mut f): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    f.reverse();
    (
        json!({"container":{"type":"Matroska","supported":true,"recognized":true},"errors":[],"warnings":[],"attachments":[],"chapters":[],"global_tags":[],"track_tags":[],"tracks":m}),
        json!({"format":{"format_name":"matroska","filename":"/private/never-export"},"chapters":[],"streams":f}),
    )
}
fn eval(policy: &CompiledPolicy, lib: &str, pair: &(Value, Value)) -> Evaluation {
    let (m, f) = (&pair.0.to_string(), &pair.1.to_string());
    policy
        .evaluate_captures(
            &library(lib),
            Capture {
                source: &SOURCE,
                json: m,
            },
            Capture {
                source: &SOURCE,
                json: f,
            },
        )
        .unwrap()
}
fn advised(e: &Evaluation) -> &Advisory {
    e.advisory()
        .unwrap_or_else(|| panic!("{}", serde_json::to_string(explain(e)).unwrap()))
}
fn reason(e: &Evaluation, r: &str) -> bool {
    explain(e).reviews.iter().any(|v| v.reason == r)
}
fn rule(id: &str, scope: &str, priority: i16, when: &str, action: &str) -> String {
    format!(
        "\n[rules.{id}]\nscope='{scope}'\npriority={priority}\nwhen=\"{when}\"\naction={{{action}}}\n"
    )
}
fn custom(ids: &[&str], rules: &str) -> String {
    format!(
        "{}\n[templates.custom]\nscope='audio'\ntext='{{language}} • {{layout}}'\n[profiles.unit]\nextends='base'\nrules={ids:?}\n{rules}",
        CONFIG.replace("[libraries]", "[libraries]\nunit='unit'")
    )
}
const STYLE: &str = "kind='use_title',template='custom'";
const OLD: &str = "kind='use_title',template='audio_parens'";
const REVIEW: &str = "kind='request_review',reason='manual_check'";

#[test]
fn published_policy_compiles_both_semantic_tables() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let pairs = roots(vec![audio(2, 7, "eng", "en"), audio(5, 2, "jpn", "ja")]);
    for id in ["movies", "tv", "anime", "kids", "documentaries"] {
        let e = eval(&p, id, &pairs);
        let a = advised(&e);
        assert_eq!(a.titles[&uid(7)], "Inglés (AAC 2.0)");
        assert_eq!(a.titles[&uid(2)], "Japonés (AAC 2.0)");
        assert_eq!(a.audio_ranking[0], uid(if id == "anime" { 2 } else { 7 }));
        assert_eq!(explain(&e).defaults["audio_title"].as_deref(), Some("base"));
        assert_eq!(explain(&e).lineage.last().unwrap(), id);
        assert_eq!(a.preferred_original, None);
        assert!(reason(&e, "original_not_unique_or_unverified"));
    }
    assert!(p.resolve(&library("unknown")).is_err());
    assert!(
        compile_policy(
            format!("{CONFIG}\n[templates.orphan]\nscope='audio'\ntext='{{bad}}'").as_bytes()
        )
        .is_err()
    );
    assert!(
        compile_policy(
            format!(
                "{CONFIG}{}",
                rule("orphan", "audio", 9, "audio.title == 'xx'", REVIEW)
            )
            .as_bytes()
        )
        .is_err()
    );
}
#[test]
fn source_and_config_have_separate_stable_identities_and_redacted_wire() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let p2 = compile_policy(format!("{CONFIG}\n# different bytes").as_bytes()).unwrap();
    assert_ne!(p.revision(), p2.revision());
    assert_eq!(
        p.revision(),
        compile_policy(CONFIG.as_bytes()).unwrap().revision()
    );
    let pair = roots(vec![titled(
        audio(1, 7, "eng", "en"),
        "Private album notes",
    )]);
    let e = eval(&p, "tv", &pair);
    let json = serde_json::to_string(explain(&e)).unwrap();
    for private in [
        "Private album",
        "/private/",
        "4859261",
        "Inglés",
        "smpte2084",
        "'full'",
    ] {
        assert!(!json.contains(private));
    }
    assert_eq!(json.len(), explain(&e).trace_bytes);
    assert_eq!(explain(&e), explain(&eval(&p, "tv", &pair)));
    assert_ne!(explain(&e).source.as_deref(), Some(p.revision()));
    let id = SourceIdentity {
        mtime_ns: 0,
        ..SOURCE
    };
    let m = pair.0.to_string();
    let f = pair.1.to_string();
    let changed = p
        .evaluate_captures(
            &library("tv"),
            Capture {
                source: &id,
                json: &m,
            },
            Capture {
                source: &id,
                json: &f,
            },
        )
        .unwrap();
    assert_ne!(explain(&e).source, explain(&changed).source);
    let mismatch = p
        .evaluate_captures(
            &library("tv"),
            Capture {
                source: &SOURCE,
                json: &m,
            },
            Capture {
                source: &id,
                json: &f,
            },
        )
        .unwrap();
    assert_eq!(explain(&mismatch).blocker, Some(BlockCode::SourceMismatch));
    assert!(mismatch.advisory().is_none());
    assert!(explain(&mismatch).source.is_none());
}
#[test]
fn rule_priority_coalescence_and_active_conflict_are_order_independent() {
    let rules = [
        rule("a", "audio", 2, "audio.channels == 2", STYLE),
        rule("b", "audio", 2, "audio.codec == 'aac'", STYLE),
        rule("c", "audio", -1, "true", OLD),
    ]
    .concat();
    let pairs = roots(vec![audio(9, 8, "eng", "en")]);
    let check = |ids: &[&str], r: &str| {
        eval(
            &compile_policy(custom(ids, r).as_bytes()).unwrap(),
            "unit",
            &pairs,
        )
    };
    let e = check(&["a", "c", "b"], &rules);
    let reverse = check(&["b", "c", "a"], &rules);
    assert_eq!(e.advisory(), reverse.advisory());
    assert_eq!(explain(&e).rows, explain(&reverse).rows);
    assert_eq!(advised(&e).titles[&uid(8)], "Inglés • 2.0");
    let rows = &explain(&e).rows;
    assert_eq!(
        rows.iter().filter(|r| r.resolution == "coalesced").count(),
        2
    );
    assert!(
        rows.iter()
            .any(|r| r.rule.as_deref() == Some("c") && r.resolution == "shadowed")
    );
    assert!(rows.iter().any(|r| {
        r.reads
            .iter()
            .any(|f| f.provenance == "paired_codec" && f.quality == "known")
    }));
    let conflict = rules.replace("priority=-1", "priority=2");
    let e = check(&["a", "b", "c"], &conflict);
    assert_eq!(explain(&e).blocker, Some(BlockCode::RuleConflict));
    assert!(e.advisory().is_none());
    assert_eq!(
        explain(&e)
            .rows
            .iter()
            .filter(|r| r.resolution == "conflict")
            .count(),
        3
    );
    assert_eq!(
        explain(&e).rows,
        explain(&check(&["c", "b", "a"], &conflict)).rows
    );
}
#[test]
fn indeterminate_does_not_fall_through_and_file_or_uid_review_vetoes() {
    let pairs = roots(vec![audio(1, 7, "eng", "en"), audio(9, 5, "jpn", "ja")]);
    let rules = [
        rule("a", "audio", 2, "audio.original", STYLE),
        rule("b", "audio", 5, "true", OLD),
    ]
    .concat();
    let p = compile_policy(custom(&["a", "b"], &rules).as_bytes()).unwrap();
    let e = eval(&p, "unit", &pairs);
    assert!(advised(&e).titles.is_empty());
    assert!(reason(&e, "indeterminate_predicate"));
    assert!(
        explain(&e)
            .rows
            .iter()
            .filter(|r| r.rule.as_deref() == Some("a"))
            .all(|r| r.predicate == "indeterminate" && r.reads[0].quality == "missing")
    );
    let r = rule("only", "audio", 1, "audio.language == 'en'", REVIEW);
    let p = compile_policy(custom(&["only"], &r).as_bytes()).unwrap();
    let e = eval(&p, "unit", &pairs);
    assert!(reason(&e, "manual_check"));
    assert_eq!(advised(&e).titles.len(), 1);
    assert!(advised(&e).titles.contains_key(&uid(5)));
    let p = compile_policy(
        custom(
            &["only", "file"],
            &(r + &rule(
                "file",
                "file",
                1,
                "file.container == 'matroska'",
                "kind='request_review',reason='container_review'",
            )),
        )
        .as_bytes(),
    )
    .unwrap();
    let e = eval(&p, "unit", &pairs);
    assert!(reason(&e, "container_review"));
    assert!(advised(&e).titles.is_empty());
    assert_eq!(advised(&e).audio_ranking, []);
}
#[test]
fn every_incumbent_is_reserved_and_unchanged_is_not_drift() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let mut pair = roots(vec![
        audio(1, 7, "eng", "en"),
        titled(video(2, 5), " inglés (aac 2.0) "),
    ]);
    let e = eval(&p, "movies", &pair);
    assert!(reason(&e, "name_collision"));
    assert!(advised(&e).titles.is_empty());
    pair = roots(vec![titled(audio(1, 7, "eng", "en"), "Inglés (AAC 2.0)")]);
    let e = eval(&p, "movies", &pair);
    assert!(advised(&e).titles.is_empty());
    assert!(explain(&e).rows.iter().any(|r| r.reason == "no_drift"));
    let mut pair = roots(vec![audio(1, 7, "eng", "en")]);
    pair.0["attachments"] = json!([{"file_name":"x"}]);
    pair.1["streams"]
        .as_array_mut()
        .unwrap()
        .push(json!({"index":10,"codec_type":"attachment","tags":{"title":"Inglés (AAC 2.0)"}}));
    let e = eval(&p, "movies", &pair);
    assert!(reason(&e, "name_collision"));
    assert!(advised(&e).titles.is_empty());
}
#[test]
fn evidence_is_never_created_by_presentation_or_rank() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for tag in ["es", "es-Latn", "es-MX-x-private"] {
        let pair = roots(vec![audio(9, 2, "spa", tag)]);
        let e = eval(&p, "tv", &pair);
        assert!(advised(&e).titles.is_empty());
        assert_eq!(
            advised(&e).coverage["es-419"].audio.state,
            Presence::Indeterminate
        );
    }
    let mut mx = audio(2, 8, "spa", "es-MX");
    let mut lat = titled(audio(5, 6, "spa", "es-419"), "Edition");
    mx.1["tags"]["language"] = json!("es-MX");
    lat.1["tags"]["language"] = json!("es-419");
    let pairs = roots(vec![mx, lat]);
    let e = eval(&p, "kids", &pairs);
    let a = advised(&e);
    assert_eq!(a.coverage["es-419"].audio.uids, [uid(6)]);
    assert_eq!(a.coverage["es-MX"].audio.uids, [uid(8)]);
    assert_eq!(a.audio_ranking, [uid(6), uid(8)]);
    let mut no_layout = audio(1, 7, "eng", "en");
    no_layout
        .1
        .as_object_mut()
        .unwrap()
        .remove("channel_layout");
    let e = eval(&p, "movies", &roots(vec![no_layout]));
    assert!(advised(&e).titles.is_empty());
    assert!(reason(&e, "layout_unverified"));
    let mut contradictory = audio(1, 7, "spa", "es-MX");
    contradictory.1["tags"]["language"] = json!("es-ES");
    let e = eval(&p, "movies", &roots(vec![contradictory]));
    assert!(e.advisory().is_none());
}
#[test]
fn five_legacy_titles_are_not_removal_evidence_and_reviews_are_redacted() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for (name, expected) in [
        ("Director's notes", "role"),
        ("Audio Description", "descriptive_evidence"),
        ("Non-commentary", "negated_role_hint"),
        ("Comentarios", "commentary_evidence"),
        ("Director's Commentary", "commentary_evidence"),
    ] {
        let pair = roots(vec![titled(subtitle(2, 7), name)]);
        let e = eval(&p, "movies", &pair);
        assert!(advised(&e).titles.is_empty());
        assert_eq!(advised(&e).subtitle_ranking, [uid(7)]);
        assert!(
            explain(&e)
                .reviews
                .iter()
                .any(|r| r.reason == expected || r.field == expected)
        );
        assert!(!serde_json::to_string(explain(&e)).unwrap().contains(name));
    }
}
#[test]
fn role_and_range_need_positive_evidence_and_preservation_is_not_proof() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let mut vid = video(2, 7);
    let sub = subtitle(3, 8);
    let e = eval(&p, "movies", &roots(vec![vid.clone(), sub.clone()]));
    assert!(
        explain(&e)
            .rows
            .iter()
            .filter(|r| r.rule.is_some())
            .all(|r| r.predicate == "indeterminate")
    );
    assert!(advised(&e).prefer_preserve.is_empty());
    vid.1["color_transfer"] = json!("smpte2084");
    let e = eval(&p, "movies", &roots(vec![vid, titled(sub.clone(), "Full")]));
    assert_eq!(
        advised(&e)
            .prefer_preserve
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        [uid(7)]
    );
    assert!(reason(&e, "no_output_proof"));
    assert!(
        explain(&e)
            .rows
            .iter()
            .any(|r| r.rule.as_deref() == Some("full_language_only")
                && r.predicate == "true"
                && r.resolution == "vetoed")
    );
    let mut mixed = titled(sub, "Full");
    mixed.0["properties"]["forced_track"] = json!(true);
    mixed.1["disposition"]["forced"] = json!(1);
    let e = eval(&p, "movies", &roots(vec![mixed]));
    assert!(advised(&e).titles.is_empty());
    assert!(
        explain(&e)
            .rows
            .iter()
            .any(|r| r.reads.iter().any(|v| v.quality == "conflicting"))
    );
}
#[test]
fn duplicate_uid_or_stream_missing_in_either_direction_is_terminal() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for pairs in [
        roots(vec![audio(2, 7, "eng", "en"), video(1, 7)]),
        {
            let mut p = roots(vec![audio(2, 7, "eng", "en"), video(1, 9)]);
            p.1["streams"].as_array_mut().unwrap().pop();
            p
        },
        {
            let mut p = roots(vec![audio(2, 7, "eng", "en"), video(1, 9)]);
            p.0["tracks"].as_array_mut().unwrap().pop();
            p
        },
    ] {
        let e = eval(&p, "movies", &pairs);
        assert!(e.advisory().is_none());
        assert_eq!(explain(&e).rows, []);
    }
}
#[test]
fn corroborated_original_is_not_default_or_first_and_dub_is_protected() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let mut original = audio(7, 3, "jpn", "ja");
    original.0["properties"]["flag_original"] = json!(true);
    original.1["disposition"]["original"] = json!(1);
    let mut other = audio(1, 8, "eng", "en");
    other.0["properties"]["flag_original"] = json!(false);
    other.0["properties"]["default_track"] = json!(true);
    other.1["disposition"]["default"] = json!(1);
    let e = eval(&p, "tv", &roots(vec![other.clone(), original.clone()]));
    let a = advised(&e);
    assert_eq!(a.preferred_original, Some(uid(3)));
    assert_eq!(a.audio_ranking, [uid(3), uid(8)]);
    assert!(a.titles.is_empty());
    other.0["properties"]
        .as_object_mut()
        .unwrap()
        .remove("flag_original");
    let e = eval(&p, "tv", &roots(vec![other, original]));
    assert_eq!(advised(&e).preferred_original, None);
}
#[test]
fn outside_list_and_protected_roles_are_reviews_not_exclusions() {
    let config = CONFIG.replace(
        "outside_subtitle_review = []",
        "outside_subtitle_review = ['fr']",
    );
    let p = compile_policy(config.as_bytes()).unwrap();
    let mut sub = subtitle(3, 8);
    sub.0["properties"]["language"] = json!("fra");
    sub.0["properties"]["language_ietf"] = json!("fr");
    sub.1["tags"]["language"] = json!("fra");
    sub.0["properties"]["forced_track"] = json!(true);
    sub.1["disposition"]["forced"] = json!(1);
    let e = eval(&p, "movies", &roots(vec![sub]));
    let a = advised(&e);
    assert!(reason(&e, "outside_preference"));
    assert_eq!(a.coverage["fr"].forced_subtitles.uids, [uid(8)]);
    assert!(a.titles.is_empty());
    assert_eq!(a.subtitle_ranking, [uid(8)]);
}
#[test]
fn distinct_accessibility_bits_require_complete_observations() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for (m, f, title) in [
        ("flag_hearing_impaired", "hearing_impaired", "SDH"),
        (
            "flag_visual_impaired",
            "visual_impaired",
            "Audio Description",
        ),
        ("flag_commentary", "comment", "Comentarios"),
        ("", "captions", "CC"),
    ] {
        let mut sub = titled(subtitle(1, 8), title);
        if !m.is_empty() {
            sub.0["properties"][m] = json!(true);
        }
        sub.1["disposition"][f] = json!(1);
        let e = eval(&p, "tv", &roots(vec![sub.clone()]));
        let a = advised(&e);
        assert_eq!(a.coverage["en"].special_subtitles, [uid(8)]);
        assert!(a.titles.is_empty());
        sub.1["disposition"]
            .as_object_mut()
            .unwrap()
            .remove("descriptions");
        let e = eval(&p, "tv", &roots(vec![sub]));
        assert_eq!(advised(&e).coverage["en"].unknown_role_subtitles, [uid(8)]);
        assert!(reason(&e, "indeterminate_predicate"));
    }
}
#[test]
fn trace_budget_is_charged_after_serialization_without_partial_decisions() {
    let ids: Vec<_> = (0..32).map(|i| format!("r{i:02}")).collect();
    let rules = ids
        .iter()
        .map(|r| {
            rule(
                r,
                "audio",
                1,
                "audio.channels == 2 && audio.codec == 'aac'",
                REVIEW,
            )
        })
        .collect::<String>();
    let small = custom(&ids.iter().map(String::as_str).collect::<Vec<_>>(), &rules);
    let p = compile_policy(small.as_bytes()).unwrap();
    let pairs = roots(
        (0..64)
            .map(|i| {
                titled(
                    audio(i, u64::from(i) + 1, "eng", "en"),
                    &format!("fixture {i}"),
                )
            })
            .collect(),
    );
    let e = eval(&p, "unit", &pairs);
    assert_eq!(
        explain(&e).blocker,
        Some(BlockCode::LimitExceeded(Limit::TraceBytes))
    );
    let plan = planning::plan(&p, "unit", &pairs);
    assert_eq!(
        plan.report().blocker,
        Some(BlockCode::LimitExceeded(Limit::TraceBytes))
    );
    assert!(plan.report().operation.is_none() && plan.desired().is_none());
    assert_eq!(explain(&e).cost.unwrap().evaluations, 2048);
    assert!(e.advisory().is_none());
    assert_eq!(explain(&e).rows, []);
    assert_eq!(
        explain(&e).trace_bytes,
        serde_json::to_vec(explain(&e)).unwrap().len()
    );
}

// Read the predicate itself: a title veto must not conceal a false fact.
fn assert_rule(e: &Evaluation, name: &str, subject: u64, predicate: &str, quality: &str) {
    let row = explain(e)
        .rows
        .iter()
        .find(|r| r.uid == Some(uid(subject)) && r.rule.as_deref() == Some(name))
        .unwrap();
    assert_eq!(row.predicate, predicate);
    assert_eq!(row.reads[0].quality, quality);
}
#[test]
fn b5_incidental_words_do_not_establish_a_full_track() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for name in ["Full Metal Jacket", "", "Full"] {
        let e = eval(&p, "movies", &roots(vec![titled(subtitle(2, 71), name)]));
        let a = advised(&e);
        let full = &a.coverage["en"].full_subtitles;
        if name == "Full" {
            assert_rule(&e, "full_language_only", 71, "true", "known");
            assert_eq!(full.state, Presence::Observed);
            assert_eq!(full.uids, [uid(71)]);
        } else {
            assert_rule(&e, "full_language_only", 71, "indeterminate", "missing");
            assert_eq!(full.state, Presence::Indeterminate);
            assert_eq!(a.coverage["en"].unknown_role_subtitles, [uid(71)]);
        }
        assert!(a.titles.is_empty());
    }
}
#[test]
fn signs_songs_requires_a_complete_declaration_from_both_readers() {
    let p = compile_policy(
        custom(
            &["role"],
            &rule(
                "role",
                "subtitle",
                1,
                "subtitle.role == 'signs_songs'",
                REVIEW,
            ),
        )
        .as_bytes(),
    )
    .unwrap();
    for (name, paired, known) in [
        ("Signs & Songs", true, true),
        ("Signs & Songs", false, false),
        ("Songs of the sea", true, false),
        ("Signs of Life", true, false),
    ] {
        let mut sub = titled(subtitle(2, 71), name);
        if !paired {
            sub.1["tags"].as_object_mut().unwrap().remove("title");
        }
        let e = eval(&p, "unit", &roots(vec![sub]));
        let a = advised(&e);
        if known {
            assert_rule(&e, "role", 71, "true", "known");
            assert_eq!(a.coverage["en"].special_subtitles, [uid(71)]);
        } else {
            assert_rule(&e, "role", 71, "indeterminate", "missing");
            assert_eq!(a.coverage["en"].unknown_role_subtitles, [uid(71)]);
        }
        assert!(a.titles.is_empty());
    }
}
#[test]
fn b5_original_and_dub_are_not_an_unambiguous_preference() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let mut orig = audio(4, 71, "jpn", "ja");
    orig.0["properties"]["flag_original"] = json!(true);
    orig.1["disposition"]["original"] = json!(1);
    orig.1["disposition"]["dub"] = json!(1);
    let mut other = audio(1, 23, "eng", "en");
    other.0["properties"]["flag_original"] = json!(false);
    let pair = roots(vec![other.clone(), orig.clone()]);
    let e = eval(&p, "movies", &pair);
    assert_eq!(advised(&e).preferred_original, None);
    assert_eq!(advised(&e).audio_ranking, [uid(23), uid(71)]);
    let p = compile_policy(
        custom(
            &["orig"],
            &rule("orig", "audio", 2, "audio.original", STYLE),
        )
        .as_bytes(),
    )
    .unwrap();
    let e = eval(&p, "unit", &pair);
    assert_rule(&e, "orig", 71, "indeterminate", "conflicting");
    orig.1["disposition"]["dub"] = json!(0);
    let e = eval(&p, "unit", &roots(vec![other, orig]));
    assert_rule(&e, "orig", 71, "true", "known");
    assert_eq!(advised(&e).preferred_original, Some(uid(71)));
    assert_eq!(advised(&e).audio_ranking, [uid(71), uid(23)]);
}
// Use two retained tracks so a false promotion is visible in the ranking.
fn originality_pair(candidate: (Value, Value)) -> (Value, Value) {
    let mut other = audio(1, 50, "eng", "en");
    other.0["properties"]["flag_original"] = json!(false);
    roots(vec![candidate, other])
}
fn originality_policy() -> CompiledPolicy {
    compile_policy(
        custom(
            &["orig"],
            &rule("orig", "audio", 2, "audio.original", STYLE),
        )
        .as_bytes(),
    )
    .unwrap()
}
#[test]
fn recheck_original_explicit_negation() {
    let p = originality_policy();
    let published = compile_policy(CONFIG.as_bytes()).unwrap();
    for (mkv_title, ff_title, opposed) in [
        (Some("Not original"), Some("Not original"), true),
        (Some("no ORIGINAL"), None, true),
        (None, Some("NON-original"), true),
        (
            Some("Sin Original / Non-commentary"),
            Some("Sin Original / Non-commentary"),
            true,
        ),
        (Some("Original"), Some("Original"), false),
        (Some("Non-commentary"), Some("Non-commentary"), false),
    ] {
        let mut candidate = audio(8, 92, "jpn", "ja");
        candidate.0["properties"]["flag_original"] = json!(true);
        candidate.1["disposition"]["original"] = json!(1);
        if let Some(name) = mkv_title {
            candidate.0["properties"]["track_name"] = json!(name);
        }
        if let Some(name) = ff_title {
            candidate.1["tags"]["title"] = json!(name);
        }
        let pair = originality_pair(candidate);
        let e = eval(&p, "unit", &pair);
        let movies = eval(&published, "movies", &pair);
        if opposed {
            assert_rule(&e, "orig", 92, "indeterminate", "conflicting");
            assert!(reason(&e, "negated_role_hint"));
        } else {
            assert_rule(&e, "orig", 92, "true", "known");
        }
        for a in [advised(&e), advised(&movies)] {
            assert_eq!(a.preferred_original, (!opposed).then(|| uid(92)));
            let rank = if opposed {
                [uid(50), uid(92)]
            } else {
                [uid(92), uid(50)]
            };
            assert_eq!(a.audio_ranking, rank);
            assert!(!a.titles.contains_key(&uid(92)));
        }
    }
}
#[test]
fn negated_original_is_never_an_independent_negative_bit() {
    let p = originality_policy();
    for (mk, ff, truth, quality) in [
        (None, None, "indeterminate", "missing"),
        (Some(false), None, "indeterminate", "missing"),
        (None, Some(0), "indeterminate", "missing"),
        (Some(true), None, "indeterminate", "conflicting"),
        (None, Some(1), "indeterminate", "conflicting"),
        (Some(false), Some(0), "false", "known"),
    ] {
        let mut candidate = titled(audio(8, 92, "jpn", "ja"), "not original");
        if let Some(bit) = mk {
            candidate.0["properties"]["flag_original"] = json!(bit);
        }
        if let Some(bit) = ff {
            candidate.1["disposition"]["original"] = json!(bit);
        } else {
            candidate.1["disposition"]
                .as_object_mut()
                .unwrap()
                .remove("original");
        }
        let e = eval(&p, "unit", &originality_pair(candidate));
        assert_rule(&e, "orig", 92, truth, quality);
        assert_eq!(advised(&e).preferred_original, None);
        assert_eq!(advised(&e).audio_ranking, [uid(50), uid(92)]);
    }
}
#[test]
fn b5_known_bare_spanish_is_not_a_missing_language() {
    // A configured base label still cannot relax the region/title gate.
    let config = custom(
        &["only"],
        &rule("only", "audio", 2, "audio.language == 'es'", STYLE),
    )
    .replace("[naming.languages]", "[naming.languages]\nes = 'Base'");
    let p = compile_policy(config.as_bytes()).unwrap();
    let e = eval(&p, "unit", &roots(vec![audio(2, 71, "spa", "es")]));
    let a = advised(&e);
    assert_rule(&e, "only", 71, "true", "known");
    assert!(reason(&e, "region_unconfirmed"));
    assert_eq!(a.coverage["es"].audio.state, Presence::Observed);
    assert_eq!(a.coverage["es"].audio.uids, [uid(71)]);
    assert!(a.titles.is_empty());
    assert_eq!(a.coverage["es-419"].audio.state, Presence::Indeterminate);
    for tag in ["es-Latn", "es-MX-x-private"] {
        let e = eval(&p, "unit", &roots(vec![audio(2, 71, "spa", tag)]));
        assert_rule(&e, "only", 71, "indeterminate", "missing");
        assert!(!advised(&e).coverage.contains_key("es"));
    }
    let mut lone = audio(2, 71, "spa", "es");
    lone.1["tags"].as_object_mut().unwrap().remove("language");
    let e = eval(&p, "unit", &roots(vec![lone]));
    assert_rule(&e, "only", 71, "indeterminate", "missing");
    assert!(!advised(&e).coverage.contains_key("es"));
}
#[test]
fn b5_positive_subtitle_examples_are_styles_not_reachable_proposals() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for (name, m, f) in [
        ("", "forced_track", "forced"),
        ("", "flag_hearing_impaired", "hearing_impaired"),
        ("Full", "", ""),
    ] {
        let mut sub = subtitle(2, 71);
        if m.is_empty() {
            sub = titled(sub, name);
        } else {
            sub.0["properties"][m] = json!(true);
            sub.1["disposition"][f] = json!(1);
        }
        let e = eval(&p, "movies", &roots(vec![sub]));
        let a = advised(&e);
        assert!(reason(&e, "protected_title"));
        assert!(a.titles.is_empty());
    }
}
#[test]
fn b5_classic_plain_technical_title_migration() {
    let config = CONFIG.replace("Inglés", "UserLabel").replace(
        "[naming.languages]",
        "[naming.languages]\nen-GB = 'British'",
    );
    let p = compile_policy(config.as_bytes()).unwrap();
    for (name, expected) in [
        ("Director edition", false),
        ("en / AAC / Stereo", true),
        ("English / AAC / Stereo", true),
        ("English", false),
        ("English / AC3 / Stereo", false),
        ("English / AAC / Mono", false),
        ("English / AAC / Stereo edition", false),
        ("UserLabel / AAC / Stereo", false),
    ] {
        let e = eval(
            &p,
            "movies",
            &roots(vec![titled(audio(4, 71, "eng", "en"), name)]),
        );
        let a = advised(&e);
        assert_eq!(
            a.titles.get(&uid(71)).map(String::as_str),
            expected.then_some("UserLabel (AAC 2.0)"),
            "{name}"
        );
        if !expected {
            assert!(reason(&e, "protected_title"));
        }
    }
    for key in ["channel_layout", "audio_channels", "title", "language_ietf"] {
        let mut pair = titled(audio(4, 71, "eng", "en"), "English / AAC / Stereo");
        match key {
            "channel_layout" => {
                pair.1.as_object_mut().unwrap().remove(key);
            }
            "audio_channels" => {
                pair.0["properties"].as_object_mut().unwrap().remove(key);
            }
            "title" => {
                pair.1["tags"].as_object_mut().unwrap().remove(key);
            }
            _ => {
                pair.0["properties"][key] = json!("en-GB");
            }
        }
        let e = eval(&p, "movies", &roots(vec![pair]));
        assert!(advised(&e).titles.is_empty(), "{key}");
    }
}
