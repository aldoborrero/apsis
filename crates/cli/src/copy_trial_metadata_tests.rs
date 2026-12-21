//! Opt in explicitly. The confirmation is derived from the fabricated input
//! and test literals, never from C's desired state or a serialized report.
use apsis_engine::{
    plan::policy::{Operation, Status},
    policy::{CompiledPolicy, LibraryId, compile_policy},
};

use super::metadata::{Confirmation, Veto, exercise};
use super::*;

const CONFIG: &str = "policy_version=1\n[libraries]\nmovies='lab'\n[profiles.lab]\naudio_title='style'\nprefer_original_audio=false\n[templates.style]\nscope='audio'\ntext='{language} ({codec} {layout})'\n[naming.languages]\nes-MX='Español Latino'\n[naming.codecs]\nflac='FLAC'";

fn confirmed<'a>(
    src: &'a PinnedFixture<'_>,
    p: &'a CompiledPolicy,
    edit: &'a MetadataEdit,
) -> Confirmation<'a> {
    Confirmation {
        source: &src.source,
        revision: p.revision(),
        edit,
    }
}

async fn assessment(src: &PinnedFixture<'_>, p: &CompiledPolicy) -> (Status, Option<Operation>) {
    let id = LibraryId::try_from("movies".to_owned()).unwrap();
    ok(observe_pinned(
        &src.file,
        &src.source,
        || src.check(),
        |mk, ff| {
            let plan = p.plan_captures(&id, mk, ff).unwrap();
            let r = plan.report();
            Ok((r.status, r.operation))
        },
    )
    .await)
}

#[tokio::test]
#[ignore = "private CPU fixture and fixed tools only"]
async fn agree_on_exact_title_and_validate_then_replan() {
    let fixture = fabricate(FixtureShape::Neutral).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let inv = ok(src.observe().await);
    assert_eq!(inv.tracks.len(), 1);
    let props = &inv.tracks[0].mkvmerge.0["properties"];
    assert_eq!(props["flag_commentary"], false);
    assert!(props.get("flag_original").is_none());
    assert_eq!(inv.streams[0].ffprobe.0["disposition"]["original"], 0);
    assert_eq!(props["language"], "spa");
    assert_eq!(props["language_ietf"], "es-MX");
    let edit = audio_request(&inv);
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    assert_eq!(
        assessment(&src, &p).await,
        (Status::Assessed, Some(Operation::MetadataOnly))
    );
    assert_eq!(exercise(&src, &p, confirmed(&src, &p, &edit)).await, Ok(()));
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "private CPU before-editor veto matrix"]
async fn reject_divergent_combined_reviewed_and_absent_intents() {
    let fixture = fabricate(FixtureShape::Neutral).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let inv = ok(src.observe().await);
    let edit = audio_request(&inv);
    let combined = MetadataEdit {
        language: Some("spa".into()),
        language_ietf: Some("es-MX".into()),
        ..edit.clone()
    };
    let moved = MetadataEdit {
        language: Some("eng".into()),
        language_ietf: Some("en-GB".into()),
        ..edit.clone()
    };
    for (denied, reason) in [(&combined, Veto::Policy), (&moved, Veto::Evidence)] {
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, denied)).await,
            Err(reason)
        );
        assert!(
            authorize_observation(
                &src,
                &inv,
                LibraryKind::Movie,
                &src.source,
                std::slice::from_ref(denied)
            )
            .is_err()
        );
    }
    let alt = compile_policy(CONFIG.replace("Español Latino", "Fixture label").as_bytes()).unwrap();
    assert_eq!(
        assessment(&src, &alt).await,
        (Status::Assessed, Some(Operation::MetadataOnly))
    );
    assert_eq!(
        exercise(&src, &alt, confirmed(&src, &alt, &edit)).await,
        Err(Veto::Policy)
    );
    let other = MetadataEdit {
        name: Some("Fixture label (FLAC 1.0)".into()),
        ..edit.clone()
    };
    assert_eq!(
        exercise(&src, &alt, confirmed(&src, &alt, &other)).await,
        Err(Veto::FixedTrial)
    );
    let review = compile_policy(
        CONFIG
            .replace("prefer_original_audio=false", "prefer_original_audio=true")
            .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        assessment(&src, &review).await,
        (Status::Review, Some(Operation::MetadataOnly))
    );
    assert_eq!(
        exercise(&src, &review, confirmed(&src, &review, &edit)).await,
        Err(Veto::Policy)
    );
    let noop = compile_policy(CONFIG.replace("audio_title='style'\n", "").as_bytes()).unwrap();
    assert_eq!(
        assessment(&src, &noop).await,
        (Status::Assessed, Some(Operation::Noop))
    );
    assert_eq!(
        exercise(&src, &noop, confirmed(&src, &noop, &edit)).await,
        Err(Veto::Policy)
    );
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "private CPU stale confirmation checks"]
async fn reject_stale_revision_source_and_wrong_uid() {
    let fixture = fabricate(FixtureShape::Neutral).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let alt = compile_policy(CONFIG.replace("Español Latino", "Fixture label").as_bytes()).unwrap();
    let edit = audio_request(&ok(src.observe().await));
    assert_eq!(
        exercise(&src, &alt, confirmed(&src, &p, &edit)).await,
        Err(Veto::Stale)
    );
    let mut stale = src.source.clone();
    stale.ctime_ns += 1;
    assert_eq!(
        exercise(
            &src,
            &p,
            Confirmation {
                source: &stale,
                ..confirmed(&src, &p, &edit)
            }
        )
        .await,
        Err(Veto::Stale)
    );
    let wrong = MetadataEdit {
        uid: apsis_engine::media::model::TrackUid(
            std::num::NonZeroU64::new(edit.uid.0.get() ^ 1).unwrap_or(std::num::NonZeroU64::MAX),
        ),
        ..edit
    };
    assert_eq!(
        exercise(&src, &p, confirmed(&src, &p, &wrong)).await,
        Err(Veto::Stale)
    );
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "field-specific evidence cannot grant new writer permissions"]
async fn nonempty_titles_and_missing_language_partner() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for (shape, veto) in [
        (FixtureShape::TechnicalName, Veto::FixedTrial),
        (FixtureShape::TechnicalNameUnknown, Veto::Policy),
        (FixtureShape::RoleName, Veto::Evidence),
    ] {
        let fixture = fabricate(shape).await;
        let src = ok(PinnedFixture::open(&fixture.0));
        let digest = hash(&src.file);
        let edit = audio_request(&ok(src.observe().await));
        if veto == Veto::FixedTrial {
            assert_eq!(
                assessment(&src, &p).await,
                (Status::Assessed, Some(Operation::MetadataOnly))
            );
        } else if veto == Veto::Policy {
            assert_eq!(assessment(&src, &p).await.0, Status::Review);
        }
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, &edit)).await,
            Err(veto)
        );
        ok(src.check());
        assert_eq!(hash(&src.file), digest);
    }
    let fixture = fabricate(FixtureShape::LegacyLanguage).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let inv = ok(src.observe().await);
    assert!(
        inv.tracks[0].mkvmerge.0["properties"]
            .get("language_ietf")
            .is_none()
    );
    let mut edit = audio_request(&inv);
    edit.name = None;
    for tag in [None, Some("ja")] {
        edit.language_ietf = tag.map(str::to_owned);
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, &edit)).await,
            Err(Veto::Fields)
        );
    }
    edit.language = Some("jpn".into());
    for (tag, result) in [
        (None, Veto::Fields),
        (Some("ja-JP"), Veto::Evidence),
        (Some("ja"), Veto::Policy),
    ] {
        edit.language_ietf = tag.map(str::to_owned);
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, &edit)).await,
            Err(result)
        );
    }
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "an uncontradicted role hint cannot be erased by combining fields"]
async fn full_hint_distinguishes_language_from_name_requirements() {
    let fixture = fabricate(FixtureShape::FullName).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let name = audio_request(&ok(src.observe().await));
    let pair = MetadataEdit {
        uid: name.uid,
        name: None,
        language: Some("spa".into()),
        language_ietf: Some("es-MX".into()),
    };
    let combined = MetadataEdit {
        name: name.name.clone(),
        ..pair.clone()
    };
    for (edit, why) in [
        (&name, Veto::Evidence),
        (&pair, Veto::Policy),
        (&combined, Veto::Evidence),
    ] {
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, edit)).await,
            Err(why)
        );
    }
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "the compiled policy owns cross-UID collision decisions"]
async fn two_corroborated_tracks_cannot_claim_one_title() {
    let fixture = fabricate(FixtureShape::SameTarget).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let id = LibraryId::try_from("movies".to_owned()).unwrap();
    let uids = ok(observe_pinned(
        &src.file,
        &src.source,
        || src.check(),
        |mk, ff| {
            let inv = build_inventory(mk, ff)?;
            let plan = p.plan_captures(&id, mk, ff).unwrap();
            assert_eq!(plan.report().status, Status::Review);
            assert!(
                plan.report()
                    .reviews
                    .iter()
                    .any(|r| r.reason == "name_collision")
            );
            Ok(inv
                .tracks
                .iter()
                .map(|t| t.uid.unwrap())
                .collect::<Vec<_>>())
        },
    )
    .await);
    assert_eq!(uids.len(), 2);
    assert_ne!(uids[0], uids[1]);
    for uid in uids {
        let edit = MetadataEdit {
            uid,
            name: Some("Español Latino (FLAC 1.0)".into()),
            language: None,
            language_ietf: None,
        };
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, &edit)).await,
            Err(Veto::Policy)
        );
    }
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "redundant seek head exceeds the byte validator's layout contract"]
async fn matching_plan_is_not_proof_for_an_uncovered_layout() {
    let fixture = fabricate(FixtureShape::IndexedClusters).await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    let edit = audio_request(&ok(src.observe().await));
    assert_eq!(
        assessment(&src, &p).await,
        (Status::Assessed, Some(Operation::MetadataOnly))
    );
    assert_eq!(
        exercise(&src, &p, confirmed(&src, &p, &edit)).await,
        Err(Veto::Unverified(NotProven::UnsupportedLayout))
    );
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}

#[tokio::test]
#[ignore = "check actual MKVToolNix omission and FFmpeg disposition on private fixtures"]
async fn absent_is_not_observed_false_and_commentary_is_protected() {
    let p = compile_policy(CONFIG.as_bytes()).unwrap();
    for (shape, bit) in [
        (FixtureShape::NoCommentaryFlag, None),
        (FixtureShape::Commentary, Some(true)),
    ] {
        let fixture = fabricate(shape).await;
        let src = ok(PinnedFixture::open(&fixture.0));
        let digest = hash(&src.file);
        let inv = ok(src.observe().await);
        assert_eq!(inv.blockers, []);
        let [track] = inv.tracks.as_slice() else {
            panic!("expected one fabricated audio track")
        };
        let [stream] = inv.streams.as_slice() else {
            panic!("expected one stream")
        };
        let props = &track.mkvmerge.0["properties"];
        assert_eq!(
            props.get("flag_commentary"),
            bit.map(serde_json::Value::Bool).as_ref()
        );
        assert_eq!(
            stream.ffprobe.0["disposition"]["comment"],
            u64::from(bit == Some(true))
        );
        let edit = audio_request(&inv);
        assert_eq!(assessment(&src, &p).await.0, Status::Review);
        assert_eq!(
            exercise(&src, &p, confirmed(&src, &p, &edit)).await,
            Err(Veto::Evidence)
        );
        assert!(
            authorize_observation(
                &src,
                &inv,
                LibraryKind::Movie,
                &src.source,
                std::slice::from_ref(&edit)
            )
            .is_err()
        );
        ok(src.check());
        assert_eq!(hash(&src.file), digest);
    }
}
