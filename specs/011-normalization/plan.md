# Implementation Plan: isolated joint normalization

**Branch**: `feat/011-synthetic-normalization` | **Spec**: [011](spec.md) | **Base**: `9bfbede` (010)

## Summary

An ignored Linux engine test constructs one 100 ms silent mono FLAC Matroska document. With the exact 010 local profile, require the expected metadata recommendation and a noop on a separately constructed hypothetical image. Patch just the anonymous candidate in process. Reinspect with 007–008, assess with 009 and recompute 010. Return only non-content evidence after disposal. No editor process, product API or CLI.

## Technical context

Rust 2024, locked libc constants, std file/process/socket primitives, Nix ffprobe and mkvmerge. Linux procfs, O_TMPFILE with O_EXCL and abstract Unix sockets required. One fixed-size document, five frames, one attempt at a time, bounded captures and deadlines. Fail if unsupported. CPU only. See [research](research.md), [data model](data-model.md), [contract](contracts/trial.md) and [validation](quickstart.md).

## Constitution check (before and after design)

I: no persistent state or recovery artifact. II: use existing inventory, bounded reader, preservation and policy code plus external probes; no new parser or muxing facility. Accepted ADR-0001 applies: preserve physical absence separately, reject ambiguity, do not infer coverage from tool success. No proposal or historic prototype grants permission. III: 010 alone plans, never execute a FilePlan. IV: anonymous disposal only, positive proof and fresh noop mandatory. V: no runtime surface. No new license or infrastructure. Both gates pass; no exception requested.

## Project structure and delivery

Under `crates/engine/src/media`, keep the lab in `preservation/trial/normalization.rs` and `normalization/{fixture,proof,guards}.rs` behind Linux unit-test configuration. Share `preservation/trial.rs` assessment machinery without relaxing the public assessor. Restrict anonymous reader support in `reader.rs` to the lab test. `crates/engine/Cargo.toml` and `Cargo.lock` reference existing libc as a dev dependency. Deliver setup, guards, joint proof, adverse runs and regressions sequentially per [tasks](tasks.md).

## Complexity tracking

The existing 009 fixed-size field comparator cannot attest insertion. A test-only exact before/after byte witness is narrower than adding general layout transformations; it must also account for the mirrored stream title. No weakening of default validation.
