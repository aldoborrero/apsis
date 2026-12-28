# Inventory-only contract

`apsis inspect --inventory-v1 [--] FILE` leaves plain `inspect` and `plan` unchanged. The experimental `--media-v1` is not an alias. This mode takes no library profile and emits no policy, operations, edit targets or proof of preservation.

## Capture limits

- Accept one regular, readable local file under the [CLI v1 path rules](../../../docs/cli-v1.md). Pin read-only access. Require one `matroska` document type in a complete finite header within the first 4,096 bytes. Do not treat this as Segment verification.
- Run trusted `mkvmerge --output-charset UTF-8 -J` then `ffprobe` for streams, format and chapters. Both must read the same pinned file from the beginning. Restrict ffprobe to local files and the Matroska family. No shell, external reports, payload extraction, retries or network protocols.
- Limit **each** child to 30 seconds, 8 MiB stdout and 64 KiB stderr inclusive. Drain both streams. On excess, timeout or cancellation, terminate and reap the child and discard its output. Never forward raw stderr. Require successful exit and complete valid metadata.
- Work bound: at most 65,536 track/stream candidate pairs per file. Check the product before enumeration, including arithmetic overflow. Accept 256 × 256 at this gate; reject 257 × 256 with `media_limit`. Never truncate the arrays. This bounds association work, not the number of Segment children in 008. The boundary is exercised with synthetic captures, not calibrated for every production library.

## Response

One UTF-8 JSON object and LF, following the CLI v1 envelope. Exit 0 means the observation succeeded, **not** that the associations are usable. Require `schema_version: 1`, `command: "inspect"`, `ok: true` and a `result` containing:

| Field | Meaning |
| --- | --- |
| `input`, `mode` | Canonical input path and `inventory_v1` |
| `inventory.source` | Device, inode, size and timestamps as decimal strings |
| `inventory.tracks`, `inventory.streams` | Ordered [rows and mappings](../data-model.md); UIDs are strings or null. Opaque metadata objects travel as JSON text to preserve large integers. |
| `inventory.mkvmerge`, `inventory.ffprobe` | Remaining root metadata as JSON text, excluding only the corresponding row arrays |
| `inventory.blockers` | Empty for complete associations; otherwise stable reason and location. A duplicate UID never overwrites a row. |
| `languages.by_uid`, `languages.blockers` | Evidence keyed only by usable UIDs plus reasons for unavailable associations. `ietf` retains the reported tag. `region` is the resolved declared region, not a title guess. `inferred_variant` is an uncertain title hint (`es-ES` or `es-419`), never declared coverage. `title_sources` identifies tools contributing title evidence. Conflicts preserve the raw values. |

Evidence is `consistent`, `uncertain` or `conflict`. A title-only variant is uncertain. A contradiction remains a conflict even when another signal agrees. Blockers take precedence over apparent certainty. Output contains private media metadata; do not copy it into general logs.

On failure return `ok: false`, the v1 error object and **no result**. Exit 2 for usage, 3 for input, 5 for `media_type`, `source_changed`, `media_unavailable`, `media_failed`, `media_timeout`, `media_cancelled`, `media_limit` or `media_metadata`. Missing support must not silently fall back to basic inspection.
