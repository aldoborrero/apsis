# Synthetic lab validation

From the repository root on Linux with procfs and anonymous temporary file support:

```sh
nix develop --cores 4 -j1 --builders '' --no-update-lock-file
export CARGO_BUILD_JOBS=4
cargo test --locked -p apsis-engine --lib normalization:: -- --ignored --test-threads=1 --nocapture
cargo test --locked -p apsis-engine
cargo fmt --all -- --check
cargo clippy --locked -p apsis-engine --all-targets -- -D warnings
```

Only the first Cargo command opts into the lab. Expect two independent successes, refusal before editing on uncertain authority, cancellation and timeout without surviving work, vetoes on incomplete preservation or convergence, and retry exclusion during simulated owner loss. Do not supply files. A busy fence or missing tools is not a pass. No output can be recovered or promoted.
