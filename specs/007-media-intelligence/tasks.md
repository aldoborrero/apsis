# Tasks: Read-only media inventory

**Input**: [Specification](spec.md), [plan](plan.md), [research](research.md), [data model](data-model.md), [contract](contracts/inventory.md) and [validation guide](quickstart.md).

All paths are relative to the repository root. Checkboxes represent the 007 implementation, not the existence of prototype code. No live library, service or GPU is required.

Implementation notes: the baseline is `e6fcc4f`. The standalone inventory mode does not overload the prototype's policy response. A bounded candidate product prevents truncation from manufacturing unique matches. Public API tests supplement the engine's unit cases. Capture, cancellation and source-change cases run through the black-box CLI harness rather than relying on Rust-internal mocks.

## Phase 1: Setup

- [x] T001 Confirm the proposed mode name and candidate-work budget in `specs/007-media-intelligence/contracts/inventory.md` before exposing either. Record the base revision and compare the selected PR #9 files with `specs/007-media-intelligence/research.md`.
- [x] T002 Capture the legacy baseline in `crates/cli/tests/contract.py`: basic inspect and plan retain their output and require no mkvmerge. Include a tools-unavailable control.

## Phase 2: Shared foundation

- [x] T003 Add inventory-only exports in `crates/engine/src/lib.rs` and `crates/engine/src/media/mod.rs`. Keep CLI process dependencies and planner types outside the module.
- [x] T004 Implement the source tuple, exact UID codec, opaque JSON text and ordered rows in `crates/engine/src/media/model.rs`. Test round trips for missing, null, false, zero, extreme integers and invalid aliases.
- [x] T005 Factor bounded child capture in `crates/cli/src/probe.rs` without changing legacy flags or errors. Test inclusive limits, timeout, cancellation, simultaneous stream pressure and reaping through `crates/cli/tests/contract.py`.

**Checkpoint**: existing CLI contract still passes. The engine is usable without launching a process.

## Phase 3: US1 — Account for every track (P1)

**Independent test**: construct two synthetic captures with unmatched, ambiguous and auxiliary rows. Compare all identities and row counts with the expected inventory before attaching language evidence.

- [x] T006 [US1] Add oracle tests in `crates/engine/tests/media_inventory.rs` for reordered streams, unknown kinds, extreme and duplicate UIDs, cover art, attachments, chapters and one shared candidate. Include candidate-budget boundaries and cover arithmetic overflow in `crates/engine/src/media/inventory.rs`.
- [x] T007 [US1] Implement lossless root and row extraction in `crates/engine/src/media/inventory.rs`. Reject malformed captures and mismatched source tuples. Retain invalid identity rows with explicit blockers.
- [x] T008 [US1] Implement bounded bidirectional matching in `crates/engine/src/media/inventory.rs`. Separate missing, ambiguous and conflicting matches; prevent order or local IDs from resolving ties.
- [x] T009 [US1] Add source replacement, unsupported document type, malformed capture and missing-tool tests to `crates/cli/tests/contract.py` using private synthetic files. Confirm no fallback or partial report.
- [x] T010 [US1] Implement read-only pinning, header discrimination, fresh read positions, sequential probes and identity rechecks in `crates/cli/src/media.rs`. Wire the internal module in `crates/cli/src/main.rs` without advertising incomplete output.

**Checkpoint**: SC-001 passes. Failed observation and a successful but blocked inventory remain distinct. This is an internal milestone, not a public release.

## Phase 4: US2 — Interpret language evidence (P2)

**Independent test**: use fixed inventories for the seven language cases and reordered original-audio claims, without invoking external tools.

- [x] T011 [US2] Add the regional matrix and provenance assertions to `crates/engine/tests/media_languages.rs`. Include conflicting original flags, absent roles, preferred dubs, unpaired streams and duplicate keys.
- [x] T012 [US2] Add evidence types to `crates/engine/src/media/model.rs` and implement `crates/engine/src/media/languages.rs`. Keep inferred variants out of declared coverage, retain both sides of conflicts and never select an original by preference.
- [x] T013 [US2] Export the pure report from `crates/engine/src/media/mod.rs` and verify SC-002 and SC-004 under row permutations in `crates/engine/tests/media_languages.rs`.

**Checkpoint**: language and role results are attributable to an exact track or explicitly unavailable. No action or target is generated.

## Phase 5: Contract and release checks

- [x] T014 Add end-to-end cases in `crates/cli/tests/contract.py` and ensure `crates/cli/tests/contract.rs` runs them. Cover the new grammar, output keys, status distinctions, failure codes, non-ASCII titles, stable file contents and unchanged legacy behavior.
- [x] T015 Implement the opt-in argument in `crates/cli/src/input.rs`, response assembly in `crates/cli/src/media.rs` and dispatch and exit mapping in `crates/cli/src/main.rs`. Require both stories before enabling it.
- [x] T016 Add trusted tool availability in `nix/devshell.nix` and `nix/packages/apsis-cli/default.nix`. Verify the installed CLI in an empty PATH on generated media. Keep daemon closures independent.
- [x] T017 Document limits, private output handling, unsupported inputs and the absence of edit authority in `docs/cli-v1.md`. Run `specs/007-media-intelligence/quickstart.md` and record results against the implementation revision, including SC-003.

## Dependencies and coverage

Phase 1 → 2 → 3 → 4 → 5. US2 can be tested using hand-built inventories, but integration requires the US1 model. No parallel dispatch is planned. Stop before public exposure if contract review, ownership or safety checks fail.

| Requirement | Implementation and verification |
| --- | --- |
| FR-001 opt-in, read-only | T002, T009–T010, T014–T017 |
| FR-002 complete rows | T004, T006–T008 |
| FR-003 exact identity | T004, T006–T008, T010 |
| FR-004 distinct evidence | T011–T014 |
| FR-005 failure vs blocker | T005–T010, T014–T015 |
| FR-006 title inference | T011–T014 |
| FR-007 original-audio evidence | T011–T013 |
