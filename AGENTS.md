# Architecture decisions

Before proposing a design or changing an architectural boundary, read
[the constitution](.specify/memory/constitution.md) and the [ADR index](docs/adr/README.md).
From the repository root, run `adr check <repo-relative paths>` inside `nix develop`.
Include planned paths even if the files do not exist yet. If the CLI is unavailable,
read the matching records directly; a missing tool does not mean no decisions apply.

Read the full records, not just their titles. Cite relevant IDs in the plan.
Distinguish accepted constraints from proposals and historical alternatives.
Reuse existing research unless new evidence or an explicit request warrants revisiting it.
Flag conflicts before implementing. Draft changes in English and leave ratification to
maintainers. A new ADR does not amend the constitution.
