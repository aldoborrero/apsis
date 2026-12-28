# Tasks: Matroska evidence and read cost

**Input**: [spec](spec.md), [plan](plan.md), [limits](contracts/observation.md), [evidence model](data-model.md), [measurements](research.md) and [validation](quickstart.md).

The engine now has a separate, opt-in physical evidence operation. The CLI remains at the 007 inventory boundary. Lab and engine results are distinct; no production pilot or media write is part of these tasks.

## Phase 1 — Setup

- [x] T001 Identify the pinned reader and narrow evidence requirement in `specs/008-matroska-reader/plan.md` against ADR-0001 and Principle II.
- [x] T002 Reproduce the original reader in `specs/008-matroska-reader/lab/observe.rs` without policy or editor dependencies. Confirm the old cap and record initial count/spacing controls in `specs/008-matroska-reader/research.md`.

## Phase 2 — Shared prerequisites

- [x] T003 Specify direct-child budgets and outcome precedence in `specs/008-matroska-reader/contracts/observation.md`. Define evidence, CPU, RSS and I/O semantics in `specs/008-matroska-reader/data-model.md`.
- [x] T004 Separate traced, counted and timed readers in `specs/008-matroska-reader/lab/measure.py`. Pin the 15 corpus hashes in `specs/008-matroska-reader/lab/fixtures.sha256`.

## Phase 3 — US1: Physical correctness

**Independent check**: run the differential controls without performance measurements. No edited media or fixture downloads.

- [x] T005 [US1] Exercise field forms, malformed headers, supported widths, stale indices and late duplicate singletons in `specs/008-matroska-reader/lab/check.py`.
- [x] T006 [US1] Prototype constant-state traversal and four independent ceilings in `specs/008-matroska-reader/lab/segment.rs`. Compare below/at/above each ceiling and all historical samples with the pinned reader.
- [x] T007 [US1] Before product work, resolve the reuse gate in `specs/008-matroska-reader/plan.md` and specify nested work, retained-memory and cancellation limits in `contracts/observation.md`. Obtain separate approval for any required constitutional change.
- [x] T008 [US1] Introduce the reviewed physical evidence boundary in `crates/engine/src/media/reader.rs` and test source changes, cancellation, short reads and nested budgets in `crates/engine/tests/physical_reader.rs`. Preserve the 007 interface.
- [x] T009 [US1] Test the separate effective-language projection and UID binding in `crates/engine/tests/physical_reader.rs`, including empty, omitted, padded and conflicting tags. Check descriptor position and identity before and after the observation.

## Phase 4 — US2: Read cost

**Independent check**: run the lab with the same geometry for each variant and verify the evidence digest before interpreting timing.

- [x] T010 [US2] Establish local thresholds in `specs/008-matroska-reader/plan.md` before comparing split and grouped header reads in `lab/segment.rs`.
- [x] T011 [US2] Record the seven-round comparison and isolated 21-round follow-up in `specs/008-matroska-reader/research.md`, including the slower dispersed eviction-hint case.
- [x] T012 [US2] Investigate the dispersed regression in `specs/008-matroska-reader/lab/measure.py` using synthetic inputs with a reproducible storage profile. Compare the integrated engine against the reference before selecting a default. No live storage experiments.

## Phase 5 — Integration review

- [x] T013 Run the final engine, CLI, workspace lint and Nix checks from `specs/008-matroska-reader/quickstart.md` after extending it with the product validation commands. Record limits, unsupported inputs and measured coverage in `docs/cli-v1.md`. Do not promote partial evidence to an edit or a definitive no-op.

## Coverage and dependencies

T001–T006 establish the lab before T010–T011. T007 gates T008–T009. T012 requires T009 and T011 for an integrated comparison; T013 follows successful review. FR-001 maps to T005 and T009; FR-002 to T005–T006 and T008; FR-003 and FR-004 to T003 and T006–T009; FR-005 to T004 and T010–T013. SC-001 and SC-002 cover the linked engine and synthetic boundary cases. SC-003 and SC-004 are local measurements, not a rollout decision. The engine suite passed 125 tests including the doctest, plus 13 CLI contract cases; Nix engine tests, CLI packaging, workspace Clippy and formatting passed on x86_64 Linux.
