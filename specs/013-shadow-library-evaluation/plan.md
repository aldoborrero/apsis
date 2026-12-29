# Implementation Plan: Shadow Library Evaluation

**Branch**: `docs/013-shadow-evaluation` | **Spec**: [013](spec.md) | **Base**: `d5c40a9` | **Status**: proposed, no execution

## Summary and technical context

Design a separate Linux/Rust observation package, not a scheduler mode. A single coordinator validates an approved bounded frame, schedules opaque work over isolated JetStream and evaluates evidence from a local read-only consumer. Local descriptor exchange keeps private locators off the broker. An offline projection reconciles coverage and cost without an Unmanic connection. No code, deployment or trials in this change.

Reuse workspace Rust tooling, Tokio, async-nats, serde, existing validation and engine APIs, pinned CPU probes, tracing and Prometheus. Prefer established sandbox and descriptor APIs over custom process management. Target system-manager on a separately reviewed host, not an assumed deployment. File-backed JetStream and private KV are bounded caches. Capacity is governed by [cost limits](contracts/report.md), not a throughput target. Review [research](research.md) before implementation.

## Constitution check (before and after design)

[Constitution 3.0.0](../../.specify/memory/constitution.md) and [scheduler decisions](../../docs/design/rust-scheduler.md) govern. Pre-design: the existing writer pilot, shared broker credential and production bootstrap fail the isolation requirement. Do not activate them. Post-design review:

- I: versioned Nix/config and revision-pinned inputs; no live policy edits. [Recovery](data-model.md) rebuilds advice by rescan without reconstructing authorization from cache.
- II: reuse JetStream, bounded inventory and policy; no queue engine, media transfer, dashboard or general parser. Accepted [ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md) confines native reading to physical evidence. No reader expansion or implied amendment. Resolve any outstanding Principle II integration conflict with maintainers before implementation.
- III: one decision owner, no worker replanning and no transcode pass or plan. IV: stronger no-write boundary, explicit leases, bounded poison handling, idempotent reconciliation. Nothing bypasses writer verification.
- V: closed internal observation protocol, no new plugin seam, hooks or console powers. Use existing aggregate observability and fail-fast validation; on unsafe deployment stay off rather than falling back to a writer. MIT-compatible dependencies and original code only, no Unmanic source reuse.

No new accepted ADR or constitutional change. The topology below is a feature proposal, not current behavior. Recheck ADR matches and isolation assumptions if implementation paths change.

## Structure and delivery

This directory contains the [checklist](checklists/requirements.md), [isolation](contracts/isolation.md), [observation](contracts/observation.md) and [report](contracts/report.md) contracts, [review guide](quickstart.md) and [future backlog](tasks.md). Proposed `crates/shadow/src/`: `main.rs` for startup/supervision, `broker.rs` for narrowly bound transport, `coordinator.rs` for scheduling and policy, `reader.rs` for descriptor-based inventory, `report.rs` for reconciliation. Tests under `crates/shadow/tests/`. Do not depend on production daemon entry points. Review any extraction from [CLI inspection](../../crates/cli/src/media.rs) separately for unchanged 007–010 semantics.

Sequence: contract and package review → deny-first synthetic boundary proof with isolated NATS → bounded evidence and recovery → comparison and cost audit. Stop after each phase for review. No real infrastructure dependency for design. See [gates](quickstart.md) for separate operational decisions.
