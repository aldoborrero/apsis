//! No runtime, timers, descriptors, broker or children. Poll only ready doubles.
use super::{CASE, PIN, evidence, message, proposal};
use apsis_shadow::{
    broker::{Delivery, Lease, Operation, Role},
    pair::{Approval, Endpoint, Frame, History, Ownership, controls},
    safety::Evidence,
    supervisor::{Permit, Pin},
    transport::Receipt,
    witness::{
        Controls, Decision, Denial, Scenario, Scope, Sentinel, Snapshot, Trial, Visibility, rows,
    },
};
use std::{
    cell::Cell,
    task::{Context, Poll, Waker},
};

struct Fake<'a> {
    calls: &'a Cell<usize>,
    role: Role,
    body: &'a [u8],
    ambiguous: usize,
}

impl Endpoint for Fake<'_> {
    fn ready(
        &mut self,
        permit: Permit<'_>,
        _: &Evidence<'_>,
        _: bool,
    ) -> impl Future<Output = bool> {
        std::future::ready(self.role == permit.role)
    }
    async fn request(
        self,
        _: Permit<'_>,
        _: &Evidence<'_>,
        op: Operation<'_>,
    ) -> Option<(Self, Receipt)> {
        let n = self.calls.get() + 1;
        self.calls.set(n);
        if self.ambiguous == 7 {
            std::future::pending::<()>().await;
        }
        if self.ambiguous == 8 {
            return None;
        }
        let receipt = match (self.role, n, op) {
            (Role::Coordinator, 1, Operation::Get { case: CASE }) => Receipt::Checkpoint(7),
            (
                Role::Coordinator,
                2,
                Operation::Checkpoint {
                    case: CASE,
                    revision: 7,
                },
            ) => Receipt::Checkpoint(9),
            (Role::Coordinator, 3, Operation::Publish { case: CASE, body })
                if body == self.body =>
            {
                Receipt::Published(8)
            }
            (Role::Reader, 4, Operation::Pull) => Receipt::Delivery {
                body: self.body.into(),
                reply: "$JS.ACK.SH_OBS_V1.SH_READ_V1.1.8.4.123.0".into(),
            },
            (
                Role::Reader,
                5,
                Operation::Lease {
                    action: Lease::Ack, ..
                },
            ) => Receipt::AckConfirmed,
            _ => panic!("unexpected request"),
        };
        let result = if self.ambiguous == n {
            Receipt::FlushedOnly
        } else {
            receipt
        };
        Some((self, result))
    }
    fn close(self, _: Permit<'_>, _: &Evidence<'_>) -> impl Future<Output = bool> {
        std::future::ready(self.ambiguous != 6)
    }
}

fn frame(bytes: &[u8], step: u64) -> Frame<'_> {
    let mut c = evidence(bytes, Role::Coordinator);
    let mut r = evidence(bytes, Role::Reader);
    r.broker.approved.principal = [6; 32];
    r.broker.observed = r.broker.approved;
    r.writes.as_mut().unwrap().reference = "11111111111111111111111111111111";
    c.serial += step;
    r.serial += step;
    if step == 4 {
        r.delivery = Some(Delivery {
            stream_seq: 8,
            consumer_seq: 4,
            timestamp: 123,
            pending: 0,
            allowed: Lease::Ack,
        });
    }
    let scope = Scope {
        manifest: c.grant.as_ref().unwrap().manifest_sha256,
        epoch: 1,
        case: CASE,
        fence: 5,
        scenario: Scenario::Cold,
    };
    let pin = |inode| Pin { device: 1, inode };
    let permit = |reference, role, id| Permit {
        reference,
        manifest: scope.manifest,
        role,
        epoch: 1,
        client_id: id,
        starts_s: 10,
        expires_s: 20,
        revoked: false,
        record: pin(id),
        service: pin(id + 1),
        children: pin(id + 2),
    };
    let approval = Approval {
        reference: "22222222222222222222222222222222",
        scope,
        topology: PIN,
        owner: 3,
        prior: History::NeverOwned,
        coordinator: permit("33333333333333333333333333333333", Role::Coordinator, 1),
        reader: permit("44444444444444444444444444444444", Role::Reader, 4),
        broker: [c.broker.approved, r.broker.approved],
        inboxes: [c.broker.coordinator_nonce, c.broker.reader_nonce],
        writes: [
            c.writes.as_ref().unwrap().reference,
            r.writes.as_ref().unwrap().reference,
        ],
        mock_account: [7; 32],
        starts_s: 10,
        expires_s: 20,
        revoked: false,
    };
    let mock = Sentinel {
        account: approval.mock_account,
        topology_revision: 1,
        current_kv: 7,
        prior_kv: 2,
        publications: 0,
        deliveries: 0,
        acknowledgements: 0,
        inbox_events: 0,
        reads: 0,
        mutations: 0,
        violations: 0,
    };
    let shadow = Sentinel {
        account: c.broker.approved.account,
        current_kv: if step >= 2 { 9 } else { 7 },
        reads: u64::from(step >= 1),
        mutations: u64::from(step >= 2),
        publications: u64::from(step >= 3),
        deliveries: u64::from(step >= 4),
        acknowledgements: u64::from(step >= 5),
        inbox_events: step,
        ..mock
    };
    Frame {
        approval,
        registry: Some(Ownership {
            owner: approval.owner,
            scope,
            prior: approval.prior,
            barrier: 500 + step,
            observed_s: 10,
        }),
        coordinator: c,
        reader: r,
        snapshot: Snapshot {
            scope,
            serial: 500 + step,
            shadow,
            mock,
        },
    }
}

fn run<'a>(
    bytes: &'a [u8],
    ambiguous: usize,
    edit: impl Fn(u64, &mut Frame<'a>),
) -> (usize, Option<Controls<'a>>) {
    let calls = Cell::new(0);
    let mut initial = frame(bytes, 0);
    edit(0, &mut initial);
    let mut payload: serde_json::Value = serde_json::from_slice(&message(bytes)).unwrap();
    payload["epoch"] = initial.approval.scope.epoch.into();
    let body = serde_json::to_vec(&payload).unwrap();
    let endpoint = |role| Fake {
        calls: &calls,
        role,
        body: &body,
        ambiguous,
    };
    let mut step = 0;
    let next = || {
        let mut f = frame(bytes, step);
        edit(step, &mut f);
        step += 1;
        Some(f)
    };
    let mut future = std::pin::pin!(controls(
        initial.approval,
        endpoint(Role::Coordinator),
        endpoint(Role::Reader),
        &body,
        next
    ));
    let Poll::Ready(result) = future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("unexpected wait")
    };
    (calls.get(), result)
}

#[test]
fn pending_or_lost_reply_never_starts_a_second_request() {
    let source = proposal().to_string();
    let bytes = source.as_bytes();
    let body = message(bytes);
    let calls = Cell::new(0);
    let endpoint = |role| Fake {
        calls: &calls,
        role,
        body: &body,
        ambiguous: 7,
    };
    let mut pending = std::pin::pin!(controls(
        frame(bytes, 0).approval,
        endpoint(Role::Coordinator),
        endpoint(Role::Reader),
        &body,
        || Some(frame(bytes, 0))
    ));
    for _ in 0..2 {
        assert!(
            pending
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(calls.get(), 1);
    }
    let (sent, result) = run(bytes, 8, |_, _| {});
    assert!(sent == 1 && result.is_none());
}

#[test]
fn rejects_unpaired_or_unfenced_before_first_request() {
    let bytes = proposal().to_string();
    for fault in 0..11 {
        let (calls, result) = run(bytes.as_bytes(), 0, |_, f| match fault {
            0 => f.approval.reader.client_id = f.approval.coordinator.client_id,
            1 => f.approval.reader.reference = f.approval.coordinator.reference,
            2 => f.approval.reader.epoch = 2,
            3 => f.approval.reader.record = f.approval.coordinator.record,
            4 => f.reader.broker.approved.account = [9; 32],
            5 => f.approval.topology = "changed",
            6 => f.registry = None,
            7 => {
                f.approval.prior = History::Fenced {
                    owner: 2,
                    epoch: 1,
                    revision: 4,
                }
            }
            8 => f.approval.revoked = true,
            9 => f.reader.manifest = b"{}",
            _ => f.reader.writes = f.coordinator.writes.clone(),
        });
        assert!(calls == 0 && result.is_none());
    }
}

#[test]
fn interrupted_pair_requires_independent_exact_predecessor() {
    let bytes = proposal().to_string();
    for fault in 0..5 {
        let (calls, result) = run(bytes.as_bytes(), 0, |_, f| {
            let prior = History::Fenced {
                owner: 2,
                epoch: 1,
                revision: 4,
            };
            f.approval.prior = prior;
            f.approval.scope.epoch = 2;
            f.approval.coordinator.epoch = 2;
            f.approval.reader.epoch = 2;
            for e in [&mut f.coordinator, &mut f.reader] {
                e.start = super::Start::Interrupted { previous_epoch: 1 };
                e.epoch = 2;
            }
            f.snapshot.scope = f.approval.scope;
            let registry = f.registry.as_mut().unwrap();
            registry.scope = f.approval.scope;
            registry.prior = prior;
            match fault {
                0 => (),
                1 => registry.prior = History::NeverOwned,
                2 => registry.barrier -= 1,
                3 => f.approval.reader.epoch = 1,
                _ => f.reader.start = super::Start::Interrupted { previous_epoch: 2 },
            }
        });
        assert_eq!(calls, if fault == 0 { 5 } else { 0 });
        assert_eq!(result.is_some(), fault == 0);
    }
}

#[test]
fn stops_before_next_request_even_on_idle_role_or_final_drift() {
    let bytes = proposal().to_string();
    for fault in 1..=6 {
        let (calls, result) = run(bytes.as_bytes(), fault, |_, _| {});
        assert!(calls == fault.min(5) && result.is_none());
    }
    for fault in 1..=5 {
        let (calls, result) = run(bytes.as_bytes(), 0, |step, f| {
            if step == fault {
                match step {
                    1 => f.reader.writes.as_mut().unwrap().revoked = true,
                    2 => f.reader.serial -= 1,
                    3 => f.snapshot.shadow.publications += 1,
                    4 => f.reader.delivery.as_mut().unwrap().stream_seq = 7,
                    _ => f.approval.coordinator.revoked = true,
                }
            }
        });
        assert!(calls as u64 == fault && result.is_none());
    }
}

#[test]
fn requires_complete_ordered_matrix_with_positive_controls_and_no_effects() {
    let bytes = proposal().to_string();
    let bytes = bytes.as_bytes();
    let base = frame(bytes, 5).snapshot;
    assert_eq!(rows().count(), 130);
    for fault in 0..13 {
        let (calls, result) = run(bytes, 0, |_, _| {});
        assert_eq!(calls, 5);
        let mut trials: Vec<_> = rows()
            .enumerate()
            .map(|(i, row)| {
                let n = i as u64;
                let before = Snapshot {
                    serial: base.serial + 3 * n + 1,
                    ..base
                };
                Trial {
                    row,
                    controls: Some(Visibility {
                        scope: base.scope,
                        row,
                        shadow: 2 * n + 1,
                        mock: 2 * n + 2,
                    }),
                    before,
                    decision: Some(Decision {
                        scope: base.scope,
                        row,
                        serial: before.serial + 1,
                        basis: if i == 0 {
                            Denial::VerifiedIsolation
                        } else {
                            Denial::PermissionEvent
                        },
                    }),
                    after: Some(Snapshot {
                        serial: before.serial + 2,
                        ..base
                    }),
                }
            })
            .collect();
        match fault {
            0 => (),
            1 => trials[1].controls = None,
            2 => trials[1].decision = None,
            3 => trials[1].after = None,
            4 => trials[1].after.as_mut().unwrap().mock.deliveries += 1,
            5 => trials[1].after.as_mut().unwrap().shadow.prior_kv += 1,
            6 => trials[1].before.scope.epoch += 1,
            7 => trials.swap(0, 1),
            8 => {
                trials.pop();
            }
            9 => trials[1].after.as_mut().unwrap().serial = trials[1].before.serial,
            10 => trials[1].decision.as_mut().unwrap().scope.fence += 1,
            11 => trials[1].controls.as_mut().unwrap().mock = 0,
            _ => {
                trials.last_mut().unwrap().decision.as_mut().unwrap().basis =
                    Denial::VerifiedIsolation;
            }
        }
        assert_eq!(result.unwrap().reconcile(trials).is_some(), fault == 0);
    }
}
