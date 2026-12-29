//! Linux, dedicated single-threaded S1 supervisor only. No launcher, reset,
//! takeover or implicit creation. Descriptors and pins come from an independent
//! provisioner, never a job. Unsupported systems have no supervisor API.

use crate::{broker::Role, lower_hex, safety::Evidence};
use nix::{
    errno::Errno,
    fcntl::{Flock, FlockArg, OFlag, openat},
    sys::{
        prctl,
        stat::Mode,
        statfs::{CGROUP2_SUPER_MAGIC, EXT4_SUPER_MAGIC, fstatfs},
        wait::{Id, WaitPidFlag, waitid},
    },
    unistd::geteuid,
};
use std::{
    fs::File,
    io::Read,
    os::unix::fs::{FileExt, MetadataExt},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub device: u64,
    pub inode: u64,
}

impl Pin {
    fn matches(self, file: &File) -> bool {
        file.metadata()
            .is_ok_and(|m| self.inode != 0 && self.inode == m.ino() && self.device == m.dev())
    }
}

/// Separate permission for one synthetic role session, consuming the stop
/// record only. Neither this nor runtime KV rights authorize process cleanup.
/// The provider must exclude rollback, aliasing and outside group migration.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Permit<'a> {
    pub reference: &'a str,
    pub manifest: [u8; 32],
    pub epoch: u32,
    pub role: Role,
    /// Independently attested server-assigned connection, not a local handle.
    pub client_id: u64,
    pub starts_s: u64,
    pub expires_s: u64,
    pub revoked: bool,
    pub record: Pin,
    pub service: Pin,
    pub children: Pin,
}

impl Permit<'_> {
    pub(crate) fn matches(&self, e: &Evidence<'_>) -> Option<()> {
        (lower_hex(self.reference, 32)
            && self.client_id != 0
            && !self.revoked
            && (self.starts_s..self.expires_s).contains(&e.now_s)
            && self.service.inode != self.children.inode
            && self.reference != e.grant.as_ref()?.reference
            && self.reference != e.writes.as_ref()?.reference
            && self.manifest == e.grant.as_ref()?.manifest_sha256
            && self.role == e.broker.role
            && self.epoch == e.epoch)
            .then_some(())
    }
}

pub struct Domain {
    pub state_dir: File,
    /// Independently pinned parent of two distinct, non-overmounted siblings.
    pub groups: File,
}

fn open(dir: &File, name: &str, access: OFlag) -> Option<File> {
    let flags = access | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
    openat(dir, name, flags, Mode::empty()).ok().map(File::from)
}

fn read(dir: &File, name: &str) -> Option<String> {
    let mut text = String::new();
    open(dir, name, OFlag::O_RDONLY)?
        .take(1025)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 1024).then_some(text)
}

fn empty(events: &str) -> bool {
    let mut rows = events.lines().filter(|s| s.starts_with("populated"));
    rows.next() == Some("populated 0") && rows.next().is_none()
}

fn record(permit: &Permit<'_>) -> Vec<u8> {
    let mut bytes = b"A:shadow-s1-v1:".to_vec();
    bytes.extend(permit.reference.as_bytes());
    bytes.extend(permit.manifest);
    bytes.extend(permit.epoch.to_be_bytes());
    bytes.extend(permit.client_id.to_be_bytes());
    bytes.extend(permit.starts_s.to_be_bytes());
    bytes.extend(permit.expires_s.to_be_bytes());
    for pin in [permit.record, permit.service, permit.children] {
        bytes.extend(pin.device.to_be_bytes());
        bytes.extend(pin.inode.to_be_bytes());
    }
    bytes.push(match permit.role {
        Role::Coordinator => 1,
        Role::Reader => 2,
    });
    bytes
}

struct Owner {
    file: Flock<File>,
    expected: Vec<u8>,
    pin: Pin,
}

impl Owner {
    fn acquire(dir: &File, permit: &Permit<'_>) -> Option<Self> {
        let meta = dir.metadata().ok()?;
        let uid = geteuid();
        if uid.is_root() || !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return None;
        }
        // Always open a new file description. Never flock a caller's clone.
        let file = open(dir, "shadow.stop", OFlag::O_RDWR)?;
        if fstatfs(&file).ok()?.filesystem_type() != EXT4_SUPER_MAGIC {
            return None;
        }
        let file = Flock::lock(file, FlockArg::LockExclusiveNonblock).ok()?;
        Some(Self {
            file,
            expected: record(permit),
            pin: permit.record,
        })
    }

    fn verify(&self, dir: &File) -> Option<()> {
        let meta = self.file.metadata().ok()?;
        if !self.pin.matches(&self.file)
            || !self
                .pin
                .matches(&open(dir, "shadow.stop", OFlag::O_RDONLY)?)
            || !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != geteuid().as_raw()
            || meta.mode() & 0o7777 != 0o600
            || meta.len() != self.expected.len() as u64
        {
            return None;
        }
        let mut actual = vec![0; self.expected.len()];
        self.file.read_exact_at(&mut actual, 0).ok()?;
        (actual == self.expected).then_some(())
    }
}

// Even WNOHANG alone could consume a zombie. Observe without taking any
// status from its owner. A live, stopped or exited child blocks admission.
fn no_children() -> bool {
    let flags =
        WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT | WaitPidFlag::__WALL;
    matches!(waitid(Id::All, flags), Err(Errno::ECHILD))
}

pub(crate) struct Local {
    domain: Domain,
    owner: Owner,
}

// No signal, reap or cleanup operation exists on this boundary. S1 never
// launches a child, so it cannot establish ownership of an unexpected one.
pub(crate) trait Boundary {
    fn verify(&self, permit: &Permit<'_>) -> Option<()>;
    fn spend(&mut self) -> Option<()>;
}

impl Boundary for Local {
    fn verify(&self, permit: &Permit<'_>) -> Option<()> {
        self.owner.verify(&self.domain.state_dir)?;
        let group = |name: &str, pin: Pin| {
            let dir = open(
                &self.domain.groups,
                name,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY,
            )?;
            (pin.matches(&dir) && fstatfs(&dir).ok()?.filesystem_type() == CGROUP2_SUPER_MAGIC)
                .then_some(dir)
        };
        let service = group("service", permit.service)?;
        let children = group("children", permit.children)?;
        (prctl::get_no_new_privs().ok()?
            && !prctl::get_dumpable().ok()?
            && prctl::get_child_subreaper().ok()?
            && read(&service, "cgroup.procs")? == format!("{}\n", std::process::id())
            && read(&service, "pids.max")? == "1\n"
            && read(&service, "pids.current")? == "1\n"
            && read(&children, "pids.max")? == "0\n"
            && read(&children, "pids.current")? == "0\n"
            && empty(&read(&children, "cgroup.events")?)
            && no_children())
        .then_some(())
    }

    fn spend(&mut self) -> Option<()> {
        self.owner.file.write_all_at(b"L", 0).ok()?;
        self.owner.file.sync_all().ok()?;
        self.owner.expected[0] = b'L';
        Some(())
    }
}

pub(crate) struct Guard<'a, B = Local> {
    permit: Permit<'a>,
    scope: B,
}

impl<'a> Guard<'a> {
    pub(crate) fn enter(
        domain: Domain,
        p: Permit<'a>,
        e: &Evidence<'_>,
        ready: impl Fn() -> bool,
    ) -> Option<Self> {
        p.matches(e)?;
        Self::admit(p, e.now_s, ready, || {
            let owner = Owner::acquire(&domain.state_dir, &p)?;
            Some(Local { domain, owner })
        })
    }
}

impl<'a, B: Boundary> Guard<'a, B> {
    fn admit(
        permit: Permit<'a>,
        now_s: u64,
        ready: impl Fn() -> bool,
        acquire: impl FnOnce() -> Option<B>,
    ) -> Option<Self> {
        if permit.revoked || !(permit.starts_s..permit.expires_s).contains(&now_s) || !ready() {
            return None;
        }
        let mut scope = acquire()?;
        scope.verify(&permit)?;
        ready().then_some(())?;
        // The only write. Never undo even if verification subsequently fails.
        scope.spend()?;
        scope.verify(&permit)?;
        ready().then_some(Self { permit, scope })
    }

    pub(crate) fn check(&self, current: &Permit<'_>, now_s: u64) -> Option<()> {
        (*current == self.permit && (current.starts_s..current.expires_s).contains(&now_s))
            .then_some(())?;
        self.scope.verify(current)
    }

    // Read-only confirmation, not authorization to clean up anything.
    pub(crate) fn confirm_empty(self, current: Option<&Permit<'_>>, now_s: u64) -> bool {
        current.is_some_and(|p| self.check(p, now_s).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::Cell;

    // Exercise the production admission and confirmation ordering without
    // file descriptors, kernel calls, timers, children or broker clients.
    #[derive(Default)]
    struct Fake {
        spent: Cell<bool>,
        lost_owner: Cell<bool>,
        unexpected_child: Cell<bool>,
        drift_on_spend: bool,
    }

    impl Boundary for &Fake {
        fn verify(&self, _: &Permit<'_>) -> Option<()> {
            (!self.lost_owner.get() && !self.unexpected_child.get()).then_some(())
        }

        fn spend(&mut self) -> Option<()> {
            assert!(!self.spent.replace(true));
            if self.drift_on_spend {
                self.unexpected_child.set(true);
            }
            Some(())
        }
    }

    #[test]
    fn rejected_entry_never_spends_or_touches_unrecognized_children() {
        let fake = Fake::default();
        for p in [
            Permit {
                revoked: true,
                ..permit()
            },
            Permit {
                expires_s: 10,
                ..permit()
            },
        ] {
            assert!(
                Guard::<&Fake>::admit(p, 10, || true, || panic!("unauthorized acquisition"))
                    .is_none()
            );
        }
        assert!(
            Guard::<&Fake>::admit(permit(), 10, || false, || panic!("invalid client")).is_none()
        );
        fake.lost_owner.set(true);
        assert!(Guard::admit(permit(), 10, || true, || Some(&fake)).is_none());
        fake.lost_owner.set(false);
        fake.unexpected_child.set(true);
        assert!(Guard::admit(permit(), 10, || true, || Some(&fake)).is_none());
        assert!(fake.unexpected_child.get());
        assert!(!fake.spent.get());
    }

    #[test]
    fn post_spend_failure_stays_locked_without_cleanup() {
        let fake = Fake {
            drift_on_spend: true,
            ..Fake::default()
        };
        assert!(Guard::admit(permit(), 10, || true, || Some(&fake)).is_none());
        assert!(fake.spent.get() && fake.unexpected_child.get());
    }

    #[test]
    fn confirmation_needs_current_authority_ownership_and_empty_scope() {
        let p = permit();
        let changed = Permit {
            children: p.service,
            ..p
        };
        let revoked = Permit { revoked: true, ..p };
        for (current, now, lost, child, expected) in [
            (None, 10, false, false, false),
            (Some(&revoked), 10, false, false, false),
            (Some(&changed), 10, false, false, false),
            (Some(&p), 20, false, false, false),
            (Some(&p), 10, true, false, false),
            (Some(&p), 10, false, true, false),
            (Some(&p), 10, false, false, true),
        ] {
            let fake = Fake::default();
            let guard = Guard::admit(p, 10, || true, || Some(&fake)).unwrap();
            fake.lost_owner.set(lost);
            fake.unexpected_child.set(child);
            assert_eq!(guard.confirm_empty(current, now), expected);
            assert_eq!(fake.unexpected_child.get(), child);
            assert!(fake.spent.get());
        }
    }

    #[test]
    fn absence_is_not_an_empty_group() {
        assert!(empty("populated 0\nfrozen 0\n"));
        for invalid in [
            "",
            "frozen 0\n",
            "populated 1\n",
            "populated 0\npopulated 0\n",
            "populated 00\n",
        ] {
            assert!(!empty(invalid));
        }
    }

    fn permit() -> Permit<'static> {
        let pin = Pin {
            device: 1,
            inode: 2,
        };
        Permit {
            reference: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            manifest: [9; 32],
            epoch: 1,
            role: Role::Reader,
            client_id: 3,
            starts_s: 10,
            expires_s: 20,
            revoked: false,
            record: pin,
            service: Pin { inode: 4, ..pin },
            children: Pin { inode: 5, ..pin },
        }
    }

    #[test]
    fn armed_bytes_are_single_scope() {
        let permit = permit();
        let armed = record(&permit);
        let mut locked = armed.clone();
        locked[0] = b'L';
        assert_ne!(armed, locked);
        for changed in [
            Permit {
                role: Role::Coordinator,
                ..permit
            },
            Permit { epoch: 2, ..permit },
            Permit {
                client_id: 6,
                ..permit
            },
            Permit {
                manifest: [8; 32],
                ..permit
            },
        ] {
            assert_ne!(armed, record(&changed));
        }
    }
}
