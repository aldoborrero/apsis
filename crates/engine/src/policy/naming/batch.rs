use std::collections::{BTreeMap, BTreeSet};

use icu_normalizer::ComposingNormalizer;

use super::{CompiledTemplates, ReviewReason, TitleFacts};
use crate::{media::model::TrackUid, policy::TemplateId};

/// Supplied by B3's protection and title-evidence gates. `Eligible` is for an
/// empty or corroborated technical incumbent only, never raw/unclassified text.
#[derive(Clone, Copy, Debug)]
pub enum TitleGate<'a> {
    Eligible {
        current: &'a str,
    },
    Protected,
    /// A meaningful incumbent: comparison is allowed, replacement never is.
    CompareOnly {
        current: &'a str,
    },
    Uncertain,
}

/// Only for an already-selected style in a source-bound, UID-keyed batch.
#[derive(Clone, Copy, Debug)]
pub struct TitleRequest<'a> {
    pub template: &'a TemplateId,
    pub facts: TitleFacts<'a>,
    pub gate: TitleGate<'a>,
}

/// Reserve *all* observed names, even on unrequested, reviewed or auxiliary
/// streams. None is unattributed, not a wildcard owner. May repeat per owner.
#[derive(Clone, Copy, Debug)]
pub struct Incumbent<'a> {
    pub owner: Option<TrackUid>,
    pub title: &'a str,
}

/// Advisory presentation only. A review retains the observed name.
#[derive(Debug, Eq, PartialEq)]
pub enum TitleDecision {
    Unchanged,
    Review(ReviewReason),
    Proposed(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BatchError {
    UnknownTemplate,
    ScopeMismatch,
}

use crate::media::policy::name_key;

// None in the map denotes a contested or unattributed reservation; it stays reserved.
fn reserve(map: &mut BTreeMap<String, Option<TrackUid>>, key: String, owner: Option<TrackUid>) {
    map.entry(key)
        .and_modify(|held| {
            if *held != owner {
                *held = None;
            }
        })
        .or_insert(owner);
}

fn held_by_other(map: &BTreeMap<String, Option<TrackUid>>, key: &str, uid: TrackUid) -> bool {
    map.get(key).is_some_and(|owner| *owner != Some(uid))
}

impl CompiledTemplates {
    /// Call once per bounded source after binding, rule resolution and protection
    /// checks. Omitting a request preserves its title, not its right to reserve a
    /// name: `incumbents` must include the complete inventory. Does not read media,
    /// authorize edits, infer title eligibility, or choose a fallback template.
    pub fn propose_titles(
        &self,
        requests: &BTreeMap<TrackUid, TitleRequest<'_>>,
        incumbents: &[Incumbent<'_>],
    ) -> Result<BTreeMap<TrackUid, TitleDecision>, BatchError> {
        self.propose_with_equality(requests, incumbents, false)
    }

    pub(crate) fn propose_with_equality(
        &self,
        requests: &BTreeMap<TrackUid, TitleRequest<'_>>,
        incumbents: &[Incumbent<'_>],
        literal: bool,
    ) -> Result<BTreeMap<TrackUid, TitleDecision>, BatchError> {
        let unchanged = |current: &str, target: &str| {
            if literal && current != target {
                TitleDecision::Review(ReviewReason::UncertainTitle)
            } else {
                TitleDecision::Unchanged
            }
        };
        let mut existing = BTreeMap::new();
        let mut by_owner: BTreeMap<TrackUid, BTreeSet<String>> = BTreeMap::new();
        let mut observe = |owner: Option<TrackUid>, title: &str| {
            let key = name_key(title);
            if let Some(uid) = owner {
                by_owner.entry(uid).or_default().insert(key.clone());
            }
            reserve(&mut existing, key, owner);
        };
        for entry in incumbents {
            observe(entry.owner, entry.title);
        }
        let mut decisions = BTreeMap::new();
        let mut pending = BTreeMap::new();
        let mut targets = BTreeMap::new();
        for (&uid, request) in requests {
            let template = self
                .templates
                .get(request.template)
                .ok_or(BatchError::UnknownTemplate)?;
            if template.scope != request.facts.scope() {
                return Err(BatchError::ScopeMismatch);
            }
            let decision = match request.gate {
                TitleGate::CompareOnly { current } => {
                    observe(Some(uid), current);
                    if let Ok(target) = template.render(request.facts, &self.naming)
                        && ComposingNormalizer::new_nfc().normalize(current) == target
                    {
                        unchanged(current, &target)
                    } else {
                        TitleDecision::Review(ReviewReason::ProtectedTitle)
                    }
                }
                TitleGate::Protected => TitleDecision::Review(ReviewReason::ProtectedTitle),
                TitleGate::Uncertain => TitleDecision::Review(ReviewReason::UncertainTitle),
                TitleGate::Eligible { current } => {
                    observe(Some(uid), current);
                    match template.render(request.facts, &self.naming) {
                        Err(reason) => TitleDecision::Review(reason),
                        Ok(target)
                            if ComposingNormalizer::new_nfc().normalize(current) == target =>
                        {
                            unchanged(current, &target)
                        }
                        Ok(target) => {
                            let key = name_key(&target);
                            reserve(&mut targets, key.clone(), Some(uid));
                            pending.insert(uid, (key, target));
                            continue;
                        }
                    }
                }
            };
            decisions.insert(uid, decision);
        }
        // Never rely on another proposal vacating an incumbent or on iteration
        // order. Veto both ends of a contested move so a second pass is stable.
        for (uid, (key, target)) in pending {
            let blocked = held_by_other(&existing, &key, uid)
                || held_by_other(&targets, &key, uid)
                || by_owner.get(&uid).is_some_and(|names| {
                    names.iter().any(|name| held_by_other(&targets, name, uid))
                });
            decisions.insert(
                uid,
                if blocked {
                    TitleDecision::Review(ReviewReason::NameCollision)
                } else {
                    TitleDecision::Proposed(target)
                },
            );
        }
        Ok(decisions)
    }
}
