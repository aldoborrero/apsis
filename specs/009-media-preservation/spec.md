# Feature Specification: Evidence of media preservation

**Feature Branch**: `009-media-preservation` (feature directory only)

**Created**: 2026-12-22

**Status**: Draft

**Input**: Let reviewers identify unintended changes before considering any output safe.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Find every protected change (Priority: P1)

A reviewer needs to locate losses even if the remaining movie still plays.

**Why this priority**: File size, playback and track counts alone can conceal a loss.

**Independent Test**: Compare a known inventory with variants missing a commentary track, forced subtitle flag, font or chapter.

**Acceptance Scenarios**:

1. **Given** a lost item, **When** comparing, **Then** name the affected track or container field and show the change.
2. **Given** duplicate identities or missing observations, **When** comparing, **Then** report an indeterminate result even if the visible fields agree.

### User Story 2 - Separate metadata from content (Priority: P2)

A reviewer wants to know whether the requested metadata difference is the only change.

**Why this priority**: A clean inventory comparison alone cannot establish packet preservation.

**Independent Test**: Compare two synthetic observations with the same 14 packets but a declared duration change from 256 to 300 ms.

**Acceptance Scenarios**:

1. **Given** identical packets and that duration change, **When** reviewing, **Then** show the 44 ms container difference separately and veto an edit that did not request it.
2. **Given** an approved title target on one track, **When** that title changes on a different track, **Then** reject the result.

### Edge Cases

Check equal track counts with swapped identities, changed order, identical titles with different payloads, shifted subtitles, empty versus absent values and a difference report exceeding its display limit.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Each manifest MUST identify its observation, track identities, order, original and alternate audio, accessibility signals, subtitles, chapters, attachments and coverage gaps.
- **FR-002**: Comparison MUST distinguish equal within scope, different and indeterminate. It MUST locate each reported difference and disclose truncation.
- **FR-003**: A trial MUST bind each permitted change to the intended source, track, field, previous value and requested value. An omitted or additional semantic change MUST veto the trial. Evaluate structural differences separately under FR-006.
- **FR-004**: A metadata-only trial MUST compare payloads, packet order, timing and counts per track separately from container properties. Missing proof or an incomplete difference set MUST veto it.
- **FR-005**: Comparison MUST NOT mutate either input or authorize replacement, including when all observations agree.
- **FR-006**: Report structural changes separately. Only documented, verified differences in top-level padding or relocated index references to the same targets may be tolerated in a metadata trial. Unknown elements, internal padding changes and unverifiable references MUST NOT be ignored.

### Key Entities

- **Manifest**: snapshot of observable properties and coverage for one input.
- **Difference**: subject, property, before and after values, and whether the change was requested.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Every single-loss variant is identified at the correct subject; zero missing or ambiguous observations pass as equal.
- **SC-002**: An unchanged complete pair produces no differences. Every wrong-track, packet, order, timing and excess-change variant vetoes the trial.
- **SC-003**: A valid relocated index and a stale one yield distinct verdicts; only the former can pass, and neither hides a simultaneous track loss.
- **SC-004**: The duration regression reports exactly 44 ms of container drift and zero changed packets, not a successful preservation verdict.

## Assumptions

[007](../007-media-intelligence/spec.md) supplies inventories. Physical claims require [008](../008-matroska-reader/spec.md). Tests may use recorded or synthetic observations. No remux, encoding, editing or deployment is included.
