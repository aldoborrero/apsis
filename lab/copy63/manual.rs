//! Injected only into a disposable private CLI unit-test snapshot. Never a Cargo feature.
use std::ffi::OsStr;
use std::os::fd::AsFd;

use apsis_engine::media::model::TrackUid;

use super::*;

const ADMIT: &str = "media::copy_trial::manual::admissibility";
const EDIT: &str = "media::copy_trial::manual::anonymous_trial";
type Gate<T> = Result<T, &'static str>;
const UNKNOWN: &str = "indeterminate";

fn budgeted() -> Gate<()> {
    // Check hard limits (inherited by tools) rather than trusting a wrapper's name.
    let limits = fs::read_to_string("/proc/self/limits").map_err(|_| UNKNOWN)?;
    for (key, ceiling) in [
        ("Max core file size", 0),
        ("Max file size", MAX_TRIAL_BYTES),
        ("Max cpu time", 90),
        ("Max address space", 1 << 30),
    ] {
        let hard = limits
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|tail| tail.split_whitespace().nth(1))
            .and_then(|value| value.parse::<u64>().ok());
        if hard.is_none_or(|n| n > ceiling) {
            return Err(UNKNOWN);
        }
    }
    Ok(())
}

struct Selection {
    digest: String,
    profile: LibraryKind,
    edit: MetadataEdit,
}

impl Selection {
    fn parse(record: &str) -> Gate<Self> {
        let mut lines = record.strip_suffix('\n').ok_or(UNKNOWN)?.split('\n');
        let digest = lines.next().ok_or(UNKNOWN)?;
        let profile = match lines.next() {
            Some("movie") => LibraryKind::Movie,
            Some("tv") => LibraryKind::Tv,
            Some("anime") => LibraryKind::Anime,
            _ => return Err(UNKNOWN),
        };
        let digits = lines.next().ok_or(UNKNOWN)?;
        let uid = TrackUid(digits.parse().map_err(|_| UNKNOWN)?);
        let name = lines.next().ok_or(UNKNOWN)?;
        if lines.next().is_some()
            || digest.len() != 64
            || !digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            || digits != uid.0.to_string()
            || !(1..=128).contains(&name.len())
            || name.trim() != name
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || " .()-".contains(c))
        {
            return Err(UNKNOWN);
        }
        Ok(Self {
            digest: digest.to_owned(),
            profile,
            edit: MetadataEdit {
                uid,
                name: Some(name.to_owned()),
                language: None,
                language_ietf: None,
            },
        })
    }
}

async fn matches_digest(src: &PinnedFixture<'_>, expected: &str) -> Gate<()> {
    src.check().map_err(|_| UNKNOWN)?;
    let mut command = Command::new(concat!(env!("APSIS_TEST_COREUTILS_BIN"), "/sha256sum"));
    command
        .arg("/proc/self/fd/0")
        .current_dir("/")
        .env_clear()
        .stdin(src.file.try_clone().map_err(|_| UNKNOWN)?);
    let (output, _) = probe::capture(command, Some(0))
        .await
        .map_err(|_| UNKNOWN)?;
    if output != format!("{expected}  /proc/self/fd/0\n").as_bytes() {
        return Err(UNKNOWN);
    }
    src.check().map_err(|_| UNKNOWN)
}

fn stdin_copy() -> Gate<File> {
    let input = io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|_| UNKNOWN)?;
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", input.as_raw_fd()))
        .map_err(|_| UNKNOWN)?;
    let flags = info
        .lines()
        .find_map(|s| s.strip_prefix("flags:"))
        .and_then(|s| i32::from_str_radix(s.trim(), 8).ok())
        .ok_or(UNKNOWN)?;
    if flags & (libc::O_ACCMODE | libc::O_PATH) != libc::O_RDONLY {
        return Err(UNKNOWN);
    }
    Ok(input.into())
}

fn private_leaf(m: &fs::Metadata, uid: u32) -> bool {
    m.is_file() && m.uid() == uid && m.nlink() == 1 && m.mode() & 0o7777 == 0o600
}

async fn run(mode: &str) -> Gate<()> {
    // Even --include-ignored in this special build must not consume stdin.
    if !std::env::args_os()
        .skip(1)
        .eq(["--ignored", "--exact", mode, "--test-threads=1"].map(OsStr::new))
    {
        return Err(UNKNOWN);
    }
    budgeted()?;
    let uid = fs::metadata("/proc/self").map_err(|_| UNKNOWN)?.uid();
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(".")
        .map_err(|_| UNKNOWN)?;
    let root = fd_path(&dir);
    let check_dir = || -> Gate<()> {
        let m = dir.metadata().map_err(|_| UNKNOWN)?;
        if !m.is_dir() || m.uid() != uid || m.mode() & 0o7777 != 0o700 {
            return Err(UNKNOWN);
        }
        let mut count = 0;
        for entry in fs::read_dir(&root).map_err(|_| UNKNOWN)?.take(3) {
            let name = entry.map_err(|_| UNKNOWN)?.file_name();
            if name != "fixture.mkv" && name != "selection" {
                return Err(UNKNOWN);
            }
            count += 1;
        }
        (count == 2).then_some(()).ok_or(UNKNOWN)
    };
    check_dir()?;
    let input = stdin_copy()?;
    if !private_leaf(&input.metadata().map_err(|_| UNKNOWN)?, uid) {
        return Err(UNKNOWN);
    }
    let src = PinnedFixture::from_file(&dir, input).map_err(|_| UNKNOWN)?;
    let selection_path = root.join("selection");
    let selection = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(&selection_path)
        .map_err(|_| UNKNOWN)?;
    let meta = selection.metadata().map_err(|_| UNKNOWN)?;
    if !private_leaf(&meta, uid) || meta.len() > 256 || identity(&meta) == src.source {
        return Err(UNKNOWN);
    }
    let mut record = String::new();
    (&selection)
        .take(257)
        .read_to_string(&mut record)
        .map_err(|_| UNKNOWN)?;
    if record.len() > 256 {
        return Err(UNKNOWN);
    }
    let selection_value = Selection::parse(&record)?;
    let check = || -> Gate<()> {
        check_dir()?;
        src.check().map_err(|_| UNKNOWN)?;
        let cur = selection_path.symlink_metadata().map_err(|_| UNKNOWN)?;
        if !private_leaf(&cur, uid) || identity(&cur) != identity(&meta) {
            return Err(UNKNOWN);
        }
        Ok(())
    };
    check()?;
    matches_digest(&src, &selection_value.digest).await?;
    let inventory = src.observe().await.map_err(|_| UNKNOWN)?;
    let trial = authorize_observation(
        &src,
        &inventory,
        selection_value.profile,
        &src.source,
        std::slice::from_ref(&selection_value.edit),
    )
    .map_err(|_| "veto")?;
    check()?;
    if trial.edits() != std::slice::from_ref(&selection_value.edit) {
        return Err("veto");
    }
    if mode == EDIT {
        let TrialOutcome::Unvalidated(copy) = edit_authorized(&src, inventory, trial)
            .await
            .map_err(|_| UNKNOWN)?
        else {
            return Err(UNKNOWN);
        };
        copy.verify(&src).await.map_err(|_| UNKNOWN)?;
    }
    matches_digest(&src, &selection_value.digest).await?;
    check()
}

#[tokio::test]
#[ignore = "manual, digest-pinned, read-only admission only"]
async fn admissibility() -> Gate<()> {
    run(ADMIT).await
}

#[tokio::test]
#[ignore = "manual, digest-pinned, anonymous disposable edit and verification"]
async fn anonymous_trial() -> Gate<()> {
    run(EDIT).await
}
