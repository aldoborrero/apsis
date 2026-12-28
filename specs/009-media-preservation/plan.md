# Implementation Plan: Evidence of media preservation

**Branch**: `docs/009-preservation-plan` (design only) | **Date**: 2026-12-28 | **Spec**: [009](spec.md)

**Input**: `main` at `2da76ee`, [007 inventory](../007-media-intelligence/contracts/inventory.md), [008 physical evidence](../008-matroska-reader/contracts/observation.md) and [PR #9](https://github.com/aldoborrero/apsis/pull/9) at `e66544d`.

## Summary

Deliver two independently testable read-only layers. First compare two deliberately paired inventory snapshots and report what changed, what cannot be paired and what was not measured. Then evaluate an explicit metadata-only trial against complete, independent content evidence. Never turn a clean metadata comparison into permission to edit, remux, replace or publish a file.

**Dependency gate:** the first layer needs only 007. The second requires review of [PR #15](https://github.com/aldoborrero/apsis/pull/15) and validation against the exact integrated 008 API. Do not copy its candidate into 009 or assume that a clean inventory implies physical coverage. No dependence on an editor or a future policy evaluator: a caller supplies expected changes and owns planning and convergence.

## Technical Context

- **Language and platform:** existing Rust 2024 workspace and pinned development shell. Pure comparison in `apsis-engine`; descriptor checks only on supported Unix targets. No new services, database, network APIs or tools required by the CLI.
- **Data:** borrowed snapshots for comparison, bounded typed differences and explicit proof gaps. Source identity is provenance, not a content hash. Compare packet witnesses only when their identity and completeness can be established.
- **Scale:** two bounded observations per call. Enforce independent comparison-work, retained-report and depth ceilings before allocating or descending; see the [contract](contracts/comparison.md). Overruns never promote equality.
- **Validation:** deterministic synthetic pairs and the recorded duration counterexample. Compare bytes, timing and counts independently. No production files or live pilot.

## Constitution Check

| Principle | Design and post-contract check |
| --- | --- |
| I | Recompute from supplied observations; no hidden mutable policy or live-only state. |
| II | Reuse 007 bindings and 008 physical evidence under [ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md). No second EBML traversal implementation or custom decoder. Unsupported proof remains a veto. |
| III | No new planner or execution pass. Explicit expected changes are data, not commands. |
| IV | Read-only and fail closed. No comparison result authorizes replacement. A trial requires two independently verified sources. |
| V | Internal typed API only. No UI, runtime hooks, plugin or new policy language. |

## Project Structure

[Research](research.md) identifies prototype gaps; [data model](data-model.md) and [contract](contracts/comparison.md) define comparison semantics. [Validation](quickstart.md) and [tasks](tasks.md) separate metadata from content checks.

- `crates/engine/src/media/{bindings,model,preservation}.rs`: common address validation, manifest and bounded comparison.
- `crates/engine/src/media/preservation/trial.rs`: independent expectation and witness checks after 008 review.
- `crates/engine/tests/{media_preservation,preservation_trial}.rs`: loss, ambiguity, boundary and timing controls.

## Complexity Tracking

Do not import `validate_copy` wholesale. It combines proof checking with a particular editing workflow. Reuse its failure cases, leaving policy selection to 010, editing and convergence to 011, and deployment out of scope. Changing the CLI wire contract or adding a packet collector requires a separate design review.
