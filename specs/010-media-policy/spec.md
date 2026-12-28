# Feature Specification: Explainable media policy and advisory planning

**Feature Branch**: `010-media-policy` (feature directory only)

**Created**: 2026-12-22

**Status**: Draft

**Input**: Explain what a library policy would change and when a curator must intervene, without executing the plan.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Check the selected policy (Priority: P1)

An operator needs to verify the effective preferences for each library before opening a file.

**Why this priority**: A mistaken library fallback would affect every title in that collection.

**Independent Test**: Resolve the reference profiles for movies, TV, documentaries, kids and anime; then request an unknown library.

**Acceptance Scenarios**:

1. **Given** anime and movie preferences, **When** explaining the same Japanese and Spanish tracks, **Then** show the different rankings and the origin of each preference without dropping either track.
2. **Given** a missing library, cyclic inheritance or invalid rule, **When** validating the request, **Then** identify the problem before inspecting media.

### User Story 2 - Understand a proposed operation (Priority: P2)

A curator needs one answer and the evidence behind it, including reasons to stop.

**Why this priority**: Advice is useful only after policy selection is trustworthy.

**Independent Test**: Present a compliant input, a technical audio title, an uncertain original language and a blocked inventory to the same policy.

**Acceptance Scenarios**:

1. **Given** complete evidence of compliance, **When** planning, **Then** report `assessed/noop`. An unverified original or conflicting title instead requires review or a block.
2. **Given** several compatible changes, **When** planning, **Then** describe one overall operation and retain the reasons for the lesser changes.
3. **Given** a blocked identity, **When** planning, **Then** return the blocker without partial operations or targets.

### Edge Cases

An explicit empty list replaces inherited preferences. Tied or unranked tracks retain relative order. No preference supplies missing language evidence. A review can coexist with a suggestion but never with a clean verdict.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Policy selection MUST use an explicit library mapping, validate before media access and identify the exact policy revision and inherited settings.
- **FR-002**: Conditional preferences MUST stay within [004](../004-rich-profiles-cel/spec.md): bounded, side-effect-free configuration only. No competing planner or worker decisions.
- **FR-003**: The explanation MUST bind to the same stable input, policy revision and observations as the advice. It MUST distinguish missing facts from negative facts.
- **FR-004**: A plan MUST report at most one overall operation. Transcoding outranks remuxing, which outranks metadata changes. `noop` requires complete evidence, no drift and no outstanding review. A failed inspection is an error, not a plan. A blocker overrides review, which overrides a clean assessment.
- **FR-005**: Media advice MUST NOT authorize execution, infer permission to discard tracks or expose a partial plan after a blocker. Joint audio normalization requires explicit selection on the chosen profile, never inheritance.

### Key Entities

- **Resolved policy**: library, revision, effective preferences and their origins.
- **Advisory decision**: assessment status, optional operation, reasons, reviews and blocker.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: All five reference libraries resolve as documented; all invalid selections fail before media access.
- **SC-002**: Repeated evaluation of each fixed input and policy yields identical decisions. No uncertain, blocked or failed case is counted as compliant.
- **SC-003**: Every mixed-change case yields at most one operation, with no lost reasons, executions or file changes.

## Assumptions

[004](../004-rich-profiles-cel/spec.md) owns profile expressiveness. This feature owns library selection, evidence and advice over [007](../007-media-intelligence/spec.md), [008](../008-matroska-reader/spec.md) and [009](../009-media-preservation/spec.md). It does not replace the scheduler's single planning authority.
