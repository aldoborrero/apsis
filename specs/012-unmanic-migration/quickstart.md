# Synthetic rehearsal only

In `nix develop --no-update-lock-file --cores 4 -j 1 --builders ''`, run:

```sh
cargo test --locked -j 4 -p apsis-engine --example unmanic_sim
cargo run --locked -j 4 -p apsis-engine --example unmanic_sim
```

Expect five libraries, both callbacks, all six categories and undetermined readiness. Compare the sum of each partition with the unique schedule. The last fixture simulates interruption; its missing attempt is not a timeout. No input files or plugin installation are needed.

## Future decision record, not instructions to execute

Stop on loss, ambiguous ownership, stale evidence, unexplained discrepancy, missing rollback proof or breached limits. Require a defined population and approved coverage and error limits, independent loss review including 011 gaps, a named rollback owner and a rehearsed restore before considering a separately authorized pilot. No owner is assigned here.

For any future transfer, the owner would freeze admission, drain and reconcile in-flight work, fence the former writer and verify zero writers including retries before granting one exclusive lease and verifying exactly one writer before resumption. Never rely on a queue pause alone. On rollback stop admission, drain or quarantine pending work, fence the candidate and verify zero writers; the owner would reconcile outputs against verified backups, restore the previous policy and writer exclusively, verify integrity and sole ownership before resuming. If any verification fails remain stopped. No step is run by this example.
