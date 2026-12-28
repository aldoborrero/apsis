# 008 engine and lab validation

From the repository root, enter `nix develop`. Prepare the locked engine dependencies before running the offline measurement harness. Run builds and measurements sequentially.

```sh
cargo build --locked --release -p apsis-engine -j4
cargo test --locked -p apsis-engine --test physical_reader
cargo test --locked -p apsis-engine -p apsis-cli --features apsis-engine/probe-exec
cargo fmt --all -- --check
nix build --no-link .#apsis-cli .#checks.x86_64-linux.engine-tests \
  .#checks.x86_64-linux.clippy .#checks.x86_64-linux.rustfmt
```

## Differential comparison

From the repository root on Linux, use Python 3.11+, Git, rustc with edition 2024 support, strace with `-P` filtering, procfs and a sparse-file-capable temporary filesystem. Strace must be able to trace its own child. Use only a trusted checkout. The harness compiles reference sources from a pinned Git object in a private directory and links a fourth driver against the current locked engine library. The driver requires `/proc/self/io` and `/proc/self/status`. It never invokes the Apsis CLI.

```sh
git cat-file -e 'e66544d2f4790b91624320c335f74debb7cbf87c^{commit}'
lab=specs/008-matroska-reader/lab
python3 -B "$lab/check.py"
out=$(mktemp -d)
python3 -B "$lab/measure.py" --trials 9 > "$out/paired.jsonl"
python3 -B "$lab/measure.py" --trials 21 --spread-only > "$out/spread.jsonl"
```

If the reference is absent in a shallow checkout, obtain the history of PR #9 before running. The harness never fetches code or media. It creates and removes its own sparse structural inputs, one at a time. Avoid running builds concurrently with timing trials. There is no global cache manipulation. Do not label eviction hints as confirmed cold disk reads.

`check.py` runs synthetic controls by default. To include the historical test corpus, provide only a directory containing the exact `fixtures/synthetic/` and `fixtures/upstream/` tree listed in [fixtures.sha256](lab/fixtures.sha256):

```sh
python3 -B "$lab/check.py" --corpus "$FIXTURE_ROOT"
```

The 15-file check hashes each file before comparing observations. Hashing the logical 4 GiB sparse sample takes time. Never use a production library as the corpus. `test7` is a damaged sample where readable outer headers are expected; metadata success is not a playback or integrity verdict.

`measure.py` writes one metadata row, followed by four rows per case: `reference` (pinned), `stream` (constant traversal state, split reads), `grouped` (same state and limits, grouped reads), `engine` (current bounded library, including budget and statistics accounting). Each row contains raw timing samples and medians as described in [data-model.md](data-model.md). Timing excludes strace and the lab counting hook; the engine's own accounting remains enabled. A wrong verdict, disagreement in physical evidence, changed requested byte count on valid in-budget cases or unexpected syscall count fails the run. Review timing thresholds separately against the [plan](plan.md).
