use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::num::NonZeroU64;

use cel::{Context, Value};

use super::super::{ProfileId, RuleId};
use super::facts::FIELDS;
use super::{
    CompiledPredicate, CompiledPredicates, EvaluationError, Fact, Field, Limit, MAX_EVALUATIONS,
    MAX_FACT_BYTES, MAX_NODE_VISITS, MAX_TRACE_BYTES, MAX_TRACKS, Scope, Track, TrackFacts,
};
use EvaluationError::LimitExceeded;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Unknown {
    Missing,
    Conflicting,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Truth {
    Known(bool),
    Indeterminate(Vec<(Field, Unknown)>),
}

#[derive(Debug, Eq, PartialEq)]
pub struct PredicateRow<'a> {
    pub rule: &'a RuleId,
    pub scope: Scope,
    pub uid: Option<NonZeroU64>,
    pub truth: Truth,
}

/// Up-front reservations: counts include abstentions and *both* boolean
/// branches. Not wall time, interpreter instrumentation or allocator limits.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Cost {
    pub fact_bytes: usize,
    pub evaluations: usize,
    pub node_visits: usize,
}

impl Cost {
    fn add(&mut self, subjects: usize, nodes: usize) -> Result<(), EvaluationError> {
        self.evaluations = bounded_sum(
            self.evaluations,
            subjects,
            MAX_EVALUATIONS,
            Limit::Evaluations,
        )?;
        let count = subjects
            .checked_mul(nodes)
            .ok_or(LimitExceeded(Limit::NodeVisits))?;
        self.node_visits =
            bounded_sum(self.node_visits, count, MAX_NODE_VISITS, Limit::NodeVisits)?;
        Ok(())
    }

    /// Final gate for B3. Supply the actual serialized size, *including* all
    /// non-predicate rows, before exposing a trace or any decisions.
    pub fn check_trace_bytes(bytes: usize) -> Result<(), EvaluationError> {
        bounded_sum(0, bytes, MAX_TRACE_BYTES, Limit::TraceBytes).map(|_| ())
    }
}

fn bounded_sum(a: usize, b: usize, max: usize, limit: Limit) -> Result<usize, EvaluationError> {
    a.checked_add(b)
        .filter(|n| *n <= max)
        .ok_or(LimitExceeded(limit))
}

#[derive(Debug, Eq, PartialEq)]
pub struct PredicateReport<'a> {
    pub cost: Cost,
    pub rows: Vec<PredicateRow<'a>>,
}

impl CompiledPredicates {
    /// Evaluate a whole resolved profile atomically over a single B3-bound
    /// source. `container` belongs to the source, not individual tracks. B3
    /// must verify source identity/provenance, include every subject in scope
    /// and count *all* inventory tracks (including kinds not exposed to CEL).
    pub fn evaluate(
        &self,
        profile: &ProfileId,
        container: Fact<&str>,
        tracks: &[Track<'_>],
    ) -> Result<PredicateReport<'_>, EvaluationError> {
        self.evaluate_after(profile, container, tracks, Cost::default())
    }

    /// A counterfactual is part of the original request, not a fresh CEL budget.
    pub(crate) fn evaluate_after(
        &self,
        profile: &ProfileId,
        container: Fact<&str>,
        tracks: &[Track<'_>],
        mut cost: Cost,
    ) -> Result<PredicateReport<'_>, EvaluationError> {
        let rules = self
            .profiles
            .get(profile)
            .ok_or(EvaluationError::UnknownProfile)?;
        if tracks.len() > MAX_TRACKS {
            return Err(LimitExceeded(Limit::Tracks));
        }
        let mut subjects = BTreeMap::<Scope, Vec<Option<Track<'_>>>>::new();
        subjects.insert(Scope::File, vec![None]);
        let mut uids = BTreeSet::new();
        let field = Field::FileContainer;
        let prior_evaluations = cost.evaluations;
        cost.fact_bytes = bounded_sum(
            cost.fact_bytes,
            field.checked_bytes(field.read(container, None)?)?,
            MAX_FACT_BYTES,
            Limit::FactBytes,
        )?;
        for &track in tracks {
            if !uids.insert(track.uid) {
                return Err(EvaluationError::DuplicateUid);
            }
            let scope = track.facts.scope();
            for field in FIELDS.into_iter().filter(|f| f.scope() == scope) {
                let size = field.checked_bytes(field.read(container, Some(track.facts))?)?;
                cost.fact_bytes =
                    bounded_sum(cost.fact_bytes, size, MAX_FACT_BYTES, Limit::FactBytes)?;
            }
            subjects.entry(scope).or_default().push(Some(track));
        }
        // Preflight every applicable rule, *before* executing any Program.
        for id in rules {
            let p = &self.programs[id];
            cost.add(subjects.get(&p.scope).map_or(0, Vec::len), p.nodes)?;
        }
        let mut rows = Vec::with_capacity(cost.evaluations - prior_evaluations);
        for (scope, mut group) in subjects {
            group.sort_by_key(|t| t.map(|t| t.uid));
            for track in group {
                for id in rules {
                    let p = &self.programs[id];
                    if p.scope == scope {
                        rows.push(PredicateRow {
                            rule: id,
                            scope,
                            uid: track.map(|t| t.uid),
                            truth: p.run(container, track.map(|t| t.facts))?,
                        });
                    }
                }
            }
        }
        Ok(PredicateReport { cost, rows })
    }
}

impl CompiledPredicate {
    fn run(
        &self,
        file: Fact<&str>,
        track: Option<TrackFacts<'_>>,
    ) -> Result<Truth, EvaluationError> {
        let mut unavailable = Vec::new();
        let mut roots = BTreeMap::<&str, HashMap<&str, Value>>::new();
        for &field in &self.fields {
            match field.read(file, track)? {
                Fact::Known(value) => {
                    let (root, key) = field.keys();
                    roots.entry(root).or_default().insert(key, value.to_cel());
                }
                Fact::Missing => unavailable.push((field, Unknown::Missing)),
                Fact::Conflicting => unavailable.push((field, Unknown::Conflicting)),
            }
        }
        if !unavailable.is_empty() {
            return Ok(Truth::Indeterminate(unavailable));
        }
        let mut ctx = Context::empty();
        for (key, values) in roots {
            ctx.add_variable_from_value(key, values);
        }
        match self.program.execute(&ctx) {
            Ok(Value::Bool(b)) => Ok(Truth::Known(b)),
            _ => Err(EvaluationError::Execution),
        }
    }
}
