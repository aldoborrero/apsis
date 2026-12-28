# Feature Specification: Unmanic migration readiness

**Feature Branch**: `012-unmanic-migration` (feature directory only)

**Created**: 2026-12-22

**Status**: Draft

**Input**: Compare Apsis advice with existing behavior in isolation and identify what would block a future handover.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Observe without influencing the host (Priority: P1)

An operator wants to simulate both the library scan and worker callbacks without allowing Apsis to direct or change Unmanic.

**Why this priority**: A comparison is invalid if the observer alters the result.

**Independent Test**: Pass synthetic requests with pre-existing queue, command, repeat and destination values through both simulated callbacks.

**Acceptance Scenarios**:

1. **Given** a valid decision, **When** either callback returns, **Then** the caller receives the same request object with every field unchanged and a separate summary.
2. **Given** a timeout, unavailable inspector or malformed response, **When** the observer cannot decide, **Then** report abstention and leave the host request untouched.

### User Story 2 - Decide whether to request a pilot (Priority: P2)

An operator needs to distinguish a real disagreement from missing evidence before considering a rollout.

**Why this priority**: A high agreement rate can hide the files most at risk.

**Independent Test**: Reconcile a synthetic comparison set with known agreements, disagreements, reviews, blocks, abstentions and an interrupted batch.

**Acceptance Scenarios**:

1. **Given** a review with a suggested operation, **When** aggregating, **Then** count it as unresolved rather than compliant or actionable.
2. **Given** overlapping writers, missing rollback steps or incomplete evidence, **When** evaluating readiness, **Then** withhold a positive recommendation and list blockers.

### Edge Cases

An unknown library never falls back to another profile. A missing comparison partner is not agreement. Duplicate observations must not inflate counts. Preserve the difference between never attempted and attempted but failed.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Simulation MUST be opt-in and isolated from deployed plugins, live queues, media libraries and production credentials. Neither callback may change the request, create sidecars, schedule work or publish output.
- **FR-002**: Compare decisions only for matched inputs with recorded policy revisions and comparable meanings. Keep assessment, operation and transport failure separate.
- **FR-003**: Report per-library and per-callback totals for agreement, disagreement, review, blocked, abstained and unattempted cases. Reports MUST exclude raw paths, titles, commands and payloads.
- **FR-004**: Assign the first applicable category: unattempted, abstained (including missing evidence or a failed comparison), blocked, review, disagreement, agreement. Preserve independent reasons even when a higher-priority category wins. Conflicting duplicates invalidate comparison; identical duplicates count once.
- **FR-005**: A readiness report MUST identify unresolved losses, limits, stop conditions, rollback ownership and the sequence that establishes exactly one writer before any handover.
- **FR-006**: Without approved coverage and error thresholds for the proposed pilot population, readiness MUST remain undetermined even if all simulations agree. The report MUST NOT start a pilot or cutover. A real census, copy trial, infrastructure change or production switch requires a separate scoped decision.

### Key Entities

- **Comparison case**: anonymous sample identity, library, callback, revisions and paired outcomes.
- **Readiness report**: reconciled counts, discrepancies, unknowns, prerequisites and stop conditions.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Across both callbacks and all five reference libraries, every synthetic request retains its identity and contents. No host action or media write is introduced.
- **SC-002**: Each unique scheduled case belongs to exactly one reporting category; all counts reconcile after duplicates and an interruption. Zero unresolved cases count as agreement.
- **SC-003**: Every simulated writer overlap or absent rollback owner blocks readiness. An otherwise clean simulation without approved thresholds never returns a positive recommendation. No report contains a seeded private filename or command.

## Assumptions

[010](../010-media-policy/spec.md) supplies advice. [011](../011-normalization/spec.md) supplies lab evidence for readiness review, not a prerequisite for observing advice. The [operations guide](../../docs/apsis-operations.md) remains authoritative for existing operations. A real migration is outside this scope.
