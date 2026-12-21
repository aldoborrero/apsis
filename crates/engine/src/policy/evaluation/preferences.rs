use super::cel::Fact;
use super::{Advisory, BoundFacts, DecisionLog, ResolvedProfile, Scope};

fn coverage(p: &ResolvedProfile, facts: &BoundFacts, out: &mut Advisory, trace: &mut DecisionLog) {
    let mut unresolved_audio = vec![];
    let mut unresolved_subtitles = vec![];
    let mut bare = std::collections::BTreeMap::<_, Vec<_>>::new();
    for tag in &p.coverage_variants.value {
        out.coverage.entry(tag.as_str().into()).or_default();
    }
    for (&uid, r) in &facts.rows {
        if r.scope == Scope::Video {
            continue;
        }
        let audio = r.scope == Scope::Audio;
        if r.region_unconfirmed {
            trace.review(r.scope, Some(uid), "region", "region_unconfirmed");
        }
        let Fact::Known(tag) = &r.language else {
            if audio {
                unresolved_audio.push(uid);
            } else {
                unresolved_subtitles.push(uid);
            }
            trace.review(r.scope, Some(uid), "language", "unverified_language");
            continue;
        };
        let v = out.coverage.entry(tag.as_str().to_owned()).or_default();
        if audio {
            v.audio.uids.push(uid);
        } else {
            match r.role {
                Fact::Known("full") => v.full_subtitles.uids.push(uid),
                Fact::Known("forced") => v.forced_subtitles.uids.push(uid),
                Fact::Known(_) => v.special_subtitles.push(uid),
                _ => v.unknown_role_subtitles.push(uid),
            }
        }
        if tag.base() == tag.as_str() {
            bare.entry((tag.base(), r.scope)).or_default().push(uid);
        }
    }
    for (tag, variant) in &mut out.coverage {
        let local = |scope| {
            tag.split_once('-')
                .and_then(|(base, _)| bare.get(&(base, scope)))
                .map_or(&[][..], Vec::as_slice)
        };
        variant.finish(
            if unresolved_audio.is_empty() {
                local(Scope::Audio)
            } else {
                &unresolved_audio
            },
            if unresolved_subtitles.is_empty() {
                local(Scope::Subtitle)
            } else {
                &unresolved_subtitles
            },
        );
    }
}
pub(super) fn project(
    p: &ResolvedProfile,
    facts: &BoundFacts,
    out: &mut Advisory,
    trace: &mut DecisionLog,
    veto: &std::collections::BTreeSet<Option<crate::media::model::TrackUid>>,
) {
    coverage(p, facts, out, trace);
    if veto.contains(&None) {
        return;
    }
    let audio: Vec<_> = facts
        .rows
        .iter()
        .filter(|(_, r)| r.scope == Scope::Audio)
        .collect();
    if p.prefer_original_audio.value && !audio.is_empty() {
        let originals: Vec<_> = audio
            .iter()
            .filter(|(_, r)| r.original == Fact::Known(true))
            .collect();
        if originals.len() == 1
            && audio
                .iter()
                .all(|(_, r)| matches!(r.original, Fact::Known(_)))
        {
            if veto.contains(&Some(*originals[0].0)) {
                trace.review(
                    Scope::Audio,
                    Some(*originals[0].0),
                    "prefer_original_audio",
                    "review_required",
                );
            } else {
                out.preferred_original = Some(*originals[0].0);
            }
        } else {
            trace.review(
                Scope::File,
                None,
                "prefer_original_audio",
                "original_not_unique_or_unverified",
            );
        }
    }
    for (scope, order, ranking) in [
        (Scope::Audio, &p.audio_order.value, &mut out.audio_ranking),
        (
            Scope::Subtitle,
            &p.subtitle_order.value,
            &mut out.subtitle_ranking,
        ),
    ] {
        let mut tracks: Vec<_> = facts
            .rows
            .iter()
            .filter(|(_, r)| r.scope == scope)
            .collect();
        tracks.sort_by_key(|(uid, r)| {
            let rank = match &r.language {
                Fact::Known(tag) => order.iter().position(|t| t == tag),
                _ => None,
            };
            (
                Some(**uid) != out.preferred_original,
                rank.unwrap_or(usize::MAX),
                r.index,
            )
        });
        ranking.extend(tracks.into_iter().map(|(uid, _)| *uid));
    }
}
