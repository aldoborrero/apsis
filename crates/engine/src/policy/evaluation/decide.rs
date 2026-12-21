use super::cel::{Fact, Field, Truth, Unknown};
use super::{
    Advisory, BlockCode, BoundFacts, CompiledPolicy, DecisionLog, DecisionRow, FactRead, ProfileId,
    ResolvedProfile, Scope, TrackUid, cel, preferences,
};
use crate::policy::{
    AudioAction, FileAction, FileReason, RuleDef, SubtitleAction, SubtitleReason, TemplateId,
    naming,
};
use naming::{Incumbent, ReviewReason, Slot, TitleDecision, TitleRequest};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent<'a> {
    Review(&'static str),
    Style(&'a TemplateId),
    Preserve,
}
impl Intent<'_> {
    fn field(self) -> &'static str {
        match self {
            Self::Review(_) => "review",
            Self::Style(_) => "title_style",
            Self::Preserve => "preservation",
        }
    }
}
fn action(def: &RuleDef) -> (i16, Intent<'_>) {
    match def {
        RuleDef::File(r) => {
            let FileAction::RequestReview { reason } = r.action;
            (
                r.priority,
                Intent::Review(match reason {
                    FileReason::ManualCheck => "manual_check",
                    FileReason::ContainerReview => "container_review",
                }),
            )
        }
        RuleDef::Video(r) => (r.priority, Intent::Preserve),
        RuleDef::Audio(r) => (
            r.priority,
            match &r.action {
                AudioAction::UseTitle { template } => Intent::Style(template),
                AudioAction::RequestReview { .. } => Intent::Review("manual_check"),
            },
        ),
        RuleDef::Subtitle(r) => (
            r.priority,
            match &r.action {
                SubtitleAction::UseTitle { template } => Intent::Style(template),
                SubtitleAction::RequestReview { reason } => Intent::Review(match reason {
                    SubtitleReason::ManualCheck => "manual_check",
                    SubtitleReason::OutsidePreference => "outside_preference",
                }),
            },
        ),
    }
}
fn provenance(f: Field) -> &'static str {
    match f {
        Field::FileContainer => "container_declarations",
        Field::VideoDynamicRange => "ffprobe_transfer",
        Field::VideoHeight => "ffprobe_height",
        Field::AudioLanguage | Field::SubtitleLanguage => "bound_language_declarations",
        Field::AudioCodec => "paired_codec",
        Field::AudioChannels => "ffprobe_channels",
        Field::AudioOriginal => "paired_original_flags",
        Field::SubtitleRole => "bound_role_evidence",
    }
}
fn review_reason(r: ReviewReason) -> &'static str {
    match r {
        ReviewReason::MissingFact(s) => match s {
            Slot::Language => "language_unverified",
            Slot::Codec => "codec_unverified",
            Slot::Layout => "layout_unverified",
            Slot::Role => "role_unverified",
        },
        ReviewReason::ConflictingFact(_) => "conflicting_slot",
        ReviewReason::MissingLabel(_) => "missing_label",
        ReviewReason::ProtectedTitle => "protected_title",
        ReviewReason::UncertainTitle => "uncertain_title",
        ReviewReason::NameCollision => "name_collision",
        ReviewReason::InvalidOutput => "invalid_output",
    }
}

type Destination = (Scope, Option<TrackUid>, &'static str);
#[derive(Default)]
struct DestinationRules<'a> {
    unknown: bool,
    matched: Vec<(usize, i16, Intent<'a>)>,
}
fn update(row: &mut DecisionRow, resolution: &'static str, reason: &'static str) {
    row.resolution = resolution;
    row.reason = reason;
}
fn base(trace: &mut DecisionLog, scope: Scope, uid: TrackUid, field: &'static str) -> usize {
    let i = trace.rows.len();
    trace.rows.push(DecisionRow {
        scope,
        uid: Some(uid),
        field,
        rule: None,
        priority: None,
        reads: vec![],
        predicate: "profile_default",
        resolution: "selected",
        reason: "profile_preference",
    });
    i
}
pub(super) fn evaluate(
    policy: &CompiledPolicy,
    p: &ResolvedProfile,
    id: &ProfileId,
    facts: &BoundFacts,
    spent: cel::Cost,
    trace: &mut DecisionLog,
) -> Result<Advisory, BlockCode> {
    let tracks: Vec<_> = facts
        .rows
        .iter()
        .map(|(uid, t)| cel::Track {
            uid: uid.0,
            facts: t.subject(),
        })
        .collect();
    let report = policy
        .predicates
        .evaluate_after(id, facts.container, &tracks, spent)
        .map_err(|e| match e {
            cel::EvaluationError::LimitExceeded(l) => BlockCode::LimitExceeded(l),
            cel::EvaluationError::Execution => BlockCode::PredicateError,
            _ => BlockCode::InvalidProjection,
        })?;
    trace.cost = Some(report.cost);
    let mut veto = BTreeSet::new();
    let groups = gather(policy, report, trace, &mut veto)?;
    let selected = select(&groups, &mut veto, trace)?;
    let mut out = Advisory::default();
    preferences::project(p, facts, &mut out, trace, &veto);
    let batch = prepare(p, facts, selected, &groups, veto, &mut out, trace);
    render(
        policy,
        facts,
        &batch,
        p.normalize_audio_metadata,
        &mut out,
        trace,
    )?;
    Ok(out)
}

type Groups<'a> = BTreeMap<Destination, DestinationRules<'a>>;
type Selected<'a> = BTreeMap<Destination, (Intent<'a>, Vec<usize>)>;
type Veto = BTreeSet<Option<TrackUid>>;
#[derive(Default)]
struct Batch<'a> {
    requests: BTreeMap<TrackUid, TitleRequest<'a>>,
    winners: BTreeMap<TrackUid, Vec<usize>>,
}
fn gather<'a>(
    policy: &'a CompiledPolicy,
    report: cel::PredicateReport<'_>,
    trace: &mut DecisionLog,
    veto: &mut Veto,
) -> Result<Groups<'a>, BlockCode> {
    let mut groups = Groups::new();
    for r in report.rows {
        let (priority, intent) = action(&policy.doc.rules()[r.rule]);
        let field = intent.field();
        let uid = r.uid.map(TrackUid);
        let key = (r.scope, uid, field);
        let idx = trace.rows.len();
        let group = groups.entry(key).or_default();
        let (predicate, resolution, reason) = match &r.truth {
            Truth::Known(true) => {
                group.matched.push((idx, priority, intent));
                ("true", "not_applied", "matched")
            }
            Truth::Known(false) => ("false", "not_applied", "predicate_false"),
            Truth::Indeterminate(_) => {
                group.unknown = true;
                trace.review(r.scope, uid, field, "indeterminate_predicate");
                if field == "review" {
                    veto.insert(uid);
                }
                ("indeterminate", "vetoed", "unverified_read")
            }
        };
        let reads = policy
            .predicates
            .get(r.rule)
            .ok_or(BlockCode::InvalidProjection)?
            .fields()
            .iter()
            .map(|&f| {
                let missing = if let Truth::Indeterminate(fields) = &r.truth {
                    fields.iter().find(|(k, _)| *k == f).map(|p| p.1)
                } else {
                    None
                };
                FactRead {
                    keys: f.keys(),
                    provenance: provenance(f),
                    quality: match missing {
                        None => "known",
                        Some(Unknown::Missing) => "missing",
                        Some(Unknown::Conflicting) => "conflicting",
                    },
                }
            })
            .collect();
        trace.rows.push(DecisionRow {
            scope: r.scope,
            uid,
            field,
            rule: Some(r.rule.as_str().into()),
            priority: Some(priority),
            reads,
            predicate,
            resolution,
            reason,
        });
    }
    Ok(groups)
}
fn select<'a>(
    groups: &Groups<'a>,
    veto: &mut Veto,
    trace: &mut DecisionLog,
) -> Result<Selected<'a>, BlockCode> {
    let mut selected = BTreeMap::new();
    let mut conflict = false;
    for (&(scope, uid, field), group) in groups {
        if field == "review" {
            for &(idx, _, intent) in &group.matched {
                let Intent::Review(reason) = intent else {
                    return Err(BlockCode::InvalidProjection);
                };
                veto.insert(uid);
                trace.review(scope, uid, field, reason);
                let n = group
                    .matched
                    .iter()
                    .filter(|(_, _, i)| *i == intent)
                    .count();
                update(
                    &mut trace.rows[idx],
                    if n > 1 { "coalesced" } else { "selected" },
                    reason,
                );
            }
            continue;
        }
        let Some(&max) = group.matched.iter().map(|(_, priority, _)| priority).max() else {
            continue;
        };
        let top: Vec<_> = group
            .matched
            .iter()
            .copied()
            .filter(|(_, pri, _)| *pri == max)
            .collect();
        let value = top[0].2;
        let different = top.iter().any(|(_, _, i)| *i != value);
        conflict |= different;
        for &(idx, priority, _) in &group.matched {
            let (res, reason) = if priority < max {
                ("shadowed", "lower_priority")
            } else if different {
                ("conflict", "rule_conflict")
            } else if group.unknown {
                ("vetoed", "indeterminate_predicate")
            } else if top.len() > 1 {
                ("coalesced", "equal_preference")
            } else {
                ("selected", "highest_priority")
            };
            update(&mut trace.rows[idx], res, reason);
        }
        if !group.unknown && !different {
            selected.insert(
                (scope, uid, field),
                (
                    value,
                    top.into_iter().map(|(i, _, _)| i).collect::<Vec<_>>(),
                ),
            );
        }
    }
    if conflict {
        for row in &mut trace.rows {
            if matches!(row.resolution, "selected" | "coalesced") {
                update(row, "not_applied", "source_blocked");
            }
        }
        return Err(BlockCode::RuleConflict);
    }
    Ok(selected)
}
fn prepare<'a>(
    p: &'a ResolvedProfile,
    facts: &'a BoundFacts,
    mut selected: Selected<'a>,
    groups: &Groups<'_>,
    mut veto: Veto,
    out: &mut Advisory,
    trace: &mut DecisionLog,
) -> Batch<'a> {
    let mut batch = Batch::default();
    let file_veto = veto.contains(&None);
    for (&uid, r) in &facts.rows {
        let subject = Some(uid);
        let scope = r.scope;
        if let Some(reason) = r.caution {
            trace.review(scope, subject, "protection", reason);
        }
        if scope == Scope::Subtitle {
            if let Fact::Known(tag) = &r.language
                && p.outside_subtitle_review
                    .value
                    .iter()
                    .any(|b| b.as_str() == tag.base())
            {
                veto.insert(subject);
                trace.review(scope, subject, "review", "outside_preference");
            }
            if !matches!(r.role, Fact::Known(_)) {
                trace.review(scope, subject, "role", "unverified_role");
            }
        }
        let blocked = file_veto || veto.contains(&subject);
        if scope == Scope::Video {
            if let Some((Intent::Preserve, idxs)) =
                selected.remove(&(scope, subject, "preservation"))
            {
                if blocked || !matches!(r.range, Fact::Known(_)) {
                    for idx in idxs {
                        update(&mut trace.rows[idx], "vetoed", "review_required");
                    }
                    trace.review(scope, subject, "preservation", "preservation_unverified");
                } else {
                    out.prefer_preserve.insert(uid);
                    trace.review(scope, subject, "preservation", "no_output_proof");
                }
            }
            continue;
        }
        let key = (scope, subject, "title_style");
        let default = if scope == Scope::Audio {
            &p.audio_title
        } else {
            &p.subtitle_title
        };
        let base_row = default
            .value
            .as_ref()
            .map(|_| base(trace, scope, uid, "title_style"));
        if groups.get(&key).is_some_and(|g| g.unknown) {
            if let Some(i) = base_row {
                update(&mut trace.rows[i], "vetoed", "indeterminate_predicate");
            }
            continue;
        }
        let (style, idxs) = if let Some((Intent::Style(style), idxs)) = selected.remove(&key) {
            if let Some(i) = base_row {
                update(&mut trace.rows[i], "shadowed", "rule_priority");
            }
            (style, idxs)
        } else if let Some((style, i)) = default.value.as_ref().zip(base_row) {
            (style, vec![i])
        } else {
            continue;
        };
        if blocked {
            for i in idxs {
                update(&mut trace.rows[i], "vetoed", "review_required");
            }
            continue;
        }
        let (title_facts, mut gate) = r.title();
        // Missing/mixed subtitle role never licenses renaming via a language-only style.
        if scope == Scope::Subtitle && !matches!(r.role, Fact::Known(_)) {
            gate = naming::TitleGate::Uncertain;
        }
        batch.requests.insert(
            uid,
            TitleRequest {
                template: style,
                facts: title_facts,
                gate,
            },
        );
        batch.winners.insert(uid, idxs);
    }
    batch
}
fn title_read(slot: Slot, r: &super::bind::Row) -> FactRead {
    fn quality<T>(f: &Fact<T>) -> &'static str {
        match f {
            Fact::Known(_) => "known",
            Fact::Missing => "missing",
            Fact::Conflicting => "conflicting",
        }
    }
    let (keys, origin, state) = match slot {
        Slot::Language => (
            if r.scope == Scope::Audio {
                Field::AudioLanguage.keys()
            } else {
                Field::SubtitleLanguage.keys()
            },
            "bound_language_declarations",
            quality(&r.language),
        ),
        Slot::Role => (
            Field::SubtitleRole.keys(),
            "bound_role_evidence",
            quality(&r.role),
        ),
        Slot::Codec => (Field::AudioCodec.keys(), "paired_codec", quality(&r.codec)),
        Slot::Layout => (
            ("audio", "layout"),
            "ffprobe_layout_and_channels",
            quality(&r.layout),
        ),
    };
    FactRead {
        keys,
        provenance: origin,
        quality: state,
    }
}
fn render(
    policy: &CompiledPolicy,
    facts: &BoundFacts,
    batch: &Batch<'_>,
    literal: bool,
    out: &mut Advisory,
    trace: &mut DecisionLog,
) -> Result<(), BlockCode> {
    let incumbents = facts
        .incumbents
        .iter()
        .map(|(uid, t)| Incumbent {
            owner: *uid,
            title: t,
        })
        .collect::<Vec<_>>();
    for (uid, decision) in policy
        .templates
        .propose_with_equality(&batch.requests, &incumbents, literal)
        .map_err(|_| BlockCode::InvalidProjection)?
    {
        let (res, reason) = match decision {
            TitleDecision::Unchanged => {
                out.satisfied_titles.insert(uid);
                ("unchanged", "no_drift")
            }
            TitleDecision::Proposed(title) => {
                out.titles.insert(uid, title);
                ("selected", "observed_format")
            }
            TitleDecision::Review(r) => {
                let reason = review_reason(r);
                trace.review(facts.rows[&uid].scope, Some(uid), "title_style", reason);
                ("vetoed", reason)
            }
        };
        if res != "selected" {
            for &idx in &batch.winners[&uid] {
                update(&mut trace.rows[idx], res, reason);
            }
        }
        let row = &facts.rows[&uid];
        let reads = policy
            .templates
            .slots(batch.requests[&uid].template)
            .map(|s| title_read(s, row))
            .collect();
        trace.rows.push(DecisionRow {
            scope: row.scope,
            uid: Some(uid),
            field: "title",
            rule: None,
            priority: None,
            predicate: "presentation",
            reads,
            resolution: res,
            reason,
        });
    }
    Ok(())
}
