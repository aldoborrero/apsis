# Tasks: explainable advisory media policy

## Phase 1 — Setup

- [x] T001 Verify 009 base, ADR-0001 and design in `specs/010-media-policy/plan.md`.

## Phase 2 — Foundations

- [x] T002 Register `crates/engine/src/media/mod.rs` policy module and locked TOML and revision dependencies in `crates/engine/Cargo.toml` and `Cargo.lock`.

## Phase 3 — US1 (P1, MVP)

Independent check: resolve five libraries without media, reject malformed or unknown selections even with an invalid input path.

- [x] T003 [P] [US1] Test `specs/010-media-policy/reference.toml`, boundaries, inheritance and rules in `crates/engine/tests/policy.rs`.
- [x] T004 [P] [US1] Test pre-access validation in `crates/cli/tests/policy.rs`.
- [x] T005 [US1] Resolve exact revision, sourced fields and bounded 004 rules in `crates/engine/src/media/policy.rs`.
- [x] T006 [US1] Add explicit selection and configuration-only mode to `crates/cli/src/input.rs` and `crates/cli/src/main.rs`.

## Phase 4 — US2 (P2)

Independent check: compare fixed synthetic observations across libraries, review, failure, blocker, noop and mixed changes.

- [x] T007 [US2] Exercise deterministic outcomes, unchanged input, stable ordering, joint opt-in and negative cases in `crates/cli/tests/policy.rs`.
- [x] T008 [US2] Share codec criterion with `crates/engine/src/plan.rs`; combine evidence, reasons, reviews and one operation in `crates/engine/src/media/policy.rs`.
- [x] T009 [US2] Bind pinned inventory, languages, physical evidence and manifest gaps to advice in `crates/cli/src/media.rs`.

## Phase 5 — Cross-cutting

- [x] T010 Run `specs/010-media-policy/quickstart.md`, regressions, format, strict Clippy and relevant Nix checks; verify `specs/010-media-policy/contracts/advice.md`.

## Dependencies and delivery

Proceed in phase order, tests before implementation. T003 and T004 are independent examples, executed sequentially here. US2 consumes US1; do not expose any execution path. Revalidate both stories after integration.
