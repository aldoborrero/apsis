//! Faults are injected only into the independent anonymous inode, never the source.
use super::*;

fn unique(bytes: &[u8], needle: &[u8]) -> usize {
    let mut hits = bytes
        .windows(needle.len())
        .enumerate()
        .filter(|(_, s)| *s == needle);
    let at = hits.next().expect("fabricated marker missing").0;
    assert!(hits.next().is_none());
    at
}

fn bytes(file: &File) -> Vec<u8> {
    let size = file.metadata().unwrap().len();
    assert!((1..=MAX_LAB_BYTES).contains(&size));
    let mut buf = vec![0; usize::try_from(size).unwrap()];
    file.read_exact_at(&mut buf, 0).unwrap();
    buf
}

fn partial_copy_is_discarded(src: &PinnedFixture<'_>) {
    let scratch = PrivateDir::new().unwrap();
    let scratch_path = scratch.entry.clone();
    let partial = IndependentCopy::from_fixture_in(src, scratch, |writer, chunk| {
        writer.write_all(&chunk[..1])?;
        Err(io::Error::from_raw_os_error(libc::ENOSPC))
    });
    assert!(matches!(partial, Err(Error::Internal)));
    assert!(!scratch_path.exists());
}

async fn reject_writable(
    src: &joint::Source<'_>,
    trial: &JointTrial<'_>,
    ro: &File,
    id: &SourceIdentity,
) {
    // Probes read only the RO inode. Even with their genuine captures a second
    // writable FD for that same candidate cannot be the validation witness.
    let writable = OpenOptions::new()
        .read(true)
        .write(true)
        .open(fd_path(ro))
        .unwrap();
    let witness = joint::Witness::Candidate(ro, id);
    let rejected = ok(observe_pinned(
        ro,
        id,
        || witness.check(src, trial).map_err(|_| Error::SourceChanged),
        |mk, ff| Ok(trial.verify(&writable, mk, ff)),
    )
    .await);
    assert_eq!(rejected, Err(NotProven::SourceMismatch));
}

// Independent wire sentinels for this muxer's exact TrackEntry encodings.
fn guard_bytes(old: &[u8], new: &[u8]) -> usize {
    for flag in [0xab, 0xac, 0xad, 0xaf] {
        let sentinel = [0x55, flag, 0x81, 0];
        unique(old, &sentinel);
        unique(new, &sentinel);
    }
    let iso = b"\x22\xb5\x9c\x83jpn";
    unique(old, iso);
    unique(new, iso)
}

#[tokio::test]
#[ignore = "private CPU synthetic FLAC; read-only probes and anonymous candidate"]
async fn corruption_staleness_and_cleanup() {
    let fixture = joint::OwnedFixture::new().await;
    let root = fixture.space().entry.clone();
    let src = ok(fixture.pin());
    let hash_before = hash(&src.file);
    let (uid, target) = independently_confirm(&src);
    let p = compile_policy(CONFIG).unwrap();
    let lib = LibraryId::try_from("movies".to_owned()).unwrap();
    let keep = [uid];
    let confirm = || Confirmation {
        source: &src.source,
        revision: LAB_REVISION,
        library: &lib,
        retained_in_order: &keep,
        target: &target,
    };
    let mut trial = joint::admit(&src, &p, confirm()).await.unwrap();
    let edits = trial.edit();
    assert_eq!(edits.language, None); // ISO is not an allowed write
    assert_eq!(edits.language_ietf.as_deref(), Some("ja"));
    partial_copy_is_discarded(&src);
    let copy = ok(IndependentCopy::from_fixture(&src));
    let ro = ok(copy.apply(EditPermit::Joint(&mut trial)).await);
    assert!(matches!(trial.take_for_editor(), Err(Error::Input)));
    let id = identity(&ro.metadata().unwrap());
    assert_ne!((id.device, id.inode), (src.source.device, src.source.inode));
    assert_eq!(ro.metadata().unwrap().nlink(), 0);
    assert!(read_tracks(&ro, &id).is_err()); // candidate cannot masquerade as source
    assert!(
        joint::verify(&src, &trial, &src.file, &src.source)
            .await
            .is_err()
    );
    assert_eq!(joint::verify(&src, &trial, &ro, &id).await, Ok(()));
    reject_writable(&src, &trial, &ro, &id).await;
    let old = bytes(&src.file);
    let new = bytes(&ro);
    let iso_at = guard_bytes(&old, &new);
    let packets = joint::packets(&src, &trial, joint::Witness::Source)
        .await
        .unwrap();
    assert!(
        packets
            == joint::packets(&src, &trial, joint::Witness::Candidate(&ro, &id))
                .await
                .unwrap()
    );
    let last_size = packets.last().unwrap().size.parse::<usize>().unwrap();
    let elementary = bytes(&File::open(fd_path(&fixture.space().dir).join("tone.flac")).unwrap());
    let frame = &elementary[elementary.len() - last_size..];
    unique(&old, frame);
    let flip_at = unique(&new, frame) + frame.len() - 1;
    let mutate = |offset: usize, value: u8| {
        let f = OpenOptions::new().write(true).open(fd_path(&ro)).unwrap();
        f.write_all_at(&[value], u64::try_from(offset).unwrap())
            .unwrap();
    };
    mutate(flip_at, new[flip_at] ^ 1);
    assert_eq!(
        joint::verify(&src, &trial, &ro, &id).await,
        Err(NotProven::SourceMismatch)
    );
    let damaged = identity(&ro.metadata().unwrap());
    assert!(
        packets
            != joint::packets(&src, &trial, joint::Witness::Candidate(&ro, &damaged))
                .await
                .unwrap()
    );
    assert_eq!(
        joint::verify(&src, &trial, &ro, &damaged).await,
        Err(NotProven::ContentDifference)
    );
    mutate(flip_at, new[flip_at]);
    mutate(iso_at + 6, b'x');
    let wrong_guard = identity(&ro.metadata().unwrap());
    assert!(
        joint::verify(&src, &trial, &ro, &wrong_guard)
            .await
            .is_err()
    );
    assert_eq!(hash(&src.file), hash_before);
    ok(src.check());
    drop(ro);
    assert!(!super::super::recovery::has_local_fd(&id));
    assert_eq!(
        fs::read_dir(fd_path(&fixture.space().dir)).unwrap().count(),
        2
    );
    drop(trial);
    drop(src);
    drop(fixture);
    assert!(!root.exists());
    println!(
        "Verified {} complete packet hashes and rejection of protected packet/ISO mutations; candidate and fixture released.",
        packets.len()
    );
}
