use std::os::unix::fs::symlink;
use std::process::{Command as TestCommand, Stdio};

use apsis_engine::media::{
    languages,
    model::{Advice, Blocker, BlockerCode, PolicyResult, TrackKind},
    policy,
};

use super::*;

#[path = "copy_trial_metadata_tests.rs"]
mod configured;

#[path = "copy_trial_joint.rs"]
pub(super) mod joint;

#[path = "copy_trial_joint_tests.rs"]
mod joint_lab;

#[path = "copy_trial_recovery_tests.rs"]
mod recovery;

struct Synthetic(PrivateDir);
impl Drop for Synthetic {
    fn drop(&mut self) {
        for name in ["fixture.mkv", "tone.flac", "other.srt", "alias"] {
            let _ = fs::remove_file(fd_path(&self.0.dir).join(name));
        }
    }
}

fn ok<T>(r: Result<T, Error>) -> T {
    r.unwrap_or_else(|e| panic!("{}", e.public().1))
}

enum FixtureShape {
    Legacy,
    Neutral,
    NoCommentaryFlag,
    Commentary,
    IndexedClusters,
    TechnicalName,
    TechnicalNameUnknown,
    RoleName,
    FullName,
    SameTarget,
    LegacyLanguage,
}

async fn synthetic() -> Synthetic {
    fabricate(FixtureShape::Legacy).await
}

// Fixture fabrication only. The trial writer has no transcoder or muxer.
async fn fabricate_bounded(dir: &std::path::Path, tool: Tool, args: &[&str], cap: u64) {
    let mut cmd = Command::new(ok(Tool::Limit.path()));
    cmd.args(["--core=0:0", &format!("--fsize={cap}:{cap}"), "--"])
        .arg(ok(tool.path()))
        .current_dir(dir)
        .args(args)
        .env_clear()
        .env("HOME", "/dev/null")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null());
    assert_eq!(ok(probe::capture(cmd, Some(0)).await).0.len(), 0);
}

async fn fabricate(shape: FixtureShape) -> Synthetic {
    fabricate_with_cap(shape, 16 << 20).await
}

async fn fabricate_with_cap(shape: FixtureShape, cap: u64) -> Synthetic {
    assert!((1..=16 << 20).contains(&cap));
    let fixture = Synthetic(PrivateDir::new().unwrap());
    let dir = fd_path(&fixture.0.dir);
    fabricate_bounded(
        &dir,
        Tool::FixtureAudio,
        &[
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=mono",
            "-t",
            "0.1",
            "-threads",
            "1",
            "tone.flac",
        ],
        cap,
    )
    .await;
    let mut args = vec!["--quiet", "-o", "fixture.mkv"];
    if !matches!(shape, FixtureShape::Legacy) {
        args.extend([
            "--disable-track-statistics-tags",
            "--no-global-tags",
            "--no-track-tags",
        ]);
    }
    if matches!(shape, FixtureShape::IndexedClusters) {
        args.push("--clusters-in-meta-seek");
    }
    if matches!(shape, FixtureShape::LegacyLanguage) {
        args.extend(["--disable-language-ietf", "--language", "0:jpn"]);
    } else {
        args.extend(["--language", "0:es-MX"]);
    }
    let neutral = [
        "--hearing-impaired-flag",
        "0:0",
        "--visual-impaired-flag",
        "0:0",
        "--text-descriptions-flag",
        "0:0",
    ];
    args.extend(neutral);
    match shape {
        FixtureShape::TechnicalName
        | FixtureShape::TechnicalNameUnknown
        | FixtureShape::SameTarget => args.extend(["--track-name", "0:FLAC"]),
        FixtureShape::RoleName => args.extend(["--track-name", "0:FLAC Commentary"]),
        FixtureShape::FullName => args.extend(["--track-name", "0:Full"]),
        _ => (),
    }
    match shape {
        FixtureShape::NoCommentaryFlag | FixtureShape::TechnicalNameUnknown => (),
        FixtureShape::Commentary => args.extend(["--commentary-flag", "0:1"]),
        _ => args.extend(["--commentary-flag", "0:0"]),
    }
    args.push("tone.flac");
    if matches!(shape, FixtureShape::SameTarget) {
        args.extend(neutral);
        args.extend([
            "--language",
            "0:es-MX",
            "--track-name",
            "0:1.0",
            "--commentary-flag",
            "0:0",
            "tone.flac",
        ]);
    }
    if matches!(shape, FixtureShape::Legacy) {
        fs::write(
            dir.join("other.srt"),
            b"1\n00:00:00,000 --> 00:00:00,080\nAPSIS_PACKET_CONTENT\n",
        )
        .unwrap();
        args.extend([
            "--language",
            "0:en-GB",
            "--forced-display-flag",
            "0:1",
            "other.srt",
        ]);
    }
    fabricate_bounded(&dir, Tool::Muxer, &args, cap).await;
    fixture
}

fn hash(file: &File) -> Vec<u8> {
    let r = TestCommand::new("sha256sum")
        .env_remove("LANGUAGE")
        .stdin(File::open(fd_path(file)).unwrap())
        .output()
        .unwrap();
    assert!(r.status.success());
    r.stdout
}

#[tokio::test]
#[ignore = "opt-in CPU trial; requires the pinned tools, Linux procfs and O_TMPFILE"]
async fn edit_independent_synthetic_copy() {
    let fixture = synthetic().await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let before = ok(src.observe().await);
    assert!(before.blockers.is_empty(), "{:?}", before.blockers);
    let source_hash = hash(&src.file);
    let request = audio_request(&before);
    let run = |requested| try_disposable_copy(&src, LibraryKind::Movie, &src.source, requested);
    assert!(matches!(ok(run(&[]).await), TrialOutcome::Noop));
    let TrialOutcome::Unvalidated(mut pending) = ok(run(std::slice::from_ref(&request)).await)
    else {
        panic!("missing trial copy");
    };
    let m = pending.read_only.metadata().unwrap();
    assert_eq!(m.nlink(), 0);
    assert_eq!(m.mode() & 0o7777, 0o600);
    assert_ne!((m.dev(), m.ino()), (src.source.device, src.source.inode));
    assert!(pending.read_only.write_all(b"X").is_err());
    let after = ok(pending.observe_copy().await);
    let trial = pending.trial;
    check_observations(&before, &after, &request);
    assert_eq!(trial.source(), &src.source);
    assert_eq!(trial.edits(), std::slice::from_ref(&request));
    assert_eq!(source_hash, hash(&src.file));
    ok(src.check());
    let malformed = ok(IndependentCopy::from_fixture(&src));
    malformed.0.set_len(0).unwrap();
    assert!(malformed.edit(&trial).await.is_err());
    assert_eq!(source_hash, hash(&src.file));
    println!(
        "Synthetic source SHA-256 unchanged before/after success and failure: {}",
        std::str::from_utf8(&source_hash[..64]).unwrap()
    );
    test_vetoes(&before, request);
}

fn audio_request(before: &Inventory) -> MetadataEdit {
    // All fixtures in this module fabricate exactly one audio track. Confirm its
    // observed UID independently, not an ordinal or a UID selected by the plan.
    let mut audio = before.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
    let uid = audio.next().unwrap().uid.unwrap();
    assert!(audio.next().is_none());
    MetadataEdit {
        uid,
        name: Some("Español Latino (FLAC 1.0)".into()),
        language: None,
        language_ietf: None,
    }
}

fn check_observations(before: &Inventory, after: &Inventory, request: &MetadataEdit) {
    let uid = request.uid;
    assert_eq!(after.blockers, []);
    let second = policy::advise(
        after,
        &languages::analyze_languages(after),
        LibraryKind::Movie,
    );
    let PolicyResult::Advisory { by_uid } = second.result else {
        panic!("second plan blocked")
    };
    assert!(matches!(
        by_uid[&uid].advice,
        Advice::Keep {
            name: None,
            language: None,
            language_ietf: None
        }
    ));
    assert_eq!(before.tracks.len(), after.tracks.len());
    for (a, b) in before.tracks.iter().zip(&after.tracks) {
        assert_eq!(a.uid, b.uid);
        let mut expected = a.mkvmerge.clone();
        if a.uid == Some(uid) {
            expected.0.get_mut("properties").unwrap()["track_name"] =
                serde_json::json!(request.name);
        }
        assert_eq!(
            expected, b.mkvmerge,
            "all original track metadata except the exact requested name"
        );
    }
}

#[tokio::test]
#[ignore = "opt-in CPU integrated metadata trial; requires trusted tools and O_TMPFILE"]
async fn validate_anonymous_synthetic_copy() {
    let fixture = synthetic().await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let request = audio_request(&ok(src.observe().await));
    let TrialOutcome::Unvalidated(mut copy) = ok(try_disposable_copy(
        &src,
        LibraryKind::Movie,
        &src.source,
        std::slice::from_ref(&request),
    )
    .await) else {
        panic!("expected a pending copy");
    };
    assert_eq!(copy.verify(&src).await, Ok(()));
    let after = ok(copy.observe_copy().await);
    let reprojection = |inv: &Inventory| copy.trial.reproject(inv, &copy.copy_id);
    assert_eq!(reprojection(&after), Ok(vec![]));
    assert!(
        DisposableCopyTrial::authorize(
            &after,
            LibraryKind::Movie,
            &copy.copy_id,
            std::slice::from_ref(&request)
        )
        .is_err()
    );
    let mut missing = after;
    let track = missing
        .tracks
        .iter_mut()
        .find(|t| t.uid == Some(request.uid))
        .unwrap();
    track
        .mkvmerge
        .0
        .get_mut("properties")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("flag_commentary");
    assert!(
        reprojection(&missing).is_err(),
        "missing protection evidence is not an empty plan"
    );
    // Negative only: overwrite one byte of our generated subtitle packet on
    // the same anonymous inode. The observation remains parseable and unchanged.
    let mut bytes = vec![0; usize::try_from(copy.copy_id.size).unwrap()];
    copy.read_only.read_exact_at(&mut bytes, 0).unwrap();
    let marker = b"APSIS_PACKET_CONTENT";
    let offsets: Vec<_> = bytes
        .windows(marker.len())
        .enumerate()
        .filter_map(|(i, b)| (b == marker).then_some(i))
        .collect();
    assert_eq!(offsets.len(), 1);
    let rw = OpenOptions::new()
        .write(true)
        .open(fd_path(&copy.read_only))
        .unwrap();
    rw.write_all_at(b"!", offsets[0] as u64).unwrap();
    drop(rw);
    assert_eq!(copy.verify(&src).await, Err(NotProven::SourceMismatch));
    // Even giving the verifier a fresh identity for the damaged inode cannot
    // hide the byte difference; it takes a new real pinned capture of that inode.
    copy.copy_id = identity(&copy.read_only.metadata().unwrap());
    assert_eq!(copy.verify(&src).await, Err(NotProven::ContentDifference));
    ok(src.check());
    assert_eq!(hash(&src.file), digest);
    println!(
        "Verified disposable copy; stale and recaptured corrupt copy rejected. Unchanged source SHA-256: {}",
        std::str::from_utf8(&digest[..64]).unwrap()
    );
}

fn test_vetoes(inv: &Inventory, edit: MetadataEdit) {
    let authorize =
        |i, edits| DisposableCopyTrial::authorize(i, LibraryKind::Movie, &inv.source, edits);
    for size in [0, MAX_TRIAL_BYTES + 1] {
        let mut oversized = inv.clone();
        oversized.source.size = size;
        assert!(
            DisposableCopyTrial::authorize(
                &oversized,
                LibraryKind::Movie,
                &oversized.source,
                std::slice::from_ref(&edit)
            )
            .is_err()
        );
    }
    let mut stale = inv.clone();
    stale.source.ctime_ns += 1;
    assert!(authorize(&stale, &[]).is_err());
    let mut blocked = inv.clone();
    blocked.blockers.push(Blocker {
        code: BlockerCode::MissingEvidence,
        uid: None,
        field: "test".into(),
    });
    assert!(authorize(&blocked, &[]).is_err());
    let mut missing = inv.clone();
    let track = missing
        .tracks
        .iter_mut()
        .find(|t| t.uid == Some(edit.uid))
        .unwrap();
    track
        .mkvmerge
        .0
        .get_mut("properties")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("flag_commentary");
    assert!(
        DisposableCopyTrial::authorize(
            &missing,
            LibraryKind::Movie,
            &inv.source,
            std::slice::from_ref(&edit)
        )
        .is_err()
    );
    let mut reviewed = inv.clone();
    reviewed
        .tracks
        .iter_mut()
        .find(|t| t.uid == Some(edit.uid))
        .unwrap()
        .mkvmerge
        .0
        .get_mut("properties")
        .unwrap()["track_name"] = serde_json::json!("FLAC");
    reviewed
        .streams
        .iter_mut()
        .find(|s| s.kind == TrackKind::Audio)
        .unwrap()
        .ffprobe
        .0
        .get_mut("tags")
        .unwrap()["title"] = serde_json::json!("FLAC");
    let review = policy::advise(
        &reviewed,
        &languages::analyze_languages(&reviewed),
        LibraryKind::Movie,
    );
    let PolicyResult::Advisory { by_uid } = review.result else {
        panic!("expected review")
    };
    assert_eq!(by_uid[&edit.uid].advice, Advice::Review);
    assert_eq!(
        by_uid[&edit.uid].suggestions.as_ref().unwrap().name,
        edit.name
    );
    assert!(
        DisposableCopyTrial::authorize(
            &reviewed,
            LibraryKind::Movie,
            &inv.source,
            std::slice::from_ref(&edit)
        )
        .is_err()
    );
    test_refused_fields(inv, edit);
}

fn test_refused_fields(inv: &Inventory, edit: MetadataEdit) {
    for denied in [
        MetadataEdit {
            language: Some("spa".into()),
            ..edit.clone()
        },
        MetadataEdit {
            language_ietf: Some("es-419".into()),
            ..edit.clone()
        },
        MetadataEdit {
            name: Some("--set".into()),
            ..edit.clone()
        },
        MetadataEdit {
            name: Some(String::new()),
            ..edit.clone()
        },
        MetadataEdit {
            uid: inv
                .tracks
                .iter()
                .find(|t| t.kind == TrackKind::Subtitle)
                .unwrap()
                .uid
                .unwrap(),
            ..edit.clone()
        },
    ] {
        assert!(
            DisposableCopyTrial::authorize(inv, LibraryKind::Movie, &inv.source, &[denied])
                .is_err()
        );
    }
    assert!(
        DisposableCopyTrial::authorize(inv, LibraryKind::Movie, &inv.source, &[edit.clone(), edit])
            .is_err()
    );
}

// Only the no-editor alias test consumes this root. Work through pinned FDs
// and create both children exclusively; never adopt an existing fixture.
fn alias_test_root() -> Option<File> {
    let root = PathBuf::from(std::env::var_os("APSIS_ALIAS_TEST_ROOT")?);
    let build = PathBuf::from(std::env::var_os("NIX_BUILD_TOP").expect("missing Nix build top"));
    assert!(root.is_absolute() && root.parent() == Some(build.as_path()));
    assert_eq!(root.canonicalize().unwrap(), root);
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let euid: u32 = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|ids| ids.split_whitespace().nth(1))
        .expect("missing effective uid")
        .parse()
        .unwrap();
    Some(open_alias_dir(&root, euid))
}

fn open_alias_dir(path: &Path, owner: u32) -> File {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .unwrap();
    let pinned = dir.metadata().unwrap();
    let named = path.symlink_metadata().unwrap();
    assert_eq!((pinned.dev(), pinned.ino()), (named.dev(), named.ino()));
    assert_eq!((pinned.uid(), pinned.mode() & 0o7777), (owner, 0o700));
    dir
}

#[test]
fn reject_aliases_stale_and_oversize() {
    let root = alias_test_root();
    let fresh = |name| {
        let Some(root) = &root else {
            return PrivateDir::new().unwrap();
        };
        let entry = fd_path(root).join(name);
        DirBuilder::new().mode(0o700).create(&entry).unwrap();
        let dir = open_alias_dir(&entry, root.metadata().unwrap().uid());
        PrivateDir { dir, entry }
    };
    let space = Synthetic(fresh("source"));
    let leaf = space.0.fixture();
    let alias = fd_path(&space.0.dir).join("alias");
    fs::write(&alias, b"1").unwrap();
    symlink("alias", &leaf).unwrap();
    assert!(PinnedFixture::open(&space.0).is_err());
    fs::remove_file(&leaf).unwrap();
    fs::hard_link(&alias, &leaf).unwrap(); // negative test only; never passed to an editor
    assert!(PinnedFixture::open(&space.0).is_err());
    fs::remove_file(&alias).unwrap();
    let pinned = ok(PinnedFixture::open(&space.0));
    fs::rename(&leaf, &alias).unwrap();
    symlink("alias", &leaf).unwrap();
    assert!(matches!(pinned.check(), Err(Error::SourceChanged)));
    assert!(matches!(
        IndependentCopy::from_fixture_in(&pinned, fresh("scratch"), |_, _| panic!("stale copy")),
        Err(Error::SourceChanged)
    ));
    fs::remove_file(&leaf).unwrap();
    let sized = File::create_new(&leaf).unwrap();
    sized.set_len(MAX_TRIAL_BYTES).unwrap();
    assert!(PinnedFixture::open(&space.0).is_ok());
    sized.set_len(MAX_TRIAL_BYTES + 1).unwrap();
    assert!(PinnedFixture::open(&space.0).is_err());
}
