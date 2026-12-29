# Implementation Plan: Explainable media policy

**Branch**: `feat/010-media-policy` | **Spec**: [010](spec.md) | **Base**: `57fdfc7` (009)

## Summary

Resolve an explicit library from a bounded, versioned TOML document before touching media. Reuse 004 to apply size-conditioned priorities. Extend the read-only inventory path to explain one advisory outcome from 007 language evidence and 008 physical tracks, with 009 manifest limitations. Do not construct jobs.

## Technical context

Rust workspace, Linux CLI, serde, toml, sha2 and existing CEL. Local configuration and a pinned descriptor only. At most 64 KiB config, 64 profiles, eight levels, eight rules per list, 16 languages; one stable sort of audio and one bounded observation. Cargo contract tests use synthetic inputs; Nix checks cover packaging and regressions.

## Constitution check (before research and after design)

Pass I–V: reproducible config revision, existing parsers and engine, shared codec decision in `plan.rs`, no independent FilePlan, execution, deletion, state or hooks. Fixed CEL shape only. Accepted ADR-0001 governs `media` and CLI: keep the specialized bounded reader; neither external probe nor an effective default proves physical presence. No parser replacement, new traversal or reconsideration evidence. No proposals or exceptions.

## Project structure and delivery

- Phase 0: [research](research.md); Phase 1: [model](data-model.md), [contract](contracts/advice.md), [sample](reference.toml), [quickstart](quickstart.md).
- Phase 2: [tasks](tasks.md). Engine `crates/engine/src/media/{mod,policy,policy/decision}.rs` consumes shared `languages.rs` bindings, serializes `reader.rs` fields and `model.rs` proof gaps, and shares `src/plan.rs` codec and `src/overrides.rs` rule evaluation. Update engine manifest and lock. CLI `crates/cli/src/{input,main,media}.rs` reuses pinned capture and errors. Each crate has `tests/policy.rs`; `nix/rust.nix` and `nix/packages/apsis-cli/default.nix` include the exact reference TOML in filtered test sources.
- First deliver selection without probing; then evaluate and test combined advice, uncertainty and failure. No worker, scheduler or trial changes.
