# Physical evidence and measurements

## Evidence boundary

An observation binds one stable file identity to an ordered sequence of exact, nonzero segment-local UIDs and a map of track entries. Each entry keeps number, type, optional flags, name, legacy language, BCP47 language, the legacy zero-length indicator and text padding evidence. Match observations by identity, not order. Compare order as a separate property. The lab compares both the map and sequence; it does not emit a new inventory contract.

| Physical legacy field | Modern tag | Effective interpretation for a future projection |
| --- | --- | --- |
| Omitted | Absent | English default; not written |
| Zero-length element | Absent | English default; element present |
| Nonempty NUL padding only | Absent | Uninterpreted, not a zero-length element |
| `eng` | Absent | Explicit English |
| `eng` | `es-ES` | Modern tag takes precedence; preserve the conflicting legacy evidence |

A probe not exposing a field, or a parser not visiting it, never establishes physical omission. An unsupported structure yields no usable partial observation. The lab compares physical evidence. `crates/engine/tests/physical_reader.rs` separately checks effective precedence and full track-address matching. The address check does not attest to stream coverage, tags, order or payloads. The 007 output is unchanged.

## Measurement unit

One row per scenario and variant. `calls`, `bytes` and `jumps` come from an instrumented `View::peek` build for the historical variants and from `ReadStats` for the integrated reader (null on refusal); a jump crosses at least 256 logical 4 KiB pages between consecutive request starts. `pread64` is independently counted with strace on the uninstrumented binary, filtered to the fixture. The stale-source control performs no reads and is not traced. Counts say nothing about physical disk or network requests.

`warm` and `evict_hint` each contain `[wall_ns, process_cpu_ns, peak_kib, storage_bytes]` samples and their respective medians. The last field, added for the engine comparison, is the change in Linux `/proc/self/io` read_bytes across the timed operation. This is kernel accounting, not a physical disk trace. A cache eviction hint is not confirmation of a cold disk. Wall time covers the reader only. CPU includes process startup and formatting; it must not be subtracted from reader wall time. Peak is process `VmHWM` immediately after observation, not an allocation ceiling. The digest covers the diagnostic representation of the order and entries or refusal; it omits the changing test inode. Compare within a pinned toolchain only. Each timing run must agree with the counting run. Inputs are never decoded as movies.
