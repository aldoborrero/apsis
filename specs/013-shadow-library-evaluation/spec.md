# Feature Specification: Shadow Library Evaluation

**Feature**: `013-shadow-library-evaluation` | **Created**: 2026-12-29 | **Status**: Draft, design only

**Input**: Estimate what Apsis would recommend, what it cannot determine and what observation costs, without participating in Unmanic's work. Isolated NATS is required from the first running slice. GPU is excluded.

## User Scenarios & Testing

### User Story 1 - Prove separation before reading (Priority: P1)

An operator needs to reject a deployment that could change media, influence another queue or compete for a GPU.

**Why this priority**: A successful report cannot compensate for a writer or control path.

**Independent Test**: Review a synthetic environment matrix with one missing safeguard at a time.

**Acceptance Scenarios**:

1. **Given** a writable alias, inherited credential, GPU device or unknown mount, **When** starting or restarting, **Then** refuse before enumeration or consumption.
2. **Given** an isolated reader, **When** presented with a transcode request or cross-account intent, **Then** it cannot act or reach another deployment.

### User Story 2 - Account for a bounded sample (Priority: P1)

An evaluator needs one defensible answer per scheduled observation, including after a crash.

**Why this priority**: Missing work and unstable sources otherwise inflate apparent compliance.

**Independent Test**: Reconcile a fixed synthetic schedule after replacement, duplication, timeout, cancellation and restart.

**Acceptance Scenarios**:

1. **Given** an alias, changing source or incomplete inspection, **When** classifying it, **Then** retain the reason and withhold compliance.
2. **Given** a committed result without acknowledgement, **When** delivered again, **Then** count it once without repeating inspection.
3. **Given** exhausted limits, **When** work remains, **Then** stop admission and distinguish unfinished attempts from untouched entries.

### User Story 3 - Judge coverage and cost (Priority: P2)

A reviewer needs disagreements, unknowns and load by stage before deciding whether to request another sample.

**Why this priority**: Only safe, reconciled observations support a comparison.

**Independent Test**: Inspect a synthetic report with one unmatched baseline, one conflicting pair, a slow stage and private canaries.

**Acceptance Scenarios**:

1. **Given** no comparable Unmanic evidence, **When** reporting, **Then** keep Apsis advice but claim no agreement.
2. **Given** perfect agreement, **When** reviewing cost and readiness, **Then** expose missing counters and require a new decision regardless of the score.

### Edge Cases

An inaccessible subtree makes population coverage unknown. An empty sample is not 100% agreement. Loss of cache, a changed policy or an expired grant cannot silently reset the reading budget. A read-only view does not freeze another writer.

## Requirements

### Functional Requirements

- **FR-001**: Require a separate deployment, host-enforced read-only roots, verified confinement and nonprivileged identities. Refuse missing proof, writers, GPU access or drift before work and at restart.
- **FR-002**: Use only an observation contract with isolated JetStream account, credentials, resources and minimal role permissions from day one. Deny production access in both directions, including after restart and replay.
- **FR-003**: Bind a deterministic, bounded schedule to approved library scope and immutable revisions. Only the coordinator may derive advice; no plans, edits, commands, hooks or production controls.
- **FR-004**: Verify identity and stability throughout. Distinguish aliases, concurrent changes, unsupported input and missing evidence from assessed noop.
- **FR-005**: Bound discovery, reads, subprocesses, retries, storage and elapsed time. Stop safely on cancellation, interference, grant expiry or lost safeguards.
- **FR-006**: Reconstruct progress, fence stale attempts, reconcile duplicate and conflicting results, and surface exhausted retries without unbounded replay.
- **FR-007**: Compare only independently supplied equivalent observations with pinned revisions. Never query, install into or influence Unmanic. Reconcile all categories separately from Apsis advice.
- **FR-008**: Report stage latency, I/O, coverage, reasons and revision provenance without exposing names, paths, titles, payloads or secrets in telemetry or exports.
- **FR-009**: Require separate scoped approvals for each experiment and scale, infrastructure, preflight, GPU and writes. No result authorizes progression or production.

### Key Entities

A run binds scope and revisions. A scheduled case links attempts to one source generation and one disposition. A comparison joins independently collected evidence; a report reconciles cases, costs and limits. See [data model](data-model.md).

## Success Criteria

- **SC-001**: All unsafe synthetic startup and access cases are refused, including restart and redelivery. Zero media writes, GPU opens, writer jobs or production effects.
- **SC-002**: Every unique scheduled case counts once after each fault; zero ambiguous, unstable, linked or incomplete inputs count as noop. No stale attempt advances progress.
- **SC-003**: Each injected cap or stop prevents new admissions and ends active work within its approved grace or records failed containment and locks out restart. No hidden retries.
- **SC-004**: Each comparison partition sums to its schedule; zero incomparable pairs count as agreement. Every stage reports cost or explicit unknown, and seeded private strings occur zero times in collected outputs.
- **SC-005**: Every missing, expired or out-of-scope authorization blocks its corresponding action, including after perfect synthetic results.

## Assumptions

No CT, broker, media, baseline or approved thresholds are assumed available. This package specifies future tests; it neither runs nor authorizes them.
