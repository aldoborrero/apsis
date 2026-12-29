# Implementation plan: isolated Unmanic readiness simulation

**Branch**: `feat/012-unmanic-simulation` | **Spec**: [012](spec.md) | **Base**: 0e8e48d (011)

## Summary and technical context

Run an opt-in Rust Cargo example, not a plugin or installed command. Linux CPU, workspace toolchain, existing apsis-engine and serde dependencies; fixed in-memory fixtures, stdout JSON only. Pin the five libraries via 010 `select` and compare normalized synthetic decisions, not actual media or live behavior. Key a finite schedule by library, callback and anonymous sample; reconcile in sorted maps in O(n log n). No persistence, external input or performance target beyond this small matrix.

## Constitution check (before and after design)

Pass I–V: reproduce from tracked constants; reuse policy selection and serde; no second planner, scheduler state, media writes, hooks, deployment, dashboard or extensibility surface. Original code only, no new dependencies. ADRKit found no governing records; ADR 0001 concerns the native reader, which is not used or changed. No exception, new ADR or ratification needed.

## Structure and delivery

[Research](research.md) → [model](data-model.md) and [contract](contracts/simulation.md) → [quickstart](quickstart.md) and [tasks](tasks.md). Keep the example and its unit tests in `crates/engine/examples/unmanic_sim.rs`, outside all installed targets. US1 proves identity, failure isolation and revision binding before US2 aggregates cases and reports handover blockers. Verify with locked Cargo tests, strict Clippy, rustfmt and Nix checks. No plugin, existing guide or host changes.
