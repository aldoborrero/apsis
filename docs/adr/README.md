# Architecture decision records

Start here when a design question spans features. The [constitution](../../.specify/memory/constitution.md)
sets project principles. The [scheduler decisions](../design/rust-scheduler.md) remain
in force. Feature plans and experiments live under [specs](../../specs); an ADR
records why a choice applies beyond one plan. Check each record's front matter
for status. A proposal is not an accepted rule.

| Record | Consult when changing |
| --- | --- |
| [0001 — Retain a specialized native Matroska reader](0001-retain-a-specialized-native-matroska-reader.md) | Matroska inventory, physical metadata, EBML traversal or reader selection |

## Before and after planning

From the repository root in `nix develop`, use repository-relative paths. For
example, the following path from PR #9 matches 0001 even before it lands:

```sh
adr explain crates/engine/src/media/validation/ebml.rs
adr check crates/cli/src/media.rs crates/engine/src/media/validation/physical.rs
adr lint
```

Read the matching Markdown files. Compare the plan with the decision, alternatives
and reconsideration criteria. Include the relevant IDs in `plan.md` and explain
any conflict. These commands match paths and validate records; they do **not**
prove that code or a plan complies. No evaluator snapshot is configured.

Spec Kit's Claude integration registers `/speckit-adrkit-context`,
`/speckit-adrkit-check` and `/speckit-adrkit-draft`. The post-plan check is
optional. Pass the intended source paths, not just the plan path. For Pi or
another shell-based agent, use the commands above or the same adapter scripts:

```sh
scripts=.specify/extensions/adrkit/scripts
"$scripts/context.sh" crates/cli/src/media.rs
# With the current feature selected in .specify/feature.json:
"$scripts/check.sh" crates/cli/src/media.rs
```

If no feature is selected, set `SPECIFY_FEATURE_DIRECTORY=specs/<feature>`
for Spec Kit, or `ADRKIT_FEATURE_DIR=specs/<feature>` for just the adapter.
The directory must contain the actual `plan.md`. Context needs no plan.

## Record a decision

1. Search the index and existing research. Write a new record only for a
   consequential choice with plausible alternatives.
2. With a plan, run `.specify/extensions/adrkit/scripts/draft.sh 'Decision title'`.
   Without a plan, run `adr new 'Decision title' --status draft`. Both create a
   scaffold, not a summary of your research.
3. Write in English. Set accurate provenance, including `authoredBy: agent-drafted`
   for assisted drafts. Add narrow `affects` path matchers, alternatives, evidence,
   trade-offs and conditions for revisiting the decision. Link the record above.
4. Check a matching path and an unrelated path. Run `adr lint` and
   `nix build --no-link .#checks.x86_64-linux.adrkit`. Propose the record for
   human review. Do not mark a draft accepted on a maintainer's behalf.
5. Supersede an accepted decision with a linked record rather than rewriting its
   rationale. Follow the constitution's amendment procedure for principle changes.

## Tool provenance

The checked-in [Spec Kit adapter](../../.specify/extensions/adrkit) is the
[0.1.5 release](https://github.com/mbeacom/adrkit/releases/download/spec-kit-v0.1.5/adrkit.zip)
(SHA-256 `c6392238470d50ca75153606aea26905c776c339f7ec9da41395671a035e608f`),
registered with Specify CLI 0.16.5. Keep its license and notice. Review scripts,
hooks and generated skills on upgrades. The separate [CLI lockfile](../../nix/packages/adrkit/package-lock.json)
pins npm dependencies for Nix; no global npm install is required. The adapter honors
`ADRKIT_CLI` and otherwise prefers a local `node_modules/.bin/adr` over PATH.
