//! Linux S1 control channel. Both ends must already own an exclusive, fresh
//! stream connected by the actual peers (not a launcher-created socketpair).
//! `SO_PEERCRED` authenticates connection time, not subsequent descriptor holders:
//! provisioning must forbid delegation, aliases, forks and identity changes.
//! No connection setup, task spawning, retries or authority transfer here.

use crate::{
    Expected,
    broker::{Lease, Operation, Role},
    matches_inspection,
    pair::Endpoint,
    safety::Evidence,
    supervisor::Permit,
    transport::{Receipt, Session},
};
use nix::{
    fcntl::{FcntlArg, FdFlag, OFlag, fcntl},
    unistd::{geteuid, getpid},
};
use sha2::{Digest, Sha256};
use std::{os::unix::net::UnixStream, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream as Stream,
    time::{Instant, timeout_at},
};

/// Supplied independently in the receiver's namespaces, never learned on wire.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub pid: i32,
    pub uid: u32,
    pub gid: u32,
}

impl Peer {
    fn accepts(self, observed: Self, pid: i32, uid: u32) -> bool {
        self == observed
            && self.pid > 0
            && self.pid != pid
            && self.uid != uid
            && ![self.uid, self.gid, uid].contains(&0)
    }
}

/// Independently provision both ends for one role and one approval only. The
/// public channel ID must be fresh even across restarts of the same run.
pub struct Pins<'a> {
    pub peer: Peer,
    pub channel: [u8; 32],
    pub permit: Permit<'a>,
    pub case: &'a str,
    pub body: &'a [u8],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Ready,
    Get,
    Cas,
    Publish,
    Pull,
    Ack,
    Stop,
}

// Six barriers, interleaved with only the actions owned by this role.
fn step(role: Role, index: usize) -> Option<Step> {
    use Step::{Ack, Cas, Get, Publish, Pull, Ready, Stop};
    let steps: &[Step] = match role {
        Role::Coordinator => &[
            Ready, Get, Ready, Cas, Ready, Publish, Ready, Ready, Ready, Stop,
        ],
        Role::Reader => &[Ready, Ready, Ready, Ready, Pull, Ready, Ack, Ready, Stop],
    };
    steps.get(index).copied()
}

struct Script<'a> {
    pins: Pins<'a>,
    index: usize,
    serial: u64,
    now_s: u64,
    revision: u64,
    reply: String,
}

impl Script<'_> {
    fn next(&self) -> Option<Step> {
        step(self.pins.permit.role, self.index)
    }

    fn at_barrier(&self, action: Step, serial: u64) -> bool {
        if action == Step::Ready {
            serial > self.serial
        } else {
            serial == self.serial
        }
    }

    fn operation(&self, action: Step) -> Option<Operation<'_>> {
        let case = self.pins.case;
        let body = self.pins.body;
        Some(match action {
            Step::Get => Operation::Get { case },
            Step::Cas => Operation::Checkpoint {
                case,
                revision: self.revision,
            },
            Step::Publish => Operation::Publish { case, body },
            Step::Pull => Operation::Pull,
            Step::Ack => Operation::Lease {
                case,
                body,
                headers: false,
                reply: &self.reply,
                action: Lease::Ack,
            },
            Step::Ready | Step::Stop => return None,
        })
    }

    // Both sides derive the entire request independently. Only its fixed-size
    // digest crosses the socket. This is correlation, not authentication.
    fn request(
        &mut self,
        permit: Permit<'_>,
        e: &Evidence<'_>,
        action: Step,
    ) -> Option<([u8; 32], Duration)> {
        let p = &self.pins;
        let (run, _, stage, _) = e.limits()?;
        permit.matches(e)?;
        let manifest = format!("{:x}", Sha256::digest(e.manifest));
        if permit != p.permit
            || self.next()? != action
            || e.scheduled_case != Some(p.case)
            || e.now_s < self.now_s
            || !self.at_barrier(action, e.serial)
            || !matches_inspection(
                p.body,
                false,
                Some(&Expected {
                    run: &run,
                    manifest: &manifest,
                    case: p.case,
                    epoch: permit.epoch,
                }),
            )
        {
            return None;
        }
        if let Some(op) = self.operation(action) {
            e.broker
                .prepare(&run, &manifest, e.epoch, Some(p.case), e.delivery, op)?;
        }
        self.serial = e.serial;
        self.now_s = e.now_s;
        Some((self.digest(action)?, Duration::from_millis(stage)))
    }

    fn digest(&self, action: Step) -> Option<[u8; 32]> {
        let p = &self.pins;
        let permit = p.permit;
        let mut hash = Sha256::new();
        hash.update(b"shadow-ipc-v1");
        hash.update(p.channel);
        hash.update(permit.manifest);
        hash.update(permit.epoch.to_be_bytes());
        hash.update(permit.client_id.to_be_bytes());
        hash.update([
            permit.role as u8,
            u8::try_from(self.index).ok()?,
            action as u8,
        ]);
        hash.update(self.serial.to_be_bytes());
        hash.update(self.now_s.to_be_bytes());
        hash.update(self.revision.to_be_bytes());
        hash.update(Sha256::digest(p.body)); // includes run and case
        hash.update(self.reply.as_bytes());
        Some(hash.finalize().into())
    }
}

// Request echo plus three big-endian integers. Never send a broker subject.
// A delivery is returned only after byte equality at the role.
type ResultBytes = [u8; 24];
const EMPTY: ResultBytes = [0; 24];
fn encode(action: Step, receipt: &Receipt, expected: &[u8]) -> Option<ResultBytes> {
    let mut bytes = EMPTY;
    match (action, receipt) {
        (Step::Get | Step::Cas, Receipt::Checkpoint(n))
        | (Step::Publish, Receipt::Published(n))
            if *n != 0 =>
        {
            bytes[..8].copy_from_slice(&n.to_be_bytes());
        }
        (Step::Pull, Receipt::Delivery { body, reply }) if body == expected => {
            let [stream, consumer, stamp, 0] = crate::transport::delivery_numbers(reply)? else {
                return None;
            };
            bytes[..8].copy_from_slice(&stream.to_be_bytes());
            bytes[8..16].copy_from_slice(&consumer.to_be_bytes());
            bytes[16..].copy_from_slice(&stamp.to_be_bytes());
        }
        (Step::Ack, Receipt::AckConfirmed) => (),
        _ => return None,
    }
    Some(bytes)
}

enum Response {
    Confirmed,
    Action(Receipt),
}

impl Script<'_> {
    fn accept(&mut self, action: Step, bytes: ResultBytes) -> Option<Response> {
        if self.next()? != action {
            return None;
        }
        let number = u64::from_be_bytes(bytes[..8].try_into().ok()?);
        let receipt = match action {
            Step::Get | Step::Cas => Some(Receipt::Checkpoint(number)),
            Step::Publish => Some(Receipt::Published(number)),
            Step::Pull => Some(Receipt::Delivery {
                body: self.pins.body.to_vec(),
                reply: format!(
                    "{}.1.{number}.{}.{}.0",
                    crate::broker::ACK,
                    u64::from_be_bytes(bytes[8..16].try_into().ok()?),
                    u64::from_be_bytes(bytes[16..].try_into().ok()?)
                ),
            }),
            Step::Ack => Some(Receipt::AckConfirmed),
            Step::Ready | Step::Stop => None,
        };
        if let Some(r) = &receipt {
            if encode(action, r, self.pins.body)? != bytes {
                return None;
            }
            match r {
                Receipt::Checkpoint(n) if action == Step::Get => self.revision = *n,
                Receipt::Delivery { reply, .. } => self.reply.clone_from(reply),
                _ => (),
            }
        } else if bytes != EMPTY {
            return None;
        }
        self.index += 1;
        Some(receipt.map_or(Response::Confirmed, Response::Action))
    }
}

pub struct Remote<'a> {
    socket: Option<Stream>,
    deadline: Instant,
    script: Script<'a>,
}

impl<'a> Remote<'a> {
    /// Call inside an I/O and time enabled Tokio runtime. Reject rather than
    /// repair descriptors which were not provisioned nonblocking and CLOEXEC.
    #[must_use]
    pub fn bind(socket: UnixStream, pins: Pins<'a>, deadline: Instant) -> Option<Self> {
        let now = Instant::now();
        if pins.channel == [0; 32]
            || deadline <= now
            || deadline.duration_since(now) > Duration::from_secs(1800)
            || fcntl(&socket, FcntlArg::F_GETFD).ok()? & FdFlag::FD_CLOEXEC.bits() == 0
            || fcntl(&socket, FcntlArg::F_GETFL).ok()? & OFlag::O_NONBLOCK.bits() == 0
        {
            return None;
        }
        socket.peer_addr().ok()?;
        let socket = Stream::from_std(socket).ok()?;
        let cred = socket.peer_cred().ok()?;
        let observed = Peer {
            pid: cred.pid()?,
            uid: cred.uid(),
            gid: cred.gid(),
        };
        pins.peer
            .accepts(observed, getpid().as_raw(), geteuid().as_raw())
            .then_some(Self {
                socket: Some(socket),
                deadline,
                script: Script {
                    pins,
                    index: 0,
                    serial: 0,
                    now_s: 0,
                    revision: 0,
                    reply: String::new(),
                },
            })
    }

    async fn call(
        &mut self,
        permit: Permit<'_>,
        e: &Evidence<'_>,
        action: Step,
    ) -> Option<Response> {
        // Take before the first await: even cancellation of borrowed readiness
        // permanently closes this endpoint. Never resend a partial frame.
        let mut io = self.socket.take()?;
        let start = Instant::now();
        let (request, stage) = self.script.request(permit, e, action)?;
        let end = self.deadline.min(start.checked_add(stage)?);
        if !quiet(&io) || Instant::now() >= end {
            return None;
        }
        let bytes = timeout_at(end, async {
            io.write_all(&request).await.ok()?;
            receive(&mut io, request, action).await
        })
        .await
        .ok()??;
        if (action != Step::Stop && !quiet(&io)) || Instant::now() >= end {
            return None;
        }
        let receipt = self.script.accept(action, bytes)?;
        self.socket = Some(io);
        Some(receipt)
    }
}

async fn receive(
    io: &mut (impl tokio::io::AsyncRead + Unpin),
    request: [u8; 32],
    action: Step,
) -> Option<ResultBytes> {
    let mut echo = [0; 32];
    let mut bytes = EMPTY;
    io.read_exact(&mut echo).await.ok()?;
    if echo != request {
        return None;
    }
    io.read_exact(&mut bytes).await.ok()?;
    if action == Step::Stop && io.read(&mut [0]).await.ok()? != 0 {
        return None;
    }
    Some(bytes)
}

impl Endpoint for Remote<'_> {
    async fn ready(&mut self, permit: Permit<'_>, e: &Evidence<'_>, initial: bool) -> bool {
        if initial != (self.script.index == 0) {
            self.socket.take();
            return false;
        }
        self.call(permit, e, Step::Ready).await.is_some()
    }
    async fn request(
        mut self,
        permit: Permit<'_>,
        e: &Evidence<'_>,
        op: Operation<'_>,
    ) -> Option<(Self, Receipt)> {
        let action = self.script.next()?;
        if self.script.operation(action)? != op {
            return None;
        }
        let Response::Action(receipt) = self.call(permit, e, action).await? else {
            return None;
        };
        Some((self, receipt))
    }
    async fn close(mut self, permit: Permit<'_>, e: &Evidence<'_>) -> bool {
        self.call(permit, e, Step::Stop).await.is_some()
    }
}

// Check the nonblocking descriptor directly, not just cached reactor readiness.
// A queued extra byte, EOF or any error other than would-block is terminal.
fn quiet(io: &Stream) -> bool {
    nix::unistd::read(io, &mut [0]) == Err(nix::errno::Errno::EAGAIN)
}

/// Run only in the independently supervised role process. `current` must be a
/// bounded, nonblocking local recheck of all authority (including paired owner
/// and revocation) and the same collection barrier, never data from the peer.
/// Dropping the future closes both local handles; it cannot retract broker work.
pub async fn serve<'a>(
    mut channel: Remote<'_>,
    mut session: Session<'_>,
    mut current: impl FnMut() -> Option<(Permit<'a>, Evidence<'a>)>,
) -> Option<()> {
    let mut io = channel.socket.take()?;
    let script = &mut channel.script;
    if script.index != 0 {
        return None;
    }
    let deadline = channel.deadline;
    loop {
        let mut request = [0; 32];
        let receive_by = deadline.min(Instant::now() + Duration::from_secs(10));
        timeout_at(receive_by, io.read_exact(&mut request))
            .await
            .ok()?
            .ok()?;
        let start = Instant::now();
        if start >= receive_by {
            return None;
        }
        let (permit, evidence) = current()?;
        let action = script.next()?;
        let (expected, stage) = script.request(permit, &evidence, action)?;
        let end = deadline.min(start.checked_add(stage)?);
        if request != expected
            || Instant::now() >= end
            || !session.ready(&permit, &evidence, script.index == 0)
            || !quiet(&io)
            || Instant::now() >= end
        {
            return None;
        }
        let mut extra = [0];
        let bytes = if let Some(op) = script.operation(action) {
            // EOF, error or a pipelined byte fences the in-flight exchange.
            let (next, receipt) = tokio::select! {
                biased;
                _ = io.read(&mut extra) => return None,
                result = timeout_at(end, session.exchange(&permit, &evidence, op)) => result.ok()??,
            };
            session = next;
            encode(action, &receipt, script.pins.body)?
        } else {
            EMPTY
        };
        script.accept(action, bytes)?;
        let respond = async {
            if !quiet(&io) || Instant::now() >= end {
                return None;
            }
            timeout_at(end, async {
                io.write_all(&request).await?;
                io.write_all(&bytes).await
            })
            .await
            .ok()?
            .ok()?;
            (Instant::now() < end).then_some(())
        };
        if action == Step::Stop {
            session.stop(Some(&permit), evidence.now_s).then_some(())?;
            return respond.await;
        }
        respond.await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::Pin;

    const DELIVERY: &str = "$JS.ACK.SH_OBS_V1.SH_READ_V1.1.8.4.123.0";
    const PEER: Peer = Peer {
        pid: 42,
        uid: 1001,
        gid: 2001,
    };

    fn script(role: Role) -> Script<'static> {
        let pin = Pin {
            device: 1,
            inode: 2,
        };
        let permit = Permit {
            role,
            epoch: 1,
            client_id: 3,
            manifest: [4; 32],
            reference: "local",
            starts_s: 1,
            expires_s: 10,
            revoked: false,
            record: pin,
            service: pin,
            children: pin,
        };
        Script {
            pins: Pins {
                peer: PEER,
                channel: [5; 32],
                permit,
                case: "case",
                body: b"pinned",
            },
            index: 0,
            serial: 0,
            now_s: 1,
            revision: 0,
            reply: String::new(),
        }
    }

    #[test]
    fn refuses_peer_substitution_root_and_self() {
        assert!(PEER.accepts(PEER, 43, 1002));
        for peer in [
            Peer { pid: 41, ..PEER },
            Peer { uid: 1, ..PEER },
            Peer { gid: 2, ..PEER },
        ] {
            assert!(!PEER.accepts(peer, 43, 1002));
        }
        assert!(!PEER.accepts(PEER, 42, 1002));
        assert!(!PEER.accepts(PEER, 43, 1001));
        let root = Peer { uid: 0, ..PEER };
        assert!(!root.accepts(root, 43, 1002));
    }

    #[test]
    fn binds_channel_role_run_epoch_barrier_sequence_and_request() {
        let baseline = script(Role::Reader).digest(Step::Ready).unwrap();
        for change in 0..9 {
            let mut other = script(Role::Reader);
            match change {
                0 => other.pins.channel[1] += 1,
                1 => other.pins.permit.role = Role::Coordinator,
                2 => other.pins.permit.manifest[0] += 1,
                3 => other.pins.permit.epoch += 1,
                4 => other.serial += 1,
                5 => other.index += 1,
                6 => other.pins.body = b"different",
                7 => other.reply = "other".into(),
                _ => other.revision = 8,
            }
            assert_ne!(other.digest(Step::Ready), Some(baseline));
        }
        assert_ne!(script(Role::Reader).digest(Step::Pull), Some(baseline));
    }

    #[test]
    fn rejects_wrong_echo_short_frames_and_trailing_stop_data() {
        use std::task::{Context, Poll, Waker};
        fn read(mut bytes: &[u8]) -> Option<ResultBytes> {
            let mut future = std::pin::pin!(receive(&mut bytes, [7; 32], Step::Stop));
            let Poll::Ready(result) = future
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            else {
                panic!("slice unexpectedly pending")
            };
            result
        }
        let mut frame = [7; 57];
        frame[32..].fill(0);
        for n in 0..=57 {
            assert_eq!(read(&frame[..n]), (n == 56).then_some(EMPTY));
        }
        frame[0] = 8;
        assert!(read(&frame[..56]).is_none());
    }

    #[test]
    fn scripted_doubles_roundtrip_both_roles_once() {
        for role in [Role::Coordinator, Role::Reader] {
            let mut client = script(role);
            let mut server = script(role);
            let mut barriers = 0;
            while let Some(action) = client.next() {
                if action == Step::Ready {
                    assert!(!client.at_barrier(action, barriers));
                    barriers += 1;
                }
                assert!(client.at_barrier(action, barriers));
                client.serial = barriers;
                server.serial = barriers;
                assert_eq!(client.digest(action), server.digest(server.next().unwrap()));
                let result = match server.operation(action) {
                    None => None,
                    Some(Operation::Get { .. }) => Some(Receipt::Checkpoint(7)),
                    Some(Operation::Checkpoint { revision: 7, .. }) => Some(Receipt::Checkpoint(9)),
                    Some(Operation::Publish { .. }) => Some(Receipt::Published(8)),
                    Some(Operation::Pull) => Some(Receipt::Delivery {
                        body: b"pinned".into(),
                        reply: DELIVERY.into(),
                    }),
                    Some(Operation::Lease {
                        reply: DELIVERY,
                        action: Lease::Ack,
                        ..
                    }) => Some(Receipt::AckConfirmed),
                    _ => panic!("wrong operation"),
                };
                let bytes = result.map_or(EMPTY, |r| encode(action, &r, server.pins.body).unwrap());
                server.accept(action, bytes).unwrap();
                client.accept(action, bytes).unwrap();
            }
            assert_eq!(barriers, 6);
            assert!(client.accept(Step::Stop, EMPTY).is_none());
        }
    }

    #[test]
    fn malformed_or_ambiguous_results_do_not_advance() {
        let mut client = script(Role::Coordinator);
        assert!(client.accept(Step::Ready, [1; 24]).is_none());
        assert!(client.accept(Step::Get, [1; 24]).is_none());
        client.accept(Step::Ready, EMPTY).unwrap();
        assert!(client.accept(Step::Get, EMPTY).is_none());
        assert!(client.accept(Step::Get, [1; 24]).is_none());
        assert_eq!(client.index, 1);
        assert!(encode(Step::Ack, &Receipt::FlushedOnly, b"").is_none());
        for reply in [String::new(), "a\0b".into(), "x".repeat(129)] {
            let receipt = Receipt::Delivery {
                body: vec![],
                reply,
            };
            assert!(encode(Step::Pull, &receipt, b"").is_none());
        }
        let receipt = Receipt::Delivery {
            body: vec![],
            reply: DELIVERY.into(),
        };
        assert!(encode(Step::Pull, &receipt, b"pinned").is_none());
    }
}
