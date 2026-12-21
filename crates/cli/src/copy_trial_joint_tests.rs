use super::*;
use apsis_engine::{
    media::{
        execution::{
            AudioMetadataTarget, LanguagePair,
            joint::{Confirmation, LAB_REVISION, MAX_LAB_BYTES},
        },
        model::TrackUid,
        validation::physical::read_tracks,
    },
    policy::{LibraryId, compile_policy},
};

#[path = "copy_trial_joint_corruption.rs"]
mod corruption;

#[path = "copy_trial_joint_guards.rs"]
mod guards;

const CONFIG: &[u8] = b"policy_version=1\n[libraries]\nmovies='lab'\n[profiles.lab]\nnormalize_audio_metadata=true\naudio_title='style'\nprefer_original_audio=false\n[naming.languages]\nja='Japanese'\n[templates.style]\nscope='audio'\ntext='{language}'";
fn independently_confirm(src: &PinnedFixture<'_>) -> (TrackUid, AudioMetadataTarget) {
    let rows = read_tracks(&src.file, &src.source).unwrap();
    assert_eq!(rows.len(), 1);
    let (uid, row) = rows.first_key_value().unwrap();
    assert_eq!(row.language.as_deref(), Some("jpn"));
    assert!(!row.text_padded);
    assert_eq!(
        [
            row.hearing_impaired,
            row.visual_impaired,
            row.text_descriptions,
            row.commentary
        ],
        [Some(false); 4]
    );
    assert_eq!(row.original, None);
    assert_eq!(
        (row.name.as_ref(), row.language_bcp47.as_ref()),
        (None, None)
    );
    (
        *uid,
        AudioMetadataTarget {
            uid: *uid,
            name: "Japanese".into(),
            language: LanguagePair {
                bibliographic: "jpn".into(),
                bcp47: "ja".into(),
            },
        },
    )
}

#[tokio::test]
#[ignore = "synthetic private CPU trial; requires the pinned tools, procfs and namespaces"]
async fn combined_edit_and_full_verification() {
    let fixture = joint::OwnedFixture::new().await;
    let src = ok(fixture.pin());
    let digest = hash(&src.file);
    let (uid, target) = independently_confirm(&src);
    let p = compile_policy(CONFIG).unwrap();
    let library = LibraryId::try_from("movies".to_owned()).unwrap();
    assert_eq!(p.revision(), LAB_REVISION);
    let confirmation = Confirmation {
        source: &src.source,
        revision: LAB_REVISION,
        library: &library,
        retained_in_order: &[uid],
        target: &target,
    };
    confirmation.preflight(&src.file, &p).unwrap();
    ok(src.check());
    let mut decode = Command::new(ok(Tool::FixtureAudio.path()));
    decode
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-i",
            "/proc/self/fd/0",
            "-threads",
            "1",
            "-f",
            "null",
            "-",
        ])
        .stdin(src.file.try_clone().unwrap())
        .current_dir("/")
        .env_clear();
    assert_eq!(ok(probe::capture(decode, Some(0)).await).0.len(), 0);
    confirmation.preflight(&src.file, &p).unwrap();
    ok(src.check());
    let result = joint::exercise(&src, &p, confirmation).await;
    assert_eq!(hash(&src.file), digest);
    ok(src.check());
    assert_eq!(result, Ok(()));
    println!(
        "Verified joint trial; stable synthetic source SHA-256 {}",
        std::str::from_utf8(&digest[..64]).unwrap()
    );
}

#[tokio::test]
#[ignore = "veto before candidate construction; fixed CPU fixtures only"]
async fn stale_and_incomplete_confirmations_never_admitted() {
    let fixture = joint::OwnedFixture::new().await;
    let src = ok(fixture.pin());
    let digest = hash(&src.file);
    let (uid, mut target) = independently_confirm(&src);
    let p = compile_policy(CONFIG).unwrap();
    let lib = LibraryId::try_from("movies".to_owned()).unwrap();
    let fixed = MetadataEdit {
        uid,
        name: Some("Japanese".into()),
        language: Some("jpn".into()),
        language_ietf: Some("ja".into()),
    };
    let keep = [uid];
    let confirmed = Confirmation {
        source: &src.source,
        revision: LAB_REVISION,
        library: &lib,
        retained_in_order: &keep,
        target: &target,
    };
    confirmed.preflight(&src.file, &p).unwrap();
    assert!(matches!(
        DisposableCopyTrial::authorize(
            &ok(src.observe().await),
            LibraryKind::Movie,
            &src.source,
            std::slice::from_ref(&fixed)
        ),
        Err(apsis_engine::media::execution::TrialVeto::NotAuthorized)
    ));
    // M4 must refuse the combined target before it reaches its names-only writer.
    let legacy_result = metadata::exercise(
        &src,
        &p,
        metadata::Confirmation {
            source: &src.source,
            revision: LAB_REVISION,
            edit: &fixed,
        },
    )
    .await;
    assert_eq!(legacy_result, Err(metadata::Veto::Policy));
    let mut stale = src.source.clone();
    stale.ctime_ns += 1;
    let mut over = src.source.clone();
    over.size = MAX_LAB_BYTES + 1;
    let mut zero = src.source.clone();
    zero.size = 0;
    for id in [&over, &zero] {
        let c = Confirmation {
            source: id,
            ..confirmed
        };
        assert!(matches!(
            joint::admit(&src, &p, c).await,
            Err(NotProven::Limit)
        ));
    }
    let wrong = TrackUid(
        (uid.0.get() ^ 1)
            .try_into()
            .unwrap_or(std::num::NonZeroU64::MAX),
    );
    for (id, rev, order) in [
        (&stale, p.revision(), &keep[..]),
        (&src.source, "other revision", &keep[..]),
        (&src.source, p.revision(), &[][..]),
        (&src.source, LAB_REVISION, &[wrong][..]),
    ] {
        let c = Confirmation {
            source: id,
            revision: rev,
            retained_in_order: order,
            ..confirmed
        };
        assert!(joint::admit(&src, &p, c).await.is_err());
    }
    for (name, iso, tag) in [
        ("", "jpn", "ja"),
        ("Unapproved", "jpn", "ja"),
        ("Japanese", "", "ja"),
        ("Japanese", "jpn", ""),
        ("Japanese", "jpn", "ja-JP"),
    ] {
        target.name = name.to_owned();
        target.language.bibliographic = iso.to_owned();
        target.language.bcp47 = tag.to_owned();
        let c = Confirmation {
            source: &src.source,
            revision: p.revision(),
            library: &lib,
            retained_in_order: &keep,
            target: &target,
        };
        assert!(matches!(
            joint::admit(&src, &p, c).await,
            Err(NotProven::InvalidEdits)
        ));
    }
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
}
