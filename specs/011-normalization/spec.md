# Feature Specification: Isolated audio metadata normalization trial

**Feature Branch**: `011-normalization` (feature directory only)

**Created**: 2026-12-22

**Status**: Draft

**Input**: Demonstrate one repeatable, reversible-by-disposal metadata correction without touching any original.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Verify a joint title and language correction (Priority: P1)

A reviewer wants proof that correcting one audio title and adding its corroborated language tag leaves the recording intact.

**Why this priority**: A successful edit is not evidence that the result is safe or stable.

**Independent Test**: Use only the exact approved synthetic Matroska sample with one FLAC audio track and a fixed expected title and language pair.

**Acceptance Scenarios**:

1. **Given** an explicitly enabled trial and corroborated targets, **When** a fresh anonymous copy is edited, **Then** only the intended title and modern language tag change on the selected track. Retain the legacy language literally.
2. **Given** the verified copy, **When** independently inspected and planned again with the same policy, **Then** return `assessed/noop` without further edits.

### User Story 2 - Stop and recover safely (Priority: P1)

A reviewer needs to cancel a trial without leaving a writer or recoverable output behind.

**Why this priority**: Containment is a prerequisite for running even a successful trial.

**Independent Test**: Trigger cancellation before inspection, during editing and during verification, then start a clean trial.

**Acceptance Scenarios**:

1. **Given** a cancellation or timeout, **When** reporting completion, **Then** all trial processes have ended, no output was published and the original is unchanged.
2. **Given** a source alias or a similar but unapproved sample, **When** starting, **Then** refuse it before editing.

### Edge Cases

Reject changed source identity, inherited opt-in, ambiguous track mapping, protected audio, pre-existing contradictory tags, unverifiable packet timing and a second plan requesting more changes.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Trials MUST be disabled by default and limited to an exact allowlisted synthetic fixture, explicit policy opt-in and fixed expected changes. No arbitrary media path may qualify by similarity.
- **FR-002**: Before any probe or edit, the trial MUST establish independent source and copy identities, read-only original access, no published destination and no aliasing. Recheck identity across stages.
- **FR-003**: The proposed pair MUST converge in a hypothetical re-evaluation before editing. The actual result MUST pass [009](../009-media-preservation/spec.md) and a fresh second plan.
- **FR-004**: A mismatch, incomplete check, timeout or cancellation MUST prevent success. Every controlled exit MUST end child work and discard the copy. On abrupt process or host loss, do not assume cleanup ran: no partial output may be published, resumed or treated as verified. An interrupted attempt with uncertain child status MUST block retry until isolation and termination are confirmed. A retry MUST start from the original.
- **FR-005**: The report MUST distinguish eligibility, requested changes, observed changes, preservation, convergence and cleanup without exposing media content.

### Key Entities

- **Trial authorization**: exact fixture identity, track, policy revision and permitted fields.
- **Trial outcome**: stage results, failure reason, cleanup status and second decision.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Two independent successful trials each show exactly the two requested field changes, zero packet or timing differences and no second edit.
- **SC-002**: Every ineligible input is refused before editing. Every cancellation point leaves zero running children, zero published outputs and an unchanged original.
- **SC-003**: Simulated loss of the trial owner leaves no publishable result; a restart refuses unresolved child state and never resumes an old copy. This does not certify physical power-loss recovery.
- **SC-004**: Every preservation or convergence failure is explicitly reported and prevents a success verdict.

## Assumptions

Requires the verified inventory, comparison and advice from [007](../007-media-intelligence/spec.md) through [010](../010-media-policy/spec.md). This is a lab acceptance specification, not authorization for real files, replacement, remux, encoding or expanding the fixture set.
