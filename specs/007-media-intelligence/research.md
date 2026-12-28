# 007 research: what can be extracted from PR #9?

Reference: [e66544d](https://github.com/aldoborrero/apsis/tree/e66544d2f4790b91624320c335f74debb7cbf87c). These are source observations, not results from an integrated build.

## Observation boundary

**Decision:** start with the row model and `build_inventory` from `95bd969`, reviewing the later matching changes in `8e08624` and title evidence in `9fed96d` against the reference tip. Keep both original tool roots minus their row arrays, and the original metadata for every row. Do not equate array offsets, track IDs, track UIDs and global stream indices.

**Rationale:** the [basic CLI](../../docs/cli-v1.md) deliberately reports a reduced view. Extending that view in place would change its semantics and tool requirements. The prototype's `crates/cli/src/media.rs::report` also invokes policy, coverage and preservation. A direct cherry-pick mixes stages.

**Alternative considered:** expose the prototype's `--media-v1` while omitting its policy fields. Rejected: existing experimental consumers could interpret an incomplete response as complete. The [proposed opt-in mode](contracts/inventory.md) has no library argument because the observations must not change with preferences. No alias for the prototype is promised.

## Source and capture

**Decision:** preserve the prototype's single-open inspection and sequential observations. Compare the descriptor and resolved input identity before, between and after captures, and before returning. Use independent read positions for both tools. Keep existing legacy limits and errors unchanged.

**Rationale:** reading a path twice can silently mix two imports. A pin alone does not detect replacement of the path. Agreement is evidence for one observation, not an assurance against every filesystem race.

**Alternative considered:** re-open after a tool failure or trust the filename suffix. Neither establishes the same input. A bounded finite header with a single Matroska document type is a format check only. The physical track reader and projection from `0c040d5` and `520d0b0` belong to 008.

## Language and identity

**Decision:** keep an explicit region and an inferred variant as independent facts. A title can suggest Castilian or Latin American Spanish when `spa` has no conflicting evidence. Do not count this as an observed regional declaration. Do not infer the original language from the first or default audio track.

**Rationale:** the earlier [media contract](https://github.com/aldoborrero/apsis/blob/e66544d2f4790b91624320c335f74debb7cbf87c/docs/media-v1.md) separates claims from advice. A local index match cannot transport a neighboring stream's flags. Treat a disagreement as evidence to display, not a vote.

**Alternative considered:** always prefer either probe. That loses contradictory information and can falsely turn a default into a declaration. Reuse the earlier synthetic cases for extreme UIDs, conflicting flags and unmatched items; do not assume past results cover the new boundary.
