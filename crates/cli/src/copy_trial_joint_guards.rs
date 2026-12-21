use super::*;

#[tokio::test]
#[ignore = "private synthetic lab; can run with a first-probe counter"]
async fn preprobe_both_roles() {
    let fixture = joint::OwnedFixture::new().await;
    let src = ok(fixture.pin());
    let (uid, target) = independently_confirm(&src);
    let p = compile_policy(CONFIG).unwrap();
    let lib = LibraryId::try_from("movies".to_owned()).unwrap();
    let c = Confirmation {
        source: &src.source,
        revision: LAB_REVISION,
        library: &lib,
        retained_in_order: &[uid],
        target: &target,
    };
    // The only permitted inventory capture in this control.
    let trial = joint::admit(&src, &p, c).await.unwrap();
    let unknown = TrackUid(
        (uid.0.get() ^ 1)
            .try_into()
            .unwrap_or(std::num::NonZeroU64::MAX),
    );
    let (_, mut other) = independently_confirm(&src);
    other.uid = unknown;
    let wrong = Confirmation {
        target: &other,
        retained_in_order: &[unknown],
        ..c
    };
    assert!(matches!(
        joint::admit(&src, &p, wrong).await,
        Err(NotProven::InvalidEdits)
    ));
    let mut stale = src.source.clone();
    stale.mtime_ns += 1;
    assert!(matches!(
        joint::admit(
            &src,
            &p,
            Confirmation {
                source: &stale,
                ..c
            }
        )
        .await,
        Err(NotProven::SourceMismatch)
    ));
    stale.size = MAX_LAB_BYTES + 1;
    assert!(matches!(
        joint::admit(
            &src,
            &p,
            Confirmation {
                source: &stale,
                ..c
            }
        )
        .await,
        Err(NotProven::Limit)
    ));
    // O_PATH reports zero access-mode bits but is not a readable witness.
    let path = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH)
        .open(fd_path(&src.file))
        .unwrap();
    assert_eq!(c.preflight(&path, &p), Err(NotProven::SourceMismatch));
    let copy = ok(IndependentCopy::from_fixture(&src));
    let rw = &copy.0;
    let ro = File::open(fd_path(rw)).unwrap();
    let id = identity(&ro.metadata().unwrap());
    assert_eq!(
        Confirmation { source: &id, ..c }.preflight(&ro, &p),
        Err(NotProven::SourceMismatch)
    );
    let empty = ok(anonymous_file(PrivateDir::new().unwrap()));
    let empty = File::open(fd_path(&empty)).unwrap();
    for (proof, expected, rejection) in [
        (rw, &id, NotProven::SourceMismatch),
        (&src.file, &src.source, NotProven::SourceMismatch),
        (&ro, &src.source, NotProven::SourceMismatch),
        (&ro, &stale, NotProven::Limit),
        (&empty, &id, NotProven::Limit), // actual size zero, plausible confirmation
    ] {
        assert_eq!(
            joint::verify(&src, &trial, proof, expected).await,
            Err(rejection)
        );
        assert!(
            joint::packets(&src, &trial, joint::Witness::Candidate(proof, expected))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
#[ignore = "explicit immediate cancellation of this lab's own direct child"]
async fn cancel_at_spawn_is_reaped_on_return() {
    let fixture = joint::OwnedFixture::new().await;
    let src = ok(fixture.pin());
    let (uid, target) = independently_confirm(&src);
    let p = compile_policy(CONFIG).unwrap();
    let lib = LibraryId::try_from("movies".to_owned()).unwrap();
    let keep = [uid];
    let mut trial = joint::admit(
        &src,
        &p,
        Confirmation {
            source: &src.source,
            revision: LAB_REVISION,
            library: &lib,
            retained_in_order: &keep,
            target: &target,
        },
    )
    .await
    .unwrap();
    let copy = ok(IndependentCopy::from_fixture(&src));
    let id = identity(&copy.0.metadata().unwrap());
    let mut child = None;
    let result = ok(copy
        .apply_joint_until(&mut trial, |pid| {
            child = Some(pid);
            std::future::ready(())
        })
        .await);
    assert!(matches!(result, joint_editor::Exit::Cancelled));
    let err = fs::metadata(format!("/proc/{}", child.unwrap())).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(!super::super::recovery::has_local_fd(&id));
    assert!(trial.take_for_editor().is_err());
    ok(src.check());
}
