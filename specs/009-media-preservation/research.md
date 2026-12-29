# 009 research: what a comparison can establish

## Match identities, not counts

**Decision:** adapt the [prototype comparator](https://github.com/aldoborrero/apsis/blob/e66544d2f4790b91624320c335f74debb7cbf87c/crates/engine/src/media/preservation.rs) to 007. Validate each side before joining by an exact segment-local UID in a caller-paired observation. Compare relative order separately. Anonymous tracks prevent confident add/remove claims. Never transport evidence from a disputed stream.

**Reason:** matching by position or index can conceal replacement at constant count. `Bindings` on `main` no longer returns the prototype's `unattributed` or `has_anonymous_tracks` fields. Recover those distinctions without weakening the inventory checks. Compare auxiliary observations as ordered sections, not fictitious cross-file identities.

## Bound the report as well as the inputs

**Decision:** use typed path components and bounded traversal. Avoid sorting or copying entire unions of untrusted keys before budget checks. Count visited entries, including equal observations. Stop with a visible blocker if the report cannot represent a change.

**Reason:** the old recursive diff allocates a path for every visited field and has no aggregate output bound. Limiting only the displayed rows would let a truncated report look complete. `null`, missing, false and zero remain distinct.

## Separate the container from the timeline

**Decision:** retain the synthetic 256 → 300 ms case as a veto even when all packets match. Reuse the comparison evidence from `run_9ee45ced4b51/preservation` and the [fixture timing code](https://github.com/aldoborrero/apsis/blob/e66544d2f4790b91624320c335f74debb7cbf87c/crates/cli/src/copy_trial_remux/timing.rs); do not generalize its codec-specific assumptions.

**Reason:** the historical comparison reported 60 metadata differences and 14 unchanged packets across three tracks. The old declared duration matched the audio endpoint, while video already reached 300 ms. The 44 ms container delta does not prove a packet shift. Neither suppressing all duration differences nor rejecting unchanged packets as modified describes what happened.

## Avoid circular dependencies

**Decision:** use explicit expected changes rather than running policy inside the comparison. Compare each physical observation with its own inventory before evaluating a trial. Require separate content proof for opaque sections even when header observations agree.

**Reason:** PR #9's copy validator also checks edit planning and a second pass. Those belong to later specs. 008 skips opaque bodies and index targets by design; it cannot prove them unchanged. Fail closed if the available witnesses are insufficient.

## Implementation baseline (T001)

At `5ed766e`, 007 bounds each probe at 8 MiB stdout and 64 KiB stderr and each association graph at 65,536 candidate pairs. Neither the product (especially with an empty side) nor JSON byte size bounds paired traversal, path retention or diagnostics tightly enough. Keep all four independent inclusive comparison ceilings; a valid 007 inventory can still exhaust 009. Reject the prototype’s unbounded key union, string paths and recursive equality on unchecked trees.

## Integrated 008 gate (T009)

At `5ed766e`, `read_observation` brackets positional reads with single-link regular-file identity checks. `TrackObservation::matches_inventory` checks source, blockers, exact UID set, raw kind and optional number, **not** sequence, field equivalence, packets, index targets, checksums or skipped bytes. The integrated physical reader regression suite passed. ADR-0001 governs: reuse its finite envelope traversal and bounds, never follow a pointer. The trial needs explicit independent packet rows and endpoints. For structure, observe limited ranges during that same walk and compare the complementary bytes directly on the two pinned descriptors. Unsupported layouts and missing witnesses remain vetoes; no general demuxer, collector or new CLI mode.
