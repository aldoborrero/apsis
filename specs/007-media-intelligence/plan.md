# Implementation Plan: Read-only media inventory

**Branch**: `docs/media-specs` (design only) | **Date**: 2026-12-23 | **Spec**: [007](spec.md)

**Input**: [Read-only inventory and language evidence](spec.md), based on `main` at `3a3e97e` and the experimental tree at `e66544d`.

## Summary

Give curators a complete account of what two metadata tools reported for one stable input. Keep unmatched rows visible and regional guesses distinct from declarations. Start with a pure inventory and a bounded CLI observation; add language evidence before exposing the new mode. Do not copy the prototype's planner or physical Segment traversal.

## Technical Context

- **Language/version**: Rust 2024, workspace rust-version 1.87; use the repository's pinned development shell. A successful pinned build does not prove MSRV compatibility.
- **Dependencies**: existing JSON and process libraries, trusted `mkvmerge -J` and `ffprobe` executables. No linked demuxer. Keep tool execution out of `apsis-engine`.
- **Storage/platform**: one local, regular Matroska input on Linux with procfs. No database, queue, sidecar or durable identifier. The pure engine must remain buildable without process support.
- **Scale and limits**: one observation per invocation; no census. At most two sequential probes with the [existing per-child limits](../../docs/cli-v1.md). Reject excessive matching work before allocating a candidate matrix; see [contract](contracts/inventory.md). Record counts, not raw tool diagnostics, on refusal.
- **Tests**: offline engine tests, CLI contract tests with synthetic captures and a generated media sample, packaged smoke check with an empty PATH. No GPU, deployed services, external media or live Unmanic.

## Constitution Check

| Principle | Before design and after contract review |
| --- | --- |
| I — Recoverability | No policy or live state is introduced. Captures apply to one invocation only. |
| II — Reuse | Use existing probes and bounded runner. The only format-specific CLI check is a bounded Matroska header discriminator; no new general parser. Document why probe family labels cannot distinguish WebM. Any broader reader belongs to 008 and its governance review. |
| III — Single decision | No `FilePlan`, second planner, ranking or execution. Legacy inspection and planning keep their existing paths. |
| IV — Library safety | Read-only descriptors, source rechecks, no fallback after failure. Inventory completeness is relative to the tools; no preservation verdict. |
| V — Bounded scope | Fixed observation contract only, no plugin host, configuration changes or UI. |

[ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md) is accepted for evidence the tools cannot establish. Neither a missing tool field nor an effective default proves physical absence. Do not introduce the experimental reader's 4,096-child cap in this stage. No constitutional amendment is proposed by this plan.

## Project Structure

### Documentation

[Research](research.md) records the extraction boundary. [Data model](data-model.md) defines identity and evidence. [Contract](contracts/inventory.md) defines draft wire semantics. [Quickstart](quickstart.md) defines acceptance checks. [Tasks](tasks.md) orders implementation.

### Source code

| Area | Responsibility |
| --- | --- |
| `crates/engine/src/media/{mod,model,inventory,languages}.rs` | Pure parsing, associations and evidence. Export through `crates/engine/src/lib.rs`. |
| `crates/cli/src/{input,main,media,probe}.rs` | Opt-in dispatch, pinned input, bounded children, stable errors and one response. |
| `crates/engine/tests/`, `crates/cli/tests/` | Synthetic oracles, negative cases and legacy regressions. |
| `nix/devshell.nix`, `nix/packages/apsis-cli/default.nix` | Trusted runtime tools and installed-binary test. No new daemon dependency. |

## Complexity Tracking

Do not replay entire commits. Extract the smallest coherent modules from PR #9 using [the source map](research.md). Review the proposed inventory-only spelling before committing a public interface. If preserving the full prototype interface is required, defer public exposure rather than returning dummy advice. Integrate and validate each phase sequentially in a separate implementation worktree.
