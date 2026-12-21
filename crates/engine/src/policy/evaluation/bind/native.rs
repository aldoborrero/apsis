//! Adapt M3's already interpreted declarations to the existing policy binder.
//! No additional language, title, role or stream classifier lives here.
use super::{
    BTreeMap, BTreeSet, Bindings, BlockCode, BoundFacts, Capture, EvidenceState, Inventory,
    LanguageReport, NativeChecks, Readings, TrackKind, TrackLanguage, bind_inventory, inventory,
    probe_tags,
};
use crate::media::{
    languages::projection::{self, BindingError},
    validation::physical::TrackObservation,
};

/// Bind one native observation and the *same* two checked captures. Never
/// retry on capture-only facts when the finite reader or exact join fails.
pub fn bind_observation(
    mkv: Capture<'_>,
    ff: Capture<'_>,
    obs: &TrackObservation,
) -> Result<BoundFacts, BlockCode> {
    if mkv.source != &obs.source {
        return Err(BlockCode::SourceMismatch);
    }
    let inv = inventory(mkv, ff)?;
    bind_inventory(&inv, |inv, view| readings(inv, view, obs))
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
        let e = projected.evidence;
        let fields = &projected.physical.fields;
        let agreement = projected.corroboration;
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
