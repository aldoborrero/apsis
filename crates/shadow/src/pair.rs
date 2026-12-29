//! One synthetic positive path. Endpoints belong to separate supervisors.
//! No connection, retries, takeover, or operational admission here.

use crate::{
    Expected,
    broker::{Lease, Operation, Role},
    lower_hex, matches_inspection,
    safety::{Evidence, Start},
    supervisor::Permit,
    transport::{Receipt, Session},
    witness::{Controls, Scope, Snapshot},
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum History {
    NeverOwned,
    Fenced {
        owner: u64,
        epoch: u32,
        revision: u64,
    },
}

/// Separate synthetic decision, not an observation or runtime-write grant.
/// The provider authenticates the reviewed scope and both permit identities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Approval<'a> {
    pub reference: &'a str,
    pub scope: Scope<'a>,
    pub topology: &'a str,
    pub owner: u64,
    pub prior: History,
    pub coordinator: Permit<'a>,
    pub reader: Permit<'a>,
    /// Role arrays are in coordinator, reader order.
    pub broker: [crate::broker::Identity; 2],
    pub inboxes: [&'a str; 2],
    pub writes: [&'a str; 2],
    pub mock_account: [u8; 32],
    pub starts_s: u64,
    pub expires_s: u64,
    pub revoked: bool,
}

/// Independent registry response to the current collection barrier. A fenced
/// predecessor means independently confirmed death, not just lock release.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ownership<'a> {
    pub owner: u64,
    pub scope: Scope<'a>,
    pub prior: History,
    pub barrier: u64,
    pub observed_s: u64,
}

/// Current authority, independent owner registry, both supervisors and the
/// independent account collector. Missing evidence must yield no frame.
pub struct Frame<'a> {
    pub approval: Approval<'a>,
    pub registry: Option<Ownership<'a>>,
    pub coordinator: Evidence<'a>,
    pub reader: Evidence<'a>,
    pub snapshot: Snapshot<'a>,
}

fn unique<T: PartialEq>(values: &[T]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(i, v)| !values[..i].contains(v))
}

impl Approval<'_> {
    fn history_matches(&self, start: Start) -> bool {
        let scope = self.scope;
        match self.prior {
            History::NeverOwned => start == Start::Fresh,
            History::Fenced {
                owner,
                epoch,
                revision,
            } => {
                owner != 0
                    && owner != self.owner
                    && revision != 0
                    && revision < scope.fence
                    && start
                        == Start::Interrupted {
                            previous_epoch: epoch,
                        }
            }
        }
    }

    fn topology_matches(&self, coord: &Evidence<'_>, read: &Evidence<'_>) -> bool {
        let coordinator = coord.broker.approved;
        let reader = read.broker.approved;
        coordinator.principal != reader.principal
            && coordinator.account == reader.account
            && coordinator.endpoint == reader.endpoint
            && coordinator.server == reader.server
            && coordinator.resources == reader.resources
            && coord.broker.coordinator_nonce == read.broker.coordinator_nonce
            && coord.broker.reader_nonce == read.broker.reader_nonce
            && self.inboxes == [coord.broker.coordinator_nonce, coord.broker.reader_nonce]
            && self.broker == [coordinator, reader]
            && coord.topology == self.topology
            && read.topology == self.topology
    }

    fn verify(&self, frame: &Frame<'_>) -> Option<String> {
        let coord = &frame.coordinator;
        let read = &frame.reader;
        let (run, run_ms, _, grace_ms) = coord.limits()?;
        let (other, ..) = read.limits()?;
        let coord_permit = self.coordinator;
        let reader_permit = self.reader;
        coord_permit.matches(coord)?;
        reader_permit.matches(read)?;
        let coordinator = coord.broker.approved;
        let scope = self.scope;
        let pins = [
            coord_permit.record,
            coord_permit.service,
            coord_permit.children,
            reader_permit.record,
            reader_permit.service,
            reader_permit.children,
        ];
        let writes = [
            coord.writes.as_ref()?.reference,
            read.writes.as_ref()?.reference,
        ];
        let refs = [
            self.reference,
            coord_permit.reference,
            reader_permit.reference,
            coord.grant.as_ref()?.reference,
            writes[0],
            writes[1],
        ];
        let available_ms = self.expires_s.checked_sub(coord.now_s)?.checked_mul(1000)?;
        (*self == frame.approval
            && !self.revoked
            && (self.starts_s..self.expires_s).contains(&coord.now_s)
            && lower_hex(self.reference, 32)
            && unique(&refs)
            && unique(&pins)
            && pins.iter().all(|pin| pin.inode != 0)
            && run_ms.checked_add(grace_ms)? <= available_ms
            && self.history_matches(coord.start)
            && self.owner != 0
            && scope.fence != 0
            && frame.registry
                == Some(Ownership {
                    owner: self.owner,
                    scope,
                    prior: self.prior,
                    barrier: frame.snapshot.serial,
                    observed_s: coord.now_s,
                })
            && self.topology_matches(coord, read)
            && self.writes == writes
            && frame.snapshot.scope == scope
            && frame.snapshot.valid(coordinator.account, self.mock_account)
            && coord_permit.role == Role::Coordinator
            && reader_permit.role == Role::Reader
            && coord_permit.client_id != reader_permit.client_id
            && coord_permit.manifest == scope.manifest
            && reader_permit.manifest == scope.manifest
            && coord_permit.epoch == scope.epoch
            && reader_permit.epoch == scope.epoch
            && run == other
            && coord.grant == read.grant
            && coord.now_s == read.now_s
            && coord.start == read.start
            && lower_hex(scope.case, 32)
            && coord.scheduled_case == Some(scope.case)
            && read.scheduled_case == coord.scheduled_case
            && coord.delivery.is_none())
        .then_some(run)
    }
}

fn advances(old: &Evidence<'_>, new: &Evidence<'_>) -> bool {
    new.serial > old.serial
        && new.now_s >= old.now_s
        && new.writes == old.writes
        && new.grant == old.grant
        && new.mount_ids == old.mount_ids
        && new.broker == old.broker
}

/// Trusted one-shot endpoint. No arbitrary request interface: each exchange
/// consumes the endpoint, including when its future is cancelled.
pub trait Endpoint: Sized {
    fn ready(
        &mut self,
        permit: Permit<'_>,
        evidence: &Evidence<'_>,
        initial: bool,
    ) -> impl Future<Output = bool>;
    fn request(
        self,
        permit: Permit<'_>,
        evidence: &Evidence<'_>,
        op: Operation<'_>,
    ) -> impl Future<Output = Option<(Self, Receipt)>>;
    fn close(self, permit: Permit<'_>, evidence: &Evidence<'_>) -> impl Future<Output = bool>;
}

impl Endpoint for Session<'_> {
    fn ready(
        &mut self,
        permit: Permit<'_>,
        evidence: &Evidence<'_>,
        initial: bool,
    ) -> impl Future<Output = bool> {
        std::future::ready(Session::ready(self, &permit, evidence, initial))
    }
    async fn request(
        self,
        permit: Permit<'_>,
        evidence: &Evidence<'_>,
        op: Operation<'_>,
    ) -> Option<(Self, Receipt)> {
        self.exchange(&permit, evidence, op).await
    }
    fn close(self, permit: Permit<'_>, evidence: &Evidence<'_>) -> impl Future<Output = bool> {
        std::future::ready(self.stop(Some(&permit), evidence.now_s))
    }
}

struct Watch<'a, F> {
    frame: Frame<'a>,
    next: F,
}

impl<'a, F: FnMut() -> Option<Frame<'a>>> Watch<'a, F> {
    async fn step<E: Endpoint>(
        &mut self,
        endpoint: E,
        idle: &mut impl Endpoint,
        op: Operation<'_>,
    ) -> Option<(E, Receipt)> {
        let f = &self.frame;
        let mut expected = f.snapshot.shadow;
        expected.inbox_events = expected.inbox_events.checked_add(1)?;
        let (permit, evidence) = match op {
            Operation::Pull | Operation::Lease { .. } => (f.approval.reader, &f.reader),
            _ => (f.approval.coordinator, &f.coordinator),
        };
        let (mut endpoint, receipt) = endpoint.request(permit, evidence, op).await?;
        let next = (self.next)()?;
        f.approval.verify(&next)?;
        if !advances(&f.coordinator, &next.coordinator) || !advances(&f.reader, &next.reader) {
            return None;
        }
        match (op, &receipt) {
            (Operation::Get { .. }, Receipt::Checkpoint(seq)) if *seq == expected.current_kv => {
                expected.reads = expected.reads.checked_add(1)?;
            }
            (Operation::Checkpoint { revision, .. }, Receipt::Checkpoint(seq))
                if revision == expected.current_kv && *seq > revision =>
            {
                expected.current_kv = *seq;
                expected.mutations = expected.mutations.checked_add(1)?;
            }
            (Operation::Publish { .. }, Receipt::Published(seq)) if *seq != 0 => {
                expected.publications = expected.publications.checked_add(1)?;
            }
            (Operation::Pull, Receipt::Delivery { .. }) => {
                expected.deliveries = expected.deliveries.checked_add(1)?;
            }
            (
                Operation::Lease {
                    action: Lease::Ack, ..
                },
                Receipt::AckConfirmed,
            ) => {
                expected.acknowledgements = expected.acknowledgements.checked_add(1)?;
            }
            _ => return None,
        }
        if !next.snapshot.follows(&f.snapshot, expected)
            || next.reader.delivery.is_some() != matches!(op, Operation::Pull)
        {
            return None;
        }
        let a = next.approval;
        let both_ready = match permit.role {
            Role::Coordinator => {
                endpoint
                    .ready(a.coordinator, &next.coordinator, false)
                    .await
                    && idle.ready(a.reader, &next.reader, false).await
            }
            Role::Reader => {
                idle.ready(a.coordinator, &next.coordinator, false).await
                    && endpoint.ready(a.reader, &next.reader, false).await
            }
        };
        both_ready.then_some(())?;
        self.frame = next;
        Some((endpoint, receipt))
    }
}

/// Six fresh frames around exactly five serial requests. The final frame of
/// each exchange is the admission check for the next. No reusable pair escapes.
pub async fn controls<'a>(
    approval: Approval<'a>,
    mut coordinator: impl Endpoint,
    mut reader: impl Endpoint,
    body: &[u8],
    mut next: impl FnMut() -> Option<Frame<'a>>,
) -> Option<Controls<'a>> {
    let frame = next()?;
    let run = approval.verify(&frame)?;
    let case = approval.scope.case;
    let digest = format!("{:x}", Sha256::digest(frame.coordinator.manifest));
    if !coordinator
        .ready(approval.coordinator, &frame.coordinator, true)
        .await
        || !reader.ready(approval.reader, &frame.reader, true).await
    {
        return None;
    }
    if frame.reader.delivery.is_some()
        || !matches_inspection(
            body,
            false,
            Some(&Expected {
                run: &run,
                case,
                manifest: &digest,
                epoch: approval.scope.epoch,
            }),
        )
    {
        return None;
    }
    let baseline = frame.snapshot.serial;
    let mut watch = Watch { frame, next };
    let revision = watch.frame.snapshot.shadow.current_kv;
    let (c, _) = watch
        .step(coordinator, &mut reader, Operation::Get { case })
        .await?;
    let (c, _) = watch
        .step(c, &mut reader, Operation::Checkpoint { case, revision })
        .await?;
    let (mut c, Receipt::Published(seq)) = watch
        .step(c, &mut reader, Operation::Publish { case, body })
        .await?
    else {
        return None;
    };
    let (
        r,
        Receipt::Delivery {
            body: received,
            reply,
        },
    ) = watch.step(reader, &mut c, Operation::Pull).await?
    else {
        return None;
    };
    let d = watch.frame.reader.delivery?;
    let ack = Operation::Lease {
        case,
        body,
        headers: false,
        reply: &reply,
        action: Lease::Ack,
    };
    if received != body || d.stream_seq != seq || d.pending != 0 {
        return None;
    }
    watch.frame.reader.broker.prepare(
        &run,
        &digest,
        approval.scope.epoch,
        Some(case),
        Some(d),
        ack,
    )?;
    let (r, _) = watch.step(r, &mut c, ack).await?;
    let coordinator_empty = c
        .close(approval.coordinator, &watch.frame.coordinator)
        .await;
    let reader_empty = r.close(approval.reader, &watch.frame.reader).await;
    (coordinator_empty && reader_empty).then_some(Controls(watch.frame.snapshot, baseline))
}
