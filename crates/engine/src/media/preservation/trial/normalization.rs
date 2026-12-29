//! Explicit Linux acceptance lab only. No path, output handle or public API.
mod fixture;
mod guards;
mod proof;
use crate::media::{
    policy::{self, Policy},
    reader,
};
use fixture::{Pair, Pin};
use guards::Guard;
use proof::{Observation, uid};
use serde_json::json;

const CONFIG: &str = "version=1\n[libraries]\nfixture=\"lab\"\n[profiles.lab]\njoint=true\n";
const REVISION: &str = "0b61935fb552414a1bc2469e847393d24d87d3919e8c72b9267937ff131fdf64";
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Fault {
    #[default]
    None,
    Disabled,
    Inherited,
    Lookalike,
    Alias,
    Identity,
    Drift,
    Protected,
    Ambiguous,
    Contradiction,
    Busy,
    Io,
    Probe,
    Timeout,
    Unresolved,
    Inventory,
    Policy,
    Prediction,
    Before,
    Editing,
    Verify,
    Packets,
    MissingTiming,
    Payload,
    Timing,
    ExtraMetadata,
    Preservation,
    Convergence,
}
type Lab<T> = Result<T, Fault>;
impl From<std::io::Error> for Fault {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}
fn ensure(ok: bool, fault: Fault) -> Lab<()> {
    if ok { Ok(()) } else { Err(fault) }
}
#[derive(Debug, PartialEq, Eq)]
enum Delta {
    TitleAndIetf,
}
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    AssessedNoop,
}
#[derive(Debug, Default)]
struct Report {
    requested: Option<Delta>,
    prediction: Option<Decision>,
    edits: usize,
    observed: Option<Delta>,
    duration_delta_ns: Option<i128>,
    changed_packets: Option<usize>,
    vetoes: std::collections::BTreeSet<super::Veto>,
    preserved: bool,
    second: Option<Decision>,
    source_unchanged: bool,
    reaped: usize,
    disposed: bool,
    failure: Fault,
}
fn authorize(fault: Fault) -> Lab<Policy> {
    let text = match fault {
        Fault::Disabled => "version=1\n[libraries]\nfixture='lab'\n[profiles.lab]",
        Fault::Inherited => {
            "version=1\n[libraries]\nfixture='lab'\n[profiles.base]\njoint=true\n[profiles.lab]\nextends='base'"
        }
        _ => CONFIG,
    };
    let p = policy::select(text, "fixture").map_err(|_| Fault::Policy)?;
    let v = serde_json::to_value(&p).map_err(|_| Fault::Policy)?;
    ensure(
        v["joint"] == json!({"value":true,"origin":"lab"}) && v["revision"] == REVISION,
        Fault::Policy,
    )?;
    Ok(p)
}
fn decision(policy: &Policy, o: &Observation, after: bool) -> Lab<()> {
    let fail = if after {
        Fault::Convergence
    } else {
        Fault::Policy
    };
    let report = policy
        .explain(&o.inv, Some(&o.physical))
        .map_err(|_| fail)?;
    let f = &o.physical.entries()[&uid()].fields;
    ensure(
        f.language.as_deref() == Some("jpn")
            && !f.text_padded
            && f.language_bcp47.as_deref() == after.then_some("ja")
            && f.name.as_deref() == Some(if after { "Japanese" } else { "FLAC" })
            && [
                f.commentary,
                f.hearing_impaired,
                f.visual_impaired,
                f.text_descriptions,
            ] == [Some(false); 4]
            && f.original.is_none()
            && o.inv.streams.len() == 1
            && o.inv.streams[0].ffprobe.0.get("codec_name") == Some(&json!("flac")),
        fail,
    )?;
    let v = serde_json::to_value(report).map_err(|_| fail)?;
    let a = &v["advice"];
    ensure(
        a["status"] == "assessed"
            && a["ranking"] == json!([uid()])
            && a["reviews"] == json!([])
            && a["blocker"].is_null(),
        fail,
    )?;
    if after {
        ensure(
            a["operation"] == "noop" && a["targets"] == json!([]) && a["reasons"] == json!([]),
            fail,
        )
    } else {
        ensure(
            a["operation"] == "metadata"
                && a["targets"] == json!([{"uid":uid(),"title":"Japanese","language_ietf":"ja"}]),
            fail,
        )
    }
}
fn attempt(pair: &mut Pair, g: &mut Guard, r: &mut Report, fault: Fault, p: &Policy) -> Lab<()> {
    ensure(fault != Fault::Before, Fault::Before)?;
    if fault == Fault::Drift {
        pair.drift();
    }
    let mut old = Observation::collect(
        pair,
        &pair.source,
        g,
        if fault == Fault::Timeout {
            fault
        } else {
            Fault::None
        },
    )?;
    match fault {
        Fault::Protected => {
            old.inv.streams[0].ffprobe.0.get_mut("disposition").unwrap()["comment"] = json!(1);
        }
        Fault::Ambiguous => old.inv.streams.clear(),
        Fault::Contradiction => {
            old.inv.tracks[0].mkvmerge.0.get_mut("properties").unwrap()["language_ietf"] =
                json!("es");
        }
        _ => (),
    }
    decision(p, &old, false)?;
    r.requested = Some(Delta::TitleAndIetf);
    let source_packets = proof::packets(pair, &pair.source, g)?;
    let prediction = Pin::predict()?;
    let projected = Observation::collect(pair, &prediction, g, Fault::None)?;
    decision(
        p,
        if fault == Fault::Prediction {
            &old
        } else {
            &projected
        },
        true,
    )
    .map_err(|_| Fault::Prediction)?;
    drop(prediction);
    r.prediction = Some(Decision::AssessedNoop);
    g.tick()?;
    r.edits += 1;
    pair.edit(|| {
        g.tick()?;
        ensure(fault != Fault::Editing, Fault::Editing)
    })?;
    let mut new = Observation::collect(
        pair,
        &pair.copy,
        g,
        if fault == Fault::Verify {
            fault
        } else {
            Fault::None
        },
    )?;
    let mut actual = proof::packets(pair, &pair.copy, g)?;
    let rows = &mut actual.tracks.get_mut(&uid()).unwrap().rows;
    match fault {
        Fault::MissingTiming => rows[1].pts = None,
        Fault::Payload => rows[1].payload[0] ^= 1,
        Fault::Timing => rows[1].dts = Some(21),
        Fault::ExtraMetadata => {
            new.inv.streams[0].ffprobe.0.get_mut("tags").unwrap()["other"] = json!(true);
        }
        _ => (),
    }
    proof::preserve(pair, (&old, &source_packets), (&new, &actual), g, r)?;
    r.preserved = true;
    decision(
        p,
        if fault == Fault::Convergence {
            &old
        } else {
            &new
        },
        true,
    )?;
    pair.check()?;
    g.tick()?;
    r.second = Some(Decision::AssessedNoop);
    Ok(())
}
fn execute(fault: Fault) -> Report {
    let mut report = Report::default();
    let result = (|| {
        let p = authorize(fault)?;
        let mut g = Guard::acquire()?;
        let mut pair = Pair::new(fault)?;
        let out = attempt(&mut pair, &mut g, &mut report, fault, &p);
        report.reaped = g.reaped;
        report.source_unchanged = pair.source.check().is_ok();
        ensure(g.spawned == g.reaped, Fault::Unresolved)?;
        ensure(report.source_unchanged, Fault::Identity)?;
        out
    })();
    report.failure = result.err().unwrap_or_default();
    report.disposed = reader::ANONYMOUS.with_borrow(std::collections::BTreeSet::is_empty)
        && !matches!(report.failure, Fault::Unresolved | Fault::Busy);
    report
}
#[test]
#[ignore = "explicit synthetic 011 joint trial"]
fn twice() {
    for _ in 0..2 {
        let r = execute(Fault::None);
        println!("{r:?}");
        assert_eq!(r.failure, Fault::None);
        assert!(
            r.prediction == Some(Decision::AssessedNoop)
                && r.second == Some(Decision::AssessedNoop)
                && r.preserved
                && r.source_unchanged
                && r.disposed
        );
        assert_eq!(r.requested, Some(Delta::TitleAndIetf));
        assert_eq!(r.requested, r.observed);
        assert_eq!((r.edits, r.reaped), (1, 8));
    }
}
#[test]
#[ignore = "explicit synthetic 011 admission refusals"]
fn refuses() {
    for fault in [
        Fault::Disabled,
        Fault::Inherited,
        Fault::Lookalike,
        Fault::Alias,
        Fault::Drift,
        Fault::Protected,
        Fault::Ambiguous,
        Fault::Contradiction,
        Fault::Prediction,
    ] {
        let r = execute(fault);
        assert_eq!(
            r.failure,
            match fault {
                Fault::Lookalike | Fault::Alias | Fault::Drift => Fault::Identity,
                Fault::Prediction => fault,
                _ => Fault::Policy,
            },
            "{fault:?}: {r:?}"
        );
        println!("{fault:?}: {r:?}");
        assert!(r.disposed && r.edits == 0);
        if matches!(
            fault,
            Fault::Lookalike | Fault::Alias | Fault::Drift | Fault::Disabled | Fault::Inherited
        ) {
            assert_eq!(r.reaped, 0);
        }
    }
}
#[test]
#[ignore = "explicit synthetic 011 interrupted and incomplete trials"]
fn stops() {
    for fault in [
        Fault::Before,
        Fault::Timeout,
        Fault::Editing,
        Fault::Verify,
        Fault::MissingTiming,
        Fault::Payload,
        Fault::Timing,
        Fault::ExtraMetadata,
        Fault::Convergence,
    ] {
        let r = execute(fault);
        assert_eq!(
            r.failure,
            match fault {
                Fault::MissingTiming | Fault::Payload | Fault::Timing | Fault::ExtraMetadata =>
                    Fault::Preservation,
                _ => fault,
            },
            "{fault:?}: {r:?}"
        );
        println!("{fault:?}: {r:?}");
        assert!(r.source_unchanged && r.disposed && r.second.is_none());
        match fault {
            Fault::MissingTiming | Fault::Timing => {
                assert!(r.vetoes.contains(&super::Veto::Timing));
            }
            Fault::Payload => assert!(r.vetoes.contains(&super::Veto::Payload)),
            Fault::ExtraMetadata => assert!(r.vetoes.contains(&super::Veto::Expectation)),
            Fault::Convergence => assert!(r.preserved),
            _ => (),
        }
        assert_eq!(
            r.reaped,
            match fault {
                Fault::Before => 0,
                Fault::Timeout => 1,
                Fault::Editing => 5,
                Fault::Verify => 6,
                _ => 8,
            }
        );
    }
    assert_eq!(execute(Fault::None).failure, Fault::None);
}
