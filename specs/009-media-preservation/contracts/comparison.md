# Proposed internal comparison contract

This design introduces no CLI switch, executable operation or externally supplied evidence format. All inputs are local observations from trusted, bounded collection paths. Hand-built examples are limited to tests.

## Metadata layer (FR-001, FR-002, FR-005)

- Construct a manifest without dropping blocked or unpaired observations. Compare two explicitly paired snapshots. Do not equate differing source tuples with content drift or identical tuples with preservation.
- Revalidate UID, kind and address consistency. Compare orders of common uniquely identified tracks independently of additions/removals. An anonymous row on the opposite side prevents inferring a removal by absence. Do not pair auxiliary streams by index.
- Compare raw fields including presence, protected roles, dispositions, regional tags, subtitle flags, attachments, chapters and unknown fields. Ignore only the tools' input path fields (`mkvmerge.file_name`, `ffprobe.format.filename`), not attachment names or similarly named nested fields.
- Proposed inclusive ceilings per pair: 64 nested path components, 100,000 visited nodes, 1,024 reported differences and 256 KiB combined retained paths and diagnostics. Check before descending, allocating or appending. Reserve a fixed out-of-band reason for exhaustion; set `truncated` and `indeterminate` even if the cutoff occurs on the first difference. Do not log raw titles or payloads.
- Preserve the original comparison even if later evidence explains a difference. Stable ordering and identical inputs must produce identical reports.

## Trial layer (FR-003 through FR-006)

Check the distinct input and copy identities independently before and after collecting evidence. Require one complete expectation set, exact previous values and a one-to-one match between proposed and observed semantic changes. Changed source, aliases, wrong UID, duplicate fields, no actual change, missing target and additional change each veto the trial.

Require complete per-track packet evidence in original order. Compare payload, count, timestamps and duration with checked rational arithmetic. Do not silently round, infer missing times or interpret overflow as equality. Keep declared container duration separate. An unchanged payload cannot excuse an unrelated timeline change or vice versa.

Report a structural difference separately and tolerate it only when the supplied evidence proves inert top-level padding or the same resolved index targets. Unresolved offsets, ambiguous targets, changed internal padding, unaccounted opaque content and invalidated checksums remain vetoes. A clean metadata report is not this proof. No fallback to trusting a SeekHead pointer or a tool's successful exit.

## Release boundary

The first deliverable can report metadata differences without validating an edit. Until all required witnesses exist, a trial must remain unproven. No success value may be passed as authorization to a writer, worker or host plugin.
