//! Opt-in tests: synthetic MKV, anonymous copies, no installation target.
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

fn assert_gone(path: &Path) {
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

fn assert_only_fixture_inputs(space: &PrivateDir) {
    let names: BTreeSet<_> = fs::read_dir(fd_path(&space.dir))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        names,
        ["fixture.mkv", "tone.flac", "other.srt"]
            .map(OsString::from)
            .into()
    );
}

pub(super) fn has_local_fd(id: &SourceIdentity) -> bool {
    // Only this test process, and only the inode we already hold/just dropped.
    fs::read_dir("/proc/self/fd").unwrap().any(|entry| {
        fs::metadata(entry.unwrap().path())
            .is_ok_and(|m| (m.dev(), m.ino()) == (id.device, id.inode))
    })
}

async fn pending(src: &PinnedFixture<'_>, request: &MetadataEdit) -> Box<PendingTrial> {
    match ok(try_disposable_copy(
        src,
        LibraryKind::Movie,
        &src.source,
        std::slice::from_ref(request),
    )
    .await)
    {
        TrialOutcome::Unvalidated(pending) => pending,
        TrialOutcome::Noop => panic!("expected a new unvalidated copy"),
    }
}

async fn retry_and_clean(fixture: Synthetic, original: &SourceIdentity, digest: &[u8]) {
    let entry = fixture.0.entry.clone();
    {
        assert_only_fixture_inputs(&fixture.0);
        let fresh = ok(PinnedFixture::open(&fixture.0));
        assert_eq!(&fresh.source, original);
        assert_eq!(hash(&fresh.file), digest);
        let request = audio_request(&ok(fresh.observe().await));
        let retry = pending(&fresh, &request).await;
        assert_eq!(retry.verify(&fresh).await, Ok(()));
        let id = retry.copy_id.clone();
        assert!(has_local_fd(&id));
        drop(retry);
        assert!(!has_local_fd(&id));
        ok(fresh.check());
        assert_eq!(hash(&fresh.file), digest);
        assert_only_fixture_inputs(&fixture.0);
    }
    drop(fixture);
    assert_gone(&entry);
    println!(
        "Fresh retry verified, fixture cleaned, source SHA-256 unchanged: {}",
        std::str::from_utf8(&digest[..64]).unwrap()
    );
}

#[tokio::test]
#[ignore = "synthetic CPU recovery; requires trusted tools and O_TMPFILE"]
async fn recover_after_partial_write_enospc() {
    let fixture = synthetic().await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let scratch = PrivateDir::new().unwrap();
    let scratch_entry = scratch.entry.clone();
    let mut wrote = 0;
    let failed = IndependentCopy::from_fixture_in(&src, scratch, |sink, bytes| {
        assert_gone(&scratch_entry);
        assert!(bytes.len() > 7);
        sink.write_all(&bytes[..7])?;
        wrote += 7;
        // Deterministic failure at the sink, never consume real disk space to exhaustion.
        Err(io::Error::from_raw_os_error(libc::ENOSPC))
    });
    assert_eq!(wrote, 7);
    assert!(matches!(failed, Err(Error::Internal))); // no usable partial copy
    assert_gone(&scratch_entry);
    let source = src.source.clone();
    retry_and_clean(fixture, &source, &digest).await;
}

#[tokio::test]
#[ignore = "opt-in private child interruption; requires Linux procfs and coreutils tee"]
async fn recover_after_killing_only_the_partial_writer() {
    let fixture = synthetic().await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let request = audio_request(&ok(src.observe().await));
    let candidate = pending(&src, &request).await;
    assert_eq!(candidate.read_only.metadata().unwrap().nlink(), 0);
    let id = candidate.copy_id.clone();
    // A sacrificial writer, NOT mkvpropedit. It writes one byte to the real
    // anonymous candidate (stdout), mirrors it to the ack pipe, then blocks
    // on our still-open stdin. No shell, sleeps, PID lookup or group signal.
    assert!(id.size < MAX_TRIAL_BYTES);
    let output = OpenOptions::new()
        .append(true)
        .open(fd_path(&candidate.read_only))
        .unwrap();
    let mut child = Command::new("tee")
        .arg("/proc/self/fd/2")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(output)
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let confirmed = tokio::time::timeout(Duration::from_secs(5), async {
        child.stdin.as_mut().unwrap().write_all(b"!").await?;
        let ack = child.stderr.as_mut().unwrap().read_u8().await?;
        let mut observed = [0];
        candidate.read_only.read_exact_at(&mut observed, id.size)?;
        io::Result::Ok((ack, observed[0]))
    })
    .await;
    // Kill and reap even if the bounded handshake failed, before any assertion.
    child.kill().await.unwrap();
    assert_eq!(child.wait().await.unwrap().signal(), Some(libc::SIGKILL));
    assert_eq!(confirmed.unwrap().unwrap(), (b'!', b'!'));
    assert_eq!(candidate.verify(&src).await, Err(NotProven::SourceMismatch));
    drop(candidate);
    assert!(!has_local_fd(&id));
    let source = src.source.clone();
    retry_and_clean(fixture, &source, &digest).await;
}

#[tokio::test]
#[ignore = "opt-in concurrent CPU trials on one synthetic source"]
async fn concurrent_trials_are_independent_and_reject_swapped_fds() {
    let fixture = synthetic().await;
    let src = ok(PinnedFixture::open(&fixture.0));
    let digest = hash(&src.file);
    let request = audio_request(&ok(src.observe().await));
    let (mut a, b) = tokio::join!(pending(&src, &request), pending(&src, &request));
    assert_ne!(
        (a.copy_id.device, a.copy_id.inode),
        (b.copy_id.device, b.copy_id.inode)
    );
    for c in [&a, &b] {
        assert_eq!(c.read_only.metadata().unwrap().nlink(), 0);
    }
    assert_eq!(
        tokio::join!(a.verify(&src), b.verify(&src)),
        (Ok(()), Ok(()))
    );
    // Substitute an otherwise valid descriptor; it cannot complete the first
    // trial. Its own concurrent trial must stay valid and independent.
    let id_a = a.copy_id.clone();
    let id_b = b.copy_id.clone();
    a.read_only = b.read_only.try_clone().unwrap();
    assert!(!has_local_fd(&id_a));
    assert_eq!(a.verify(&src).await, Err(NotProven::SourceMismatch));
    drop(a);
    assert_eq!(b.verify(&src).await, Ok(()));
    drop(b);
    assert!(!has_local_fd(&id_b));
    let source = src.source.clone();
    retry_and_clean(fixture, &source, &digest).await;
}
