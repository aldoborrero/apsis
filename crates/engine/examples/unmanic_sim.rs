//! Opt-in, in-memory rehearsal. No plugin, media input or host transport.
use apsis_engine::media::policy::select;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const REFERENCE: &str = include_str!("../../../specs/010-media-policy/reference.toml");
const REVISION: &str = "dde8093f1feed1118369f3a3db516fe83d652d8f10d09e5ce985e97a1d57f84e";
const LEGACY: &str = "synthetic-baseline-v1";
const LIBRARIES: [&str; 5] = ["movies", "tv", "documentaries", "kids", "anime"];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Callback {
    Scan,
    Worker,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Key {
    library: &'static str,
    callback: Callback,
    sample: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Noop,
    Metadata,
    Remux,
    Transcode,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "status", content = "operation", rename_all = "snake_case")]
enum Decision {
    Assessed(Operation),
    Review(Option<Operation>),
    Blocked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Answer {
    input: Key,
    revision: &'static str,
    meaning_version: u8,
    decision: Decision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    MissingPartner,
    Timeout,
    Unavailable,
    Malformed,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    Failure(Failure),
    UnknownLibrary,
    InputMismatch,
    RevisionMismatch,
    Incomparable,
    Conflict,
    Blocked,
    Review,
    DifferentOperation,
}

type Reply = Result<Answer, Failure>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pair {
    baseline: Reply,
    advice: Reply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Category {
    Unattempted,
    Abstained,
    Blocked,
    Review,
    Disagreement,
    Agreement,
}

// Project each side independently. Never serialize an untrusted Answer or request.
#[derive(PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Summary {
    baseline: Result<Decision, Failure>,
    advice: Result<Decision, Failure>,
}

#[derive(Serialize)]
struct Case {
    key: Key,
    outcomes: BTreeSet<Summary>,
    category: Category,
    reasons: BTreeSet<Reason>,
}

fn inspect(
    reply: Reply,
    key: Key,
    revision: &str,
    reasons: &mut BTreeSet<Reason>,
) -> Option<Operation> {
    let answer = match reply {
        Ok(answer) => answer,
        Err(reason) => {
            reasons.insert(Reason::Failure(reason));
            return None;
        }
    };
    if answer.input != key {
        reasons.insert(Reason::InputMismatch);
    }
    if answer.revision != revision {
        reasons.insert(Reason::RevisionMismatch);
    }
    if answer.meaning_version != 1 {
        reasons.insert(Reason::Incomparable);
    }
    match answer.decision {
        Decision::Blocked => {
            reasons.insert(Reason::Blocked);
            None
        }
        Decision::Review(suggestion) => {
            reasons.insert(Reason::Review);
            suggestion
        }
        Decision::Assessed(operation) => Some(operation),
    }
}

fn observe<'a>(request: &'a Value, key: Key, attempts: &[Pair]) -> (&'a Value, Case) {
    let mut reasons = BTreeSet::new();
    if !LIBRARIES.contains(&key.library) {
        reasons.insert(Reason::UnknownLibrary);
    } else if !select(REFERENCE, key.library)
        .is_ok_and(|policy| json!(policy)["revision"] == REVISION)
    {
        reasons.insert(Reason::RevisionMismatch);
    }
    let policy_verified = reasons.is_empty();
    if attempts.windows(2).any(|pair| pair[0] != pair[1]) {
        reasons.insert(Reason::Conflict);
    }
    for pair in attempts {
        let mut flags = BTreeSet::new();
        let legacy = inspect(pair.baseline, key, LEGACY, &mut flags);
        let advice = inspect(pair.advice, key, REVISION, &mut flags);
        if policy_verified
            && flags.iter().all(|r| matches!(r, Reason::Review))
            && legacy.zip(advice).is_some_and(|(a, b)| a != b)
        {
            flags.insert(Reason::DifferentOperation);
        }
        reasons.extend(flags);
    }
    let category = if attempts.is_empty() {
        Category::Unattempted
    } else if reasons.iter().any(|r| {
        !matches!(
            r,
            Reason::Blocked | Reason::Review | Reason::DifferentOperation
        )
    }) {
        Category::Abstained
    } else if reasons.contains(&Reason::Blocked) {
        Category::Blocked
    } else if reasons.contains(&Reason::Review) {
        Category::Review
    } else if reasons.contains(&Reason::DifferentOperation) {
        Category::Disagreement
    } else {
        Category::Agreement
    };
    let library = if LIBRARIES.contains(&key.library) {
        key.library
    } else {
        "unknown"
    };
    (
        request,
        Case {
            key: Key { library, ..key },
            outcomes: attempts
                .iter()
                .map(|pair| Summary {
                    baseline: pair.baseline.map(|a| a.decision),
                    advice: pair.advice.map(|a| a.decision),
                })
                .collect(),
            category,
            reasons,
        },
    )
}

fn fixture(key: Key) -> Vec<Pair> {
    use Decision::{Assessed, Blocked, Review};
    use Operation::{Metadata, Noop, Remux, Transcode};
    let answer = |revision, decision| {
        Ok(Answer {
            input: key,
            revision,
            meaning_version: 1,
            decision,
        })
    };
    let baseline = answer(LEGACY, Assessed(Noop));
    let advice = |decision| answer(REVISION, decision);
    let same = Pair {
        baseline,
        advice: advice(Assessed(Noop)),
    };
    let reply = match key.sample {
        0 => return vec![same, same],
        1 => advice(Assessed(Transcode)),
        2 => advice(Review(Some(Metadata))),
        3 => advice(Blocked),
        4 => Err(Failure::Timeout),
        5 => Err(Failure::Unavailable),
        6 => Err(Failure::Malformed),
        7 => Err(Failure::MissingPartner),
        8 => {
            return vec![
                same,
                Pair {
                    baseline,
                    advice: advice(Assessed(Remux)),
                },
            ];
        }
        _ => return vec![], // interruption before the next attempt
    };
    vec![Pair {
        baseline,
        advice: reply,
    }]
}

type Counts = BTreeMap<Category, usize>;
fn zeros() -> Counts {
    use Category::{Abstained, Agreement, Blocked, Disagreement, Review, Unattempted};
    [
        Unattempted,
        Abstained,
        Blocked,
        Review,
        Disagreement,
        Agreement,
    ]
    .map(|c| (c, 0))
    .into()
}

struct Safeguards {
    writers: Option<u8>,
    rollback_owner: bool,
    rollback_steps: bool,
}

fn readiness(counts: &Counts, safeguards: &Safeguards) -> Value {
    let mut blockers = vec![
        "coverage_and_error_thresholds_not_approved",
        "population_loss_evidence_missing",
    ];
    if counts[&Category::Agreement] == 0
        || counts
            .iter()
            .any(|(&category, &n)| category != Category::Agreement && n > 0)
    {
        blockers.push("unresolved_comparisons");
    }
    if safeguards.writers != Some(1) {
        blockers.push("sole_writer_not_verified");
    }
    if !safeguards.rollback_owner {
        blockers.push("rollback_owner_missing");
    }
    if !safeguards.rollback_steps {
        blockers.push("rollback_steps_missing");
    }
    json!({
        "state":"undetermined", "blockers":blockers,
        "limits":{"coverage":null,"error":null},
        "unresolved_losses":["track_and_metadata_preservation", "normalization_outside_lab"],
        "stop_on":["possible_loss","unexplained_difference","missing_evidence","writer_overlap","limit_breach"],
        "handover":["freeze_admission","drain_and_reconcile","fence_old_writer","verify_zero","grant_exclusive_lease","verify_one_before_resume"],
        "rollback_owner_assigned":safeguards.rollback_owner,
        "rollback":["freeze_admission","drain_or_quarantine","fence_candidate","verify_zero","verify_backups_and_restore","restore_previous_policy_and_exclusive_writer","verify_integrity_and_one_writer"]
    })
}

fn simulate(request: &Value) -> Value {
    let mut cases = Vec::new();
    let mut total = zeros();
    let mut libraries = BTreeMap::new();
    let mut callbacks = BTreeMap::new();
    let mut schedule = BTreeSet::new();
    for library in LIBRARIES {
        for callback in [Callback::Scan, Callback::Worker] {
            for sample in 0..10 {
                schedule.insert(Key {
                    library,
                    callback,
                    sample,
                });
            }
        }
    }
    for key in schedule {
        let attempts = fixture(key);
        let (_, case) = observe(request, key, &attempts);
        for counts in [
            &mut total,
            libraries.entry(key.library).or_insert_with(zeros),
            callbacks.entry(key.callback).or_insert_with(zeros),
        ] {
            *counts.entry(case.category).or_default() += 1;
        }
        cases.push(case);
    }
    let safeguards = Safeguards {
        writers: None,
        rollback_owner: false,
        rollback_steps: false,
    };
    json!({"version":1,"synthetic":true,"baseline_revision":LEGACY,"advice_revision":REVISION,
        "cases":cases,"overall":total,"libraries":libraries,"callbacks":callbacks,
        "readiness":readiness(&total,&safeguards)})
}

fn request() -> Value {
    json!({"queue":true,"command":["synthetic-private-command"],"repeat":true,
        "destination":"synthetic-private-file.mkv","nested":{"title":"synthetic-private-title"}})
}

fn main() {
    println!("{}", simulate(&request()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use Category::{Abstained, Agreement, Blocked, Disagreement, Review, Unattempted};

    const KEY: Key = Key {
        library: "tv",
        callback: Callback::Scan,
        sample: 0,
    };

    #[test]
    fn identity_and_precedence_across_both_callbacks() {
        let data = request();
        let original = data.clone();
        let expected = [
            Agreement,
            Disagreement,
            Review,
            Blocked,
            Abstained,
            Abstained,
            Abstained,
            Abstained,
            Abstained,
            Unattempted,
        ];
        for library in LIBRARIES {
            for callback in [Callback::Scan, Callback::Worker] {
                for (sample, category) in (0..10).zip(expected) {
                    let key = Key {
                        library,
                        callback,
                        sample,
                    };
                    let (returned, case) = observe(&data, key, &fixture(key));
                    assert!(std::ptr::eq(returned, &data));
                    assert_eq!(returned, &original);
                    assert_eq!(case.category, category);
                    if category == Agreement {
                        assert_eq!(case.outcomes.len(), 1);
                    }
                    if category == Review {
                        assert!(case.reasons.contains(&Reason::DifferentOperation));
                        assert_eq!(
                            json!(case)["outcomes"][0]["advice"]["Ok"],
                            json!({"status":"review","operation":"metadata"})
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn only_bound_and_comparable_answers_count() {
        let pair = fixture(KEY)[0];
        let valid = pair.advice.unwrap();
        for answer in [
            Answer {
                input: Key { sample: 1, ..KEY },
                ..valid
            },
            Answer {
                input: Key {
                    callback: Callback::Worker,
                    ..KEY
                },
                ..valid
            },
            Answer {
                input: Key {
                    library: "kids",
                    ..KEY
                },
                ..valid
            },
            Answer {
                revision: "",
                ..valid
            },
            Answer {
                meaning_version: 2,
                ..valid
            },
        ] {
            let bad = Pair {
                advice: Ok(answer),
                ..pair
            };
            assert_eq!(observe(&request(), KEY, &[bad]).1.category, Abstained);
        }
        let stale = Pair {
            baseline: pair.advice,
            ..pair
        };
        assert_eq!(observe(&request(), KEY, &[stale]).1.category, Abstained);
        let unknown = Key {
            library: "synthetic-private-library",
            ..KEY
        };
        let case = observe(&request(), unknown, &fixture(unknown)).1;
        assert_eq!(case.category, Abstained);
        assert!(!json!(case).to_string().contains("synthetic-private"));
    }

    #[test]
    fn conflicting_replay_keeps_independent_reasons_in_any_order() {
        let mut pair = fixture(KEY)[0];
        pair.baseline.as_mut().unwrap().decision = Decision::Blocked;
        pair.advice.as_mut().unwrap().decision = Decision::Review(None);
        let case = observe(&request(), KEY, &[pair, pair]).1;
        assert_eq!(case.category, Blocked);
        assert!(case.reasons.contains(&Reason::Review));
        let failed = Pair {
            baseline: Err(Failure::Timeout),
            ..pair
        };
        for attempts in [[pair, failed, pair], [failed, pair, pair]] {
            let case = observe(&request(), KEY, &attempts).1;
            assert_eq!(case.category, Abstained);
            assert!(
                case.reasons
                    == BTreeSet::from([
                        Reason::Conflict,
                        Reason::Blocked,
                        Reason::Review,
                        Reason::Failure(Failure::Timeout)
                    ])
            );
        }
    }

    #[test]
    fn all_partitions_reconcile_without_private_fields() {
        let report = simulate(&request());
        assert!(!report.to_string().contains("synthetic-private"));
        let cases = report["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 100);
        assert_eq!(
            cases
                .iter()
                .map(|c| c["key"].to_string())
                .collect::<BTreeSet<_>>()
                .len(),
            100
        );
        let expected = |n: usize| json!({"agreement":n,"disagreement":n,"blocked":n,"review":n,"abstained":5*n,"unattempted":n});
        assert_eq!(report["overall"], expected(10));
        for library in LIBRARIES {
            assert_eq!(report["libraries"][library], expected(2));
        }
        for callback in ["scan", "worker"] {
            assert_eq!(report["callbacks"][callback], expected(5));
        }
        assert!(
            report["readiness"]["blockers"]
                .to_string()
                .contains("unresolved_comparisons")
        );
    }

    #[test]
    fn perfect_agreement_cannot_approve_a_pilot() {
        let mut counts = zeros();
        counts.insert(Agreement, 100);
        for writers in [None, Some(0), Some(1), Some(2), Some(3)] {
            for rollback_owner in [true, false] {
                for rollback_steps in [true, false] {
                    let report = readiness(
                        &counts,
                        &Safeguards {
                            writers,
                            rollback_owner,
                            rollback_steps,
                        },
                    );
                    assert_eq!(report["state"], "undetermined");
                    let blockers = report["blockers"].as_array().unwrap();
                    assert!(
                        blockers.contains(&json!("coverage_and_error_thresholds_not_approved"))
                    );
                    assert_eq!(
                        blockers.contains(&json!("sole_writer_not_verified")),
                        writers != Some(1)
                    );
                    assert_eq!(
                        blockers.contains(&json!("rollback_owner_missing")),
                        !rollback_owner
                    );
                    assert_eq!(
                        blockers.contains(&json!("rollback_steps_missing")),
                        !rollback_steps
                    );
                    assert!(!blockers.contains(&json!("unresolved_comparisons")));
                }
            }
        }
    }
}
