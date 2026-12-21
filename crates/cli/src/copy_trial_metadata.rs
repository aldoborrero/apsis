//! Intersection test only: an advisory C plan can veto the fixed copy trial,
//! never authorize a new value, writer or destination. One synthetic movie,
//! one independently confirmed audio title, no output handle or receipt.
use apsis_engine::{
    plan::policy::{Operation, Status},
    policy::{CompiledPolicy, LibraryId},
};

use super::*;

pub(super) struct Confirmation<'a> {
    pub(super) source: &'a SourceIdentity,
    pub(super) revision: &'a str,
    pub(super) edit: &'a MetadataEdit,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Veto {
    Stale,
    Observation,
    Policy,
    FixedTrial,
    CopyFailed,
    Unverified(NotProven),
}

struct Intersection<'a> {
    policy: &'a CompiledPolicy,
    id: LibraryId,
    confirmed: Confirmation<'a>,
}

impl Intersection<'_> {
    // Called only inside the pinned reader. Before: the *whole* sparse delta
    // must equal the confirmation. After: no outstanding operation or review.
    fn corroborate(
        &self,
        mk: Capture<'_>,
        ff: Capture<'_>,
        inventory: &Inventory,
        expected: Operation,
    ) -> bool {
        let Ok(plan) = self.policy.plan_captures(&self.id, mk, ff) else {
            return false;
        };
        let Some(d) = plan.desired() else {
            return false;
        };
        let r = plan.report();
        let edit = self.confirmed.edit;
        r.status == Status::Assessed
            && r.operation == Some(expected)
            && r.blocker.is_none()
            && r.reviews.is_empty()
            && r.revision == self.confirmed.revision
            && d.source == inventory.source
            && d.audio_order.is_none()
            && d.video.is_none()
            && d.retain_tracks
                .iter()
                .copied()
                .map(Some)
                .eq(inventory.tracks.iter().map(|t| t.uid))
            && match expected {
                Operation::MetadataOnly => {
                    d.titles.len() == 1
                        && edit
                            .name
                            .as_ref()
                            .is_some_and(|n| d.titles.get(&edit.uid) == Some(n))
                        && edit.language.is_none()
                        && edit.language_ietf.is_none()
                }
                Operation::Noop => d.titles.is_empty(),
                Operation::Remux | Operation::Transcode => false,
            }
    }

    async fn preflight(
        &self,
        src: &PinnedFixture<'_>,
    ) -> Result<(Inventory, DisposableCopyTrial), Veto> {
        if self.confirmed.source != &src.source || self.confirmed.revision != self.policy.revision()
        {
            return Err(Veto::Stale);
        }
        let (inv, agrees) = observe_pinned(
            &src.file,
            &src.source,
            || src.check(),
            |mk, ff| {
                let inv = build_inventory(mk, ff)?;
                let agrees = self.corroborate(mk, ff, &inv, Operation::MetadataOnly);
                Ok((inv, agrees))
            },
        )
        .await
        .map_err(|_| Veto::Observation)?;
        if !agrees {
            return Err(Veto::Policy);
        }
        let trial = authorize_observation(
            src,
            &inv,
            LibraryKind::Movie,
            self.confirmed.source,
            std::slice::from_ref(self.confirmed.edit),
        )
        .map_err(|_| Veto::FixedTrial)?;
        Ok((inv, trial))
    }
}

pub(super) async fn exercise(
    src: &PinnedFixture<'_>,
    policy: &CompiledPolicy,
    confirmed: Confirmation<'_>,
) -> Result<(), Veto> {
    let run = Intersection {
        policy,
        id: LibraryId::try_from("movies".to_owned()).map_err(|_| Veto::Policy)?,
        confirmed,
    };
    let (inv, trial) = run.preflight(src).await?;
    let TrialOutcome::Unvalidated(candidate) = edit_authorized(src, inv, trial)
        .await
        .map_err(|_| Veto::CopyFailed)?
    else {
        return Err(Veto::Policy);
    };
    candidate
        .verify_with(src, |mk, ff, inv| {
            run.corroborate(mk, ff, inv, Operation::Noop)
                .then_some(())
                .ok_or(Error::Input)
        })
        .await
        .map_err(Veto::Unverified)
}
