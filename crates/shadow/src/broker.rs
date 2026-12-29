//! Closed operation preparation only. No transport, bootstrap or credential lookup.
//! Pinned non-domain `JetStream` subjects; do not broaden them for discovery.

use crate::{Expected, lower_hex, matches_inspection};

pub(crate) const INSPECT: &str = "shadow.v1.inspect";
const PULL: &str = "$JS.API.CONSUMER.MSG.NEXT.SH_OBS_V1.SH_READ_V1";
pub(crate) const ACK: &str = "$JS.ACK.SH_OBS_V1.SH_READ_V1";
const KV: &str = "$KV.SH_RUN_V1";
const GET: &str = "$JS.API.DIRECT.GET.KV_SH_RUN_V1.$KV.SH_RUN_V1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Coordinator,
    Reader,
}

/// Canonical ordered allowlist. The adapter must reject unrepresented grants.
#[derive(Clone, PartialEq, Eq)]
pub struct Permissions {
    pub publish: Vec<String>,
    pub subscribe: String,
}

#[must_use]
pub fn permissions(role: Role, run: &str, coordinator: &str, reader: &str) -> Option<Permissions> {
    if ![run, coordinator, reader]
        .iter()
        .all(|id| lower_hex(id, 32))
        || coordinator == reader
        || run == coordinator
        || run == reader
    {
        return None;
    }
    let (nonce, publish) = match role {
        Role::Coordinator => (
            coordinator,
            vec![
                INSPECT.into(),
                format!("{KV}.{run}.*"),
                format!("{GET}.{run}.*"),
            ],
        ),
        Role::Reader => (reader, vec![PULL.into(), format!("{ACK}.*.*.*.*.*")]),
    };
    Some(Permissions {
        publish,
        subscribe: format!("_INBOX.{nonce}.>"),
    })
}

/// Independent public identity and resource digests, never secret material.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub endpoint: [u8; 32],
    pub server: [u8; 32],
    pub account: [u8; 32],
    pub principal: [u8; 32],
    pub resources: [u8; 32],
    pub role: Role,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Binding<'a> {
    pub approved: Identity,
    pub observed: Identity,
    pub role: Role,
    pub coordinator_nonce: &'a str,
    pub reader_nonce: &'a str,
    pub expires_s: u64,
    pub permissions: Permissions,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lease {
    Progress,
    Ack,
    Nak { delay_ms: u32 },
}

/// Independent current first-delivery receipt. `allowed` must reflect the
/// supervisor's lease deadline, retry budget or confirmed settlement decision.
/// Redelivery is not eligible until fenced reconciliation exists.
#[derive(Clone, Copy)]
pub struct Delivery {
    pub stream_seq: u64,
    pub consumer_seq: u64,
    pub timestamp: u64,
    pub pending: u64,
    pub allowed: Lease,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation<'a> {
    Publish {
        case: &'a str,
        body: &'a [u8],
    },
    Pull,
    Get {
        case: &'a str,
    },
    Checkpoint {
        case: &'a str,
        revision: u64,
    },
    Lease {
        case: &'a str,
        body: &'a [u8],
        headers: bool,
        reply: &'a str,
        action: Lease,
    },
}

/// A validated intent, not a send capability. No free-form subject, headers,
/// ACK verb, KV value or client reply inbox is accepted from a caller.
pub struct Request {
    subject: String,
    kind: Kind,
}

#[derive(PartialEq, Eq)]
pub enum Kind {
    PublishWithAck(Vec<u8>),
    PullOneNoWait,
    DirectGet,
    CompareAndSet { expected_subject_sequence: u64 },
    Lease(Lease),
}

impl Request {
    #[must_use]
    pub fn subject(&self) -> &str {
        &self.subject
    }
    #[must_use]
    pub fn kind(&self) -> &Kind {
        &self.kind
    }
}

impl Binding<'_> {
    pub(crate) fn valid(&self, run: &str, now_s: u64) -> bool {
        let pins = self.approved;
        self.expires_s > now_s
            && pins == self.observed
            && pins.role == self.role
            && ![
                pins.endpoint,
                pins.server,
                pins.account,
                pins.principal,
                pins.resources,
            ]
            .contains(&[0; 32])
            && permissions(self.role, run, self.coordinator_nonce, self.reader_nonce).as_ref()
                == Some(&self.permissions)
    }

    pub(crate) fn prepare(
        &self,
        run: &str,
        manifest: &str,
        epoch: u32,
        scheduled: Option<&str>,
        delivery: Option<Delivery>,
        op: Operation<'_>,
    ) -> Option<Request> {
        let scheduled_case = |case: &str| lower_hex(case, 32) && scheduled == Some(case);
        let valid = |case, body, headers| {
            scheduled_case(case)
                && matches_inspection(
                    body,
                    headers,
                    Some(&Expected {
                        run,
                        case,
                        manifest,
                        epoch,
                    }),
                )
        };
        let (subject, kind) = match (self.role, op) {
            (Role::Coordinator, Operation::Publish { case, body }) if valid(case, body, false) => {
                (INSPECT.into(), Kind::PublishWithAck(body.to_vec()))
            }
            (Role::Coordinator, Operation::Get { case }) if scheduled_case(case) => {
                (format!("{GET}.{run}.{case}"), Kind::DirectGet)
            }
            (Role::Coordinator, Operation::Checkpoint { case, revision })
                if scheduled_case(case) && revision != 0 =>
            {
                (
                    format!("{KV}.{run}.{case}"),
                    Kind::CompareAndSet {
                        expected_subject_sequence: revision,
                    },
                )
            }
            (Role::Reader, Operation::Pull) if delivery.is_none() => {
                (PULL.into(), Kind::PullOneNoWait)
            }
            (
                Role::Reader,
                Operation::Lease {
                    case,
                    body,
                    headers,
                    reply,
                    action,
                },
            ) if valid(case, body, headers) => {
                let d = delivery?;
                if d.allowed != action
                    || action == (Lease::Nak { delay_ms: 0 })
                    || [d.stream_seq, d.consumer_seq, d.timestamp].contains(&0)
                {
                    return None;
                }
                let bound = format!(
                    "{ACK}.1.{}.{}.{}.{}",
                    d.stream_seq, d.consumer_seq, d.timestamp, d.pending
                );
                if reply != bound {
                    return None;
                }
                (bound, Kind::Lease(action))
            }
            _ => return None,
        };
        Some(Request { subject, kind })
    }
}
