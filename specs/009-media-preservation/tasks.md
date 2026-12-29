# Tasks: Media preservation evidence

**Input**: [spec](spec.md), [plan](plan.md), [research](research.md), [data model](data-model.md), [contract](contracts/comparison.md), [validation](quickstart.md).

Paths are relative to the repository root. Work is sequential. This is a plan, not authorization to edit media.

## Phase 1 — Setup

- [x] T001 Confirm the proposed work, depth, report and retained-byte budgets in `specs/009-media-preservation/contracts/comparison.md` against the 007 inventory limits. Record the tested baseline and rejected assumptions in `specs/009-media-preservation/research.md`.
- [x] T002 Define hand-authored inventory pairs and expected outcomes in `crates/engine/tests/media_preservation.rs`, independent of the comparator under test.

## Phase 2 — Shared foundation

- [x] T003 Define observation scope, source provenance, typed paths, difference kinds, proof gaps and incomplete-report reasons in `crates/engine/src/media/model.rs`. No executable command or write authority.
- [x] T004 Extend `crates/engine/src/media/bindings.rs` to distinguish anonymous tracks and unattributed streams. Preserve 007 behavior and test duplicated or contested selectors in `crates/engine/tests/media_inventory.rs`.

## Phase 3 — US1: Find protected losses (P1)

**Independent test**: compare two fixture inventories without any filesystem access. Distinguish a missing track, a changed field and an impossible comparison.

- [x] T005 [US1] Cover UID replacement, displaced stream selectors, ordering, lost commentary, subtitle flags, chapters, fonts and private field names in `crates/engine/tests/media_preservation.rs`.
- [x] T006 [US1] Implement the manifest and identity-aware comparison in `crates/engine/src/media/preservation.rs`. Keep blocked evidence and gaps. Compare auxiliary observations separately, without matching by row number.
- [x] T007 [US1] Enforce independent budgets before traversing or retaining output in `crates/engine/src/media/preservation.rs`. Add below/at/above controls, empty-vs-absent cases and ambiguous self-comparisons in `crates/engine/tests/media_preservation.rs`.
- [x] T008 [US1] Export the pure comparison via `crates/engine/src/media/mod.rs` and document the distinction between no observed difference and preservation proof in `specs/009-media-preservation/contracts/comparison.md`.

**Checkpoint:** metadata reports alone can ship for review. They may never certify packet or structural preservation.

## Phase 4 — US2: Check an exact trial delta (P2)

**Independent test**: use paired synthetic evidence with an explicit target and controlled changes. No editor or policy planner is required.

- [x] T009 [US2] Verify the integrated 008 identity, address and coverage contract in `crates/engine/src/media/reader.rs` before binding physical evidence. Record any unmet proof requirement in `specs/009-media-preservation/research.md`; stop this phase if the dependency is missing.
- [x] T010 [US2] Add negative controls for source aliasing, stale observations, wrong UID, duplicate expectations and omitted targets in `crates/engine/tests/preservation_trial.rs`. Bind each expectation to the original source and previous value in `crates/engine/src/media/preservation/trial.rs`.
- [x] T011 [US2] Compare per-track count, order, payload and checked rational timing in `crates/engine/src/media/preservation/trial.rs`. Reproduce the 14-packet, +44 ms container-only regression, time-base equivalence and overflow in `crates/engine/tests/preservation_trial.rs`.
- [x] T012 [US2] Require separate evidence for padding, relocated and stale index targets, untouched opaque content and simultaneous losses in `crates/engine/src/media/preservation/trial.rs`. Exercise every veto in `crates/engine/tests/preservation_trial.rs`.

## Phase 5 — Release checks

- [x] T013 Run `specs/009-media-preservation/quickstart.md` and record results against the implementation revision. Confirm no change to `docs/cli-v1.md` behavior, planner, worker, host callbacks or media files.

## Coverage and dependencies

T001–T008 precede T009. Only T009–T012 require integrated physical evidence; T013 closes both layers. No parallel dispatch is planned.

| Requirement | Verification |
| --- | --- |
| FR-001 complete manifest | T002–T006, SC-001 |
| FR-002 explicit comparison scope and cutoffs | T003–T008, SC-001 and SC-002 |
| FR-003 exact requested delta | T009–T010, SC-002 |
| FR-004 packet and timeline evidence | T011, SC-002 and SC-004 |
| FR-005 no mutation or authorization | T003, T008, T010, T013; all scenarios |
| FR-006 structural differences | T012, SC-003 |
