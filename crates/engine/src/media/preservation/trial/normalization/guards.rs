//! A probe inherits the lifetime fence as stderr, not the writer. Closing
//! only the owner's descriptors therefore cannot authorize a concurrent retry.
use super::{
    Fault, Lab, ensure,
    fixture::{Pair, Pin},
};
use std::{
    io::{ErrorKind, Read},
    os::{
        fd::OwnedFd,
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) struct Guard {
    lease: UnixDatagram,
    diagnostics: UnixDatagram,
    deadline: Instant,
    pub spawned: usize,
    pub reaped: usize,
}
impl Guard {
    pub(super) fn acquire() -> Lab<Self> {
        let address = |name: &[u8]| SocketAddr::from_abstract_name(name);
        let lease =
            UnixDatagram::bind_addr(&address(b"apsis-011-exclusive")?).map_err(|_| Fault::Busy)?;
        let diagnostics = UnixDatagram::bind_addr(&address(b"apsis-011-diagnostics")?)?;
        diagnostics.set_nonblocking(true)?;
        lease.connect_addr(&diagnostics.local_addr()?)?;
        Ok(Self {
            lease,
            diagnostics,
            deadline: Instant::now() + Duration::from_secs(30),
            spawned: 0,
            reaped: 0,
        })
    }
    pub(super) fn tick(&self) -> Lab<()> {
        ensure(Instant::now() < self.deadline, Fault::Timeout)
    }
    fn inherit(&self) -> Lab<Stdio> {
        Ok(Stdio::from(OwnedFd::from(self.lease.try_clone()?)))
    }
    pub(super) fn capture(
        &mut self,
        pair: &Pair,
        pin: &Pin,
        tool: &str,
        args: &[&str],
        interrupt: Fault,
    ) -> Lab<String> {
        let check = || {
            pair.check()?;
            pin.check()
        };
        check()?;
        self.tick()?;
        let binary = std::env::split_paths(&std::env::var_os("PATH").ok_or(Fault::Probe)?)
            .map(|dir| dir.join(tool))
            .filter_map(|path| path.canonicalize().ok())
            .find(|path| path.starts_with("/nix/store") && path.is_file())
            .ok_or(Fault::Probe)?;
        let mut cmd = Command::new(binary);
        cmd.env_clear()
            .env("LC_ALL", "C")
            .env("HOME", "/dev/null")
            .current_dir("/")
            .args(args)
            .arg("/proc/self/fd/0")
            .stdin(pin.file.try_clone()?)
            .stdout(Stdio::piped())
            .stderr(self.inherit()?);
        let mut child = cmd.spawn().map_err(|_| Fault::Probe)?;
        drop(cmd);
        self.spawned += 1;
        if interrupt == Fault::Timeout {
            self.deadline = Instant::now();
        }
        let result = loop {
            if interrupt == Fault::Verify {
                break Err(Fault::Verify);
            }
            if let Err(e) = self.tick() {
                break Err(e);
            }
            match child.try_wait() {
                Ok(Some(status)) => break ensure(status.success(), Fault::Probe),
                Ok(None) => std::thread::sleep(Duration::from_millis(2)),
                Err(_) => break Err(Fault::Probe),
            }
        };
        if result.is_err() {
            let _ = child.kill();
        }
        child.wait().map_err(|_| Fault::Unresolved)?;
        self.reaped += 1;
        result?;
        check()?;
        self.tick()?;
        ensure(
            matches!(self.diagnostics.recv(&mut [0]),Err(e) if e.kind()==ErrorKind::WouldBlock),
            Fault::Probe,
        )?;
        // Fixed small responses only. A producer filling the pipe hits the
        // deadline above rather than causing unbounded buffering.
        let mut output = String::new();
        child
            .stdout
            .take()
            .ok_or(Fault::Probe)?
            .take(8193)
            .read_to_string(&mut output)?;
        ensure(!output.is_empty() && output.len() <= 8192, Fault::Probe)?;
        Ok(output)
    }
}

#[test]
#[ignore = "explicit synthetic 011 owner-loss drill"]
fn owner_loss() {
    let mut guard = Guard::acquire().unwrap();
    let mut pair = Pair::new(Fault::None).unwrap();
    let policy = super::authorize(Fault::None).unwrap();
    let mut report = super::Report::default();
    // Leave the two length bytes changed but no new tags. The only possible
    // recovery is disposal; even this partial state has no directory entry.
    assert_eq!(
        super::attempt(&mut pair, &mut guard, &mut report, Fault::Editing, &policy),
        Err(Fault::Editing)
    );
    assert_eq!(report.edits, 1);
    assert_eq!(guard.spawned, guard.reaped);
    assert!(pair.copy.check().is_err());
    pair.source.check().unwrap();
    let mut child = Command::new("cat")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(guard.inherit().unwrap())
        .spawn()
        .unwrap();
    // Simulate kernel closure, without executing any normal trial cleanup.
    let old = pair.copy.id.clone();
    drop(pair);
    drop(guard);
    let refused = matches!(Guard::acquire(), Err(Fault::Busy));
    let alive = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(refused && alive);
    let fresh = Guard::acquire().unwrap();
    let retry = Pair::new(Fault::None).unwrap();
    assert_ne!(old, retry.copy.id);
    retry.check().unwrap();
    drop(retry);
    drop(fresh);
    assert_eq!(super::execute(Fault::None).failure, Fault::None);
}
