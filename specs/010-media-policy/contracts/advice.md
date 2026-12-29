# Read-only contract v1

`apsis policy --config FILE --library ID [--] [MEDIA]` selects without inspection when MEDIA is omitted. With MEDIA, the Linux CLI reuses the inventory_v1 probes and bounded physical read. One JSON envelope on stdout: `schema_version: 1`, `command: policy`, `ok` and either `result` or `error`. Usage exits 2, input 3, policy 4, failed inspection 5 and evaluation failure 6. A readable blocked inventory is a successful query, not an inspection failure. Policy errors (e.g. `unknown_library`, `unknown_profile`, `cycle`, `invalid_rule`, `invalid_policy`) precede media validation, opening and tool startup.

## Document

[Reference](../reference.toml): UTF-8 TOML ≤65536 bytes, version 1, 1–64 libraries and profiles each, lower-case ASCII identifiers (letters, digits, `_`, `-`, 1–32 bytes). Unknown keys, duplicate assignments, invalid references, cycles and invalid unselected profiles fail. `extends` has at most eight profiles including self. Each setting is reported as `{value, origin}`, where `origin` is a profile ID or null for a built-in default. Lists replace, never merge.

- `priority`: up to 16 distinct canonical base codes from 007 (default empty). Movies, tv and documentaries prefer `es, ja, en`; kids `es, en`; anime `ja, es, en`. Stable ties and unranked tracks retain physical order.
- `prefer_original`: default false. With this enabled, a unique corroborated positive original flag and explicit negatives on other audio are required to prefer that track. Unverified selection needs review. Preference is not evidence.
- `joint`: default false, never inherited. Enables joint *suggestions* only.
- `rules`: default empty; up to eight `{above_bytes = N, priority = [...]}` entries; N is a nonnegative signed 64-bit integer. Each compiles to 004 `size > N` and a literal `audio.priority` replacement. No free-form CEL or plan outputs. Last match wins.

## Result

`mode=policy_v1`, `policy` identifies library, selected profile, SHA-256 revision of the exact document bytes and sourced settings. With media, `input`, `inventory`, `languages`, UID-keyed `physical` evidence and `manifest_gaps` accompany `advice`. Preserve string UIDs and source identity. Missing original flags remain null; an effective default is not a written tag. `advice.priority` is the effective order; `rule` is the zero-based winning index in `policy.rules.value` (null if none), whose origin identifies the defining profile.

`status` is `blocked`, `review` or `assessed`; nullable `operation` is `noop`, `metadata`, `remux` or `transcode`. Ordered `reasons` and `reviews` identify a UID or the file. `blocker` overrides all drift; blocked results have empty `targets`, `ranking` and `reasons` even after a late discrepancy. Literal physical disagreement, including a tool-normalized legacy spelling, fails closed. Language uncertainty remains visible in 007 evidence; generic Spanish can rank by base but does not establish a region or justify retagging.

- An unprotected audio title equal to the codec name (ASCII case insensitive) can suggest `Japanese`, `English` or `Spanish` from consistent declarations. Unknown title vocabulary requires review. Joint mode may also suggest the canonical base as `language_ietf` when physically absent and legacy and probe language agree literally. Never change legacy spelling. Null `language_ietf` means no suggestion, not removal.
- Audio order drift suggests remux; video outside the HEVC skip list suggests transcode. Keep every lesser reason, reporting the strongest operation only. No track removal, command, destination or permission.
- Reviews may accompany drift but never noop. Only complete compliance within these preferences means `assessed/noop`; this is not a preservation verdict or trial authorization.
