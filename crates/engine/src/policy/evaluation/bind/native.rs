//! Adapt M3's already interpreted declarations to the existing policy binder.
//! No additional language, title, role or stream classifier lives here.
mod replay;
use super::{
    BTreeMap, BTreeSet, Bindings, BlockCode, BoundFacts, Capture, EvidenceState, Inventory,
    LanguageReport, NativeChecks, Readings, TrackKind, TrackLanguage, bind_inventory, inventory,
    probe_tags,
};
use crate::media::execution::AudioSlice;
use crate::media::{
    languages::projection::{self, BindingError},
    validation::physical::TrackObservation,
};
pub(super) use replay::Replay;

/// Bind one native observation and the *same* two checked captures. Never
/// retry on capture-only facts when the finite reader or exact join fails.
pub fn bind_observation(
    mkv: Capture<'_>,
    ff: Capture<'_>,
    obs: &TrackObservation,
) -> Result<BoundFacts, BlockCode> {
    bind_for_policy(mkv, ff, obs, true)
}

/// Only an actual planning consumer needs the bounded counterfactual inputs.
/// The hypothetical pass itself never keeps inputs for a third evaluation.
pub(crate) fn bind_for_policy(
    mkv: Capture<'_>,
    ff: Capture<'_>,
    obs: &TrackObservation,
    prepare_replay: bool,
) -> Result<BoundFacts, BlockCode> {
    if mkv.source != &obs.source {
        return Err(BlockCode::SourceMismatch);
    }
    let inv = inventory(mkv, ff)?;
    let mut facts = bind_inventory(&inv, |inv, view| readings(inv, view, obs))?;
    if let AudioSlice::Bound(uid, declarations) = &facts.planning.joint_audio {
        // Identities have already been joined by UID, number and kind. Only now
        // compare the physical sequence with MKV order and increasing FF indices.
        if inv.streams.len() != obs.order.len()
            || obs.order != facts.planning.all
            || !obs
                .order
                .windows(2)
                .all(|pair| facts.rows[&pair[0]].index < facts.rows[&pair[1]].index)
        {
            facts.planning.joint_audio = AudioSlice::Unverified;
        } else if prepare_replay
            && !declarations.pair_complete
            && (1..=crate::media::execution::MAX_TRIAL_BYTES).contains(&obs.source.size)
        {
            facts.replay = Some(Replay::new(mkv, ff, obs, *uid, facts.rows[uid].index));
        }
    }
    Ok(facts)
}

/// The decoded spelling alone can hide physical padding. Require the exact
/// bibliographic member, never a default, alias or a probe-derived region.
fn declarations(
    row: &projection::ProjectedTrack<'_>,
) -> Option<crate::media::execution::AudioDeclarations> {
    let e = &row.evidence;
    let fields = &row.physical.fields;
    let (iso, bcp47) = row.corroboration.language_pair.as_ref()?;
    (!fields.text_padded
        && e.state == EvidenceState::Consistent
        && e.region.is_none()
        && e.title_regions.is_empty()
        && e.title_roles.is_empty()
        && e.flag_roles.is_empty()
        && !bcp47.contains('-')
        && fields.language.as_deref() == Some(*iso)
        && fields
            .language_bcp47
            .as_ref()
            .is_none_or(|tag| tag == bcp47)
        && fields
            .name
            .as_ref()
            .is_none_or(|n| !n.is_empty() && n.trim() == n && row.corroboration.name))
    .then(|| crate::media::execution::AudioDeclarations {
        iso,
        bcp47: bcp47.clone(),
        name: fields.name.clone(),
        pair_complete: fields.language_bcp47.is_some(),
    })
}

fn readings(
    inv: &Inventory,
    view: &Bindings<'_>,
    obs: &TrackObservation,
) -> Result<Readings, BlockCode> {
    let projected_rows = projection::project_rows(obs, Some((inv, view)), projection::native_track)
        .map_err(|e| match e {
            BindingError::Source => BlockCode::SourceMismatch,
            _ => BlockCode::IncompleteJoin,
        })?;
    let mut report = LanguageReport {
        source: inv.source.clone(),
        by_uid: BTreeMap::new(),
        blockers: vec![],
    };
    let mut negated = BTreeSet::new();
    let mut native = BTreeMap::new();
    for (uid, (projected, notes)) in projected_rows {
        let e = &projected.evidence;
        let fields = &projected.physical.fields;
        let agreement = &projected.corroboration;
        if e.reasons.contains("unverified_track_number") {
            return Err(BlockCode::IncompleteJoin);
        }
        // A physically present incumbent unseen by either tool could otherwise
        // disappear from the batch collision check. Do not construct partial facts.
        if e.state == EvidenceState::Conflict
            || (fields.name.as_ref().is_some_and(|n| !n.is_empty()) && !agreement.name)
            || e.reasons.contains("uncorroborated_probe_name")
        {
            return Err(BlockCode::InvalidProjection);
        }
        let s = view.streams.get(&uid).ok_or(BlockCode::IncompleteJoin)?;
        let protective = [
            fields.commentary,
            fields.hearing_impaired,
            fields.visual_impaired,
            fields.text_descriptions,
        ];
        let protections_observed = protective.iter().all(Option::is_some)
            && (s.kind == TrackKind::Audio || fields.original.is_some());
        let ordinary_candidate = protections_observed
            && protective.iter().all(|v| *v == Some(false))
            && projected.effective.enabled
            && fields.forced != Some(true)
            && if s.kind == TrackKind::Audio {
                fields.original.is_none()
            } else {
                fields.original == Some(false)
            }
            && e.reasons
                .iter()
                .all(|&r| s.kind == TrackKind::Video && r == "missing_language");
        native.insert(
            uid,
            NativeChecks {
                consistent: e.state == EvidenceState::Consistent,
                declarations: if s.kind == TrackKind::Audio && ordinary_candidate {
                    declarations(&projected)
                } else {
                    None
                },
                original: fields
                    .original
                    .filter(|_| e.state == EvidenceState::Consistent),
                protections_observed,
                ordinary_candidate,
                default: fields.default,
            },
        );
        if !matches!(s.kind, TrackKind::Audio | TrackKind::Subtitle) {
            continue;
        }
        if notes.negates_original {
            negated.insert(uid);
        }
        // A generic corroborated base can participate in coverage/ranking.
        // The region caution remains in state/reasons and vetoes title rendering.
        let supported = agreement.language_pair.is_some() || notes.bare_language;
        let e = projected.evidence;
        let state = if !supported && e.state == EvidenceState::Consistent {
            EvidenceState::Uncertain
        } else {
            e.state
        };
        report.by_uid.insert(
            uid,
            TrackLanguage {
                iso639: fields.language.clone(),
                ietf: fields.language_bcp47.clone(),
                probe_language: probe_tags(s, "language")
                    .next()
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                language: e.language.filter(|_| supported),
                region: e.region.filter(|_| supported),
                title_regions: e.title_regions.into_iter().collect(),
                title_roles: e.title_roles.into_iter().collect(),
                flag_roles: e.flag_roles.into_iter().collect(),
                state,
                reasons: e.reasons.into_iter().map(str::to_owned).collect(),
            },
        );
    }
    Ok(Readings {
        report,
        negated,
        native,
    })
}
