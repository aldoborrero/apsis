---
schemaVersion: 0.2.0
id: "0001"
title: Retain a specialized native Matroska reader
status: accepted
deciders: ["@aldoborrero"]
date: 2026-12-22
tags: [matroska, ebml, preservation]
scope: component
affects:
  - type: path
    pattern: crates/engine/src/media/**
  - type: path
    pattern: crates/cli/src/media.rs
  - type: path
    pattern: crates/engine/tests/*mkv*
provenance:
  authoredBy: agent-drafted
  sourceArtifact: run_9ee45ced4b51/compare/informe.md
  ratifiedBy: "@aldoborrero"
review:
  decidedAt: 2026-12-22T17:48:00Z
---

# ADR-0001: Retain a specialized native Matroska reader

## Context

An audio track with no legacy `Language` can have the same effective language
as one explicitly tagged `eng`. A player can use the effective value. A tool
proposing to edit that tag also needs to know what was written. A missing
field in a probe result alone cannot answer that question.

This records the 2026-12-21 comparison and the direction taken in
[PR #9](https://github.com/aldoborrero/apsis/pull/9), not a claim that the
reader has shipped on `main`.

## Decision

Keep a bounded Rust reader only for physical EBML evidence that external tools
cannot establish. This decision does not amend Principle II or authorize a
broader parser. Resolve any required constitutional amendment separately
before integrating the reader. Use `mkvmerge -J`
and `ffprobe` for complementary inventories, not as proof of physical absence.
Do not build a general demuxer. Keep physical presence, effective value,
unvisited input and fields not exposed by a tool distinct.

A successful probe or a `SeekHead` entry does not establish completeness.
Do not infer unique `Info` and `Tracks` from the first match. Unsupported
layouts, exhausted budgets and ambiguous evidence must not authorize an edit.

## Alternatives and evidence

At `ac75069`, four adapters ran against 15 fixtures (eight official, seven
synthetic) in three fresh-process rounds: 180 observations. The opening
counts below exclude two truncated inputs and one damaged input. They are
not correctness scores.

| Adapter | Opened | Why not use it as the sole physical reader? |
| --- | ---: | --- |
| `mkv-element` 0.4.0 | 11/12 | Reached late chapters but lost presence for common defaulted flags and failed the official live sample. |
| `webm-iterable` + `ebml-iterable` 0.7.1 | 10/12 | Distinguished omitted flags from explicit zero and one in the prefix, but missed chapters beyond 4 GiB in the sparse fixture. |
| `matroska` 0.30.1 | 10/12 | Returned effective values without all presence bits and failed both live samples. |
| `matroska-demuxer` 0.8.3 | 12/12 | Reported false for three default-true lacing flags and collapsed twelve absent optional flags to false. |

All four returned identical metadata for a 437-byte fixture and the same
file missing its final five bytes. That illustrates the difference between
metadata extraction and integrity validation. The comparison did **not**
benchmark the Apsis reader or establish that it handles every fixture.

## Consequences and reconsideration

We own parser correctness, resource budgets and I/O costs. In the later
50-file read-only pilot, four files hit the direct `Segment` child limit.
The limit counts more than clusters. Optimizations must still detect late
duplicates and distinguish incomplete inspection from a clean result.

Revisit replacement when a candidate or adapter can preserve these distinctions
under bounded reads. Compare explicit and omitted flags, language defaults,
late metadata, malformed and truncated inputs, and safe refusal on unsupported
layouts. Measure read counts and latency separately from correctness.

## References

- [Physical inspection at the reviewed revision](https://github.com/aldoborrero/apsis/blob/e66544d2f4790b91624320c335f74debb7cbf87c/crates/engine/src/media/validation/physical.rs)
- Evidence IDs: `run_9ee45ced4b51/compare` (matrix and traces), `run_223204d0fc75/pilot50b` (pilot). No private media is needed to read this record.
