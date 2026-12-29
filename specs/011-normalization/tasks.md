# Tasks: isolated normalization

## Setup

- [x] T001 Confirm 010, review ADR-0001 and verify `specs/011-normalization/plan.md` with ADRKit.

## Foundation

- [x] T002 Gate `crates/engine/src/media/preservation/trial/normalization.rs` to ignored Linux tests and lock dev constants in `crates/engine/Cargo.toml` and `Cargo.lock`.
- [x] T003 Build the exact synthetic specimen and independently pinned anonymous files in `crates/engine/src/media/preservation/trial/normalization/fixture.rs`; scope `crates/engine/src/media/reader.rs` anonymous access to tests.

## US2 (P1) — containment first

Independent test: stop before inspection, mid-edit and in verification; simulate owner loss and retry.

- [x] T004 [US2] Exercise aliases, lookalikes, source drift and interruption in `crates/engine/src/media/preservation/trial/normalization.rs`.
- [x] T005 [US2] Implement lifetime fence, deadline, child cancellation and reap in `crates/engine/src/media/preservation/trial/normalization/guards.rs`; demonstrate blocked then fresh retry.

## US1 (P1) — joint correction

Independent test: two fresh trials with two semantic changes, no packet drift and assessed/noop.

- [x] T006 [US1] Test direct and inherited policy, protected or contradictory evidence and ambiguity in `crates/engine/src/media/preservation/trial/normalization.rs`.
- [x] T007 [US1] Require 007–010 agreement, predicted noop and fixed in-process correction in `crates/engine/src/media/preservation/trial/normalization.rs`.
- [x] T008 [US1] Share `crates/engine/src/media/preservation/trial.rs` assessment, check exact changes and packet proof in `crates/engine/src/media/preservation/trial/normalization/proof.rs` and test vetoes plus fresh noop.
- [x] T009 [US1] Check non-content stage reports and two independent successes in `crates/engine/src/media/preservation/trial/normalization.rs`.

## Validation

- [x] T010 Execute `specs/011-normalization/quickstart.md`, regressions, strict lint and relevant Nix checks.

Dependencies: T001 → T002–T003 → T004–T005 → T006–T009 → T010. No parallel dispatch. The minimum deliverable includes both stories; no standalone editor.
