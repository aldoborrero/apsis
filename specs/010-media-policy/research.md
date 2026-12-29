# Decisions and evidence

- Retain the explicit map, bounded ancestry and sourced replacements from PR #9 (`git show e66544d:crates/engine/src/policy/resolve.rs`). Walk each path independently so cached ancestors cannot hide excessive depth. Reject implicit fallback and inherited joint opt-in. Hash exact TOML bytes, not a mutable revision label.
- `overrides.rs` validates against a canary, not all possible inputs. Construct only `size > N` and literal `audio.priority` overrides; use 004 validation and resolution rather than admitting arbitrary CEL or porting another interpreter. No missing probe fields enter conditions.
- As in PR #9 `evaluation/preferences.rs`, uncertain language is not negative evidence. Use 007's normalized base and reasons, require physical corroboration under ADR-0001, and retain every UID. Original preference needs positive evidence; absence is not false.
- Reuse the planner's skip-codec test, not its destructive track selection or output defaults. Rank and explain metadata in the engine only. A 009 manifest describes coverage gaps; self-comparison cannot prove preservation and there is no second file to assess.
