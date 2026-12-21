use std::{collections::BTreeMap, num::NonZeroU64};

use super::*;
use crate::{
    media::model::TrackUid,
    policy::{ErrorCode, StructureError, TemplateId, resolve_document},
};
use Fact::{Conflicting, Corroborated, Missing};
use TitleDecision::{Proposed, Review, Unchanged};

const ROOT: &str = "policy_version=1\n[libraries]\n[profiles]\n";
const LABELS: &str = "[naming.languages]\nen='Inglés'\nes='Español'\nes-MX='Español Latino'\n[naming.codecs]\naac='AAC'\n[naming.roles]\nfull='Completo'\n";
const STYLES: &str = "[templates.parens]\nscope='audio'\ntext='{language} ({codec} {layout})'\n[templates.dots]\nscope='audio'\ntext='{language} • {codec} • {layout}'\n[templates.lang]\nscope='audio'\ntext='{language}'\n[templates.sub]\nscope='subtitle'\ntext='{language}: {role}'\n";

fn compiled(defs: &str, labels: &str) -> Result<CompiledTemplates, StructureError> {
    compile_templates(&resolve_document(
        format!("{ROOT}{defs}{labels}").as_bytes(),
    )?)
}
fn audio_template(text: &str) -> String {
    format!("[templates.style]\nscope='audio'\ntext='{text}'\n")
}
fn id(name: &str) -> TemplateId {
    name.to_owned().try_into().unwrap()
}
fn tag(key: &str) -> Tag {
    key.to_owned().try_into().unwrap()
}
fn uid(n: u64) -> TrackUid {
    TrackUid(NonZeroU64::new(n).unwrap())
}
fn audio(language: &Tag) -> TitleFacts<'_> {
    TitleFacts::Audio {
        language: Corroborated(language),
        codec: Corroborated(CodecKey::from_key("aac").unwrap()),
        layout: Corroborated(AudioLayout::Stereo),
    }
}
fn one(
    compiled: &CompiledTemplates,
    name: &str,
    facts: TitleFacts<'_>,
    gate: TitleGate<'_>,
) -> TitleDecision {
    let style = id(name);
    let requests = BTreeMap::from([(
        uid(1),
        TitleRequest {
            template: &style,
            facts,
            gate,
        },
    )]);
    compiled
        .propose_titles(&requests, &[])
        .unwrap()
        .remove(&uid(1))
        .unwrap()
}
fn empty() -> TitleGate<'static> {
    TitleGate::Eligible { current: "" }
}

#[test]
fn rejects_unused_bad_templates_no_literal_language_or_expressions() {
    for invalid in [
        "",
        "{codec}",
        "{language}{language}",
        "{language}{layout}{layout}",
        "{language}{role}",
        "{language}{track.uid}",
        "${language}",
        "{language:>4}",
        "{{language}}",
        "{{{language}}",
        "{language}}",
        "{language}{",
        "{language}{if(x)}",
        "{language} Atmos",
        "{language}\\",
        "{language}\u{202e}",
        "{language}\t",
        "{language} ",
    ] {
        let err = compiled(&format!("{STYLES}{}", audio_template(invalid)), "").unwrap_err();
        assert_eq!(
            (err.code, err.location.as_str()),
            (ErrorCode::InvalidDocument, "templates.style.text"),
            "{invalid:?}"
        );
    }
    let bad_sub = "[templates.sub]\nscope='subtitle'\ntext='{language}{codec}'\n";
    assert_eq!(
        compiled(bad_sub, "").unwrap_err().code,
        ErrorCode::InvalidDocument
    );
}

#[test]
fn escapes_punctuation_and_segment_byte_limits_are_exact() {
    let en = tag("en");
    let style = compiled(&audio_template("{{{language}}} ( ) / - • · : ,"), LABELS).unwrap();
    assert_eq!(
        one(&style, "style", audio(&en), empty()),
        Proposed("{Inglés} ( ) / - • · : ,".into())
    );
    for (count, limit) in [(15, false), (16, true)] {
        let text = format!("{}{l}", "{{".repeat(count), l = "{language}");
        let result = compiled(&audio_template(&text), "");
        if limit {
            assert_eq!(result.unwrap_err().code, ErrorCode::LimitExceeded);
        } else {
            result.unwrap();
        }
    }
    let exactly = format!("{}{{language}}", ":".repeat(118));
    assert_eq!(exactly.len(), 128);
    compiled(&audio_template(&exactly), "").unwrap();
    assert_eq!(
        compiled(&audio_template(&(exactly + ":")), "")
            .unwrap_err()
            .code,
        ErrorCode::LimitExceeded
    );
}

#[test]
fn two_styles_present_the_same_observation_and_never_fill_missing_layout() {
    let compiled = compiled(STYLES, LABELS).unwrap();
    let en = tag("en");
    assert_eq!(
        one(&compiled, "parens", audio(&en), empty()),
        Proposed("Inglés (AAC 2.0)".into())
    );
    assert_eq!(
        one(&compiled, "dots", audio(&en), empty()),
        Proposed("Inglés • AAC • 2.0".into())
    );
    let no_layout = TitleFacts::Audio {
        language: Corroborated(&en),
        codec: Corroborated(CodecKey::from_key("aac").unwrap()),
        layout: Missing,
    };
    for style in ["parens", "dots"] {
        assert_eq!(
            one(&compiled, style, no_layout, empty()),
            Review(ReviewReason::MissingFact(Slot::Layout))
        );
    }
    let no_format = TitleFacts::Audio {
        language: Corroborated(&en),
        codec: Conflicting,
        layout: Missing,
    };
    assert_eq!(
        one(&compiled, "parens", no_format, empty()),
        Review(ReviewReason::ConflictingFact(Slot::Codec))
    );
    assert_eq!(
        one(&compiled, "lang", no_format, empty()),
        Proposed("Inglés".into())
    );
}

#[test]
fn exact_document_labels_only_no_regional_codec_or_role_fallback() {
    let styles = compiled(STYLES, LABELS).unwrap();
    assert_eq!(
        one(&styles, "lang", audio(&tag("es-419")), empty()),
        Review(ReviewReason::MissingLabel(Slot::Language))
    );
    assert_eq!(
        one(&styles, "lang", audio(&tag("es-MX")), empty()),
        Proposed("Español Latino".into())
    );
    let en = tag("en");
    let facts = TitleFacts::Audio {
        language: Corroborated(&en),
        codec: Corroborated(CodecKey::from_key("flac").unwrap()),
        layout: Corroborated(AudioLayout::Mono),
    };
    assert_eq!(
        one(&styles, "dots", facts, empty()),
        Review(ReviewReason::MissingLabel(Slot::Codec))
    );
    let sub = |role| TitleFacts::Subtitle {
        language: Corroborated(&en),
        role,
    };
    assert_eq!(
        one(&styles, "sub", sub(Conflicting), empty()),
        Review(ReviewReason::ConflictingFact(Slot::Role))
    );
    assert_eq!(
        one(
            &styles,
            "sub",
            sub(Corroborated(RoleKey::from_key("forced").unwrap())),
            empty()
        ),
        Review(ReviewReason::MissingLabel(Slot::Role))
    );
    assert_eq!(
        one(
            &styles,
            "sub",
            sub(Corroborated(RoleKey::from_key("full").unwrap())),
            empty()
        ),
        Proposed("Inglés: Completo".into())
    );
    let custom = compiled(STYLES, "[naming.languages]\nen='English'\n").unwrap();
    assert_eq!(
        one(&custom, "lang", audio(&en), empty()),
        Proposed("English".into())
    );
    let no_labels = compiled(STYLES, "").unwrap();
    assert_eq!(
        one(&no_labels, "lang", audio(&en), empty()),
        Review(ReviewReason::MissingLabel(Slot::Language))
    );
    assert_eq!(CodecKey::from_key("AAC"), None);
    assert_eq!(RoleKey::from_key("Completo"), None);
}

#[test]
fn protected_or_uncertain_never_propose_and_current_nfc_is_not_drift() {
    let styles = compiled(STYLES, LABELS).unwrap();
    let en = tag("en");
    for (gate, reason) in [
        (TitleGate::Protected, ReviewReason::ProtectedTitle),
        (TitleGate::Uncertain, ReviewReason::UncertainTitle),
    ] {
        assert_eq!(one(&styles, "lang", audio(&en), gate), Review(reason));
    }
    for current in ["Inglés", "Ingle\u{301}s"] {
        assert_eq!(
            one(&styles, "lang", audio(&en), TitleGate::Eligible { current }),
            Unchanged
        );
    }
}

#[test]
fn no_selected_style_is_not_a_fallback_and_an_unrequested_track_still_owns_its_name() {
    let styles = compiled(STYLES, LABELS).unwrap();
    let occupied = [Incumbent {
        owner: Some(uid(2)),
        title: "Inglés",
    }];
    assert!(
        styles
            .propose_titles(&BTreeMap::new(), &occupied)
            .unwrap()
            .is_empty()
    );
    let style = id("lang");
    let en = tag("en");
    let req = TitleRequest {
        template: &style,
        facts: audio(&en),
        gate: empty(),
    };
    let one_track = BTreeMap::from([(uid(1), req)]);
    assert_eq!(
        styles.propose_titles(&one_track, &occupied).unwrap()[&uid(1)],
        Review(ReviewReason::NameCollision)
    );
    let no_tag = TitleFacts::Audio {
        language: Missing,
        codec: Corroborated(CodecKey::from_key("aac").unwrap()),
        layout: Corroborated(AudioLayout::Stereo),
    };
    assert_eq!(
        one(&styles, "lang", no_tag, empty()),
        Review(ReviewReason::MissingFact(Slot::Language))
    );
}

#[test]
fn normalize_before_output_byte_limit_no_trimming_or_truncation() {
    // Decomposed Hangul letters are valid label alphanumerics. NFC reduces 6 bytes to 3.
    let labels = format!(
        "[naming.languages]\nen='{}'\n",
        "\u{1100}\u{1161}".repeat(8)
    );
    for (spaces, excessive) in [(104, false), (105, true)] {
        let pad = " ".repeat(spaces);
        let styles = compiled(&audio_template(&format!("{{language}}{pad}")), &labels).unwrap();
        let expected = if excessive {
            Review(ReviewReason::InvalidOutput)
        } else {
            Proposed(format!("{}{pad}", "가".repeat(8)))
        };
        assert_eq!(one(&styles, "style", audio(&tag("en")), empty()), expected);
    }
}

#[test]
fn duplicate_proposals_and_unattributed_auxiliary_or_same_uid_reservations() {
    let styles = compiled(STYLES, LABELS).unwrap();
    let style = id("lang");
    let en = tag("en");
    let req = TitleRequest {
        template: &style,
        facts: audio(&en),
        gate: empty(),
    };
    let current = "  INGLE\u{301}S  ";
    let single = BTreeMap::from([(
        uid(1),
        TitleRequest {
            gate: TitleGate::Eligible { current },
            ..req
        },
    )]);
    let pair = BTreeMap::from([(uid(1), req), (uid(2), req)]);
    let collision = Review(ReviewReason::NameCollision);
    assert!(
        styles
            .propose_titles(&pair, &[])
            .unwrap()
            .values()
            .all(|d| *d == collision)
    );
    let existing = |owner| Incumbent {
        owner,
        title: current,
    };
    for owner in [None, Some(uid(2))] {
        let incumbents = [existing(Some(uid(1))), existing(owner)];
        assert_eq!(
            styles.propose_titles(&single, &incumbents).unwrap()[&uid(1)],
            collision
        );
        assert_eq!(
            styles
                .propose_titles(&single, &[incumbents[1], incumbents[0]])
                .unwrap()[&uid(1)],
            collision
        );
    }
    assert_eq!(
        styles
            .propose_titles(&single, &[existing(Some(uid(1))); 2])
            .unwrap()[&uid(1)],
        Proposed("Inglés".into())
    );
}

#[test]
fn chains_do_not_vacate_contested_names_unrelated_candidate_survives() {
    let styles = compiled(STYLES, LABELS).unwrap();
    let style = id("lang");
    let en = tag("en");
    let es = tag("es");
    let mx = tag("es-MX");
    let req = |lang, current| TitleRequest {
        template: &style,
        facts: audio(lang),
        gate: TitleGate::Eligible { current },
    };
    let requests = BTreeMap::from([
        (uid(1), req(&en, "")),
        (uid(2), req(&es, "Inglés")),
        (uid(3), req(&mx, "")),
    ]);
    let decisions = styles.propose_titles(&requests, &[]).unwrap();
    assert_eq!(decisions[&uid(1)], Review(ReviewReason::NameCollision));
    assert_eq!(decisions[&uid(2)], Review(ReviewReason::NameCollision));
    assert_eq!(decisions[&uid(3)], Proposed("Español Latino".into()));
}

#[test]
fn wrong_snapshot_selection_or_scope_is_a_batch_error_even_for_protected_uid() {
    let styles = compiled(STYLES, LABELS).unwrap();
    let en = tag("en");
    let lang = id("lang");
    for (selected, err) in [
        (id("absent"), BatchError::UnknownTemplate),
        (id("sub"), BatchError::ScopeMismatch),
    ] {
        let req = TitleRequest {
            template: &lang,
            facts: audio(&en),
            gate: empty(),
        };
        let requests = BTreeMap::from([
            (uid(1), req),
            (
                uid(2),
                TitleRequest {
                    template: &selected,
                    gate: TitleGate::Protected,
                    ..req
                },
            ),
        ]);
        assert_eq!(styles.propose_titles(&requests, &[]), Err(err));
    }
}
