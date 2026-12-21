//! Inspect the shipped policy via the public structural API. No CEL evaluation or rendering.
use apsis_engine::policy::{
    LibraryId, ProfileId, ResolvedDocument, ResolvedProfile, RuleDef, RuleId, Sourced,
    SubtitleAction, Tag, TemplateId, TitleScope, VideoAction, resolve_document,
};

const EXAMPLE: &[u8] = include_bytes!("../../../examples/unmanic/apsis.toml");
const LIBRARIES: [&str; 5] = ["movies", "tv", "anime", "kids", "documentaries"];
const BASE_ORDER: &[&str] = &["es-ES", "en", "es-419", "es-MX"];

fn document() -> ResolvedDocument {
    resolve_document(EXAMPLE).expect("the shipped policy must resolve structurally")
}

fn profile<'a>(doc: &'a ResolvedDocument, name: &str) -> &'a ResolvedProfile {
    doc.for_library(&LibraryId::try_from(name.to_owned()).unwrap())
        .expect("explicit library mapping")
}

fn origin<T>(field: &Sourced<T>) -> Option<&str> {
    field.origin.as_ref().map(ProfileId::as_str)
}

fn tags(field: &Sourced<Vec<Tag>>) -> Vec<&str> {
    field.value.iter().map(Tag::as_str).collect()
}

#[test]
fn five_explicit_library_selections_have_no_fallback() {
    let doc = document();
    assert_eq!(doc.libraries().len(), LIBRARIES.len());
    for id in LIBRARIES {
        assert_eq!(doc.libraries()[id].as_str(), id);
        let lineage: Vec<_> = profile(&doc, id)
            .lineage
            .iter()
            .map(ProfileId::as_str)
            .collect();
        if id == "kids" {
            assert_eq!(lineage, ["base", "tv", "kids"]);
        } else {
            assert_eq!(lineage, ["base", id]);
        }
    }
    for id in ["base", "unmapped"] {
        assert!(
            doc.for_library(&LibraryId::try_from(id.to_owned()).unwrap())
                .is_none()
        );
    }
}

#[test]
fn anime_overrides_language_order_but_not_original_preference_or_coverage() {
    let doc = document();
    for id in LIBRARIES {
        let p = profile(&doc, id);
        if id == "anime" {
            assert_eq!(
                tags(&p.audio_order),
                ["ja", "es-ES", "en", "es-419", "es-MX"]
            );
            assert_eq!(
                tags(&p.subtitle_order),
                ["es-ES", "en", "ja", "es-419", "es-MX"]
            );
            assert_eq!(origin(&p.audio_order), Some("anime"));
            assert_eq!(origin(&p.subtitle_order), Some("anime"));
        } else {
            assert_eq!(tags(&p.audio_order), BASE_ORDER);
            assert_eq!(tags(&p.subtitle_order), BASE_ORDER);
            assert_eq!(origin(&p.audio_order), Some("base"));
            assert_eq!(origin(&p.subtitle_order), Some("base"));
        }
        assert!(p.prefer_original_audio.value);
        assert_eq!(origin(&p.prefer_original_audio), Some("base"));
        assert_eq!(tags(&p.coverage_variants), ["es-ES", "es-419", "es-MX"]);
        assert_eq!(origin(&p.coverage_variants), Some("base"));
    }
}

#[test]
fn all_libraries_share_titles_without_container_review_or_codec_exceptions() {
    let doc = document();
    assert_eq!(doc.rules().len(), 2);
    let RuleDef::Video(hdr) = &doc.rules()["hdr"] else {
        panic!("expected a video rule")
    };
    assert_eq!(hdr.action, VideoAction::PreferPreserve {});
    for id in LIBRARIES {
        let p = profile(&doc, id);
        assert_eq!(p.outside_subtitle_review.value, []);
        assert_eq!(origin(&p.outside_subtitle_review), Some("base"));
        assert_eq!(
            p.rules.value.iter().map(RuleId::as_str).collect::<Vec<_>>(),
            ["hdr", "full_language_only"]
        );
        assert_eq!(origin(&p.rules), Some("base"));
        assert_eq!(
            p.audio_title.value.as_ref().map(TemplateId::as_str),
            Some("audio_parens")
        );
        assert_eq!(origin(&p.audio_title), Some("base"));
        assert_eq!(
            p.subtitle_title.value.as_ref().map(TemplateId::as_str),
            Some("sub_role")
        );
        assert_eq!(origin(&p.subtitle_title), Some("base"));
    }
    let audio = &doc.templates()["audio_parens"];
    assert_eq!(
        (audio.scope, audio.text.as_str()),
        (TitleScope::Audio, "{language} ({codec} {layout})")
    );
}

#[test]
fn role_label_is_required_unless_the_rule_selects_full_explicitly() {
    let doc = document();
    let scoped = &doc.templates()["sub_role"];
    assert_eq!(
        (scoped.scope, scoped.text.as_str()),
        (TitleScope::Subtitle, "{language} ({role})")
    );
    for (role, label) in [
        ("forced", "Forzados"),
        ("sdh", "SDH"),
        ("closed_captions", "CC"),
    ] {
        assert_eq!(doc.naming().roles[role], label);
    }
    let RuleDef::Subtitle(rule) = &doc.rules()["full_language_only"] else {
        panic!("expected a subtitle rule")
    };
    // Pin the declared condition, not any execution semantics for missing or conflicting facts.
    assert_eq!(rule.when, "subtitle.role == 'full'");
    let SubtitleAction::UseTitle { template } = &rule.action else {
        panic!("expected a style selection")
    };
    let full = &doc.templates()[template];
    assert_eq!(
        (full.scope, full.text.as_str()),
        (TitleScope::Subtitle, "{language}")
    );
}

#[test]
fn display_labels_do_not_merge_exact_tags_or_invent_regions() {
    let doc = document();
    let naming = doc.naming();
    for (id, label) in [
        ("es-ES", "Español"),
        ("es-419", "Español Latino"),
        ("es-MX", "Español Latino"),
        ("en", "Inglés"),
        ("ja", "Japonés"),
    ] {
        let key = Tag::try_from(id.to_owned()).unwrap();
        assert_eq!(key.as_str(), id);
        assert_eq!(naming.languages[&key], label);
    }
    let spa = Tag::try_from("spa".to_owned()).unwrap();
    assert_eq!(spa.as_str(), "es");
    assert!(!naming.languages.contains_key(&spa));
    assert_eq!(naming.codecs["aac"], "AAC");
}
