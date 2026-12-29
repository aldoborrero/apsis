# Tasks: Shadow Library Evaluation

Phases 1–3 are code preparation only. Checkmarks do not indicate executed tests or operational approval. Follow [independent approvals](quickstart.md); no operational execution is part of this backlog. Paths are proposed, relative to the repository root.

## Phase 1 — Setup

- [X] T001 Review [plan](plan.md), ADR-0001, dependency licenses and packaging against `Cargo.toml` and `crates/shadow/Cargo.toml`; exclude writer entry points and implicit broker defaults.
- [X] T002 Specify deny-by-default grant, manifest and budget validators in `crates/shadow/src/main.rs` and freeze closed message fixtures in `crates/shadow/tests/boundary.rs`.

## Phase 2 — Foundation (after T002)

- [X] T003 Define disposable two-account JetStream fixtures and independent sentinels in `crates/shadow/tests/boundary.rs` using [isolation](contracts/isolation.md); no shared client bootstrap.
- [X] T004 Define ledger CAS, ownership, reservation and generation invariants in `crates/shadow/src/coordinator.rs` against [data model](data-model.md).

## Phase 3 — US1 (P1, minimum safety slice)

- [X] T005 [US1] Write failing S1 restart, redelivery, role denial, malformed input, unsafe host and missing approval tests in `crates/shadow/tests/boundary.rs`.
- [ ] T006 [US1] Implement fail-closed startup, rechecks, child confinement and rollback lockout in `crates/shadow/src/main.rs`.
- [ ] T007 [US1] Bind scoped publish, pull, lease and checkpoint permissions in `crates/shadow/src/broker.rs`; verify S1 with zero foreign effects before enabling inspection.

T005 covers source preparation only; no S1 result has been observed. T006 remains partial: the disabled entry point has no evidence provider. Linux `supervisor.rs` consumes a pinned one-shot record under exclusive lock, checks a zero-child cgroup policy and can confirm local emptiness without signalling or reaping. Trusted provisioning, continuous supervision, authorized cleanup of proven-owned processes, crash and confinement proofs are missing. T007 has a single-role `transport.rs` adapter, a serial `pair.rs` positive path and per-scenario `witness.rs` reconciliation. These require independently attested endpoints, authority and witnesses. Linux `ipc.rs` adds a peer-pinned control channel and role handler. No trusted socket provisioning, process or cancellation proof, owner registry, connection bootstrap, ledger store, denial traffic or effective ACL proof. No rehearsal, inspection or promotion. See the [S1 proposal](quickstart.md) before any separate decision.

## Phase 4 — US2 (P1, after S1 review)

- [ ] T008 [US2] Write S2 identity, policy and incomplete evidence tests in `crates/shadow/tests/evidence.rs` and S3 fault/stop tests in `crates/shadow/tests/recovery.rs`.
- [ ] T009 [US2] Implement quota-bound selection, alias tracking, descriptor validation and single-owner 010 advice in `crates/shadow/src/coordinator.rs`.
- [ ] T010 [US2] Implement [local evidence exchange](contracts/observation.md), bounded probes, stage accounting and cancellation in `crates/shadow/src/reader.rs`.
- [ ] T011 [US2] Integrate fenced replay, confirmed settlement, poison handling and conservative resume in `crates/shadow/src/broker.rs` and `crates/shadow/src/coordinator.rs`; verify S2/S3 totals and lockouts.

## Phase 5 — US3 (P2, after S2/S3 review)

- [ ] T012 [US3] Write S4 partition, mapping, privacy, missing cost and no-promotion cases in `crates/shadow/tests/evidence.rs`.
- [ ] T013 [US3] Implement offline comparison, distinct denominators and sanitized stage distributions in `crates/shadow/src/report.rs` per [report contract](contracts/report.md).
- [ ] T014 [US3] Verify closed telemetry and stop alerts across `crates/shadow/src/main.rs` and `crates/shadow/src/report.rs`; review S4 including negative cases.

## Phase 6 — Review only

- [ ] T015 Audit `specs/013-shadow-library-evaluation/quickstart.md` against all recorded synthetic results, remaining blockers and ungranted decisions. Stop without infrastructure or media access.

## Dependencies and coverage

Sequential by default, tests before behavior. No parallel dispatch assumed. Each story can be checked with its own synthetic fixtures after its prerequisites. US1 proves refusal only; US2 can report standalone dispositions without a baseline; US3 can consume frozen synthetic rows without readers.

| Requirement | Tasks | Proof | Outcome |
| --- | --- | --- | --- |
| FR-001 | T001 T005 T006 | S1 | SC-001 |
| FR-002 | T003 T005 T007 | S1 | SC-001 |
| FR-003 | T002 T004 T008 T009 | S2 | SC-002 |
| FR-004 | T008 T009 T010 | S2 | SC-002 |
| FR-005 | T002 T008 T010 T011 | S3 | SC-003 |
| FR-006 | T004 T008 T011 | S3 | SC-002 |
| FR-007 | T012 T013 | S4 | SC-004 |
| FR-008 | T010 T012 T013 T014 | S4 | SC-004 |
| FR-009 | T002 T005 T012 T015 | S1 S4 | SC-005 |
