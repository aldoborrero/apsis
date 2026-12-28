# Implementation Plan: Bounded Matroska observation

**Branches**: `feat/008-matroska-reader` (lab), `feat/008-physical-evidence` (engine) | **Date**: 2026-12-28 | **Spec**: [008](spec.md)

**Input**: `main` at `4612e67` (007) and the [pinned experimental reader](https://github.com/aldoborrero/apsis/tree/e66544d2f4790b91624320c335f74debb7cbf87c/crates/engine/src/media/validation). They are **not** the same code. The released inventory checks a document header and calls two tools. The reader under study also walks the whole Segment for physical track evidence. No claim about accelerating the released CLI follows from this work.

## Summary

Measure the reference before touching the traversal. First remove the aggregate direct-child failure without making memory proportional to cluster count. Then measure strict header coalescing independently of storage dispersion. Preserve complete physical observations and safe refusal. Do not infer integrity from SeekHead, a successful probe, or a fast prefix.

## Technical Context

- **Language, dependencies and target**: Linux, Rust 2024, Python 3 standard library, Git and strace. Use the same compiler and flags for both readers. No services, network fetch, cache drop at system level or production mounts.
- **Storage**: generated sparse files within a private temporary directory. Files have identical logical sizes. Control cluster count and spacing independently. Only the finite envelopes, not playable samples, are simulated.
- **Testing**: compare statuses, every ordered UID and all physical fields with the reference. Exercise missing and duplicated singletons, changed identity, truncated headers, unknown sizes and budget boundaries. Keep process measurement outside the ordinary CLI. See [contract](contracts/observation.md) and [validation](quickstart.md).
- **Scope**: the first delivery is a reproducible lab and design. A product implementation must be a separate review; neither the lab nor an index shortcut becomes a production fallback.

## Performance gates set after baseline, before candidate measurements

1. Correctness first: exact differential agreement on supported evidence and existing refusals, except explicitly reclassified limits. No skipped required ranges, reads into opaque payloads or additional requested bytes on valid in-budget inputs.
2. For the grouped-header experiment require at least 20% fewer observed file `pread64` calls on both 256-cluster geometries and the 4,096-child fixture. A four-read cluster header has one safely removable call without speculating about the next byte. This is a local mechanism test, not a deployment objective.
3. Require at least 10% lower median warm reader time at 4,096 children across seven paired runs. Flag a spread-case median regression above 10% for investigation, including under file-local eviction hints. Record process CPU and peak RSS separately; do not claim a cold-cache improvement on syscall counts alone.
4. No automatic release on passing. Real storage performance, the aspirational 500 ms and any future read-only pilot are separate decisions.

## Constitution Check

- I, III, IV, V: no runtime state, planning decision, edit, host callback or policy change. Only temporary synthetic inputs. Preserve the source descriptor, identity guards and no-partial-result rule.
- II: [ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md) confines the reader to facts the existing probes cannot establish (field presence, duplicates, exact track order). Compare the original in isolation rather than importing a second demuxer. Before product integration, document the reuse rationale against Principle II and resolve any required amendment separately. This plan does not authorize an exception.

## Project Structure

`specs/008-matroska-reader/lab/` contains the Linux driver and synthetic controls. [Research](research.md) records baselines and caveats; [data model](data-model.md) separates physical and effective values. [Tasks](tasks.md) separates laboratory, implementation and rollout gates. The engine operation lives in `crates/engine/src/media/reader.rs` with private range and envelope helpers, not in the legacy planner or worker.

## Engine boundary review (T007, 2026-12-28)

Reuse the existing Apsis physical observation code from `e66544d`, narrowing it to a Unix library operation in `apsis-engine`. This is the same domain-specific engine boundary as 007, not new scheduler infrastructure. It establishes only facts missing from the probes: actual field presence, unique addressing, and complete traversal of supported outer envelopes. Keep codec metadata, inventory and policy with their existing owners. No general EBML API, new demuxer, planner, CLI invocation or background work. This limited reuse is consistent with Principle II and ADR-0001; no principle is amended. A broader parser or enabling an automatic scan requires separate review.

Use the streaming traversal with split reads as the conservative control. The grouped candidate stays in the lab because dispersed performance was inconclusive. Measure the engine against the pinned reader before changing this selection. See the [engine budgets](contracts/observation.md#engine-budgets) for additional refusal conditions.

## Complexity Tracking

Avoid per-cluster collections and speculative read-ahead. For a finite header, read the first ID byte, then the remaining ID together with the first size byte, then exactly the remaining size bytes. That saves a call for wide IDs without requiring a byte of payload. Retain the existing parsing of nested track fields for the comparison.
