//! Linux, test builds only. No library path, output path, command, or environment
//! enters the editor interface. The fixture and scratch dirs are fresh siblings.
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use apsis_engine::media::{
    execution::{DisposableCopyTrial, MAX_TRIAL_BYTES, MetadataEdit, joint::JointTrial},
    model::{Inventory, LibraryKind, Manifest, SourceIdentity},
    preservation,
    validation::{NotProven, validate_copy},
};
use tokio::process::Command;

use super::{build_inventory, identity, inspect_pinned, observe_pinned};
use crate::{Error, probe};
use apsis_engine::media::model::Capture;

// Set by the trusted builder of the opt-in test binary. No runtime override,
// PATH fallback, or caller-selected executable/arguments for the writer.
#[derive(Clone, Copy)]
enum Tool {
    Editor,
    Limit,
    Restrict,
    Muxer,
    FixtureAudio,
    PacketProbe,
}

impl Tool {
    fn path(self) -> Result<PathBuf, Error> {
        let mkv = option_env!("APSIS_TEST_MKVTOOLNIX_BIN");
        let (dir, basename) = match self {
            Self::Editor => (mkv, "mkvpropedit"),
            Self::Muxer => (mkv, "mkvmerge"),
            Self::Limit => (option_env!("APSIS_TEST_UTIL_LINUX_BIN"), "prlimit"),
            Self::Restrict => (option_env!("APSIS_TEST_UTIL_LINUX_BIN"), "setpriv"),
            Self::FixtureAudio => (option_env!("APSIS_TEST_FFMPEG_BIN"), "ffmpeg"),
            Self::PacketProbe => (option_env!("APSIS_TEST_FFMPEG_BIN"), "ffprobe"),
        };
        let dir = Path::new(dir.ok_or(Error::Input)?);
        if !dir.is_absolute() {
            return Err(Error::Input);
        }
        Ok(dir.join(basename))
    }
}

fn fd_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

/// No caller-selected root, names, symlinks, or recursive cleanup. /tmp must
/// be a real root-owned sticky directory; an existing name is never reused.
struct PrivateDir {
    dir: File,
    entry: PathBuf,
}

impl PrivateDir {
    fn new() -> io::Result<Self> {
        let parent = Path::new("/tmp");
        let m = parent.symlink_metadata()?;
        if !m.is_dir() || m.uid() != 0 || m.mode() & 0o1000 == 0 {
            return Err(io::Error::other("untrusted temporary root"));
        }
        let mut random = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let entry = parent.join(format!("apsis-trial-{:032x}", u128::from_ne_bytes(random)));
        DirBuilder::new().mode(0o700).create(&entry)?;
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&entry);
        let dir = match opened {
            Ok(f) => f,
            Err(e) => {
                let _ = fs::remove_dir(&entry);
                return Err(e);
            }
        };
        let private = Self { dir, entry };
        if private.dir.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(io::Error::other("not private"));
        }
        Ok(private)
    }

    fn fixture(&self) -> PathBuf {
        fd_path(&self.dir).join("fixture.mkv")
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        if let (Ok(a), Ok(b)) = (self.dir.metadata(), self.entry.symlink_metadata())
            && (a.dev(), a.ino()) == (b.dev(), b.ino())
        {
            let _ = fs::remove_dir(&self.entry);
        }
    }
}

struct PinnedFixture<'a> {
    directory: &'a File,
    file: File,
    source: SourceIdentity,
}

impl<'a> PinnedFixture<'a> {
    fn open(space: &'a PrivateDir) -> Result<Self, Error> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(space.fixture())
            .map_err(|_| Error::Input)?;
        Self::from_file(&space.dir, file)
    }

    fn from_file(directory: &'a File, file: File) -> Result<Self, Error> {
        let m = file.metadata().map_err(|_| Error::Input)?;
        if !m.is_file() || m.nlink() != 1 || !(1..=MAX_TRIAL_BYTES).contains(&m.len()) {
            return Err(Error::Input);
        }
        let pinned = Self {
            directory,
            file,
            source: identity(&m),
        };
        pinned.check()?;
        Ok(pinned)
    }

    fn check(&self) -> Result<(), Error> {
        for m in [
            self.file.metadata(),
            fd_path(self.directory)
                .join("fixture.mkv")
                .symlink_metadata(),
        ] {
            let m = m.map_err(|_| Error::SourceChanged)?;
            if !m.is_file() || m.nlink() != 1 || identity(&m) != self.source {
                return Err(Error::SourceChanged);
            }
        }
        Ok(())
    }

    async fn observe(&self) -> Result<Inventory, Error> {
        inspect_pinned(&self.file, &self.source, || self.check()).await
    }
}

// Both media and private option transport are born unnameable (never unlink a named file).
fn anonymous_file(dir: PrivateDir) -> Result<File, Error> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE | libc::O_EXCL)
        .open(fd_path(&dir.dir))
        .map_err(|_| Error::Internal)?;
    drop(dir);
    let m = file.metadata().map_err(|_| Error::Internal)?;
    if !m.is_file() || m.nlink() != 0 || m.mode() & 0o7777 != 0o600 {
        return Err(Error::Internal);
    }
    Ok(file)
}

/// Only this constructor supplies the writable object passed to the editor.
/// `O_TMPFILE | O_EXCL` creates an inode which cannot even be linked later.
struct IndependentCopy(File, SourceIdentity);

enum EditPermit<'a, 'source> {
    Fixed(&'a DisposableCopyTrial),
    Joint(&'a mut tests::joint::Authorized<'source>),
}

impl IndependentCopy {
    fn from_fixture(src: &PinnedFixture<'_>) -> Result<Self, Error> {
        let scratch = PrivateDir::new().map_err(|_| Error::Internal)?;
        Self::from_fixture_in(src, scratch, |sink, bytes| sink.write_all(bytes))
    }

    // Fault seam for private fixtures. Only the anonymous sink's Write interface
    // reaches the appender; the copy constructor still owns the file on error.
    fn from_fixture_in(
        src: &PinnedFixture<'_>,
        dir: PrivateDir,
        mut append: impl FnMut(&mut dyn Write, &[u8]) -> io::Result<()>,
    ) -> Result<Self, Error> {
        src.check()?;
        let mut copy = anonymous_file(dir)?;
        let m = copy.metadata().map_err(|_| Error::Internal)?;
        if (m.dev(), m.ino()) == (src.source.device, src.source.inode) {
            return Err(Error::Internal);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut chunk = [0; 8192];
        let mut offset = 0;
        while offset < src.source.size {
            if Instant::now() >= deadline {
                return Err(Error::ProbeTimeout);
            }
            let n = usize::try_from((src.source.size - offset).min(chunk.len() as u64))
                .map_err(|_| Error::Internal)?;
            src.file
                .read_exact_at(&mut chunk[..n], offset)
                .map_err(|_| Error::SourceChanged)?;
            append(&mut copy, &chunk[..n]).map_err(|_| Error::Internal)?;
            offset += n as u64;
        }
        src.check()?;
        if copy.metadata().map_err(|_| Error::Internal)?.len() != src.source.size {
            return Err(Error::SourceChanged);
        }
        Ok(Self(copy, src.source.clone()))
    }

    async fn edit(self, trial: &DisposableCopyTrial) -> Result<File, Error> {
        self.apply(EditPermit::Fixed(trial)).await
    }

    async fn apply(self, permit: EditPermit<'_, '_>) -> Result<File, Error> {
        if let EditPermit::Joint(t) = permit {
            return match self
                .apply_joint_until(t, |_| std::future::pending())
                .await?
            {
                joint_editor::Exit::Edited(ro) => Ok(ro),
                joint_editor::Exit::Cancelled => Err(Error::Internal),
            };
        }
        let (command, _options, output_cap) = self.prepare(permit)?;
        let (out, _) = probe::capture(command, Some(0)).await?;
        if !out.is_empty() {
            return Err(Error::MediaFailed);
        }
        self.reopen_after_edit(output_cap)
    }

    async fn apply_joint_until<F: Future<Output = ()>>(
        self,
        permit: &mut tests::joint::Authorized<'_>,
        cancel: impl FnOnce(u32) -> F,
    ) -> Result<joint_editor::Exit, Error> {
        let (command, _options, cap) = self.prepare(EditPermit::Joint(permit))?;
        match joint_editor::run(command, cancel).await? {
            joint_editor::Completion::Reaped => {
                self.reopen_after_edit(cap).map(joint_editor::Exit::Edited)
            }
            joint_editor::Completion::CancelledAndReaped => Ok(joint_editor::Exit::Cancelled),
        }
    }

    fn prepare(&self, permit: EditPermit<'_, '_>) -> Result<(Command, File, u64), Error> {
        let (source, edits, joint) = match permit {
            EditPermit::Fixed(t) => (t.source(), t.edits(), false),
            EditPermit::Joint(t) => {
                let t = t.take_for_editor()?;
                t.check_source().map_err(|_| Error::SourceChanged)?;
                (t.source(), std::slice::from_ref(t.edit()), true)
            }
        };
        if source != &self.1 {
            return Err(Error::SourceChanged);
        }
        // Fixed per-trial scratch budget, independent of the admission ceiling:
        // at most 1 MiB media growth plus 16 KiB for the private option record.
        let ceiling = if joint {
            apsis_engine::media::execution::joint::MAX_LAB_BYTES
        } else {
            MAX_TRIAL_BYTES
        };
        let output_cap = ceiling.min(source.size.saturating_add(1 << 20));
        // Never put selected names/UIDs in the OS-visible command line. This
        // option file is built from typed edits, never supplied by a caller.
        let mut options = Vec::new();
        for e in edits {
            let name = e.name.as_ref().ok_or(Error::Internal)?;
            if e.language.is_some() || joint != e.language_ietf.is_some() {
                return Err(Error::Internal);
            }
            options.extend([
                "--edit".into(),
                format!("track:={}", e.uid.0),
                "--set".into(),
                format!("name={name}"),
            ]);
            if let Some(tag) = &e.language_ietf {
                options.extend(["--set".into(), format!("language-ietf={tag}")]);
            }
        }
        let record = serde_json::to_vec(&options).map_err(|_| Error::Internal)?;
        if record.len() > 16 << 10 {
            return Err(Error::Input);
        }
        let mut file = anonymous_file(PrivateDir::new().map_err(|_| Error::Internal)?)?;
        file.write_all(&record).map_err(|_| Error::Internal)?;
        let args = File::open(fd_path(&file)).map_err(|_| Error::Internal)?;
        drop(file);
        // Hold this FD until wait/reap. If procfs disallows the child's access
        // to the parent's anonymous FD, fail closed; no named or argv fallback.
        let opts = format!("/proc/{}/fd/{}", std::process::id(), args.as_raw_fd());
        let mut command = Command::new(Tool::Limit.path()?);
        command.args([
            "--core=0:0",
            &format!("--fsize={output_cap}:{output_cap}"),
            "--",
        ]);
        let opts = if joint {
            restrict_editor(&mut command, &opts)?;
            "/proc/self/fd/3"
        } else {
            opts.as_str()
        };
        command
            .arg(Tool::Editor.path()?)
            .args([
                "--command-line-charset",
                "UTF-8",
                "--normalize-language-ietf",
                "off",
                "--quiet",
                "/proc/self/fd/0",
            ])
            .arg(format!("@{opts}"));
        command
            .stdin(self.0.try_clone().map_err(|_| Error::Internal)?)
            .current_dir("/")
            .env_clear()
            .env("LC_ALL", "C.UTF-8")
            .env("TMPDIR", "/dev/null")
            .env("HOME", "/dev/null")
            .env("XDG_CONFIG_HOME", "/dev/null");
        Ok((command, args, output_cap))
    }

    fn reopen_after_edit(self, output_cap: u64) -> Result<File, Error> {
        let m = self.0.metadata().map_err(|_| Error::Internal)?;
        if m.nlink() != 0 || !(1..=output_cap).contains(&m.len()) {
            return Err(Error::MediaFailed);
        }
        let ro = File::open(fd_path(&self.0)).map_err(|_| Error::Internal)?;
        let pinned = ro.metadata().map_err(|_| Error::Internal)?;
        if !pinned.is_file()
            || pinned.mode() & 0o7777 != 0o600
            || pinned.nlink() != 0
            || identity(&pinned) != identity(&m)
        {
            return Err(Error::SourceChanged);
        }
        Ok(ro)
    }
}

// In the outer offline test namespace all host media are already absent. Inside
// it the joint editor gets no filesystem write grant except its anonymous stdin,
// and cannot open the private source or the build tree. No unrestricted retry.
fn restrict_editor(cmd: &mut Command, opts: &str) -> Result<(), Error> {
    // A fixed descriptor trampoline opens only the private option record before
    // Landlock isolates the child from its parent. No shell interpolation of data,
    // eval, helper left running or change of inheritance in the multithreaded parent.
    cmd.arg("/bin/sh").args([
        "-c",
        "exec 3<\"$1\" || exit 1; shift; exec \"$@\"",
        "fd-setup",
        opts,
    ]);
    cmd.arg(Tool::Restrict.path()?).args([
        "--no-new-privs",
        "--landlock-access",
        "fs",
        "--landlock-rule",
        "path-beneath:read-file,read-dir,execute:/nix/store",
        "--landlock-rule",
        "path-beneath:read-file,write-file,truncate:/proc/self/fd/0",
        "--landlock-rule",
        "path-beneath:read-file:/proc/self/fd/3",
        "--",
    ]);
    Ok(())
}

enum TrialOutcome {
    Noop,
    Unvalidated(Box<PendingTrial>),
}

struct PendingTrial {
    read_only: File,
    copy_id: SourceIdentity,
    trial: DisposableCopyTrial,
    before: Manifest,
}

impl PendingTrial {
    fn check_copy(&self) -> Result<(), Error> {
        let m = self
            .read_only
            .metadata()
            .map_err(|_| Error::SourceChanged)?;
        (m.nlink() == 0 && m.is_file() && identity(&m) == self.copy_id)
            .then_some(())
            .ok_or(Error::SourceChanged)
    }

    async fn observe_copy(&self) -> Result<Inventory, Error> {
        inspect_pinned(&self.read_only, &self.copy_id, || self.check_copy()).await
    }

    /// Check only a particular instant and two pinned files. No output handle,
    /// installation capability, public operation or persistent success marker.
    async fn verify(&self, src: &PinnedFixture<'_>) -> Result<(), NotProven> {
        self.verify_with(src, |_, _, _| Ok(())).await
    }

    // Additional policy gates consume exactly the copy capture used for validation.
    async fn verify_with(
        &self,
        src: &PinnedFixture<'_>,
        extra_gate: impl FnOnce(Capture<'_>, Capture<'_>, &Inventory) -> Result<(), Error>,
    ) -> Result<(), NotProven> {
        src.check().map_err(|_| NotProven::SourceMismatch)?;
        if self.trial.source() != &src.source {
            return Err(NotProven::SourceMismatch);
        }
        let id = &self.copy_id;
        let metadata = self
            .read_only
            .metadata()
            .map_err(|_| NotProven::SourceMismatch)?;
        if identity(&metadata) != *id {
            return Err(NotProven::SourceMismatch);
        }
        if !(1..=MAX_TRIAL_BYTES).contains(&id.size) {
            return Err(NotProven::Limit);
        }
        let after = preservation::manifest(
            observe_pinned(
                &self.read_only,
                id,
                || self.check_copy(),
                |mk, ff| {
                    let inventory = build_inventory(mk, ff)?;
                    extra_gate(mk, ff, &inventory)?;
                    Ok(inventory)
                },
            )
            .await
            .map_err(|_| NotProven::InventoryBlocked)?,
        );
        let result = validate_copy(
            &self.before,
            &after,
            self.trial.edits(),
            Some((&src.file, &self.read_only)),
            |m| {
                let confirmed = if m.inventory.source == src.source {
                    &src.source
                } else {
                    id
                };
                self.trial.reproject(&m.inventory, confirmed).ok()
            },
        );
        src.check().map_err(|_| NotProven::SourceMismatch)?;
        result
    }
}

/// No entry point from the public CLI. Never accept a plan, command or target path.
async fn try_disposable_copy(
    fixture: &PinnedFixture<'_>,
    library: LibraryKind,
    confirmed: &SourceIdentity,
    requested: &[MetadataEdit],
) -> Result<TrialOutcome, Error> {
    let (inventory, trial) = authorize_fixture(fixture, library, confirmed, requested).await?;
    edit_authorized(fixture, inventory, trial).await
}

async fn authorize_fixture(
    fixture: &PinnedFixture<'_>,
    library: LibraryKind,
    confirmed: &SourceIdentity,
    requested: &[MetadataEdit],
) -> Result<(Inventory, DisposableCopyTrial), Error> {
    let inventory = fixture.observe().await?;
    let trial = authorize_observation(fixture, &inventory, library, confirmed, requested)?;
    Ok((inventory, trial))
}

fn authorize_observation(
    fixture: &PinnedFixture<'_>,
    inventory: &Inventory,
    library: LibraryKind,
    confirmed: &SourceIdentity,
    requested: &[MetadataEdit],
) -> Result<DisposableCopyTrial, Error> {
    fixture.check()?;
    DisposableCopyTrial::authorize(inventory, library, confirmed, requested)
        .map_err(|_| Error::Input)
}

async fn edit_authorized(
    fixture: &PinnedFixture<'_>,
    inventory: Inventory,
    trial: DisposableCopyTrial,
) -> Result<TrialOutcome, Error> {
    fixture.check()?;
    if trial.source() != &fixture.source || inventory.source != fixture.source {
        return Err(Error::SourceChanged);
    }
    if trial.edits().is_empty() {
        return Ok(TrialOutcome::Noop);
    }
    let copy = IndependentCopy::from_fixture(fixture)?;
    let result = copy.edit(&trial).await;
    // Check on failure as well as success; discard the copy on any instability.
    fixture.check()?;
    let read_only = result?;
    let copy_id = identity(&read_only.metadata().map_err(|_| Error::SourceChanged)?);
    Ok(TrialOutcome::Unvalidated(Box::new(PendingTrial {
        read_only,
        copy_id,
        trial,
        before: preservation::manifest(inventory),
    })))
}

#[path = "copy_trial_joint_editor.rs"]
mod joint_editor;

#[path = "copy_trial_encoding.rs"]
mod encoding;

#[path = "copy_trial_metadata.rs"]
mod metadata;

#[path = "copy_trial_remux.rs"]
mod remux;

#[path = "copy_trial_tests.rs"]
mod tests;
