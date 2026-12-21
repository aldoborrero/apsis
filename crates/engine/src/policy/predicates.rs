//! Admission and evaluation of the boolean, read-only CEL subset. No action
//! is evaluated here. Keep this table with the resolved document of the same
//! revision; a predicate table alone is not a validated policy.

use std::collections::{BTreeMap, BTreeSet};

use cel::Program;

use super::{
    AudioAction, ProfileId, ResolvedDocument, RuleDef, RuleId, SubtitleAction, TemplateId,
};

mod admission;
mod evaluate;
mod facts;
#[cfg(test)]
mod tests;

pub use evaluate::{Cost, PredicateReport, PredicateRow, Truth, Unknown};
pub use facts::{Fact, Field, Track, TrackFacts};

pub const MAX_TRACKS: usize = 128;
pub const MAX_FIELD_BYTES: usize = 256;
pub const MAX_FACT_BYTES: usize = 1024 * 1024;
pub const MAX_EVALUATIONS: usize = 2048;
pub const MAX_NODE_VISITS: usize = 32_768;
/// Applies to the *complete serialized trace*, not just its predicate rows.
/// The final report assembler must enforce this before returning any intents.
pub const MAX_TRACE_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    File,
    Video,
    Audio,
    Subtitle,
}

impl Scope {
    fn of(def: &RuleDef) -> Self {
        match def {
            RuleDef::File(_) => Self::File,
            RuleDef::Video(_) => Self::Video,
            RuleDef::Audio(_) => Self::Audio,
            RuleDef::Subtitle(_) => Self::Subtitle,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    WhenBytes,
    OpeningDelimiters,
    Nodes,
    Depth,
    LiteralBytes,
    Tracks,
    FieldBytes,
    FactBytes,
    Evaluations,
    NodeVisits,
    TraceBytes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AdmissionError {
    #[error("unsupported_predicate")]
    UnsupportedPredicate,
    #[error("limit_exceeded: {0:?}")]
    LimitExceeded(Limit),
}

/// IDs have already passed structural admission. Never include CEL source,
/// vendor diagnostics, observed literals or operator-provided labels.
#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum CompileError {
    #[error("{cause} at rules.{}.when", rule.as_str())]
    Predicate { rule: RuleId, cause: AdmissionError },
    #[error("rule_conflict at profiles.{}.rules: {}, {}", profile.as_str(), first.as_str(), second.as_str())]
    RuleConflict {
        profile: ProfileId,
        first: RuleId,
        second: RuleId,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EvaluationError {
    #[error("limit_exceeded: {0:?}")]
    LimitExceeded(Limit),
    #[error("unknown_profile")]
    UnknownProfile,
    #[error("duplicate_uid")]
    DuplicateUid,
    #[error("invalid_fact: {0:?}")]
    InvalidFact(Field),
    #[error("predicate_execution_error")]
    Execution,
}

pub struct CompiledPredicate {
    program: Program,
    scope: Scope,
    fields: BTreeSet<Field>,
    nodes: usize,
    depth: usize,
}

impl CompiledPredicate {
    #[must_use]
    pub fn scope(&self) -> Scope {
        self.scope
    }
    #[must_use]
    pub fn fields(&self) -> &BTreeSet<Field> {
        &self.fields
    }
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes
    }
    #[must_use]
    pub fn depth(&self) -> usize {
        self.depth
    }
    /// Equality of the admitted CEL trees ignoring parser IDs (not a proof of
    /// logical equivalence). Parentheses, spacing and quote choice disappear.
    #[must_use]
    pub fn same_condition(&self, other: &Self) -> bool {
        self.scope == other.scope
            && admission::same_tree(self.program.expression(), other.program.expression())
    }
}

pub struct CompiledPredicates {
    programs: BTreeMap<RuleId, CompiledPredicate>,
    profiles: BTreeMap<ProfileId, Vec<RuleId>>,
}

fn title_setting(rule: &RuleDef) -> Option<(i16, &TemplateId)> {
    match rule {
        RuleDef::Audio(r) => match &r.action {
            AudioAction::UseTitle { template } => Some((r.priority, template)),
            AudioAction::RequestReview { .. } => None,
        },
        RuleDef::Subtitle(r) => match &r.action {
            SubtitleAction::UseTitle { template } => Some((r.priority, template)),
            SubtitleAction::RequestReview { .. } => None,
        },
        RuleDef::File(_) | RuleDef::Video(_) => None,
    }
}

impl CompiledPredicates {
    /// Compile every rule exactly once for this snapshot (including orphans),
    /// then reject evident conflicts *within* any resolved profile. The only
    /// divergent writes to one policy field in v1 are different title styles:
    /// review reasons are additive, and preserve has only one value.
    pub fn compile(doc: &ResolvedDocument) -> Result<Self, CompileError> {
        let mut programs = BTreeMap::new();
        for (id, def) in doc.rules() {
            let compiled = admission::compile(Scope::of(def), def.when()).map_err(|cause| {
                CompileError::Predicate {
                    rule: id.clone(),
                    cause,
                }
            })?;
            programs.insert(id.clone(), compiled);
        }
        let mut profiles = BTreeMap::new();
        for (profile, resolved) in doc.profiles() {
            let mut ids = resolved.rules.value.clone();
            ids.sort(); // diagnostics only; never choose a winning rule by order
            for (i, first) in ids.iter().enumerate() {
                let Some((priority, value)) = title_setting(&doc.rules()[first]) else {
                    continue;
                };
                for second in &ids[i + 1..] {
                    if title_setting(&doc.rules()[second])
                        .is_some_and(|(p, v)| p == priority && v != value)
                        && programs[first].same_condition(&programs[second])
                    {
                        return Err(CompileError::RuleConflict {
                            profile: profile.clone(),
                            first: first.clone(),
                            second: second.clone(),
                        });
                    }
                }
            }
            profiles.insert(profile.clone(), ids);
        }
        Ok(Self { programs, profiles })
    }

    #[must_use]
    pub fn get(&self, id: &RuleId) -> Option<&CompiledPredicate> {
        self.programs.get(id)
    }
}
