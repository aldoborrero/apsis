//! Read-only comparison at the trial boundary. No conversion to a trial or editor args.
use super::{MAX_TRIAL_BYTES, valid_trial_name};
use crate::{
    media::model::{SourceIdentity, TrackUid},
    plan::policy::{Operation, PlanEvidence, PolicyPlan, Status},
    policy::{Advisory, LibraryId},
};

/// The two declarations are confirmed together; neither member can be omitted.
#[derive(Debug, PartialEq, Eq)]
pub struct LanguagePair {
    pub bibliographic: String,
    pub bcp47: String,
}

/// A literal presentation target, not a request to modify a file.
#[derive(Debug, PartialEq, Eq)]
pub struct AudioMetadataTarget {
    pub uid: TrackUid,
    pub language: LanguagePair,
    pub name: String,
}

#[derive(Clone)]
pub(crate) struct AudioDeclarations {
    pub iso: &'static str,
    pub bcp47: String,
    pub name: Option<String>,
    pub pair_complete: bool,
}

pub(crate) enum AudioSlice {
    CaptureOnly,
    Unverified,
    Bound(TrackUid, AudioDeclarations),
}

pub(crate) struct JointIntent {
    target: AudioMetadataTarget,
    old_name: Option<String>,
}

/// Only two pending fields. The literal ISO member must remain untouched, not
/// be re-serialized along with the new BCP47 member. No FD, writer or permission.
#[derive(Debug, Eq, PartialEq)]
pub struct AudioMetadataDelta<'a> {
    pub uid: TrackUid,
    pub unchanged_iso: &'a str,
    pub insert_bcp47: &'a str,
    pub old_name: Option<&'a str>,
    pub set_name: &'a str,
}

impl JointIntent {
    pub(crate) fn target(&self) -> &AudioMetadataTarget {
        &self.target
    }

    pub(crate) fn uid(&self) -> TrackUid {
        self.target.uid
    }

    /// Intersect the native declarations with the existing collision-checked
    /// naming decision. Do not select a new title, rank, UID, or default here.
    pub(crate) fn from_observation(
        obs: &PlanEvidence,
        a: &Advisory,
    ) -> Result<Option<Self>, &'static str> {
        let AudioSlice::Bound(uid, d) = &obs.joint_audio else {
            return Err("joint_audio_unverified");
        };
        if !(1..=MAX_TRIAL_BYTES).contains(&obs.identity.size) {
            return Err("joint_audio_size_limit");
        }
        if d.pair_complete && a.satisfied_titles.contains(uid) {
            return Ok(None); // fresh query only; cannot confirm the preceding delta
        }
        let name = a
            .titles
            .get(uid)
            .filter(|n| valid_trial_name(n))
            .ok_or("joint_title_required")?;
        if d.pair_complete || d.name.as_ref() == Some(name) {
            return Err("joint_delta_required");
        }
        Ok(Some(Self {
            target: AudioMetadataTarget {
                uid: *uid,
                name: name.clone(),
                language: LanguagePair {
                    bibliographic: d.iso.to_owned(),
                    bcp47: d.bcp47.clone(),
                },
            },
            old_name: d.name.clone(),
        }))
    }
}

impl PolicyPlan {
    /// Compare a complete independent confirmation against this live, native
    /// policy plan. Nothing deserialized (including its public report) is a plan.
    /// Even a match only describes drift; D1 still refuses joint edits.
    #[must_use]
    pub fn compare_audio_metadata(
        &self,
        source: &SourceIdentity,
        revision: &str,
        library: &LibraryId,
        retained_in_order: &[TrackUid],
        target: &AudioMetadataTarget,
    ) -> Option<AudioMetadataDelta<'_>> {
        let r = self.report();
        let d = self.desired()?;
        let intent = d.joint_audio.as_ref()?;
        if r.status != Status::Assessed
            || r.operation != Some(Operation::MetadataOnly)
            || r.blocker.is_some()
            || !r.reviews.is_empty()
            || r.revision != revision
            || r.library != library.as_str()
            || &d.source != source
            || d.retain_tracks != retained_in_order
            || d.video.is_some()
            || d.audio_order.is_some()
            || d.titles.len() != 1
            || d.titles.get(&target.uid) != Some(&target.name)
            || intent.target != *target
        {
            return None;
        }
        Some(AudioMetadataDelta {
            uid: intent.target.uid,
            unchanged_iso: &intent.target.language.bibliographic,
            insert_bcp47: &intent.target.language.bcp47,
            old_name: intent.old_name.as_deref(),
            set_name: &intent.target.name,
        })
    }
}
