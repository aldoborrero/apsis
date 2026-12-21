//! Compile once and evaluate only immutable facts. Neither an evaluation nor
//! its redacted explanation is an executable plan.
mod bind;
mod decide;
mod preferences;
#[cfg(unix)]
pub(crate) use bind::bind_for_policy;
#[cfg(unix)]
pub use bind::bind_observation;
pub(crate) use bind::source_id;
pub use bind::{BoundFacts, bind_facts};

use super::{
    LibraryId, ProfileId, ResolvedDocument, ResolvedProfile, StructureError, naming,
    naming::CompiledTemplates,
    predicates::{self as cel, CompiledPredicates, Cost, Limit, Scope},
    resolve_document,
};
use crate::media::{
    coverage::VariantCoverage,
    model::{Capture, TrackUid},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error(transparent)]
    Structure(#[from] StructureError),
    #[error(transparent)]
    Predicate(#[from] cel::CompileError),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown_library")]
pub struct UnknownLibrary;
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "code", content = "limit")]
pub enum BlockCode {
    SourceMismatch,
    Inventory,
    IncompleteJoin,
    CaptureLimit,
    LimitExceeded(Limit),
    RuleConflict,
    PredicateError,
    InvalidProjection,
}
#[derive(Clone, Copy)]
enum Gate {
    Eligible,
    CompareOnly,
    Protected,
    Uncertain,
}

pub struct CompiledPolicy {
    doc: ResolvedDocument,
    templates: CompiledTemplates,
    predicates: CompiledPredicates,
    revision: String,
}
pub fn compile_policy(bytes: &[u8]) -> Result<CompiledPolicy, ConfigError> {
    let doc = resolve_document(bytes)?;
    let templates = naming::compile_templates(&doc)?;
    let predicates = CompiledPredicates::compile(&doc)?;
    let mut hash = Sha256::new();
    hash.update(b"apsis:policy:v1:catalog-v1:limits-v1\0");
    hash.update(bytes);
    Ok(CompiledPolicy {
        doc,
        templates,
        predicates,
        revision: format!("{:x}", hash.finalize()),
    })
}
impl CompiledPolicy {
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn resolve(&self, id: &LibraryId) -> Result<&ResolvedProfile, UnknownLibrary> {
        self.doc.for_library(id).ok_or(UnknownLibrary)
    }
    #[must_use]
    pub fn libraries(&self) -> &BTreeMap<LibraryId, ProfileId> {
        self.doc.libraries()
    }
    /// A binding failure still returns a terminal, redacted explanation, without
    /// trusting either source on mismatch. The direct bound API reuses evidence.
    pub fn evaluate_captures(
        &self,
        id: &LibraryId,
        mkv: Capture<'_>,
        ff: Capture<'_>,
    ) -> Result<Evaluation, UnknownLibrary> {
        let p = self.resolve(id)?;
        self.evaluate_binding(id, p, mkv, ff, bind_facts(mkv, ff))
    }
    #[cfg(unix)]
    pub fn evaluate_observation(
        &self,
        id: &LibraryId,
        mkv: Capture<'_>,
        ff: Capture<'_>,
        obs: &crate::media::validation::physical::TrackObservation,
    ) -> Result<Evaluation, UnknownLibrary> {
        let p = self.resolve(id)?;
        self.evaluate_binding(id, p, mkv, ff, bind_for_policy(mkv, ff, obs, false))
    }
    fn evaluate_binding(
        &self,
        id: &LibraryId,
        p: &ResolvedProfile,
        mkv: Capture<'_>,
        ff: Capture<'_>,
        facts: Result<BoundFacts, BlockCode>,
    ) -> Result<Evaluation, UnknownLibrary> {
        match facts {
            Ok(bound) => self.evaluate(id, &bound),
            Err(e) => {
                let source = (e != BlockCode::SourceMismatch && mkv.source == ff.source)
                    .then(|| bind::source_id(mkv.source));
                Ok(self
                    .header(id, p, source.as_deref())
                    .finish(Err(e), DecisionLog::default()))
            }
        }
    }
    pub fn evaluate(
        &self,
        id: &LibraryId,
        facts: &BoundFacts,
    ) -> Result<Evaluation, UnknownLibrary> {
        self.evaluate_after(id, facts, Cost::default())
    }
    pub(crate) fn evaluate_after(
        &self,
        id: &LibraryId,
        facts: &BoundFacts,
        spent: Cost,
    ) -> Result<Evaluation, UnknownLibrary> {
        let profile = self.resolve(id)?;
        let mut log = DecisionLog::default();
        let result = if profile.normalize_audio_metadata
            && matches!(
                facts.planning.joint_audio,
                crate::media::execution::AudioSlice::CaptureOnly
            ) {
            Err(BlockCode::InvalidProjection)
        } else {
            decide::evaluate(
                self,
                profile,
                &self.doc.libraries()[id],
                facts,
                spent,
                &mut log,
            )
        };
        Ok(self
            .header(id, profile, Some(&facts.source))
            .finish(result, log))
    }
    fn header(&self, id: &LibraryId, p: &ResolvedProfile, source: Option<&str>) -> ExplainV1 {
        let origin = |id: &Option<ProfileId>| id.as_ref().map(|s| s.as_str().to_owned());
        ExplainV1 {
            explain_version: 1,
            policy_version: 1,
            catalog_version: 1,
            limits_version: 1,
            revision: self.revision.clone(),
            library: id.as_str().into(),
            profile: self.doc.libraries()[id].as_str().into(),
            lineage: p.lineage.iter().map(|p| p.as_str().to_owned()).collect(),
            source: source.map(str::to_owned),
            defaults: BTreeMap::from([
                ("audio_order", origin(&p.audio_order.origin)),
                ("subtitle_order", origin(&p.subtitle_order.origin)),
                ("coverage_variants", origin(&p.coverage_variants.origin)),
                (
                    "outside_subtitle_review",
                    origin(&p.outside_subtitle_review.origin),
                ),
                (
                    "prefer_original_audio",
                    origin(&p.prefer_original_audio.origin),
                ),
                ("audio_title", origin(&p.audio_title.origin)),
                ("subtitle_title", origin(&p.subtitle_title.origin)),
                ("rules", origin(&p.rules.origin)),
            ]),
            rows: vec![],
            reviews: BTreeSet::new(),
            status: "advisory",
            blocker: None,
            cost: None,
            trace_bytes: 0,
            limits: TraceLimits::V1,
        }
    }
}
/// A local preference, never an edit. Titles and coverage are NOT part of the
/// redacted serialization. Rankings describe retained subjects, not selectors.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Advisory {
    /// Typed evaluator cautions; consumers never need to interpret explain rows.
    pub reviews: BTreeSet<Review>,
    pub titles: BTreeMap<TrackUid, String>,
    pub(crate) satisfied_titles: BTreeSet<TrackUid>,
    pub prefer_preserve: BTreeSet<TrackUid>,
    pub audio_ranking: Vec<TrackUid>,
    pub subtitle_ranking: Vec<TrackUid>,
    pub preferred_original: Option<TrackUid>,
    pub coverage: BTreeMap<String, VariantCoverage>,
}
#[derive(Debug)]
pub struct Evaluation {
    decision: Result<Advisory, BlockCode>,
    trace: ExplainV1,
}
impl Evaluation {
    #[must_use]
    pub fn advisory(&self) -> Option<&Advisory> {
        self.decision.as_ref().ok()
    }
    pub(crate) fn into_decision(self) -> Result<Advisory, BlockCode> {
        self.decision
    }
    #[must_use]
    pub fn explanation(&self) -> &ExplainV1 {
        &self.trace
    }
}
#[must_use]
pub fn explain(evaluation: &Evaluation) -> &ExplainV1 {
    evaluation.explanation()
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ExplainV1 {
    pub explain_version: u8,
    pub policy_version: u8,
    pub catalog_version: u8,
    pub limits_version: u8,
    pub revision: String,
    pub library: String,
    pub profile: String,
    pub lineage: Vec<String>,
    pub source: Option<String>,
    pub status: &'static str,
    pub blocker: Option<BlockCode>,
    pub defaults: BTreeMap<&'static str, Option<String>>,
    /// Completed preflight reservation, not the number of CEL calls (abstentions
    /// are charged). None means no reservation was returned, not zero work.
    pub cost: Option<Cost>,
    pub limits: TraceLimits,
    pub trace_bytes: usize,
    pub rows: Vec<DecisionRow>,
    pub reviews: BTreeSet<Review>,
}
#[derive(Debug, Copy, Clone, Serialize, PartialEq, Eq)]
pub struct TraceLimits {
    pub evaluations: usize,
    pub node_visits: usize,
    pub fact_bytes: usize,
    pub trace_bytes: usize,
    pub tracks: usize,
    pub field_bytes: usize,
}
impl TraceLimits {
    const V1: Self = Self {
        evaluations: cel::MAX_EVALUATIONS,
        node_visits: cel::MAX_NODE_VISITS,
        fact_bytes: cel::MAX_FACT_BYTES,
        trace_bytes: cel::MAX_TRACE_BYTES,
        tracks: cel::MAX_TRACKS,
        field_bytes: cel::MAX_FIELD_BYTES,
    };
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Review {
    pub scope: Scope,
    pub uid: Option<TrackUid>,
    pub field: &'static str,
    pub reason: &'static str,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DecisionRow {
    pub scope: Scope,
    pub uid: Option<TrackUid>,
    pub field: &'static str,
    pub rule: Option<String>,
    pub priority: Option<i16>,
    pub reads: Vec<FactRead>,
    pub predicate: &'static str,
    pub resolution: &'static str,
    pub reason: &'static str,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct FactRead {
    pub keys: (&'static str, &'static str),
    pub provenance: &'static str,
    pub quality: &'static str,
}
#[derive(Default)]
struct DecisionLog {
    rows: Vec<DecisionRow>,
    reviews: BTreeSet<Review>,
    cost: Option<Cost>,
}
impl DecisionLog {
    fn review(
        &mut self,
        scope: Scope,
        uid: Option<TrackUid>,
        field: &'static str,
        reason: &'static str,
    ) {
        self.reviews.insert(Review {
            scope,
            uid,
            field,
            reason,
        });
    }
}
impl ExplainV1 {
    fn blocked(&mut self, code: BlockCode) {
        self.blocker = Some(code);
        self.status = "blocked";
    }
    fn finish(mut self, mut decision: Result<Advisory, BlockCode>, log: DecisionLog) -> Evaluation {
        self.rows = log.rows;
        self.cost = log.cost;
        if let Ok(ref mut a) = decision {
            a.reviews.clone_from(&log.reviews);
        } else if let Err(code) = decision {
            self.blocked(code);
        }
        self.reviews = log.reviews;
        self.rows.sort_by(|a, b| {
            (a.scope, a.uid, a.field, b.priority, &a.rule)
                .cmp(&(b.scope, b.uid, b.field, a.priority, &b.rule))
        });
        // Include the size field itself in the actual compact wire length.
        loop {
            let bytes = serde_json::to_vec(&self)
                .expect("closed JSON trace types")
                .len();
            if Cost::check_trace_bytes(bytes).is_err() {
                self.blocked(BlockCode::LimitExceeded(Limit::TraceBytes));
                self.rows.clear();
                self.reviews.clear();
                decision = Err(BlockCode::LimitExceeded(Limit::TraceBytes));
            } else if bytes == self.trace_bytes {
                break;
            }
            self.trace_bytes = bytes;
        }
        Evaluation {
            decision,
            trace: self,
        }
    }
}
