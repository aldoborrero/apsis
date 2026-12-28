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

Retain the reference logical size ceiling of 1 TiB, other lists of 4,096, 256 tracks, 256 children per track and 4,096 bytes per text field. The header-byte budget is **not** a total file read limit. Product integration needs a separate bound across all nested reads and retained data, plus a cancellation mechanism. The lab records peak process RSS for comparison, not as proof of a hard allocator ceiling.
