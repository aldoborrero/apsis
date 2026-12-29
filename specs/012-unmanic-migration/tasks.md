# Tasks: synthetic Unmanic readiness

Sequential execution; paths below are repository relative. No shared or live fixtures.

## Phase 1 — Setup
- [x] T001 Verify 011 base and check `specs/012-unmanic-migration/plan.md` and intended paths with ADRKit.

## Phase 2 — Foundation
- [x] T002 Bind synthetic keys, revisions and comparable meanings to 010 in `crates/engine/examples/unmanic_sim.rs` (FR-002).

## Phase 3 — US1 (P1, MVP)
Independent test: unchanged request identity and deep equality for every callback and failure.
- [x] T003 [US1] Test the five-library callback matrix and invalid evidence in `crates/engine/examples/unmanic_sim.rs` (SC-001).
- [x] T004 [US1] Implement detached replies, no fallback and abstention in `crates/engine/examples/unmanic_sim.rs` (FR-001–002).

## Phase 4 — US2 (P2)
Independent test: known counts including interruption and conflicting replay; no positive readiness.
- [x] T005 [US2] Test precedence, reconciliation, redaction and readiness negatives in `crates/engine/examples/unmanic_sim.rs` (SC-002–003).
- [x] T006 [US2] Aggregate unique scheduled keys and independent reasons in `crates/engine/examples/unmanic_sim.rs` (FR-003–004).
- [x] T007 [US2] Report blockers in `crates/engine/examples/unmanic_sim.rs` and document sole ownership and rollback in `specs/012-unmanic-migration/quickstart.md` (FR-005–006).

## Phase 5 — Validation
- [x] T008 Replay `specs/012-unmanic-migration/quickstart.md`, regressions, format, strict Clippy and relevant Nix checks.

Dependencies: setup → foundation → US1 → US2 → validation. Individual identity and aggregation tests can be replayed independently after implementation; no concurrent edits planned.
