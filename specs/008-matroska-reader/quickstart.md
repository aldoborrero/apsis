# 008 lab validation

From the repository root on Linux, use Python 3.11+, Git, rustc with edition 2024 support, strace with `-P` filtering, procfs and a sparse-file-capable temporary filesystem. Strace must be able to trace its own child. Use only a trusted checkout. The harness compiles reader source from a pinned Git object in a private temporary directory. It does not install the reader in Apsis.

```sh
git cat-file -e 'e66544d2f4790b91624320c335f74debb7cbf87c^{commit}'
lab=specs/008-matroska-reader/lab
python3 -B "$lab/check.py"
python3 -B "$lab/measure.py" > /tmp/apsis-008-paired.jsonl
python3 -B "$lab/measure.py" --trials 21 --spread-only > /tmp/apsis-008-spread.jsonl
```

If the reference is absent in a shallow checkout, obtain the history of PR #9 before running. The harness never fetches code or media. It creates and removes its own sparse structural inputs, one at a time. Avoid running builds concurrently with timing trials. There is no global cache manipulation. Do not label eviction hints as confirmed cold disk reads.

`check.py` runs synthetic controls by default. To include the historical test corpus, provide only a directory containing the exact `fixtures/synthetic/` and `fixtures/upstream/` tree listed in [fixtures.sha256](lab/fixtures.sha256):

```sh
python3 -B "$lab/check.py" --corpus "$FIXTURE_ROOT"
```

The 15-file check hashes each file before comparing observations. Hashing the logical 4 GiB sparse sample takes time. Never use a production library as the corpus. `test7` is a damaged sample where readable outer headers are expected; metadata success is not a playback or integrity verdict.

`measure.py` writes one metadata row, followed by three rows per case: `reference` (pinned), `stream` (constant traversal state, split reads), `grouped` (same state and limits, grouped reads). Each row contains raw timing samples and medians as described in [data-model.md](data-model.md). Timing excludes tracing and instrumentation. A wrong verdict, disagreement in physical evidence, changed requested byte count on valid in-budget cases or unexpected syscall count fails the run. Review timing thresholds separately against the [plan](plan.md).
