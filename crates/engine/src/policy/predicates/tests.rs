use std::fmt::Write as _;
use std::num::NonZeroU64;

use super::super::resolve_document;
use super::admission::compile;
use super::*;

fn assert_rejected(source: &str, scope: Scope, expected: AdmissionError) {
    assert!(
        matches!(compile(scope, source), Err(e) if e == expected),
        "{source}"
    );
}

fn profile() -> ProfileId {
    ProfileId::try_from("p".to_owned()).unwrap()
}

fn uid(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}

fn audio(n: u64) -> Track<'static> {
    Track {
        uid: uid(n),
        facts: TrackFacts::Audio {
            language: Fact::Known("en"),
            codec: Fact::Known("aac"),
            channels: Fact::Known(2),
            original: Fact::Known(false),
        },
    }
}

fn document(ids: &[&str], definitions: &str) -> ResolvedDocument {
    let source =
        format!("policy_version=1\n[libraries]\nl='p'\n[profiles.p]\nrules={ids:?}\n{definitions}");
    resolve_document(source.as_bytes()).unwrap()
}

fn rule(id: &str, scope: Scope, when: &str) -> String {
    let (scope, action) = match scope {
        Scope::File => ("file", "kind='request_review',reason='manual_check'"),
        Scope::Video => ("video", "kind='prefer_preserve'"),
        Scope::Audio => ("audio", "kind='request_review',reason='manual_check'"),
        Scope::Subtitle => ("subtitle", "kind='request_review',reason='manual_check'"),
    };
    format!("[rules.{id}]\nscope='{scope}'\npriority=10\nwhen={when:?}\naction={{{action}}}\n")
}

#[test]
fn hypothetical_pass_has_only_the_remaining_request_budget() {
    let rules = CompiledPredicates::compile(&document(
        &["a"],
        &rule("a", Scope::Audio, "audio.codec == 'aac'"),
    ))
    .unwrap();
    let eval = |cost| rules.evaluate_after(&profile(), Fact::Known("matroska"), &[audio(1)], cost);
    let first = eval(Cost::default()).unwrap().cost;
    let second = eval(first).unwrap();
    assert_eq!(second.cost.evaluations, first.evaluations * 2);
    assert_eq!(second.cost.node_visits, first.node_visits * 2);
    assert_eq!(second.cost.fact_bytes, first.fact_bytes * 2);
    assert_eq!(second.rows.len(), 1);
    for (prior, limit) in [
        (
            Cost {
                evaluations: MAX_EVALUATIONS,
                ..first
            },
            Limit::Evaluations,
        ),
        (
            Cost {
                node_visits: MAX_NODE_VISITS,
                ..first
            },
            Limit::NodeVisits,
        ),
        (
            Cost {
                fact_bytes: MAX_FACT_BYTES,
                ..first
            },
            Limit::FactBytes,
        ),
    ] {
        assert_eq!(
            eval(prior).unwrap_err(),
            EvaluationError::LimitExceeded(limit)
        );
    }
}

#[test]
fn admitted_ast_metadata_and_equality_have_no_parser_ids() {
    let a = compile(Scope::Audio, "audio.codec == 'aac' && audio.channels == 2").unwrap();
    let b = compile(
        Scope::Audio,
        " (audio.codec==\"aac\") && (audio.channels==2) ",
    )
    .unwrap();
    assert_eq!(a.node_count(), 9); // and + 2*(equals + select + ident + literal)
    assert_eq!(a.depth(), 4);
    assert_eq!(a.scope(), Scope::Audio);
    assert_eq!(
        a.fields(),
        &BTreeSet::from([Field::AudioCodec, Field::AudioChannels])
    );
    assert!(a.same_condition(&b));
    assert!(!a.same_condition(
        &compile(Scope::Audio, "audio.codec != 'aac' && audio.channels == 2").unwrap()
    ));
    assert!(
        !compile(Scope::Audio, "true")
            .unwrap()
            .same_condition(&compile(Scope::Video, "true").unwrap())
    );
}

#[test]
fn denies_unknown_nodes_calls_scopes_and_types_including_dead_branches() {
    for s in [
        "1",
        "'en'",
        "audio.channels",
        "audio",
        "unknown.x",
        "file.path == '/tmp/secret'",
        "audio.title == 'title'",
        "audio.codec.raw == 'aac'",
        "audio.channels == audio.channels",
        "true == false",
        "2 == audio.channels",
        "audio.channels == '2'",
        "audio.codec < 'aac'",
        "audio.original > false",
        "!audio.codec",
        "true || video.height > 8",
        "false && audio.missing",
        "true || audio.channels",
        ".audio.original",
        "audio.original == null",
        "audio.channels == 2.0",
        "audio.channels == 2u",
        "audio.channels == 0",
        "audio.channels == -1",
        "audio.channels == 4294967296",
        "audio.channels + 1 == 3",
        "audio.codec == b'aac'",
        "audio.codec == 'AAC'",
        "audio.language == 'es-Latn-ES'",
        "audio.language == 'spa'",
        "audio.codec == 'free_text'",
        "has(audio.original)",
        "[1].all(x,x==1)",
        "audio.codec.matches('.*')",
        "size(audio.codec) > 0",
        "audio['original']",
        "{'a': true}",
        "true ? true : false",
        "audio.codec in ['aac']",
        "true || false // ignored",
        "!!false",
        "! !true",
        "'",
        "true &&",
        "audio.original\u{202e}",
    ] {
        assert_rejected(s, Scope::Audio, AdmissionError::UnsupportedPredicate);
    }
    assert_rejected(
        "audio.original",
        Scope::File,
        AdmissionError::UnsupportedPredicate,
    );
    assert_rejected(
        "subtitle.role == 'mixed'",
        Scope::Subtitle,
        AdmissionError::UnsupportedPredicate,
    );
    assert_rejected(
        "video.dynamic_range == 'unknown'",
        Scope::Video,
        AdmissionError::UnsupportedPredicate,
    );
}

#[test]
fn bounded_before_and_after_cel_parser() {
    use AdmissionError::LimitExceeded;
    assert!(compile(Scope::File, &format!("true{}", " ".repeat(188))).is_ok());
    assert_rejected(
        &format!("true{}", " ".repeat(189)),
        Scope::File,
        LimitExceeded(Limit::WhenBytes),
    );
    assert_rejected(
        &"[".repeat(13),
        Scope::File,
        LimitExceeded(Limit::OpeningDelimiters),
    );
    assert_rejected(
        &format!("file.container == '{}'", "(".repeat(13)),
        Scope::File,
        LimitExceeded(Limit::OpeningDelimiters),
    );
    assert_rejected(
        &format!("audio.language == '{}'", "a".repeat(49)),
        Scope::Audio,
        LimitExceeded(Limit::LiteralBytes),
    );
    let tree = ["true"; 24].join("||");
    assert_eq!(
        compile(Scope::File, &format!("!({tree})"))
            .unwrap()
            .node_count(),
        48
    );
    assert_rejected(
        &format!("{tree}||true"),
        Scope::File,
        LimitExceeded(Limit::Nodes),
    );
    let nested = |n: usize| format!("{}true{}", "!(".repeat(n), ")".repeat(n));
    assert_eq!(compile(Scope::File, &nested(11)).unwrap().depth(), 12);
    assert_rejected(&nested(12), Scope::File, LimitExceeded(Limit::Depth));
}

#[test]
fn validates_every_rule_including_orphans_and_redacts_diagnostics() {
    let doc = document(
        &[],
        &rule("orphan", Scope::File, "file.private_path == 'do_not_log'"),
    );
    let err = CompiledPredicates::compile(&doc).err().unwrap();
    assert_eq!(
        err.to_string(),
        "unsupported_predicate at rules.orphan.when"
    );
    assert!(!format!("{err:?}").contains("do_not_log"));
    let good = document(&[], &rule("orphan", Scope::File, "true"));
    let compiled = CompiledPredicates::compile(&good).unwrap();
    assert!(compiled.get(good.rules().keys().next().unwrap()).is_some());
    assert_eq!(
        compiled
            .evaluate(&profile(), Fact::Missing, &[])
            .unwrap()
            .rows,
        []
    );
}

#[test]
fn actual_program_runs_all_scopes_comparisons_and_booleans() {
    let defs = [rule("root",Scope::File,"file.container == 'matroska'"),rule("hdr",Scope::Video,"video.height >= 720 && video.height <= 2160 && video.dynamic_range != 'sdr'"),rule("stereo",Scope::Audio,"file.container == 'matroska' && audio.channels > 1 && audio.channels < 3 && !audio.original && audio.codec == 'aac' && audio.language == 'en'"),rule("cc",Scope::Subtitle,"subtitle.role == 'closed_captions' || subtitle.language == 'es-419'")].concat();
    let compiled =
        CompiledPredicates::compile(&document(&["hdr", "cc", "stereo", "root"], &defs)).unwrap();
    let mut tracks = [
        Track {
            uid: uid(4),
            facts: TrackFacts::Subtitle {
                language: Fact::Known("es-MX"),
                role: Fact::Known("full"),
            },
        },
        audio(3),
        Track {
            uid: uid(2),
            facts: TrackFacts::Video {
                dynamic_range: Fact::Known("hdr"),
                height: Fact::Known(1080),
            },
        },
    ];
    let eval = compiled
        .evaluate(&profile(), Fact::Known("matroska"), &tracks)
        .unwrap();
    assert_eq!(
        eval.rows
            .iter()
            .map(|r| (r.scope, r.uid, &r.truth))
            .collect::<Vec<_>>(),
        vec![
            (Scope::File, None, &Truth::Known(true)),
            (Scope::Video, Some(uid(2)), &Truth::Known(true)),
            (Scope::Audio, Some(uid(3)), &Truth::Known(true)),
            (Scope::Subtitle, Some(uid(4)), &Truth::Known(false))
        ]
    );
    tracks.reverse();
    assert_eq!(
        compiled
            .evaluate(&profile(), Fact::Known("matroska"), &tracks)
            .unwrap(),
        eval
    );
    assert_eq!(
        compiled
            .evaluate(&profile(), Fact::Known("webm"), &tracks)
            .unwrap()
            .rows[2]
            .truth,
        Truth::Known(false)
    );
}

#[test]
fn missing_or_conflicting_abstains_before_short_circuit_known_false_is_real() {
    let when = "true || (audio.original != false && audio.language == 'en')";
    let doc = document(
        &["r", "s"],
        &(rule("r", Scope::Audio, when) + &rule("s", Scope::Audio, "!(!audio.original)")),
    );
    let compiled = CompiledPredicates::compile(&doc).unwrap();
    let tracks = [
        Track {
            uid: uid(1),
            facts: TrackFacts::Audio {
                language: Fact::Conflicting,
                codec: Fact::Missing,
                channels: Fact::Missing,
                original: Fact::Missing,
            },
        },
        audio(2),
    ];
    let rows = compiled
        .evaluate(&profile(), Fact::Missing, &tracks)
        .unwrap()
        .rows;
    assert_eq!(
        rows[0].truth,
        Truth::Indeterminate(vec![
            (Field::AudioLanguage, Unknown::Conflicting),
            (Field::AudioOriginal, Unknown::Missing)
        ])
    );
    assert_eq!(
        rows[1].truth,
        Truth::Indeterminate(vec![(Field::AudioOriginal, Unknown::Missing)])
    );
    assert_eq!(rows[2].truth, Truth::Known(true));
    assert_eq!(rows[3].truth, Truth::Known(false));
}

#[test]
fn no_execution_before_evidence_and_unexpected_vendor_results_block_atomically() {
    let doc = document(
        &["a", "b"],
        &(rule("a", Scope::File, "true") + &rule("b", Scope::File, "file.container == 'matroska'")),
    );
    let mut table = CompiledPredicates::compile(&doc).unwrap();
    // Test-only fault injection after admission. Neither an unbound name nor a
    // non-boolean result can be introduced into an admitted program at runtime.
    for unexpected in ["unbound", "1"] {
        table.programs.get_mut("b").unwrap().program = Program::compile(unexpected).unwrap();
        let missing = table.evaluate(&profile(), Fact::Missing, &[]).unwrap();
        assert_eq!(
            missing.rows[1].truth,
            Truth::Indeterminate(vec![(Field::FileContainer, Unknown::Missing)])
        );
        assert_eq!(
            table.evaluate(&profile(), Fact::Known("matroska"), &[]),
            Err(EvaluationError::Execution)
        );
    }
}

fn budget_doc(rules: usize, extra: bool) -> ResolvedDocument {
    let ids: Vec<_> = (0..rules).map(|i| format!("r{i}")).collect();
    let mut defs = String::new();
    for (i, id) in ids.iter().enumerate() {
        let mut when = format!("!({})", ["true"; 8].join("&&")); // 16 nodes
        if extra && i == 0 {
            when = format!("!({when})");
        }
        defs.push_str(&rule(id, Scope::Audio, &when));
    }
    document(&ids.iter().map(String::as_str).collect::<Vec<_>>(), &defs)
}

#[test]
fn preflight_accepts_exact_aggregate_bounds_rejects_excess_without_rows() {
    let tracks: Vec<_> = (1..=128).map(audio).collect();
    let ctx = |doc| CompiledPredicates::compile(&doc).unwrap();
    let a = ctx(budget_doc(16, false));
    let at = a.evaluate(&profile(), Fact::Missing, &tracks).unwrap();
    assert_eq!(at.cost.node_visits, MAX_NODE_VISITS);
    assert_eq!(at.rows.len(), MAX_EVALUATIONS);
    assert_eq!(at.cost.evaluations, at.rows.len());
    assert_eq!(
        ctx(budget_doc(17, false)).evaluate(&profile(), Fact::Missing, &tracks),
        Err(EvaluationError::LimitExceeded(Limit::Evaluations))
    );
    assert_eq!(
        ctx(budget_doc(16, true)).evaluate(&profile(), Fact::Missing, &tracks),
        Err(EvaluationError::LimitExceeded(Limit::NodeVisits))
    );
    assert!(Cost::check_trace_bytes(MAX_TRACE_BYTES).is_ok());
    assert_eq!(
        Cost::check_trace_bytes(MAX_TRACE_BYTES + 1),
        Err(EvaluationError::LimitExceeded(Limit::TraceBytes))
    );
}

#[test]
fn bad_structural_facts_and_invalid_known_data_block_whole_result() {
    let doc = document(&["r"], &rule("r", Scope::File, "true"));
    let p = CompiledPredicates::compile(&doc).unwrap();
    assert_eq!(
        p.evaluate(&profile(), Fact::Missing, &[audio(1); 129]),
        Err(EvaluationError::LimitExceeded(Limit::Tracks))
    );
    assert_eq!(
        p.evaluate(&profile(), Fact::Missing, &[audio(1); 2]),
        Err(EvaluationError::DuplicateUid)
    );
    assert_eq!(
        p.evaluate(&profile(), Fact::Known(&"s".repeat(257)), &[]),
        Err(EvaluationError::LimitExceeded(Limit::FieldBytes))
    );
    assert_eq!(
        p.evaluate(&profile(), Fact::Known("path/secret"), &[]),
        Err(EvaluationError::InvalidFact(Field::FileContainer))
    );
    assert_eq!(
        p.evaluate(
            &ProfileId::try_from("missing".to_owned()).unwrap(),
            Fact::Missing,
            &[]
        ),
        Err(EvaluationError::UnknownProfile)
    );
    assert_eq!(
        p.evaluate(
            &profile(),
            Fact::Missing,
            &[Track {
                uid: uid(1),
                facts: TrackFacts::Video {
                    dynamic_range: Fact::Missing,
                    height: Fact::Known(0)
                }
            }]
        ),
        Err(EvaluationError::InvalidFact(Field::VideoHeight))
    );
}

#[test]
fn identical_ast_conflicts_only_within_resolved_profile_and_same_destination() {
    let mut defs = String::from(
        "[templates.one]\nscope='audio'\ntext='{language}'\n[templates.two]\nscope='audio'\ntext='{language}'\n",
    );
    for (id, when, title, priority) in [
        ("a", "audio.codec == 'aac'", "one", 3),
        ("b", "(audio.codec==\"aac\")", "two", 3),
        ("c", "audio.codec == 'aac'", "one", 3),
        ("d", "audio.codec == 'aac'", "two", 4),
        ("e", "audio.original", "two", 3),
    ] {
        writeln!(defs,"[rules.{id}]\nscope='audio'\npriority={priority}\nwhen={when:?}\naction={{kind='use_title',template='{title}'}}").unwrap();
    }
    let err = CompiledPredicates::compile(&document(&["b", "a"], &defs))
        .err()
        .unwrap();
    assert!(
        matches!(err,CompileError::RuleConflict{profile: p, first, second} if p==profile() && first.as_str()=="a" && second.as_str()=="b")
    );
    assert!(
        CompiledPredicates::compile(&document(
            &["a", "c", "d", "e"],
            &format!("{defs}[profiles.other]\nrules=['b']\n")
        ))
        .is_ok()
    );
}
