//! Single-role S1 adapter. No connect, discovery, resource management or
//! implicit inbox. The caller must attest a dedicated, non-reconnecting client
//! and supply fresh independent evidence. This is not a ledger implementation.

use crate::{
    Expected,
    broker::{Kind, Lease, Operation, Request, Role},
    matches_inspection,
    safety::{Evidence, Gate},
    supervisor::{Domain, Guard, Permit},
};
use async_nats::{Client, HeaderMap, Message, connection::State};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const STREAM: &str = "SH_OBS_V1";
const KV_STREAM: &str = "KV_SH_RUN_V1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack<'a> {
    stream: &'a str,
    seq: u64,
    #[serde(default)]
    duplicate: bool,
}

fn confirmed(body: &[u8], stream: &str, prior: u64) -> Option<u64> {
    if body.len() > 1024 || !body.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let ack: Ack<'_> = serde_json::from_slice(body).ok()?;
    (ack.stream == stream && !ack.duplicate && ack.seq > prior).then_some(ack.seq)
}

/// No arbitrary checkpoint payload. S1 can only CAS a preseeded synthetic
/// witness, never create rows, authorize work or commit a disposition.
fn marker(expected: &Expected<'_>) -> Vec<u8> {
    format!(
        "s1:{}:{}:{}:{}",
        expected.run, expected.case, expected.manifest, expected.epoch
    )
    .into_bytes()
}

fn header<'a>(map: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut values = map.get_all(key);
    let value = values.next()?;
    values.next().is_none().then_some(value.as_str())
}

fn lease_payload(action: Lease) -> Vec<u8> {
    match action {
        Lease::Ack => b"+ACK".to_vec(),
        Lease::Progress => b"+WPI".to_vec(),
        Lease::Nak { delay_ms } => {
            format!("-NAK {{\"delay\":{}}}", u64::from(delay_ms) * 1_000_000).into_bytes()
        }
    }
}

pub enum Receipt {
    Published(u64),
    Checkpoint(u64),
    Delivery {
        body: Vec<u8>,
        reply: String,
    },
    AckConfirmed,
    /// A flush does not prove that the consumer accepted progress or NAK.
    FlushedOnly,
}

struct InFlight {
    reply: String,
    body: Vec<u8>,
}

/// Consumed on every exchange. Cancellation, timeout and validation failure
/// release local handles without acting on any processes. No reusable session
/// is returned and the spent record is not rearmed.
pub struct Session<'a> {
    client: Client,
    gate: Gate<'a>,
    guard: Guard<'a>,
    last_s: u64,
    run: String,
    digest: String,
    deadline: Instant,
    stage: Duration,
    flight: Option<InFlight>,
    witness: Option<(String, u64)>,
    published: bool,
    exchanged: bool,
}

fn connected(client: &Client, id: u64, e: &Evidence<'_>) -> bool {
    let info = client.server_info();
    client.connection_state() == State::Connected
        && info.auth_required
        && info.tls_required
        && !info.server_id.is_empty()
        && id != 0
        && id == info.client_id
        && <[u8; 32]>::from(Sha256::digest(info.server_id.as_bytes())) == e.broker.approved.server
}

impl<'a> Session<'a> {
    /// No client is constructed here. Server INFO checks supplement, never
    /// replace, external TLS, account, ACL and no-reconnect attestation.
    #[must_use]
    pub fn bind(
        domain: Domain,
        permit: Permit<'a>,
        e: &Evidence<'a>,
        client: Client,
    ) -> Option<Self> {
        let (run, run_ms, stage_ms, grace_ms) = e.limits()?;
        let expiry = permit
            .expires_s
            .min(e.writes.as_ref()?.expires_s)
            .min(e.broker.expires_s);
        let available_ms = expiry.checked_sub(e.now_s)?.checked_mul(1000)?;
        if grace_ms > 10_000 || run_ms.checked_add(grace_ms)? > available_ms {
            return None;
        }
        let deadline = Instant::now().checked_add(Duration::from_millis(run_ms))?;
        let gate = Gate::start(Some(e))?;
        let guard = Guard::enter(domain, permit, e, || {
            e.delivery.is_none()
                && connected(&client, permit.client_id, e)
                && Instant::now() < deadline
        })?;
        Some(Self {
            client,
            gate,
            guard,
            last_s: e.now_s,
            run,
            digest: format!("{:x}", Sha256::digest(e.manifest)),
            deadline,
            stage: Duration::from_millis(stage_ms),
            flight: None,
            witness: None,
            published: false,
            exchanged: false,
        })
    }

    // Paired preflight also checks the idle role before its peer can send.
    pub(crate) fn ready(&self, current: &Permit<'_>, e: &Evidence<'_>, initial: bool) -> bool {
        (!initial || !self.exchanged)
            && self.flight.is_some() == e.delivery.is_some()
            && self.gate.current(e)
            && self.guard.check(current, e.now_s).is_some()
            && connected(&self.client, current.client_id, e)
            && Instant::now() < self.deadline
    }

    pub async fn exchange(
        mut self,
        current: &Permit<'_>,
        e: &Evidence<'_>,
        op: Operation<'_>,
    ) -> Option<(Self, Receipt)> {
        self.guard.check(current, e.now_s)?;
        self.last_s = e.now_s;
        let request = self.gate.prepare(Some(e), op)?;
        if !connected(&self.client, current.client_id, e) {
            return None;
        }
        // There is no second admission or settlement ledger in this slice.
        if self.published && matches!(op, Operation::Publish { .. }) {
            return None;
        }
        match (op, &self.flight) {
            (Operation::Lease { body, reply, .. }, Some(f))
                if f.body == body && f.reply == reply => {}
            (Operation::Lease { .. }, _) | (_, Some(_)) => return None,
            _ => (),
        }
        let case = e.scheduled_case.filter(|case| crate::lower_hex(case, 32))?;
        let expected = Expected {
            run: &self.run,
            case,
            manifest: &self.digest,
            epoch: e.epoch,
        };
        let nonce = match e.broker.role {
            Role::Coordinator => e.broker.coordinator_nonce,
            Role::Reader => e.broker.reader_nonce,
        };
        let inbox = format!("_INBOX.{nonce}.{}", e.serial);
        let remaining = self.deadline.checked_duration_since(Instant::now())?;
        let timeout = self.stage.min(remaining);
        if timeout.is_zero() {
            return None;
        }
        let result = tokio::time::timeout(timeout, self.send(&request, &expected, inbox, timeout))
            .await
            .ok()??;
        self.guard.check(current, e.now_s)?;
        if Instant::now() >= self.deadline || !connected(&self.client, current.client_id, e) {
            return None;
        }
        match &result {
            Receipt::Published(_) => self.published = true,
            Receipt::Delivery { body, reply } => {
                self.flight = Some(InFlight {
                    body: body.clone(),
                    reply: reply.clone(),
                });
            }
            Receipt::Checkpoint(seq) => self.witness = Some((case.into(), *seq)),
            Receipt::AckConfirmed => self.flight = None,
            Receipt::FlushedOnly if matches!(request.kind(), Kind::Lease(Lease::Nak { .. })) => {
                self.flight = None;
            }
            Receipt::FlushedOnly => (),
        }
        self.exchanged = true;
        Some((self, result))
    }

    async fn send(
        &self,
        request: &Request,
        expected: &Expected<'_>,
        inbox: String,
        timeout: Duration,
    ) -> Option<Receipt> {
        let mut wire = async_nats::Request::new()
            .inbox(inbox.clone())
            .timeout(Some(timeout));
        let body = match request.kind() {
            Kind::PublishWithAck(body) => body.clone(),
            Kind::PullOneNoWait => br#"{"batch":1,"no_wait":true}"#.to_vec(),
            Kind::DirectGet => Vec::new(),
            Kind::CompareAndSet {
                expected_subject_sequence: seq,
            } => {
                let (case, seen) = self.witness.as_ref()?;
                if case != expected.case || seq != seen {
                    return None;
                }
                let mut headers = HeaderMap::new();
                headers.insert("Nats-Expected-Last-Subject-Sequence", seq.to_string());
                wire = wire.headers(headers);
                marker(expected)
            }
            Kind::Lease(Lease::Ack) => lease_payload(Lease::Ack),
            Kind::Lease(action) => {
                self.client
                    .publish(request.subject().to_owned(), lease_payload(*action).into())
                    .await
                    .ok()?;
                self.client.flush().await.ok()?;
                return Some(Receipt::FlushedOnly);
            }
        };
        let msg = self
            .client
            .send_request(request.subject().to_owned(), wire.payload(body.into()))
            .await
            .ok()?;
        let subject = if matches!(request.kind(), Kind::PullOneNoWait) {
            crate::broker::INSPECT
        } else {
            &inbox
        };
        if msg.subject.as_str() != subject {
            return None;
        }
        decode(request.kind(), expected, msg)
    }

    /// Always close admission. A fresh independent permit is required even to
    /// confirm local emptiness. Never signal, reap, reset or claim remote cleanup.
    #[must_use]
    pub fn stop(mut self, current: Option<&Permit<'_>>, now_s: u64) -> bool {
        self.gate.stop();
        drop(self.client);
        now_s >= self.last_s
            && self.guard.confirm_empty(current, now_s)
            && Instant::now() < self.deadline
    }
}

pub(crate) fn delivery_numbers(reply: &str) -> Option<[u64; 4]> {
    let suffix = reply
        .strip_prefix(crate::broker::ACK)?
        .strip_prefix(".1.")?;
    let mut parts = suffix.split('.');
    let mut numbers = [0_u64; 4];
    for (i, n) in numbers.iter_mut().enumerate() {
        let part = parts.next()?;
        *n = part.parse().ok()?;
        if (i < 3 && *n == 0) || n.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(numbers)
}

fn decode(kind: &Kind, expected: &Expected<'_>, msg: Message) -> Option<Receipt> {
    if msg.status.is_some() || msg.description.is_some() || msg.payload.len() > 1024 {
        return None;
    }
    if matches!(kind, Kind::PullOneNoWait) {
        let reply = msg.reply?.to_string();
        delivery_numbers(&reply)?;
        if !matches_inspection(&msg.payload, msg.headers.is_some(), Some(expected)) {
            return None;
        }
        return Some(Receipt::Delivery {
            body: msg.payload.to_vec(),
            reply,
        });
    }
    if msg.reply.is_some() {
        return None;
    }
    if matches!(kind, Kind::DirectGet) {
        let headers = msg.headers?;
        let subject = format!("$KV.SH_RUN_V1.{}.{}", expected.run, expected.case);
        let raw = header(&headers, "Nats-Sequence")?;
        let seq = raw.parse::<u64>().ok()?;
        return (seq != 0
            && raw == seq.to_string()
            && header(&headers, "Nats-Stream")? == KV_STREAM
            && header(&headers, "Nats-Subject")? == subject
            && msg.payload.as_ref() == marker(expected)
            && headers.get("KV-Operation").is_none())
        .then_some(Receipt::Checkpoint(seq));
    }
    if msg.headers.is_some() {
        return None;
    }
    match kind {
        Kind::PublishWithAck(_) => confirmed(&msg.payload, STREAM, 0).map(Receipt::Published),
        Kind::CompareAndSet {
            expected_subject_sequence,
        } => {
            confirmed(&msg.payload, KV_STREAM, *expected_subject_sequence).map(Receipt::Checkpoint)
        }
        Kind::Lease(Lease::Ack) if msg.payload.is_empty() => Some(Receipt::AckConfirmed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_requires_exact_stream_and_new_sequence() {
        let ack = br#"{"stream":"SH_OBS_V1","seq":4}"#;
        assert_eq!(confirmed(ack, STREAM, 3), Some(4));
        assert_eq!(confirmed(ack, KV_STREAM, 0), None);
        assert_eq!(confirmed(ack, STREAM, 4), None);
        for malformed in [
            r#"["SH_OBS_V1",4,false]"#,
            r#"{"stream":"SH_OBS_V1","seq":0}"#,
            r#"{"stream":"SH_OBS_V1","seq":4,"seq":5}"#,
            r#"{"stream":"SH_OBS_V1","seq":4,"duplicate":true}"#,
            r#"{"stream":"SH_OBS_V1","seq":4,"error":null}"#,
        ] {
            assert_eq!(confirmed(malformed.as_bytes(), STREAM, 0), None);
        }
    }

    #[test]
    fn lease_uses_closed_verbs_and_nanoseconds() {
        assert_eq!(lease_payload(Lease::Ack), b"+ACK");
        assert_eq!(lease_payload(Lease::Progress), b"+WPI");
        assert_eq!(
            lease_payload(Lease::Nak { delay_ms: 10 }),
            br#"-NAK {"delay":10000000}"#
        );
    }
}
