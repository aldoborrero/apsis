# Physical observation contract and trial ceilings

These are experimental safety ceilings for the 008 lab, not production calibration. The input is one regular file, a read-only descriptor and its expected identity. No input names, child processes, mutations, index seeks or packet decoding belong in the reader.

## Outcomes

Success requires one finite document, exactly one Segment, one Info and one Tracks, at least one Cluster, unique positive track UIDs and numbers, supported field envelopes and unchanged source identity. Walk to the exact Segment end. Preserve the reference allowlist, checksum placement checks and maximum of two SeekHeads; do not infer coverage from their contents. An unknown size is unsupported. A readable envelope says nothing about damage inside opaque data.

On failure return **no tracks**, including when the file changed or a limit ran out after Tracks was found. New direct-child refusal names are `TotalLimit`, `ClusterLimit`, `MetadataLimit` and `HeaderByteLimit`. Decode within the remaining parent range and check budgets before spending them. Charge total work first, then header reads, then the appropriate category. An unknown layout inside the budget is not a resource refusal. Later product work must distinguish cancellation and short reads from a successful empty field.

## Limits

| Scope | Inclusive bound | Rationale |
| --- | ---: | --- |
| Direct Segment children | 65,536 | Caps total iterations, including tiny elements |
| Clusters | 64,000 | Allows long finite sequences; does not increase unrelated limits |
| Other direct children | 4,096 | Keep the old ceiling for metadata, including Void and CRC |
| Direct header bytes requested | 720,896 | Limits the aggregate cost of unusually wide headers independently of the count |
| Segment traversal state | One Tracks view, fixed singleton flags and counters, one 12-byte scratch area | Never store a row per cluster or allocate a payload-sized buffer |

Retain the reference logical size ceiling of 1 TiB, other lists of 4,096, 256 tracks, 256 children per track and 4,096 bytes per text field. The header-byte budget is **not** a total file read limit. The lab records peak process RSS for comparison, not as proof of a hard allocator ceiling.

## Engine budgets

In addition to the direct-child ceilings, the engine counts all non-Segment-child envelopes (including root and header) against 32,768 elements, all requested ranges against 2 MiB, and retained decoded text across the observation against 1 MiB. Charge before reading or copying. At most 256 records, their order and the bounded field lists are held alongside the text. These are input and retention bounds, not a byte-exact heap guarantee. The aggregate cutoffs deliberately reject pathological combinations of otherwise legal per-entry maxima. A limit is a refusal, never evidence of absence.

Check cooperative cancellation before reads, between elements and before returning. A caller can supply a deadline or cancellation flag; a blocked filesystem call cannot be preempted by this synchronous API. On a short range read, cancellation, source mismatch or budget exhaustion discard the entire observation. The caller owns the read-only descriptor and path checks; a file identity tuple is not a content hash or filesystem snapshot.
