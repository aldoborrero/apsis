//! Sparse desired-state deltas for a single already-bound observation. No paths,
//! stream selectors, encoder settings, permissions, or conversion to `FilePlan`.
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    config::VideoCodec,
    media::model::{Capture, SourceIdentity, TrackUid},
    policy::{
        self, Advisory, BlockCode, BoundFacts, CompiledPolicy, InputVideoCodec, LibraryId,
        ResolvedProfile, Review, UnknownLibrary, VideoPreference, predicates::Scope,
    },
};

pub(crate) struct VideoEvidence {
    pub codec: Option<InputVideoCodec>,
    pub ordinary: bool,
}

pub(crate) struct PlanEvidence {
    pub identity: SourceIdentity,
    pub all: Vec<TrackUid>,
    pub extra_sections: bool,
    pub audio: Vec<TrackUid>,
    pub order_verified: bool,
    pub ordinary_audio: bool,
    pub declared_defaults: usize,
    pub videos: BTreeMap<TrackUid, VideoEvidence>,
}

/// These fields are intents on the named source, not a reconstruction recipe.
/// All non-targeted state, even auxiliary objects without a track UID, must be
/// retained. The order (when present) changes *only* relative audio slots.
pub struct DesiredState {
    pub source: SourceIdentity,
    pub retain_tracks: Vec<TrackUid>,
    pub titles: BTreeMap<TrackUid, String>,
    pub audio_order: Option<Vec<TrackUid>>,
    pub video: Option<(TrackUid, VideoCodec)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Noop,
    MetadataOnly,
    Remux,
    Transcode,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Assessed,
    Review,
    Blocked,
}

/// Only this projection is serializable. Neither this nor `DesiredState` accepts JSON input.
#[derive(Serialize)]
pub struct PlanReport {
    pub plan_version: u8,
    pub revision: String,
    pub library: String,
    pub profile: String,
    pub source: Option<String>,
    pub status: Status,
    pub operation: Option<Operation>,
    pub capability: &'static str,
    pub preservation: &'static str,
    pub origins: BTreeMap<&'static str, Option<String>>,
    pub reasons: BTreeSet<Review>,
    pub reviews: BTreeSet<Review>,
    pub blocker: Option<BlockCode>,
}

pub struct PolicyPlan {
    report: PlanReport,
    desired: Option<DesiredState>,
}
impl PolicyPlan {
    #[must_use]
    pub fn report(&self) -> &PlanReport {
        &self.report
    }
    #[must_use]
    pub fn desired(&self) -> Option<&DesiredState> {
        self.desired.as_ref()
    }
}

fn note(scope: Scope, uid: Option<TrackUid>, field: &'static str, reason: &'static str) -> Review {
    Review {
        scope,
        uid,
        field,
        reason,
    }
}

impl CompiledPolicy {
    /// Capture-only compatibility API; not the native CLI path.
    pub fn plan_captures(
        &self,
        id: &LibraryId,
        mkv: Capture<'_>,
        ff: Capture<'_>,
    ) -> Result<PolicyPlan, UnknownLibrary> {
        let p = self.resolve(id)?;
        self.plan_binding(id, p, mkv, ff, policy::bind_facts(mkv, ff))
    }
    #[cfg(unix)]
    pub fn plan_observation(
        &self,
        id: &LibraryId,
        mkv: Capture<'_>,
        ff: Capture<'_>,
        obs: &crate::media::validation::physical::TrackObservation,
    ) -> Result<PolicyPlan, UnknownLibrary> {
        let p = self.resolve(id)?;
        self.plan_binding(id, p, mkv, ff, policy::bind_observation(mkv, ff, obs))
    }
    fn plan_binding(
        &self,
        id: &LibraryId,
        p: &ResolvedProfile,
        mkv: Capture<'_>,
        ff: Capture<'_>,
        facts: Result<BoundFacts, BlockCode>,
    ) -> Result<PolicyPlan, UnknownLibrary> {
        match facts {
            Ok(facts) => self.plan_bound(id, &facts),
            Err(e) => {
                let source = (e != BlockCode::SourceMismatch && mkv.source == ff.source)
                    .then(|| policy::source_id(mkv.source));
                Ok(self.plan_header(id, p, source).blocked(e))
            }
        }
    }
    /// No independently supplied advisory, revision, or track selector can be mixed in.
    pub fn plan_bound(
        &self,
        id: &LibraryId,
        facts: &BoundFacts,
    ) -> Result<PolicyPlan, UnknownLibrary> {
        let p = self.resolve(id)?;
        let report = self.plan_header(id, p, Some(facts.source.clone()));
        Ok(match self.evaluate(id, facts)?.into_decision() {
            Err(e) => report.blocked(e),
            Ok(a) => report.resolve(p, a, &facts.planning),
        })
    }
    fn plan_header(
        &self,
        id: &LibraryId,
        p: &ResolvedProfile,
        source: Option<String>,
    ) -> PlanReport {
        PlanReport {
            plan_version: 1,
            revision: self.revision().to_owned(),
            library: id.as_str().to_owned(),
            profile: self.libraries()[id].as_str().to_owned(),
            source,
            status: Status::Assessed,
            operation: None,
            capability: "unverified",
            preservation: "retain_all_except_explicit_changes",
            origins: [
                ("reorder_audio", &p.reorder_audio.origin),
                ("audio_order", &p.audio_order.origin),
                ("prefer_original_audio", &p.prefer_original_audio.origin),
                ("audio_title", &p.audio_title.origin),
                ("rules", &p.rules.origin),
                ("video", &p.video.origin),
            ]
            .into_iter()
            .map(|(k, origin)| (k, origin.as_ref().map(|p| p.as_str().to_owned())))
            .collect(),
            reasons: BTreeSet::new(),
            reviews: BTreeSet::new(),
            blocker: None,
        }
    }
}

impl PlanReport {
    fn blocked(mut self, code: BlockCode) -> PolicyPlan {
        self.status = Status::Blocked;
        self.blocker = Some(code);
        self.operation = None;
        self.reasons.clear();
        self.reviews.clear();
        PolicyPlan {
            report: self,
            desired: None,
        }
    }
    fn resolve(mut self, p: &ResolvedProfile, a: Advisory, obs: &PlanEvidence) -> PolicyPlan {
        // B's per-UID title decisions have already passed batch collision and veto
        // checks. A file-wide physical transformation gets a stricter review gate.
        let veto = !a.reviews.is_empty();
        self.reviews = a.reviews;
        let mut d = DesiredState {
            source: obs.identity.clone(),
            retain_tracks: obs.all.clone(),
            titles: a.titles,
            audio_order: None,
            video: None,
        };
        for uid in d.titles.keys() {
            // No subtitle editing contract in this version, even if a future
            // evaluator starts returning subtitle presentation targets.
            if !obs.audio.contains(uid) {
                return self.blocked(BlockCode::InvalidProjection);
            }
            self.reasons.insert(note(
                Scope::Audio,
                Some(*uid),
                "title",
                "observed_title_drift",
            ));
        }
        if p.reorder_audio.value && obs.audio.len() > 1 {
            match self.order_intent(obs, a.audio_ranking, veto) {
                Ok(order) => d.audio_order = order,
                Err(code) => return self.blocked(code),
            }
        }
        if let VideoPreference::EncodeIfNeeded { codec, skip_codecs } = &p.video.value {
            d.video = self.video_intent(obs, *codec, skip_codecs, veto, &a.prefer_preserve);
        }
        self.operation = if d.video.is_some() {
            Some(Operation::Transcode)
        } else if d.audio_order.is_some() {
            Some(Operation::Remux)
        } else if !d.titles.is_empty() {
            Some(Operation::MetadataOnly)
        } else if self.reviews.is_empty() {
            self.reasons
                .insert(note(Scope::File, None, "policy", "no_observed_drift"));
            Some(Operation::Noop)
        } else {
            None
        };
        if matches!(
            self.operation,
            Some(Operation::Transcode | Operation::Remux)
        ) {
            self.reviews.insert(note(
                Scope::File,
                None,
                "preservation",
                "output_preservation_unproven",
            ));
        }
        if obs.extra_sections && self.operation.is_some_and(|op| op != Operation::Noop) {
            self.reviews.insert(note(
                Scope::File,
                None,
                "preservation",
                "auxiliary_preservation_unproven",
            ));
        }
        if !self.reviews.is_empty() {
            self.status = Status::Review;
        }
        // Same ceiling as the redacted trace. Never truncate a set of reasons.
        if serde_json::to_vec(&self).expect("closed plan report").len()
            > policy::predicates::MAX_TRACE_BYTES
        {
            return self.blocked(BlockCode::LimitExceeded(
                policy::predicates::Limit::TraceBytes,
            ));
        }
        PolicyPlan {
            report: self,
            desired: Some(d),
        }
    }
    fn order_intent(
        &mut self,
        obs: &PlanEvidence,
        ranking: Vec<TrackUid>,
        veto: bool,
    ) -> Result<Option<Vec<TrackUid>>, BlockCode> {
        let reason = |code| note(Scope::File, None, "reorder_audio", code);
        if veto {
            self.reviews.insert(reason("evaluator_review_pending"));
            return Ok(None);
        }
        let members = |uids: &[TrackUid]| uids.iter().copied().collect::<BTreeSet<_>>();
        if ranking.len() != obs.audio.len() || members(&ranking) != members(&obs.audio) {
            return Err(BlockCode::InvalidProjection);
        }
        if !obs.order_verified {
            self.reviews.insert(reason("observed_orders_disagree"));
        } else if obs.audio == ranking {
            self.reasons.insert(reason("audio_order_satisfied"));
        } else if !obs.ordinary_audio {
            self.reviews.insert(reason("audio_protection_unresolved"));
        } else if obs.declared_defaults != 1 {
            self.reviews.insert(reason(if obs.declared_defaults == 0 {
                "no_declared_default"
            } else {
                "multiple_declared_defaults"
            }));
        } else {
            self.reasons.insert(reason("explicit_audio_order_drift"));
            return Ok(Some(ranking));
        }
        Ok(None)
    }
    fn video_intent(
        &mut self,
        obs: &PlanEvidence,
        target: VideoCodec,
        skip: &[InputVideoCodec],
        veto: bool,
        preserve: &BTreeSet<TrackUid>,
    ) -> Option<(TrackUid, VideoCodec)> {
        // No first-video, ordinal or guessing of a primary track.
        let mut videos = obs.videos.iter();
        let Some((
            &uid,
            VideoEvidence {
                codec: Some(observed),
                ordinary,
            },
        )) = videos.next().filter(|_| obs.videos.len() == 1)
        else {
            self.reviews.insert(note(
                Scope::File,
                None,
                "video",
                "unique_video_codec_unverified",
            ));
            return None;
        };
        // The target is always a fixed point, even when skip_codecs is empty.
        let target_name = match target {
            VideoCodec::Hevc => "hevc",
            VideoCodec::Av1 => "av1",
        };
        let accepted = std::iter::once(target_name).chain(skip.iter().map(|c| c.0));
        if super::codec_action(observed.0, accepted) == super::VideoAction::Copy {
            self.reasons
                .insert(note(Scope::Video, Some(uid), "video", "codec_accepted"));
            None
        } else if veto || !ordinary || preserve.contains(&uid) {
            let reason = if preserve.contains(&uid) {
                "preserve_preference"
            } else if veto {
                "evaluator_review_pending"
            } else {
                "ordinary_video_unverified"
            };
            self.reviews
                .insert(note(Scope::Video, Some(uid), "video", reason));
            None
        } else {
            self.reasons.insert(note(
                Scope::Video,
                Some(uid),
                "video",
                "codec_outside_preference",
            ));
            Some((uid, target))
        }
    }
}
