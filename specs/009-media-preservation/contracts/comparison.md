# Internal comparison contract

This design introduces no CLI switch, executable operation or externally supplied evidence format. All inputs are local observations from trusted, bounded collection paths. Hand-built examples are limited to tests.

## Metadata layer (FR-001, FR-002, FR-005)

- Construct a manifest without dropping blocked or unpaired observations. Compare two explicitly paired snapshots. Do not equate differing source tuples with content drift or identical tuples with preservation.
- Revalidate UID, kind and address consistency. Compare orders of common uniquely identified tracks independently of additions/removals. An anonymous row on the opposite side prevents inferring a removal by absence. Do not pair auxiliary streams by index.
- Compare raw fields including presence, protected roles, dispositions, regional tags, subtitle flags, attachments, chapters and unknown fields. Ignore only the tools' input path fields (`mkvmerge.file_name`, `ffprobe.format.filename`), not attachment names or similarly named nested fields.
- Inclusive ceilings per pair: 64 nested path components, 100,000 visited nodes, 1,024 reported differences and 256 KiB combined retained paths and diagnostics. Check before descending, allocating or appending. Reserve a fixed out-of-band reason for exhaustion; set `truncated` and `indeterminate` even if the cutoff occurs on the first difference. Do not log raw titles or payloads.
- Preserve the original comparison even if later evidence explains a difference. Stable ordering and identical inputs must produce identical reports.

## Trial layer (FR-003 through FR-006)

Check the distinct input and copy identities independently before and after collecting evidence. Require one complete expectation set, exact previous values and a one-to-one match between proposed and observed semantic changes. Changed source, aliases, wrong UID, duplicate fields, no actual change, missing target and additional change each veto the trial.

Require complete per-track packet evidence in original order. Compare payload, count, timestamps and duration with checked rational arithmetic. Do not silently round, infer missing times or interpret overflow as equality. Keep declared container duration separate. An unchanged payload cannot excuse an unrelated timeline change or vice versa.

Report a structural difference separately and tolerate it only when the supplied evidence proves inert top-level padding or the same resolved index targets. Unresolved offsets, ambiguous targets, changed internal padding, unaccounted opaque content and invalidated checksums remain vetoes. A clean metadata report is not this proof. No fallback to trusting a SeekHead pointer or a tool's successful exit.

## Release boundary

The first deliverable can report metadata differences without validating an edit. Until all required witnesses exist, a trial must remain unproven. No success value may be passed as authorization to a writer, worker or host plugin.

## Implemented metadata accounting

`preservation::compare` borrows both inventories. A manifest always retains the inventory (including blocked and anonymous rows), not a serialized claim of completeness. Non-JSON differences address whole rows, selectors or ordered sections in this immutable pair. `NoObservedDifference` never discharges any of the five manifest gaps.

The ceilings above are inclusive. Preflight charges each input node once: both roots per source, each track, stream, ambiguous candidate, existing blocker and nested JSON value (including skipped paths). A row is its own metadata root. Count path components below a root. Only then build indexes and compare checked subtrees. Retention charges each repeated UTF-8 field name, eight bytes per array index and each diagnostic string; typed fixed-size records and borrowed input values are not copied as text. The first cutoff is out of band.

## Supported trial evidence

`preservation::trial::assess` (Unix) accepts two caller-pinned read-only files, their inventories, local packet observations and one exact expectation list. As in 008 the caller owns locality, read-only access and acquisition. This is not a validator for externally submitted data. The caller must bracket collection of each inventory and packet set with descriptor identity checks; the evaluator checks both identities at entry and exit, and 008 checks each physical read separately. No source tuple is a content fingerprint.

- A request identifies one `mkvmerge.properties` track field: name, legacy language, IETF language or forced flag. Match both typed metadata values and physical declarations on the same UID. A missing value is distinct from an empty string. Only existing, unpadded, in-place payload differences with unchanged envelopes can currently be proven; absent/present transitions, changed sizes and extra probe projections veto. `requested` contains indices into the unchanged metadata differences, not permissions.
- Each packet set must name its source and every UID exactly once. Require contiguous ordinals, nonempty payload bytes, independent count, first PTS and maximum end, PTS/DTS and positive duration on a positive rational base. Compare ticks by checked cross multiplication; refuse overflow. Container duration uses integer nanoseconds or exact decimal seconds (up to nine decimal places); concurrent observations must agree. The historical regression has `duration_delta_ns = 44_000_000` and three zero changed-packet counts.
- The 008 walk optionally records the ranges of direct Segment Void elements, supported track payloads and SeekPosition values. Resolve each SeekID/position against the unique observed Info or Tracks offset, never by following it. Reject duplicate or unsupported references, Cues and checksums covering potentially changed bytes. Padding cannot move an opaque Cluster. Compare all remaining bytes in bounded positional chunks, including internal padding, headers, clusters and unnamed opaque content. A difference in this complement vetoes the trial even when every supplied packet agrees.
- Conservative lab limits, not production calibration: 16 MiB per file, 100,000 packet rows and 16 MiB packet payload across the pair, 256 lanes per side and at most 1,024 requests. The existing physical reader ceilings still apply. Unsupported data, cancellation and missing evidence never become a positive finding. No packet collector, media command or write capability is part of this API.
