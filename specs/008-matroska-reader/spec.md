# Feature Specification: Trustworthy Matroska inspection at scale

**Feature Branch**: `008-matroska-reader` (feature directory only)

**Created**: 2026-12-22

**Status**: Draft

**Input**: Inspect long movies without mistaking normal media volume for excessive metadata. Establish correctness before optimizing reads.

## Clarifications

### Session 2026-12-22

- Q: What is the scope of the native reader? → A: Retain it only for physical evidence external tools cannot establish. Do not build a general demuxer.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Trust physical evidence (Priority: P1)

A curator needs to know whether a language or accessibility flag was actually written.

**Why this priority**: An effective default is insufficient evidence for an edit.

**Independent Test**: Compare files with absent, zero-length and explicit `eng` legacy language fields, and a file with a second conflicting declaration near the end.

**Acceptance Scenarios**:

1. **Given** those three language representations without a modern tag, **When** inspecting, **Then** distinguish their physical forms even where the effective value is English. A valid modern tag takes precedence without erasing the legacy field.
2. **Given** an index pointing to the first track table, **When** a second table or duplicate segment information occurs after the last cluster, **Then** refuse a unique result.
3. **Given** an unreadable range or a changed source, **When** inspection ends, **Then** report incomplete evidence, never verified absence.

### User Story 2 - Inspect long movies efficiently (Priority: P2)

An operator wants fewer small reads without weakening the checks above.

**Why this priority**: Faster incomplete evidence would be misleading.

**Independent Test**: Compare a reference run and a candidate on identical synthetic files with 4,095, 4,096 and 4,097 direct segment children, including a long valid sequence dominated by media clusters.

**Acceptance Scenarios**:

1. **Given** 4,097 children within the new budgets, **When** inspecting, **Then** finish even if the old aggregate cap would have stopped the scan.
2. **Given** excessive metadata but few clusters, **When** the metadata budget is crossed, **Then** stop with a specific reason even if the total budget remains available.

### Edge Cases

Exercise an offset beyond 4 GiB, stale indexes, truncated structural headers, impossible lengths, unsupported unknown sizes, late duplicates and cancellation. A structurally readable file is not proof every media packet is intact.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Inspection MUST preserve the distinction between written, effective, unvisited and unexposed values for [007](../007-media-intelligence/spec.md).
- **FR-002**: It MUST establish uniqueness of required track and segment information across the supported structure, not rely on an index or a prefix alone.
- **FR-003**: It MUST bound clusters, metadata, total work, bytes read and memory independently. Publish the limits and refusal reasons before performance testing.
- **FR-004**: A source change, unsupported layout, invalid boundary, cancellation or exhausted budget MUST invalidate the result. No fallback may silently weaken the checks.
- **FR-005**: Operators MUST be able to compare logical requests, bytes requested, large jumps, elapsed time and peak memory separately from external inspection costs.

### Key Entities

- **Physical observation**: source, covered ranges, declarations, effective values and completeness.
- **Inspection budget**: resource, ceiling, observed consumption and stop reason.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Classify all 15 historical fixtures against documented expectations, including safe refusal where unsupported. No false proof of uniqueness on any late-duplicate or source-change case.
- **SC-002**: For each budget, test below, at and above its limit. All in-budget boundary fixtures pass; every overrun identifies the correct budget.
- **SC-003**: Before tuning, compare equal-size inputs with different cluster counts and equal-count inputs with different spacing. Separate processing time from elapsed time, logical requests from system calls, and warm from cold-cache measurements. Record the baseline revision, sample size, storage type and limits.
- **SC-004**: Run at least three paired trials per fixture against that baseline. Report median requests, bytes, peak memory and elapsed time separately. A reduction in requests alone is not a speedup. Require identical evidence and refusals except for documented limit changes. Set performance acceptance thresholds from the baseline before selecting an optimization; do not infer remote performance from local runs.

## Assumptions

[ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md) is accepted, not an exemption from the constitution's reuse principle. Planning must identify the evidence gaps that justify each native check and define budgets before implementation. If Principle II requires an amendment, resolve it separately before integration. The historical 500 ms aspiration is not a release threshold. No new access to real files.
