//! Pure checkpoint model, not an authority, clock, KV adapter or publisher.
//! Inputs stand for independently validated pins, worst-case charges and proofs.
//! Revisions are logical per-key CAS versions, not predicted `JetStream` sequences.

use std::collections::BTreeMap;

type Case = u128;
type Digest = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pins {
    run: u128,
    manifest: Digest,
    schedule: Digest,
    generation: Digest,
    expires: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Fence {
    owner: u128,
    epoch: u32,
    revision: u64,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Cost {
    entries: u32,
    stats: u32,
    logical_bytes: u64,
    cpu_ms: u64,
}

impl Cost {
    fn add(self, charge: Self, cap: Self) -> Option<Self> {
        let total = Self {
            entries: self.entries.checked_add(charge.entries)?,
            stats: self.stats.checked_add(charge.stats)?,
            logical_bytes: self.logical_bytes.checked_add(charge.logical_bytes)?,
            cpu_ms: self.cpu_ms.checked_add(charge.cpu_ms)?,
        };
        (total.entries <= cap.entries
            && total.stats <= cap.stats
            && total.logical_bytes <= cap.logical_bytes
            && total.cpu_ms <= cap.cpu_ms)
            .then_some(total)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Limits {
    cases: usize,
    attempts: u32,
    budget: Cost,
    scan: Cost,
    inspection: Cost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Verified,
    Admitting,
    Draining,
    Interrupted,
    Cancelled,
    Sealed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Token {
    pins: Pins,
    case: Case,
    fence: Fence,
    attempt: u32,
    deadline: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Interrupted,
    LeaseLost,
    StabilityUnknown,
    ChangedGeneration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResultCode {
    Accepted,
    Abstained(Failure),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Receipt {
    token: Token,
    evidence: Digest,
    result: ResultCode,
}

enum State {
    Pending,
    Active(Token),
    Retryable,
    Final(Receipt),
}

struct Attempt {
    reserved: Cost,
    failure: Option<Failure>,
}

struct Row {
    revision: u64,
    state: State,
    attempts: Vec<Attempt>,
    conflict: bool,
}

impl Row {
    fn verdict(&self) -> Option<ResultCode> {
        match self.state {
            State::Final(receipt) if !self.conflict => Some(receipt.result),
            _ => None,
        }
    }

    fn fail(&mut self, token: Token, reason: Failure, limit: u32) -> Option<()> {
        let next = self.revision.checked_add(1)?;
        self.attempts.last_mut()?.failure = Some(reason);
        self.state = if token.attempt < limit {
            State::Retryable
        } else {
            State::Final(Receipt {
                token,
                evidence: [0; 32],
                result: ResultCode::Abstained(reason),
            })
        };
        self.revision = next;
        Some(())
    }
}

// External checks must be fresh. No missing check defaults to success.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Confirmed,
    Unknown,
}

#[derive(Clone, Copy)]
struct Recovery {
    pins: Pins,
    reserved: Cost,
    confinement: Check,
    account: Check,
    grant: Check,
    intact_ledger: Check,
    prior_owner_dead: Check,
    children_reaped: Check,
}

struct Ledger {
    pins: Pins,
    limits: Limits,
    fence: Fence,
    phase: Phase,
    reserved: Cost,
    ticket: Option<Token>,
    rows: BTreeMap<Case, Row>,
}

impl Ledger {
    // Starts at the verified boundary, never from an envelope. The first
    // discovery charge precedes building the frozen schedule.
    fn verified(pins: Pins, limits: Limits, owner: u128, schedule: &[Case]) -> Option<Self> {
        if schedule.is_empty()
            || schedule.len() != limits.cases
            || limits.attempts == 0
            || limits.scan.entries == 0
            || limits.scan.stats == 0
            || limits.scan.cpu_ms == 0
            || limits.inspection.logical_bytes == 0
            || limits.inspection.cpu_ms == 0
            || limits.inspection.stats == 0
        {
            return None;
        }
        let reserved = Cost::default().add(limits.scan, limits.budget)?;
        let mut rows = BTreeMap::new();
        for &case in schedule {
            let row = Row {
                revision: 1,
                state: State::Pending,
                attempts: Vec::new(),
                conflict: false,
            };
            if rows.insert(case, row).is_some() {
                return None;
            }
        }
        Some(Self {
            pins,
            limits,
            fence: Fence {
                owner,
                epoch: 1,
                revision: 1,
            },
            phase: Phase::Verified,
            reserved,
            ticket: None,
            rows,
        })
    }

    fn cas(&mut self, expected: Fence) -> Option<()> {
        if self.fence != expected {
            return None;
        }
        self.fence.revision = expected.revision.checked_add(1)?;
        self.ticket = None;
        Some(())
    }

    fn transition(&mut self, expected: Fence, next: Phase, now: u64) -> Option<()> {
        use Phase::{Admitting, Cancelled, Draining, Interrupted, Sealed, Verified};
        match (self.phase, next) {
            (Verified | Admitting | Draining, Interrupted | Cancelled)
            | (Interrupted, Cancelled) => (),
            (Verified, Admitting) | (Admitting, Draining) if now < self.pins.expires => (),
            (Draining, Sealed)
                if now < self.pins.expires
                    && self.rows_covered()
                    && self
                        .rows
                        .values()
                        .all(|r| matches!(r.state, State::Final(_))) => {}
            _ => return None,
        }
        self.cas(expected)?;
        self.phase = next;
        Some(())
    }

    // Separate header CAS. Losing the ticket (or a failed subsequent row CAS)
    // burns the charge. A new header revision invalidates every older ticket.
    fn reserve(&mut self, expected: Fence, case: Case, now: u64, deadline: u64) -> Option<Token> {
        if self.phase != Phase::Admitting
            || now >= deadline
            || deadline > self.pins.expires
            || self
                .rows
                .values()
                .any(|r| matches!(r.state, State::Active(_)))
        {
            return None;
        }
        let row = self.rows.get(&case)?;
        let attempt = u32::try_from(row.attempts.len()).ok()?.checked_add(1)?;
        if !matches!(row.state, State::Pending | State::Retryable) || attempt > self.limits.attempts
        {
            return None;
        }
        let total = self
            .reserved
            .add(self.limits.inspection, self.limits.budget)?;
        self.cas(expected)?;
        self.reserved = total;
        self.ticket = Some(Token {
            pins: self.pins,
            case,
            fence: self.fence,
            attempt,
            deadline,
        });
        self.ticket
    }

    // Only the confirmed case CAS could precede publication. A reservation
    // alone does not establish an active attempt.
    fn activate(&mut self, token: Token, revision: u64, now: u64) -> Option<()> {
        if self.ticket != Some(token)
            || token.fence != self.fence
            || self.phase != Phase::Admitting
            || now >= token.deadline
        {
            return None;
        }
        let row = self.rows.get_mut(&token.case)?;
        if row.revision != revision
            || !matches!(row.state, State::Pending | State::Retryable)
            || row.attempts.len() + 1 != token.attempt as usize
        {
            return None;
        }
        row.revision = revision.checked_add(1)?;
        row.attempts.push(Attempt {
            reserved: self.limits.inspection,
            failure: None,
        });
        row.state = State::Active(token);
        self.ticket = None;
        Some(())
    }

    fn current(&self, token: Token) -> bool {
        matches!(self.phase, Phase::Admitting | Phase::Draining)
            && token.pins == self.pins
            && token.fence.owner == self.fence.owner
            && token.fence.epoch == self.fence.epoch
    }

    // Accepted means only that a prevalidated evidence binding survived the
    // generation check, never that a file is compliant. No policy here. A replay reads the immutable receipt; a
    // contradiction can only remove its verdict, never replace the evidence.
    fn finish(
        &mut self,
        token: Token,
        revision: u64,
        now: u64,
        generation: Option<Digest>,
        evidence: Digest,
    ) -> Option<Receipt> {
        if !self.current(token) || now >= self.pins.expires {
            return None;
        }
        let row = self.rows.get_mut(&token.case)?;
        let result = match generation {
            None => ResultCode::Abstained(Failure::StabilityUnknown),
            Some(g) if g != self.pins.generation => {
                ResultCode::Abstained(Failure::ChangedGeneration)
            }
            Some(_) => ResultCode::Accepted,
        };
        let receipt = Receipt {
            token,
            evidence,
            result,
        };
        match row.state {
            State::Final(prior) if prior == receipt && !row.conflict => return Some(prior),
            State::Final(prior)
                if prior.token == token
                    && !row.conflict
                    && row.revision == revision
                    && !matches!(
                        prior.result,
                        ResultCode::Abstained(Failure::Interrupted | Failure::LeaseLost)
                    ) =>
            {
                row.revision = revision.checked_add(1)?;
                row.conflict = true;
                return None;
            }
            State::Active(active)
                if active == token && now < token.deadline && row.revision == revision => {}
            _ => return None,
        }
        row.revision = revision.checked_add(1)?;
        if let ResultCode::Abstained(reason) = result {
            row.attempts.last_mut()?.failure = Some(reason);
        }
        row.state = State::Final(receipt);
        Some(receipt)
    }

    fn retire(&mut self, token: Token, revision: u64, children_reaped: Check) -> Option<()> {
        if !self.current(token) || children_reaped != Check::Confirmed {
            return None;
        }
        let row = self.rows.get_mut(&token.case)?;
        if row.revision != revision || !matches!(row.state, State::Active(t) if t == token) {
            return None;
        }
        row.fail(token, Failure::LeaseLost, self.limits.attempts)
    }

    // Rebuild charged attempt totals from the frozen rows. The header may
    // exceed them (scans and orphan tickets), never the reverse. Independent
    // integrity proof still covers the exact schedule, scans and orphan history.
    fn rows_covered(&self) -> bool {
        let mut total = Cost::default();
        if self.rows.len() != self.limits.cases {
            return false;
        }
        for row in self.rows.values() {
            if row.attempts.len() > self.limits.attempts as usize {
                return false;
            }
            for attempt in &row.attempts {
                let Some(next) = total.add(attempt.reserved, self.reserved) else {
                    return false;
                };
                if attempt.reserved != self.limits.inspection {
                    return false;
                }
                total = next;
            }
        }
        true
    }

    // The old owner must be fenced externally first. Stay interrupted on a
    // partial recovery; a new epoch cannot itself open admission.
    fn recover(&mut self, expected: Fence, owner: u128, now: u64, proof: Recovery) -> Option<()> {
        if self.phase != Phase::Interrupted
            || owner == expected.owner
            || now >= self.pins.expires
            || proof.pins != self.pins
            || proof.reserved != self.reserved
            || !self.rows_covered()
            || [
                proof.confinement,
                proof.account,
                proof.grant,
                proof.intact_ledger,
                proof.prior_owner_dead,
                proof.children_reaped,
            ]
            .contains(&Check::Unknown)
        {
            return None;
        }
        let epoch = expected.epoch.checked_add(1)?;
        let total = self.reserved.add(self.limits.scan, self.limits.budget)?;
        self.cas(expected)?;
        self.fence.owner = owner;
        self.fence.epoch = epoch;
        self.reserved = total;
        for row in self.rows.values_mut() {
            if let State::Active(token) = row.state {
                row.fail(token, Failure::Interrupted, self.limits.attempts)?;
            }
        }
        self.phase = Phase::Verified;
        Some(())
    }
}

mod tests {
    use super::*;

    const PINS: Pins = Pins {
        run: 1,
        manifest: [2; 32],
        schedule: [3; 32],
        generation: [4; 32],
        expires: 100,
    };
    const LIMITS: Limits = Limits {
        cases: 1,
        attempts: 2,
        budget: Cost {
            entries: 2,
            stats: 5,
            logical_bytes: 20,
            cpu_ms: 10,
        },
        scan: Cost {
            entries: 1,
            stats: 1,
            logical_bytes: 0,
            cpu_ms: 1,
        },
        inspection: Cost {
            entries: 0,
            stats: 1,
            logical_bytes: 10,
            cpu_ms: 2,
        },
    };

    fn ledger() -> Ledger {
        let mut l = Ledger::verified(PINS, LIMITS, 7, &[42]).unwrap();
        l.transition(l.fence, Phase::Admitting, 1).unwrap();
        l
    }

    fn start(l: &mut Ledger) -> Token {
        let token = l.reserve(l.fence, 42, 2, 20).unwrap();
        l.activate(token, l.rows[&42].revision, 3).unwrap();
        token
    }

    fn proof(l: &Ledger) -> Recovery {
        Recovery {
            pins: l.pins,
            reserved: l.reserved,
            confinement: Check::Confirmed,
            account: Check::Confirmed,
            grant: Check::Confirmed,
            intact_ledger: Check::Confirmed,
            prior_owner_dead: Check::Confirmed,
            children_reaped: Check::Confirmed,
        }
    }

    #[test]
    fn schedule_is_closed_and_single_flight() {
        let two = Limits { cases: 2, ..LIMITS };
        assert!(Ledger::verified(PINS, two, 7, &[42, 42]).is_none());
        assert!(Ledger::verified(PINS, LIMITS, 7, &[42, 43]).is_none());
        let mut l = Ledger::verified(PINS, two, 7, &[42, 43]).unwrap();
        assert!(l.reserve(l.fence, 42, 1, 10).is_none());
        l.transition(l.fence, Phase::Admitting, 1).unwrap();
        assert!(l.reserve(l.fence, 44, 1, 10).is_none());
        assert!(l.reserve(l.fence, 42, 1, 101).is_none());
        let token = start(&mut l);
        assert!(l.reserve(l.fence, 43, 4, 10).is_none());
        assert!(
            l.finish(token, 2, 20, Some(PINS.generation), [1; 32])
                .is_none()
        );
        l.transition(l.fence, Phase::Draining, 21).unwrap();
        assert!(l.transition(l.fence, Phase::Sealed, 22).is_none());
        assert_eq!(l.rows.len(), 2);
    }

    #[test]
    fn header_and_row_cas_are_distinct_and_orphans_are_charged() {
        let mut l = ledger();
        let initial = l.fence;
        assert!(
            l.reserve(
                Fence {
                    owner: 8,
                    ..initial
                },
                42,
                2,
                20
            )
            .is_none()
        );
        let lost = l.reserve(initial, 42, 2, 20).unwrap();
        assert!(l.reserve(initial, 42, 2, 20).is_none());
        assert!(l.activate(lost, 0, 3).is_none());
        let next = l.reserve(l.fence, 42, 3, 20).unwrap();
        assert!(l.activate(lost, 1, 4).is_none());
        assert!(
            l.activate(
                Token {
                    deadline: 90,
                    ..next
                },
                1,
                4
            )
            .is_none()
        );
        l.activate(next, 1, 4).unwrap();
        l.retire(next, 2, Check::Confirmed).unwrap();
        assert!(l.reserve(l.fence, 42, 5, 20).is_none());
        assert_eq!(l.reserved.logical_bytes, 20);
        assert_eq!(l.rows[&42].attempts.len(), 1);
        let full = Cost {
            logical_bytes: u64::MAX,
            ..LIMITS.budget
        };
        assert!(full.add(LIMITS.inspection, full).is_none());
    }

    #[test]
    fn duplicate_receipt_and_monotonic_conflict() {
        let mut l = ledger();
        let t = start(&mut l);
        let generation = Some(PINS.generation);
        assert!(l.finish(t, 1, 4, generation, [1; 32]).is_none());
        let prior = l.finish(t, 2, 4, generation, [1; 32]).unwrap();
        assert!(l.finish(t, 2, 5, generation, [1; 32]) == Some(prior));
        assert!(l.rows[&42].verdict() == Some(ResultCode::Accepted));
        assert!(l.finish(t, 3, 6, generation, [2; 32]).is_none());
        assert!(l.finish(t, 4, 7, generation, [1; 32]).is_none());
        assert!(l.rows[&42].conflict && l.rows[&42].verdict().is_none());
        assert!(matches!(l.rows[&42].state, State::Final(r) if r == prior));
        assert!(l.reserve(l.fence, 42, 8, 20).is_none());
        l.transition(l.fence, Phase::Draining, 9).unwrap();
        l.transition(l.fence, Phase::Sealed, 10).unwrap();
        assert!(l.transition(l.fence, Phase::Admitting, 11).is_none());
    }

    #[test]
    fn unknown_or_replaced_generation_abstains() {
        for (generation, reason) in [
            (None, Failure::StabilityUnknown),
            (Some([5; 32]), Failure::ChangedGeneration),
        ] {
            let mut l = ledger();
            let t = start(&mut l);
            let r = l.finish(t, 2, 4, generation, [1; 32]).unwrap();
            assert!(r.result == ResultCode::Abstained(reason));
        }
    }

    #[test]
    fn interruption_fences_old_attempt_and_exhaustion_is_terminal() {
        let mut l = ledger();
        let old = start(&mut l);
        l.transition(l.fence, Phase::Interrupted, 4).unwrap();
        let before = l.fence;
        l.recover(before, 8, 5, proof(&l)).unwrap();
        assert!(l.phase == Phase::Verified && l.fence.epoch == 2);
        assert_eq!(l.reserved.entries, 2);
        assert!(l.rows[&42].attempts[0].failure == Some(Failure::Interrupted));
        assert!(l.transition(before, Phase::Admitting, 6).is_none());
        l.transition(l.fence, Phase::Admitting, 6).unwrap();
        let new = l.reserve(l.fence, 42, 7, 30).unwrap();
        l.activate(new, 3, 8).unwrap();
        assert!(
            l.finish(old, 4, 9, Some(PINS.generation), [1; 32])
                .is_none()
        );
        assert!(l.retire(new, 4, Check::Unknown).is_none());
        l.retire(new, 4, Check::Confirmed).unwrap();
        let row = &l.rows[&42];
        assert!(row.verdict() == Some(ResultCode::Abstained(Failure::LeaseLost)));
        assert_eq!(
            row.attempts
                .iter()
                .map(|a| a.reserved.logical_bytes)
                .sum::<u64>(),
            20
        );
        assert!(l.reserve(l.fence, 42, 10, 30).is_none());
    }

    #[test]
    fn missing_rows_and_undercharged_history_lock_out_recovery() {
        let mut l = ledger();
        start(&mut l);
        l.transition(l.fence, Phase::Interrupted, 4).unwrap();
        l.reserved.logical_bytes = 0;
        assert!(l.recover(l.fence, 8, 5, proof(&l)).is_none());
        l.reserved.logical_bytes = 10;
        l.rows.clear();
        assert!(l.recover(l.fence, 8, 5, proof(&l)).is_none());
    }

    #[test]
    fn no_takeover_from_ambiguous_or_cancelled_state() {
        let mut l = ledger();
        let good = proof(&l);
        assert!(l.recover(l.fence, 8, 2, good).is_none());
        l.transition(l.fence, Phase::Interrupted, 3).unwrap();
        let expected = l.fence;
        for invalid in [
            Recovery {
                pins: Pins {
                    generation: [9; 32],
                    ..PINS
                },
                ..good
            },
            Recovery {
                pins: Pins {
                    schedule: [0; 32],
                    ..PINS
                },
                ..good
            },
            Recovery {
                reserved: Cost::default(),
                ..good
            },
            Recovery {
                prior_owner_dead: Check::Unknown,
                ..good
            },
            Recovery {
                children_reaped: Check::Unknown,
                ..good
            },
            Recovery {
                grant: Check::Unknown,
                ..good
            },
            Recovery {
                intact_ledger: Check::Unknown,
                ..good
            },
            Recovery {
                account: Check::Unknown,
                ..good
            },
            Recovery {
                confinement: Check::Unknown,
                ..good
            },
        ] {
            assert!(l.recover(expected, 8, 4, invalid).is_none());
        }
        assert!(l.recover(expected, 8, 100, good).is_none());
        assert!(l.fence == expected && l.reserved == good.reserved);
        l.transition(expected, Phase::Cancelled, 5).unwrap();
        assert!(l.recover(l.fence, 8, 6, good).is_none());
    }
}
