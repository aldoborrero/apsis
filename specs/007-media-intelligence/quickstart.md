# 007 validation guide

These are acceptance steps for the future implementation, not evidence that the feature is present. Use the implementation checkout on Linux in `nix develop`, with no production credentials, live services or media mounts.

## Check the design now

```sh
export SPECIFY_FEATURE_DIRECTORY=specs/007-media-intelligence
.specify/scripts/bash/check-prerequisites.sh --json --require-tasks --include-tasks
.specify/extensions/adrkit/scripts/check.sh crates/engine/src/media/inventory.rs crates/cli/src/media.rs
```

Expect the plan and tasks to resolve and ADR-0001 to govern both paths. This checks applicability, not semantic compliance.

## Exercise the implementation when available

```sh
cargo test --locked -p apsis-engine --test media_inventory
cargo test --locked -p apsis-engine --test media_languages
cargo test --locked -p apsis-cli
nix build --no-link .#apsis-cli .#checks.x86_64-linux.clippy .#checks.x86_64-linux.rustfmt
```

Use a new private temporary directory for the following commands. Only generated files belong there.

```sh
pkg=$(nix build --no-link --print-out-paths .#apsis-cli)
work=$(mktemp -d)
ffmpeg -nostdin -v error -f lavfi -i sine=duration=1 -c:a flac \
  -metadata:s:a:0 language=spa -metadata:s:a:0 title=Castellano "$work/example.mkv"
sha256sum "$work/example.mkv" > "$work/before"
PATH= "$pkg/bin/apsis" inspect --inventory-v1 -- "$work/example.mkv" > "$work/result.json"
sha256sum -c "$work/before"
```

Expect one audio row, an attributed Castilian hint, no inferred declaration, and no policy or operation. Verify actual authored tags before interpreting a generated sample: muxers can add defaults. Use controlled probe pairs for the exact [seven cases](data-model.md), all original-audio conflicts and the two extreme UIDs.

## Negative controls

- Swap row order, share one candidate across two tracks, duplicate a UID and remove a stream. Compare against hand-authored expected mappings; no speculative pairing or row loss.
- Use fake tools on private fixtures to replace the input path, mutate the file, return malformed metadata, saturate stderr and overrun each byte limit by one. Test the exact limit and one below it too. Confirm one error without a partial result, child residue or raw diagnostics.
- Exercise the candidate bound at 65,535, 65,536 and above; check the arithmetic guard separately. Run legacy CLI cases without `mkvmerge` available. Compare the input digest and directory listing before and after each run, excluding harness outputs.

Keep the revision, commands and redacted results outside the worktree. No external pilot is part of acceptance.
