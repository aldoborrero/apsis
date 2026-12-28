# 007 data model

| Entity | Identity and relationships | Constraints |
| --- | --- | --- |
| Observation | Device, inode, byte length, modification and change times in nanoseconds | All captures share this tuple. Not a hash or a durable media key. |
| Inventory | One observation, ordered track and stream lists, other root metadata and blockers | Keep unmatched, auxiliary and unknown rows. Never drop a row to make a join succeed. |
| Track | Original row position, tool-local ID, optional segment-local UID, kind and raw metadata | UID is a nonzero unsigned 64-bit integer rendered as a decimal string. Reject a rounded, fractional or noncanonical identifier as identity evidence. |
| Stream | Original row position, optional global index, kind and raw metadata | A global index is not an array position or a Matroska UID. Repeated indices are not unique. |
| Association | One track and zero or more candidate streams | `unique`, `missing`, `ambiguous` or `conflict`. Only a unique association may contribute stream facts to a track. |
| Language evidence | One row per uniquely identified audio or subtitle UID | Original declarations, probe value, separate title hints, flags, inferred variant, state and reasons. Absence, null, false and unknown remain distinct. |
| Blocker | Stable reason, subject row or field, UID when usable | Duplicate or absent identities remain in the inventory, never overwrite a keyed result. |

## Association rules

1. Compare compatible, known track kinds and codecs, then corroborating attributes such as channels, tags and dispositions when available. Similar titles, equal local numbers or order alone cannot resolve a pair.
2. Require exactly one compatible counterpart in **both** directions over the full candidate set. Never assign by elimination after a greedy match. Preserve ambiguous candidates and contradictory facts with their source row.
3. Keep unrelated auxiliary rows even if the tools model them differently. A missing required audio, video or subtitle match blocks a complete association, not the entire observation. Attachments and cover art must not be used to resolve primary video.

## Observation lifecycle

`open → validate → capture → correlate → report`. Any failed capture, malformed root, overrun or changed identity terminates with an error and no result. A successful report may contain structural blockers. A conflict on an otherwise identified track requires review, not a preferred winner. Neither status is an execution instruction.

## Regional evidence matrix

| Input | Reported declaration | Interpretation |
| --- | --- | --- |
| `spa`, `es-ES` | `es-ES` | Castilian declared |
| `spa`, `es-419` | `es-419` | Latin American Spanish declared |
| `spa`, `es-MX` | `es-MX` | Mexican Spanish declared, not an `es-419` declaration |
| `spa` alone | No region | Spanish, variant unknown |
| `spa`, title “Castellano” | No region | Probable Castilian; cite the title |
| `spa`, title “Latino” | No region | Probable Latin American Spanish; cite the title |
| `es-ES`, title “Latino” | Preserve `es-ES` | Conflict; retain both sources, no selected variant |

The declaration column describes what a tool reported, not proof of the physical bytes. Preserve explicit original flags and titles independently; a missing flag is not a negative claim. Do not select or remove any audio track.
