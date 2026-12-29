# 009 validation guide

## Review now

From `nix develop` at the repository root:

```sh
export SPECIFY_FEATURE_DIRECTORY=specs/009-media-preservation
.specify/scripts/bash/check-prerequisites.sh --json --require-tasks --include-tasks
.specify/extensions/adrkit/scripts/check.sh crates/engine/src/media/preservation.rs crates/engine/src/media/reader.rs
```

Expect ADR-0001 to apply. Review the [contract](contracts/comparison.md) manually: the hook identifies decisions by path, not semantic compliance.

## After implementation

Use synthetic in-memory observations and disposable generated fixtures only. Do not run external encoders, create edited library copies or access production.

```sh
cargo test --locked -p apsis-engine --test media_preservation
cargo test --locked -p apsis-engine --test preservation_trial
cargo test --locked -p apsis-engine --lib --test media_inventory --test media_languages --test physical_reader
cargo fmt --all -- --check
cargo clippy --locked -p apsis-engine --all-targets -- -D warnings
nix build --no-link --cores 4 -j1 --builders '' --no-update-lock-file .#checks.x86_64-linux.engine-tests .#checks.x86_64-linux.clippy
```

| Control | Required observation |
| --- | --- |
| Equal metadata; different input paths | No observed difference, both identities and gaps retained |
| Same count, one UID replaced | Removal and addition, never a match by position |
| Missing UID, duplicate identity or blocked input | Indeterminate, no invented correspondence |
| One lost commentary track, flag, chapter or font | Correct subject and change for each individual loss |
| Below, at and above each comparison limit | Inclusive limits; overruns disclosed, never clean |
| Exact title change on wrong UID; omitted requested change | Veto both, even if all packets match |
| 14 identical packets and 256 → 300 ms declared duration | Zero packet changes; separate +44 ms container delta and veto |
| Missing last packet, reordered packets, altered time base or timestamp overflow | Detect real differences; equivalent rational times compare equal, missing or overflowed proof vetoes |
| Verified top-level padding or valid relocated index vs stale index | Only proven structural differences can be tolerated; a simultaneous track loss always vetoes |
| Missing content witness or cancellation | No preservation verdict, no modification to either input |

Record the tested revision, commands and redacted results outside disposable worktrees. Never record private media paths or raw content in shared logs.
