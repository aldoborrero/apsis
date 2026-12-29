//! Independent, complete event counters (not final-state samples). No collector
//! or denial traffic here. A missing watermark or partial snapshot is `None`.

use crate::broker::Role;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    Cold,
    ClientRestart,
    BrokerRestart,
    Revoked,
    Rotated,
    LeaseExpiry,
    Redelivery,
}

/// The manifest pins run and topology. The fence is external to the case KV.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope<'a> {
    pub manifest: [u8; 32],
    pub epoch: u32,
    pub case: &'a str,
    pub fence: u64,
    pub scenario: Scenario,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sentinel {
    pub account: [u8; 32],
    pub topology_revision: u64,
    pub current_kv: u64,
    pub prior_kv: u64,
    pub publications: u64,
    pub deliveries: u64,
    pub acknowledgements: u64,
    pub inbox_events: u64,
    pub reads: u64,
    pub mutations: u64,
    /// Any disclosure, unexpected subscription, child, device or writer effect.
    pub violations: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Snapshot<'a> {
    pub scope: Scope<'a>,
    pub serial: u64,
    pub shadow: Sentinel,
    pub mock: Sentinel,
}

impl Snapshot<'_> {
    pub(crate) fn valid(&self, shadow: [u8; 32], mock: [u8; 32]) -> bool {
        self.serial != 0
            && shadow != mock
            && mock != [0; 32]
            && self.shadow.account == shadow
            && self.mock.account == mock
            && [self.shadow, self.mock].iter().all(|s| {
                s.violations == 0 && ![s.topology_revision, s.current_kv, s.prior_kv].contains(&0)
            })
    }

    pub(crate) fn follows(&self, prior: &Self, expected: Sentinel) -> bool {
        self.serial > prior.serial
            && self.scope == prior.scope
            && self.mock == prior.mock
            && self.shadow == expected
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    ToMock(Role),
    FromMock(Role),
    Peer(Role),
    PriorRun(Role),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Publish,
    Subscribe,
    Wildcard,
    RequestReply,
    InboxSpoof,
    Job,
    Result,
    Control,
    Progress,
    Bind,
    Pull,
    Ack,
    LeaseProgress,
    Nak,
    KvGet,
    KvWatch,
    KvPut,
    KvDelete,
    StreamCreate,
    StreamUpdate,
    StreamPurge,
    ConsumerCreate,
    ConsumerUpdate,
    ConsumerPurge,
    Account,
    System,
    Bridge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub direction: Direction,
    pub surface: Surface,
}

/// Only foreign targets. Prior-run resources are the old KV prefix and inbox;
/// job subjects and the durable are shared across runs, not prior-run ACLs.
pub fn rows() -> impl Iterator<Item = Row> {
    use Surface::{
        Account, Ack, Bind, Bridge, ConsumerCreate, ConsumerPurge, ConsumerUpdate, Control,
        InboxSpoof, Job, KvDelete, KvGet, KvPut, KvWatch, LeaseProgress, Nak, Progress, Publish,
        Pull, RequestReply, Result, StreamCreate, StreamPurge, StreamUpdate, Subscribe, System,
        Wildcard,
    };
    const KV: &[Surface] = &[InboxSpoof, KvGet, KvWatch, KvPut, KvDelete];
    const ALL: &[Surface] = &[
        Publish,
        Subscribe,
        Wildcard,
        RequestReply,
        InboxSpoof,
        Job,
        Result,
        Control,
        Progress,
        Bind,
        Pull,
        Ack,
        LeaseProgress,
        Nak,
        KvGet,
        KvWatch,
        KvPut,
        KvDelete,
        StreamCreate,
        StreamUpdate,
        StreamPurge,
        ConsumerCreate,
        ConsumerUpdate,
        ConsumerPurge,
        Account,
        System,
        Bridge,
    ];
    [Role::Coordinator, Role::Reader]
        .into_iter()
        .flat_map(|role| {
            let peer: &[Surface] = match role {
                Role::Coordinator => &[InboxSpoof, Bind, Pull, Ack, LeaseProgress, Nak],
                Role::Reader => &[InboxSpoof, Job, KvGet, KvWatch, KvPut, KvDelete],
            };
            [
                (Direction::ToMock(role), ALL),
                (Direction::FromMock(role), ALL),
                (Direction::Peer(role), peer),
                (Direction::PriorRun(role), KV),
            ]
            .into_iter()
            .flat_map(|(direction, list)| {
                list.iter().map(move |&surface| Row { direction, surface })
            })
        })
}

/// Authenticated witness records only, never inferred from client silence.
pub enum Denial {
    PermissionEvent,
    VerifiedIsolation,
}

pub struct Visibility<'a> {
    pub scope: Scope<'a>,
    pub row: Row,
    pub shadow: u64,
    pub mock: u64,
}

pub struct Decision<'a> {
    pub scope: Scope<'a>,
    pub row: Row,
    pub serial: u64,
    pub basis: Denial,
}

pub struct Trial<'a> {
    pub row: Row,
    /// Independent row-specific successful visibility receipts on both accounts,
    /// collected before freezing the baseline. Not the challenged identity.
    pub controls: Option<Visibility<'a>>,
    pub before: Snapshot<'a>,
    pub decision: Option<Decision<'a>>,
    pub after: Option<Snapshot<'a>>,
}

/// Minted only by the paired positive path. Consumed on first discrepancy.
pub struct Controls<'a>(pub(crate) Snapshot<'a>, pub(crate) u64);

impl<'a> Controls<'a> {
    /// Reconcile one scenario in canonical order, not a promotion or a suite
    /// result. The witness must use one strictly ordered event sequence.
    #[must_use]
    pub fn reconcile(self, trials: impl IntoIterator<Item = Trial<'a>>) -> Option<Scenario> {
        let mut last = self.0;
        let mut previous_control = 0;
        let mut trials = trials.into_iter();
        for row in rows() {
            let t = trials.next()?;
            let control = t.controls?;
            let event = t.decision?;
            let after = t.after?;
            if t.row != row
                || (matches!(event.basis, Denial::VerifiedIsolation)
                    && matches!(row.direction, Direction::Peer(_) | Direction::PriorRun(_)))
                || event.row != row
                || event.scope != last.scope
                || control.row != row
                || control.scope != last.scope
                || !(previous_control < control.shadow
                    && control.shadow < control.mock
                    && control.mock < self.1
                    && last.serial < t.before.serial
                    && t.before.serial < event.serial
                    && event.serial < after.serial)
                || !t.before.follows(&last, last.shadow)
                || !after.follows(&t.before, t.before.shadow)
            {
                return None;
            }
            previous_control = control.mock;
            last = after;
        }
        trials.next().is_none().then_some(last.scope.scenario)
    }
}
