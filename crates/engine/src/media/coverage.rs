//! Advisory coverage of *declared metadata*, not dialogue, cue coverage or equivalence.
//! Consume the language and policy reports generated for the inventory in this query.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    bindings::Bindings,
    model::{
        Advice, Decision, EvidenceState, Inventory, LanguageReport, PolicyReport, PolicyResult,
        Role, SourceIdentity, TrackKind, TrackLanguage, TrackUid,
    },
    policy::{Protection, outside_profile, protection},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Observed,
    #[default]
    NotObserved,
    Indeterminate,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub state: Presence,
    pub uids: Vec<TrackUid>,
}

impl Observation {
    fn finish(&mut self, uncertain: bool) {
        self.state = if !self.uids.is_empty() {
            Presence::Observed
        } else if uncertain {
            Presence::Indeterminate
        } else {
            Presence::NotObserved
        };
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantCoverage {
    /// All labelled audio, including commentary; not necessarily a primary dub.
    pub audio: Observation,
    /// Explicit, consistent full / forced labels without a competing special role.
    pub full_subtitles: Observation,
    pub forced_subtitles: Observation,
    /// Special role labels or a policy protection without a named role. Read
    /// the original language and policy rows for the distinct pieces of evidence.
    pub special_subtitles: Vec<TrackUid>,
    pub unknown_role_subtitles: Vec<TrackUid>,
}

impl VariantCoverage {
    pub(crate) fn finish(
        &mut self,
        unresolved_audio: &[TrackUid],
        unresolved_subtitles: &[TrackUid],
    ) {
        self.audio.finish(!unresolved_audio.is_empty());
        let uncertain_role = !unresolved_subtitles.is_empty()
            || !self.unknown_role_subtitles.is_empty()
            || !self.special_subtitles.is_empty();
        self.full_subtitles.finish(uncertain_role);
        self.forced_subtitles.finish(uncertain_role);
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    Audio,
    FullSubtitle,
}

/// One group, not a Cartesian product of possible pairs. Within each exact
/// variant or across variants these tracks may merit comparison by a human.
/// No preferred track, proof of duplication, exclusion, or executable selector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewGroup {
    pub kind: ReviewKind,
    pub language: String,
    pub by_variant: BTreeMap<String, Vec<TrackUid>>,
}

/// Disjoint counts of reviewed subtitles whose declared base language is
/// outside this library's profile. Neither bucket asserts ordinary text,
/// redundancy or a replacement.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideProfileReviews {
    /// A language observation only. Flags may be missing, titles meaningful,
    /// and subtitles styled or image-based; this is not a removal candidate.
    pub language_only: u64,
    /// The same observation with an explicit policy protection (e.g. forced).
    pub protected: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageBlocker {
    SourceMismatch,
    UpstreamBlocked,
    IncompleteJoin,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CoverageResult {
    Blocked {
        reason: CoverageBlocker,
    },
    Advisory {
        /// Exact declared base-region, not a fallback hierarchy. In particular
        /// es-MX does not attest a literal es-419 declaration (nor vice versa).
        by_declared_variant: BTreeMap<String, VariantCoverage>,
        /// UIDs that might affect Spanish coverage; kept once, not repeated in
        /// every variant. Includes contradictory evidence and unqualified `spa`.
        unresolved_audio: Vec<TrackUid>,
        unresolved_subtitles: Vec<TrackUid>,
        review_groups: Vec<ReviewGroup>,
        /// Omitted if empty (or on older reports). Never an action counter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outside_profile_subtitle_reviews: Option<OutsideProfileReviews>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageReport {
    pub source: SourceIdentity,
    pub result: CoverageResult,
}

/// Summarize existing observations, never reinterpret a raw title, flag or ISO tag.
/// A blocked report offers neither partial negatives nor comparison groups.
#[must_use]
pub fn analyze_coverage(
    inventory: &Inventory,
    labels: &LanguageReport,
    policy: &PolicyReport,
) -> CoverageReport {
    CoverageReport {
        source: inventory.source.clone(),
        result: summarize(inventory, labels, policy)
            .unwrap_or_else(|reason| CoverageResult::Blocked { reason }),
    }
}

// Project the existing labels; never manufacture a role from a missing flag.
fn observe(
    uid: TrackUid,
    lang: &TrackLanguage,
    decision: &Decision,
    audio: bool,
    protection: Protection,
    spanish: Option<&mut VariantCoverage>,
) -> Option<ReviewKind> {
    let roles = || lang.title_roles.iter().chain(&lang.flag_roles).copied();
    let full = roles().any(|r| r == Role::Full);
    let protected = protection != Protection::None;
    let plain_full = full && !protected;
    if let Some(v) = spanish {
        let uids = if audio {
            &mut v.audio.uids
        } else if plain_full {
            &mut v.full_subtitles.uids
        } else if protection == Protection::ForcedOnly && !full {
            &mut v.forced_subtitles.uids
        } else if protected {
            &mut v.special_subtitles
        } else {
            &mut v.unknown_role_subtitles
        };
        uids.push(uid);
    }
    // A name collision is a reason for comparison, never to choose a winner.
    // Never present a protected track or an exclusion as a duplicate candidate.
    let comparable = matches!(&decision.advice, Advice::Keep { .. })
        || (matches!(&decision.advice, Advice::Review) && decision.reasons == ["name_collision"]);
    if !comparable || protected {
        None
    } else if audio {
        Some(ReviewKind::Audio)
    } else {
        plain_full.then_some(ReviewKind::FullSubtitle)
    }
}

fn summarize(
    inventory: &Inventory,
    labels: &LanguageReport,
    policy: &PolicyReport,
) -> Result<CoverageResult, CoverageBlocker> {
    if inventory.source != labels.source || inventory.source != policy.source {
        return Err(CoverageBlocker::SourceMismatch);
    }
    let PolicyResult::Advisory { by_uid: decisions } = &policy.result else {
        return Err(CoverageBlocker::UpstreamBlocked);
    };
    if !inventory.blockers.is_empty() || !labels.blockers.is_empty() {
        return Err(CoverageBlocker::UpstreamBlocked);
    }
    let mut blockers = vec![];
    let bindings = Bindings::new(inventory, &mut blockers);
    if !blockers.is_empty() {
        return Err(CoverageBlocker::IncompleteJoin);
    }

    let mut by_declared_variant = BTreeMap::from([
        ("es-ES".to_owned(), VariantCoverage::default()),
        ("es-419".to_owned(), VariantCoverage::default()),
    ]);
    let mut unresolved_audio = Vec::new();
    let mut unresolved_subtitles = Vec::new();
    let mut groups = BTreeMap::<(ReviewKind, &str), BTreeMap<String, Vec<TrackUid>>>::new();
    let mut outside_reviews = None;
    let mut rows = 0;
    // Bindings iterates by UID, so both group order and member order are stable.
    for (uid, stream) in bindings.streams {
        let audio = match stream.kind {
            TrackKind::Audio => true,
            TrackKind::Subtitle => false,
            _ => continue,
        };
        let lang = labels
            .by_uid
            .get(&uid)
            .ok_or(CoverageBlocker::IncompleteJoin)?;
        let decision = decisions.get(&uid).ok_or(CoverageBlocker::IncompleteJoin)?;
        rows += 1;
        let base = lang
            .language
            .as_deref()
            .filter(|_| lang.state == EvidenceState::Consistent);
        let Some(base) = base.filter(|b| *b != "es" || lang.region.is_some()) else {
            if audio {
                unresolved_audio.push(uid);
            } else {
                unresolved_subtitles.push(uid);
            }
            continue;
        };
        let variant = match &lang.region {
            Some(r) => format!("{base}-{r}"),
            None => base.to_owned(),
        };
        let spanish =
            (base == "es").then(|| by_declared_variant.entry(variant.clone()).or_default());
        let track = &inventory.tracks[bindings.tracks[&uid].expect("unique binding")];
        let protection = protection(track, stream, lang);
        if !audio
            && matches!(decision.advice, Advice::Review)
            && (lang.iso639.is_some() || lang.ietf.is_some())
            && outside_profile(base, policy.library)
        {
            // Exactly once per uniquely joined subtitle; the u32 global-index
            // space bounds the sum. No alternative or ordinary flags inferred.
            let counts = outside_reviews.get_or_insert_with(OutsideProfileReviews::default);
            if protection == Protection::None {
                counts.language_only += 1;
            } else {
                counts.protected += 1;
            }
        }
        if let Some(kind) = observe(uid, lang, decision, audio, protection, spanish) {
            groups
                .entry((kind, base))
                .or_default()
                .entry(variant)
                .or_default()
                .push(uid);
        }
    }
    if rows != labels.by_uid.len() || rows != decisions.len() {
        return Err(CoverageBlocker::IncompleteJoin);
    }
    for v in by_declared_variant.values_mut() {
        v.finish(&unresolved_audio, &unresolved_subtitles);
    }
    let review_groups = groups
        .into_iter()
        .filter_map(|((kind, language), by_variant)| {
            let multiple = by_variant.len() > 1 || by_variant.values().any(|uids| uids.len() > 1);
            multiple.then(|| ReviewGroup {
                kind,
                language: language.into(),
                by_variant,
            })
        })
        .collect();
    Ok(CoverageResult::Advisory {
        by_declared_variant,
        unresolved_audio,
        unresolved_subtitles,
        review_groups,
        outside_profile_subtitle_reviews: outside_reviews,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{
        languages::analyze_languages,
        model::{Blocker, BlockerCode, LibraryKind, Mapping, Metadata, Stream, Track},
        policy::advise,
    };
    use serde_json::{Value, json};
    use std::num::NonZeroU64;

    fn uid(n: u64) -> TrackUid {
        TrackUid(NonZeroU64::new(n).unwrap())
    }

    fn fixture() -> Inventory {
        Inventory {
            source: SourceIdentity {
                device: 1,
                inode: 2,
                size: 3,
                mtime_ns: 4,
                ctime_ns: 5,
            },
            tracks: vec![],
            streams: vec![],
            mkvmerge: Metadata::default(),
            ffprobe: Metadata::default(),
            blockers: vec![],
        }
    }

    fn meta(v: Value) -> Metadata {
        let Value::Object(m) = v else {
            panic!("expected object")
        };
        Metadata(m)
    }

    fn add(inv: &mut Inventory, id: u64, audio: bool, props: Value) {
        let index = u32::try_from(inv.tracks.len()).unwrap();
        let kind = if audio {
            TrackKind::Audio
        } else {
            TrackKind::Subtitle
        };
        inv.tracks.push(Track {
            uid: Some(uid(id)),
            mkvmerge_id: Some(index),
            kind,
            mapping: Mapping::Unique {
                global_index: index,
                type_index: index,
            },
            mkvmerge: Metadata([("properties".into(), props)].into_iter().collect()),
        });
        inv.streams.push(Stream {
            global_index: Some(index),
            kind,
            ffprobe: meta(json!({
                "codec_type": if audio { "audio" } else { "subtitle" },
                "codec_name": if audio { "aac" } else { "subrip" },
                "channels":2, "channel_layout":"stereo",
            })),
        });
    }

    fn reports(inv: &Inventory) -> (LanguageReport, PolicyReport) {
        let labels = analyze_languages(inv);
        let policy = advise(inv, &labels, LibraryKind::Movie);
        (labels, policy)
    }

    fn analyze(inv: &Inventory) -> CoverageResult {
        let (labels, policy) = reports(inv);
        analyze_coverage(inv, &labels, &policy).result
    }

    #[test]
    fn country_macroregion_and_audio_are_not_interchangeable() {
        let mut inv = fixture();
        add(
            &mut inv,
            1,
            false,
            json!({"language_ietf":"es-MX","track_name":"Full"}),
        );
        add(
            &mut inv,
            2,
            false,
            json!({"language_ietf":"es-ES","forced_track":true}),
        );
        add(&mut inv, 3, true, json!({"language_ietf":"es-419"}));
        let CoverageResult::Advisory {
            by_declared_variant: v,
            review_groups,
            ..
        } = analyze(&inv)
        else {
            panic!()
        };
        assert_eq!(v["es-ES"].forced_subtitles.uids, [uid(2)]);
        assert_eq!(v["es-ES"].full_subtitles.state, Presence::NotObserved);
        assert_eq!(v["es-MX"].full_subtitles.uids, [uid(1)]);
        assert_eq!(v["es-MX"].forced_subtitles.state, Presence::NotObserved);
        assert_eq!(v["es-419"].audio.state, Presence::Observed);
        assert_eq!(v["es-419"].full_subtitles.state, Presence::NotObserved);
        assert_eq!(review_groups, []);
    }

    #[test]
    fn roleless_and_special_are_not_full_or_forced_by_default() {
        let mut inv = fixture();
        for (i, prop) in [
            json!({"forced_track":false}),
            json!({"flag_hearing_impaired":true}),
            json!({"track_name":"Signs & Songs"}),
            json!({"flag_commentary":true}),
            json!({"flag_future":true}),
        ]
        .into_iter()
        .enumerate()
        {
            let mut props = prop;
            props["language_ietf"] = json!("es-ES");
            add(&mut inv, i as u64 + 1, false, props);
        }
        let CoverageResult::Advisory {
            by_declared_variant: v,
            review_groups,
            ..
        } = analyze(&inv)
        else {
            panic!()
        };
        assert_eq!(v["es-ES"].unknown_role_subtitles, [uid(1)]);
        assert_eq!(
            v["es-ES"].special_subtitles,
            [uid(2), uid(3), uid(4), uid(5)]
        );
        assert_eq!(v["es-ES"].full_subtitles.state, Presence::Indeterminate);
        assert_eq!(v["es-ES"].forced_subtitles.state, Presence::Indeterminate);
        assert_eq!(v["es-419"].full_subtitles.state, Presence::NotObserved);
        assert_eq!(review_groups, []);
    }

    #[test]
    fn mixed_protections_do_not_become_plain_forced_or_full() {
        let mut inv = fixture();
        add(
            &mut inv,
            1,
            false,
            json!({"language_ietf":"es-ES", "forced_track":true}),
        );
        inv.streams[0]
            .ffprobe
            .0
            .insert("disposition".into(), json!({"forced":1, "lyrics":1}));
        add(&mut inv, 2, false, json!({"track_name":"Full"}));
        inv.streams[1]
            .ffprobe
            .0
            .insert("tags".into(), json!({"language":"es-ES"}));
        inv.streams[1]
            .ffprobe
            .0
            .insert("disposition".into(), json!({"lyrics":1}));
        let (labels, policy) = reports(&inv);
        let PolicyResult::Advisory { by_uid } = &policy.result else {
            panic!()
        };
        assert_eq!(by_uid[&uid(2)].reasons, ["undeclared_language"]);
        let CoverageResult::Advisory {
            by_declared_variant: v,
            review_groups,
            ..
        } = analyze_coverage(&inv, &labels, &policy).result
        else {
            panic!()
        };
        let es = &v["es-ES"];
        assert_eq!(es.special_subtitles, [uid(1), uid(2)]);
        assert_eq!(es.full_subtitles.state, Presence::Indeterminate);
        assert_eq!(es.forced_subtitles.state, Presence::Indeterminate);
        assert_eq!(review_groups, []);
        for id in [3, 4] {
            add(
                &mut inv,
                id,
                false,
                json!({"language_ietf":"es-ES", "track_name":"Full"}),
            );
        }
        let CoverageResult::Advisory { review_groups, .. } = analyze(&inv) else {
            panic!()
        };
        assert_eq!(review_groups.len(), 1);
        assert_eq!(review_groups[0].by_variant["es-ES"], [uid(3), uid(4)]);
    }

    #[test]
    fn uncertainty_is_not_absence_and_no_neighbour_supplies_a_region() {
        let mut inv = fixture();
        add(
            &mut inv,
            1,
            false,
            json!({"language":"spa", "track_name":"Castellano Full"}),
        );
        add(
            &mut inv,
            2,
            false,
            json!({"language":"eng", "language_ietf":"es-419"}),
        );
        add(
            &mut inv,
            3,
            false,
            json!({"language_ietf":"es-ES", "track_name":"Full"}),
        );
        add(&mut inv, 4, true, json!({"language":"und"}));
        add(&mut inv, 5, true, json!({"language":"jpn"}));
        let CoverageResult::Advisory {
            by_declared_variant: v,
            unresolved_audio,
            unresolved_subtitles,
            review_groups,
            ..
        } = analyze(&inv)
        else {
            panic!()
        };
        assert_eq!(unresolved_subtitles, [uid(1), uid(2)]);
        assert_eq!(unresolved_audio, [uid(4)]);
        assert_eq!(v["es-ES"].full_subtitles.uids, [uid(3)]);
        assert_eq!(v["es-ES"].full_subtitles.state, Presence::Observed);
        for variant in ["es-ES", "es-419"] {
            assert_eq!(v[variant].forced_subtitles.state, Presence::Indeterminate);
            assert_eq!(v[variant].audio.state, Presence::Indeterminate);
        }
        assert_eq!(v["es-419"].full_subtitles.state, Presence::Indeterminate);
        assert_eq!(review_groups, []);
    }

    #[test]
    fn grouped_alternatives_preserve_exact_regions_and_never_emit_pairs() {
        let mut inv = fixture();
        for i in (1..=96).rev() {
            add(
                &mut inv,
                i,
                false,
                json!({"language_ietf": if i%2==0 {"es-ES"} else {"es-MX"}, "track_name":"Full"}),
            );
        }
        // Same base, but one is special and one has no explicit subtitle role.
        add(
            &mut inv,
            98,
            false,
            json!({"language_ietf":"es-MX", "forced_track":true}),
        );
        add(&mut inv, 99, false, json!({"language_ietf":"es-MX"}));
        add(&mut inv, u64::MAX, true, json!({"language_ietf":"en-GB"}));
        add(&mut inv, 97, true, json!({"language_ietf":"en-GB"}));
        let first = analyze(&inv);
        inv.tracks.reverse();
        inv.streams.reverse();
        assert_eq!(analyze(&inv), first);
        let CoverageResult::Advisory { review_groups, .. } = first else {
            panic!()
        };
        let [audio, subs] = review_groups.as_slice() else {
            panic!()
        };
        assert_eq!((audio.kind, &*audio.language), (ReviewKind::Audio, "en"));
        assert_eq!(audio.by_variant["en-GB"], [uid(97), uid(u64::MAX)]);
        assert_eq!(
            serde_json::to_value(audio).unwrap()["by_variant"]["en-GB"][1],
            u64::MAX.to_string()
        );
        assert_eq!(
            (subs.kind, &*subs.language),
            (ReviewKind::FullSubtitle, "es")
        );
        assert_eq!(
            subs.by_variant["es-MX"],
            (1..=95).step_by(2).map(uid).collect::<Vec<_>>()
        );
        assert_eq!(
            subs.by_variant["es-ES"],
            (2..=96).step_by(2).map(uid).collect::<Vec<_>>()
        );
    }

    #[test]
    fn review_groups_do_not_promote_policy_reviews_or_exclusions() {
        let mut inv = fixture();
        for id in 1..=4 {
            add(
                &mut inv,
                id,
                false,
                json!({"language_ietf":"es-ES", "track_name":"Full"}),
            );
        }
        let (labels, mut policy) = reports(&inv);
        let PolicyResult::Advisory { by_uid } = &mut policy.result else {
            panic!()
        };
        by_uid.get_mut(&uid(2)).unwrap().advice = Advice::ProposeExclusion { anchor_uid: uid(1) };
        let review = by_uid.get_mut(&uid(3)).unwrap();
        review.advice = Advice::Review;
        review.reasons = vec!["existing_title".into()];
        let CoverageResult::Advisory {
            review_groups,
            by_declared_variant: v,
            ..
        } = analyze_coverage(&inv, &labels, &policy).result
        else {
            panic!()
        };
        assert_eq!(review_groups[0].by_variant["es-ES"], [uid(1), uid(4)]);
        assert_eq!(
            v["es-ES"].full_subtitles.uids,
            [uid(1), uid(2), uid(3), uid(4)]
        );
    }

    #[test]
    fn outside_profile_is_library_specific_and_advisory_even_without_ietf() {
        let mut inv = fixture();
        add(&mut inv, 1, false, json!({"language":"jpn"}));
        add(
            &mut inv,
            2,
            false,
            json!({"language":"jpn","language_ietf":"ja"}),
        );
        let labels = analyze_languages(&inv);
        for library in [LibraryKind::Tv, LibraryKind::Anime] {
            let policy = advise(&inv, &labels, library);
            let result = analyze_coverage(&inv, &labels, &policy).result;
            let mut wire = serde_json::to_value(&result).unwrap();
            let key = "outside_profile_subtitle_reviews";
            if library == LibraryKind::Tv {
                // No other subtitle or anchor, and the protective flags are absent.
                let PolicyResult::Advisory { by_uid } = &policy.result else {
                    panic!()
                };
                assert!(by_uid.values().all(|d| d.advice == Advice::Review));
                assert_eq!(wire[key], json!({"language_only":2,"protected":0}));
                wire.as_object_mut().unwrap().remove(key);
                assert!(matches!(
                    serde_json::from_value::<CoverageResult>(wire).unwrap(),
                    CoverageResult::Advisory {
                        outside_profile_subtitle_reviews: None,
                        ..
                    }
                ));
            } else {
                assert!(wire.get(key).is_none());
            }
        }
    }

    #[test]
    fn outside_profile_counts_do_not_imply_ordinary_text_or_a_removal_candidate() {
        let mut inv = fixture();
        for (i, (mkv_codec, ff_codec)) in
            [("S_TEXT/ASS", "ass"), ("S_HDMV/PGS", "hdmv_pgs_subtitle")]
                .into_iter()
                .enumerate()
        {
            add(
                &mut inv,
                i as u64 + 1,
                false,
                json!({"language_ietf":"fr","codec_id":mkv_codec}),
            );
            inv.streams[i]
                .ffprobe
                .0
                .insert("codec_name".into(), json!(ff_codec));
        }
        add(
            &mut inv,
            3,
            false,
            json!({"language":"fra","forced_track":true}),
        );
        add(
            &mut inv,
            4,
            false,
            json!({"language":"fra","track_name":"Signs & Songs"}),
        );
        let (labels, policy) = reports(&inv);
        let PolicyResult::Advisory { by_uid } = &policy.result else {
            panic!()
        };
        assert!(by_uid.values().all(|d| d.advice == Advice::Review));
        let CoverageResult::Advisory {
            outside_profile_subtitle_reviews,
            review_groups,
            ..
        } = analyze_coverage(&inv, &labels, &policy).result
        else {
            panic!()
        };
        assert_eq!(
            outside_profile_subtitle_reviews,
            Some(OutsideProfileReviews {
                language_only: 2,
                protected: 2
            })
        );
        assert_eq!(review_groups, []);
    }

    #[test]
    fn outside_profile_counts_reviews_only_even_with_a_proven_anchor() {
        let mut inv = fixture();
        for (i, tags) in [
            json!({"language":"eng", "track_name":"Full"}),
            json!({"language":"jpn"}),
            json!({"language":"jpn", "language_ietf":"ja"}),
        ]
        .into_iter()
        .enumerate()
        {
            let mut props = json!({
                "codec_id":"S_TEXT/UTF8", "enabled_track":true, "default_track":false,
                "forced_track":false, "flag_hearing_impaired":false, "flag_visual_impaired":false,
                "flag_text_descriptions":false, "flag_commentary":false, "flag_original":false,
            });
            props
                .as_object_mut()
                .unwrap()
                .extend(tags.as_object().unwrap().clone());
            add(&mut inv, i as u64 + 1, false, props);
            inv.streams[i].ffprobe.0.insert(
                "disposition".into(),
                json!({"default":0,"captions":0,"lyrics":0,"karaoke":0}),
            );
        }
        let (labels, policy) = reports(&inv);
        let PolicyResult::Advisory { by_uid } = &policy.result else {
            panic!()
        };
        assert_eq!(by_uid[&uid(2)].advice, Advice::Review);
        assert_eq!(
            by_uid[&uid(3)].advice,
            Advice::ProposeExclusion { anchor_uid: uid(1) }
        );
        let CoverageResult::Advisory {
            outside_profile_subtitle_reviews,
            ..
        } = analyze_coverage(&inv, &labels, &policy).result
        else {
            panic!()
        };
        assert_eq!(
            outside_profile_subtitle_reviews,
            Some(OutsideProfileReviews {
                language_only: 1,
                protected: 0
            })
        );
    }

    #[test]
    fn outside_profile_ignores_audio_doubt_undeclared_and_unknown_policy_languages() {
        let mut inv = fixture();
        add(
            &mut inv,
            1,
            true,
            json!({"language":"jpn", "flag_original":true}),
        );
        add(
            &mut inv,
            2,
            false,
            json!({"language":"fra", "language_ietf":"ja"}),
        );
        add(
            &mut inv,
            3,
            false,
            json!({"language":"fra", "track_name":"Bilingual"}),
        );
        add(&mut inv, 4, false, json!({"track_name":"Japanese"}));
        add(&mut inv, 5, false, json!({"language":"ast"}));
        add(&mut inv, 6, false, json!({}));
        inv.streams[5]
            .ffprobe
            .0
            .insert("tags".into(), json!({"language":"ja"}));
        let CoverageResult::Advisory {
            outside_profile_subtitle_reviews,
            ..
        } = analyze(&inv)
        else {
            panic!()
        };
        assert_eq!(outside_profile_subtitle_reviews, None);
    }

    #[test]
    fn structural_blockers_never_yield_partial_coverage() {
        let mut original = fixture();
        add(
            &mut original,
            1,
            false,
            json!({"language_ietf":"es-ES", "track_name":"Full"}),
        );
        for case in 0..8 {
            let mut inv = original.clone();
            let (mut lang, mut policy) = reports(&inv);
            let reason = match case {
                0 => {
                    inv.source.size += 1;
                    CoverageBlocker::SourceMismatch
                }
                1 => {
                    policy.source.inode += 1;
                    CoverageBlocker::SourceMismatch
                }
                2 => {
                    lang.by_uid.clear();
                    CoverageBlocker::IncompleteJoin
                }
                3 => {
                    let PolicyResult::Advisory { by_uid } = &mut policy.result else {
                        panic!()
                    };
                    let row = by_uid[&uid(1)].clone();
                    by_uid.insert(uid(99), row);
                    CoverageBlocker::IncompleteJoin
                }
                4 => {
                    policy.result = PolicyResult::Blocked { blockers: vec![] };
                    CoverageBlocker::UpstreamBlocked
                }
                5 => {
                    inv.tracks[0].uid = None;
                    CoverageBlocker::IncompleteJoin
                }
                6 => {
                    inv.tracks[0].mapping = Mapping::Missing;
                    CoverageBlocker::IncompleteJoin
                }
                _ => {
                    lang.blockers.push(Blocker {
                        code: BlockerCode::MissingEvidence,
                        uid: None,
                        field: "format".into(),
                    });
                    CoverageBlocker::UpstreamBlocked
                }
            };
            assert_eq!(
                analyze_coverage(&inv, &lang, &policy).result,
                CoverageResult::Blocked { reason }
            );
        }
    }
}
