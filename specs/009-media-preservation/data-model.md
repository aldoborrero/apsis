# 009 data model

| Entity | Scope and invariants |
| --- | --- |
| Manifest | One original 007 inventory, its source identity, blockers and explicit coverage gaps. Preserve every row and auxiliary section. Do not accept a deserialized claim that a gap has been discharged. |
| Address | A container section or an exact track UID within the paired observation. Paths use separate field and array-index components; punctuation inside a key has no structural meaning. |
| Difference | Address, added/removed/changed, before/after presence and values or bounded references into the immutable pair. Classify as requested, unexpected or verified structural only in the trial layer. |
| Comparison | Both identities, state, bounded differences, blocker reasons, remaining coverage gaps and truncation flag. An empty list alone never denotes equality. |
| Expectation | Original identity, UID, field, exact previous presence/value and exact target presence/value. No wildcards or duplicate targets. |
| Packet witness | Bound source, UID, ordinal, payload evidence and exact timestamp/duration with time base. Completeness includes count, order and endpoint coverage. Unknown timing is not zero. |
| Structural witness | Both source identities, affected ranges, field type and the proof that index targets are unchanged or padding is semantically inert. No blanket offset exemption. |
| Trial assessment | Reasons preventing a preservation conclusion, including missing witnesses. A complete assessment remains evidence only, never a command. |

## State precedence

1. Missing required observations, unresolved identities or a cutoff yield `indeterminate`, even if some definite differences are already known.
2. A complete metadata comparison with any differences yields `different`.
3. Otherwise return `no_observed_difference` **only within the observed scope**. Metadata-only gaps still include packet payloads, timing and cues, attachment bytes, chapter and tag trees and dynamic HDR data.

An expected edit normally creates a `different` metadata result. The trial layer evaluates the exact allowed delta; it does not change or erase that original report. Any unproven required preservation property vetoes the trial.
