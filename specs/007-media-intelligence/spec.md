# Feature Specification: Read-only media inventory

**Feature Branch**: `007-media-intelligence` (feature directory only)

**Created**: 2026-12-22

**Status**: Draft

**Input**: Let a curator identify everything in a Matroska file and distinguish supported facts from guesses before proposing changes.

## Clarifications

### Session 2026-12-22

- Q: How should a `spa` track titled “Castellano” or “Latino” be classified without contradictory evidence? → A: Show the probable variant and cite the title. Do not count it as a declared variant or use it alone to change tags.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Account for every track (Priority: P1)

A curator needs to see every item, including streams that only one inspection source reports.

**Why this priority**: A missing item can be silently lost in later processing.

**Independent Test**: Inspect a synthetic movie with two similar audio tracks, cover art, a font, chapters and one unmatched stream.

**Acceptance Scenarios**:

1. **Given** different source orderings, **When** inspecting, **Then** retain both orderings and only pair tracks with unique corroboration in both directions.
2. **Given** two indistinguishable candidates, **When** reporting the inventory, **Then** list both and explain the ambiguity without choosing one.

3. **Given** a preferred dub and conflicting claims about the original, **When** their order changes, **Then** preserve the claims by identity and request review rather than selecting the first track.

### User Story 2 - Understand Spanish variants (Priority: P2)

A curator wants evidence for a language label, not a guess based on library preferences.

**Why this priority**: A trustworthy inventory is useful even before classification is available.

**Independent Test**: Vary just the language declaration and title of one track.

**Acceptance Scenarios**:

1. **Given** `es-ES`, `es-419` or `es-MX`, **When** reporting languages, **Then** retain the exact regional tag and its source.
2. **Given** only `spa`, **When** the title is absent, **Then** leave the region unknown.
3. **Given** `spa` with no conflicting evidence, **When** the title is “Castellano” or “Latino”, **Then** report probable Castilian or probable Latin American Spanish respectively, cite the title and leave the declared region unset.
4. **Given** conflicting region evidence such as `es-ES` and “Latino”, **When** classifying, **Then** request review and retain both observations without choosing a variant.

### Edge Cases

Missing, zero or repeated track identifiers block identity-based advice. A replaced input, failed capture or timed-out observation yields a failure, not a partial success.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Inspection MUST be opt-in, read-only and preserve existing basic inspection and planning behavior.
- **FR-002**: The inventory MUST retain all rows, original identifiers, unknown properties, auxiliary items and unmatched observations from the same stable input.
- **FR-003**: A track identifier MUST remain exact within its segment. Position, matching index numbers or similar titles alone MUST NOT establish identity.
- **FR-004**: Language and role reports MUST distinguish declarations, inferred evidence, missing information and contradictions. Missing flags MUST NOT imply ordinary audio or full subtitles.
- **FR-005**: The report MUST distinguish failed inspection, a readable but blocked inventory and a completed inventory. None grants permission to edit.
- **FR-006**: Title-based variants MUST be labeled as inferred and attributed to the title. They MUST NOT count toward declared regional coverage or independently justify retagging.
- **FR-007**: Retain the source of each original-audio claim. Neither order, default selection nor language preference establishes original audio. Preserve all candidates and flag conflicting claims for review.

### Key Entities

- **Inventory**: source identity, ordered observations, associations and blockers.
- **Track evidence**: segment-local identity, original values, contributor and interpretation.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Every expected row survives the mixed-file test, including identifiers `9007199254740993` and `18446744073709551615`; zero ambiguous pairs are promoted.
- **SC-002**: All seven cases (three declared tags, generic Spanish alone, two title inferences and one conflict) produce the stated evidence. Neither inference increases declared coverage or changes the input.
- **SC-003**: Existing basic inspection and planning examples retain their results; every capture failure is distinguishable from a blocked inventory.
- **SC-004**: Reordering a preferred dub and an unverified original never changes the reported evidence for either identity. Conflicting claims result in review, not automatic selection.

## Assumptions

Build on [CLI v1](../../docs/cli-v1.md) using synthetic observations. This stage does not require the physical reader in [008](../008-matroska-reader/spec.md). Keep physical absence unknown until proven. No policy execution, remux or library scan.
