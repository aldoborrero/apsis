# 008 research — read cost and safe traversal

## Decision

Keep the full direct-child walk. Prefer constant traversal state to materializing every child. Keep strict header grouping experimental: it helps warm scans but has not improved the dispersed, eviction-hinted workload. Do not select a production strategy on the basis of the number of calls alone.

This extends [ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md), not the earlier library shootout. A position from SeekHead is not proof of uniqueness. Reading a fixed 12-byte prefix can consume opaque payload bytes; instead, after reading the first ID byte, group the remaining ID and the mandatory first size byte. Retain the finite-size checks. No replacement reader, full demuxer, global cache drop or real-library run was needed.

## Method

2026-12-28, local x86_64 Linux 6.18 WSL2, temporary filesystem reported as `ext2/ext3`, rustc 1.98.0 `-O`. The [lab](quickstart.md) extracts the reader from `e66544d2f4790b91624320c335f74debb7cbf87c`, not the 007 CLI. It compiles the original reader modules and identity guard with reduced exchange types. A separate counting build instruments `View::peek`. An independent file-filtered syscall trace agreed with the logical counts on each traced fixture. Timings use neither tracing nor the counting hook.

Synthetic inputs share one logical length, with sparse payloads. Clusters start 64 bytes or 1 MiB apart, with the remaining space in a trailing Void. These are structural fixtures, not a playback test. The additional index and language controls run separately. No remote storage, network or production media was measured.

## Baseline before tuning

Seven trials per condition. With dense spacing, going from 16 to 256 clusters took 96 to 1,056 calls and 0.044 to 0.410 ms warm. At 256 clusters, spacing changed neither the 1,056 calls nor the 3,131 bytes requested. It changed large jumps from zero to 257 and the eviction-hinted median from 0.653 to 53.902 ms. This motivated [separate acceptance criteria](plan.md) for call counts, time and dispersed reads. It does not identify a production bottleneck by itself.

## Paired results

Seven trials per variant and geometry, rotating variant order. Values are medians, in milliseconds except counts and process peak KiB. CPU includes process startup; wall covers only observation. `hint` requests file-local page eviction; it is not guaranteed cold physical storage.

| Geometry | Variant | Calls | Requested bytes | Warm wall | Warm CPU | Peak KiB | Hint wall |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 256 dense clusters | Reference | 1,056 | 3,131 | 0.444 | 1.284 | 2,472 | 0.645 |
| | Streaming | 1,056 | 3,131 | 0.402 | 1.172 | 2,456 | 0.637 |
| | Grouped | 798 | 3,131 | 0.306 | 1.185 | 2,456 | 0.537 |
| 256 dispersed clusters | Reference | 1,056 | 3,131 | 0.433 | 1.243 | 2,468 | 45.475 |
| | Streaming | 1,056 | 3,131 | 0.419 | 1.222 | 2,456 | 46.708 |
| | Grouped | 798 | 3,131 | 0.324 | 1.123 | 2,456 | 50.762 |
| 4,096 direct children | Reference | 16,404 | 49,175 | 8.503 | 10.493 | 2,516 | 10.257 |
| | Streaming | 16,404 | 49,175 | 7.900 | 10.281 | 2,456 | 9.066 |
| | Grouped | 12,309 | 49,175 | 5.950 | 8.150 | 2,456 | 7.236 |

The grouped variant met the request and warm-time targets (24–25% fewer calls and 30% less warm time at 4,096 children). It still made 257 large jumps on the dispersed fixture. The 11.6% increase under the eviction hint triggered a follow-up with 21 isolated trials per variant: reference 40.022 ms, streaming 40.252 ms, grouped 42.989 ms (+7.4%). The warm medians were 0.457, 0.439 and 0.338 ms. Both hinted runs were slower for grouping; neither establishes causality or a remote speedup. The follow-up does not erase the first result.

## Initial lab correctness and remaining work

- Both candidates accepted the valid 4,097-child case rejected by the old global cap. Both rejected late duplicate Tracks and Info even after the old cutoff, unsupported size encodings, truncated boundaries and mismatched identities.
- Checked one below, exactly at and one above each of the four new direct-child budgets. The streaming state retains one Tracks view, not a growing list. This does not certify total memory across nested parsing.
- All 15 historical fixture hashes matched. Both candidates agreed with the original on ordered physical evidence or refusal: 11 observations and four refusals (two live/unknown-size and two truncated). Damaged `test7` still yields outer metadata; the damage is not disproved.
- The initial lab did not test aggregate nested work, retained text, cancellation or the effective projection. These are exercised separately in the engine tests.

## Integrated engine comparison — 2026-12-28

Base `2da76ee`, same reference `e66544d`, Linux 6.18 WSL2 x86_64, local sparse fixtures on the filesystem reported as `ext2/ext3`. The four-way run used rustc 1.100.1 in the Nix development shell. Compare variants **within** this run, not absolute times against the older toolchain. Each variant processed the same fixture in rotating order, nine times per condition. A separate 21-round comparison repeated the 1 MiB spacing. `storage_bytes` is Linux process I/O accounting, not a disk or network trace.

### Isolating spacing

Each row below has 256 clusters, 1,056 logical requests, 1,056 traced file reads and 3,131 requested bytes in the integrated engine. Warm storage-byte medians were zero. Times are medians in milliseconds.

| Header spacing | Warm wall | Warm process CPU | Hint wall | Hint storage bytes | Large jumps |
| --- | ---: | ---: | ---: | ---: | ---: |
| 64 B | 0.396 | 1.278 | 0.810 | 20,480 | 0 |
| 4 KiB | 0.383 | 1.121 | 1.072 | 1,052,672 | 1 |
| 64 KiB | 0.430 | 1.145 | 36.219 | 1,052,672 | 1 |
| 1 MiB | 0.379 | 1.122 | 37.706 | 1,052,672 | 257 |

Moving from 4 KiB to 64 KiB spacing increased hinted wall time roughly 34-fold without increasing requested or accounted bytes. The old 1 MiB jump counter alone misses this change. Locality matters even below its threshold. These sparse-file tests do not distinguish kernel readahead, host caching, device latency or filesystem effects; they cannot predict remote behavior.

### Choice of traversal

| Variant | 4,096 children: calls | Warm wall (ms) | Warm peak KiB | 1 MiB hint wall (ms), 9 rounds | 1 MiB hint wall (ms), 21 rounds |
| --- | ---: | ---: | ---: | ---: | ---: |
| Reference | 16,404 | 6.239 | 2,448 | 38.464 | 36.394 |
| Streaming lab | 16,404 | 5.900 | 2,388 | 36.293 | 37.946 |
| Grouped lab | 12,309 | 4.383 | 2,388 | 39.025 | 37.685 |
| Integrated engine | 16,404 | 6.002 | 2,492 | 37.706 | 37.858 |

All four requested 49,175 bytes at 4,096 children. Grouping met the warm target, but did not resolve dispersed reads under the eviction hint. The earlier 11.6% regression was not reproduced at that magnitude. Retain the split-read streaming implementation for bounded work and correctness, **not** as a general speedup. It accepts 4,097 direct children without allocating a row per cluster. No automatic inventory scan, cache or abbreviated verification is enabled.

The linked engine matched physical evidence or refusal on all 15 hash-checked fixtures and the synthetic comparison cases, with only the documented budget changes relative to the reference. Engine integration tests additionally cover nested count, requested bytes, retained text, cancellation, descriptor stability, language precedence and address matching. The full command sequence is in [quickstart.md](quickstart.md).
