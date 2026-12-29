# Observation v1 — not a transcode job

The only broker work message on `shadow.v1.inspect` is closed UTF-8 JSON, at most 1024 bytes. Illustrative synthetic shape:

```json
{"kind":"inspect_v1","run":"00000000000000000000000000000001","case":"00000000000000000000000000000002","manifest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","epoch":1}
```

Run and case are opaque 128-bit lower-case hex IDs; manifest is the 64-hex digest of the pinned run manifest; epoch is a positive bounded 32-bit admission generation. Reject duplicate or unknown fields, wrong version, invalid sizes, extra headers carrying user data, stale epoch, unscheduled IDs and mismatched pins. No path, URL, title, source bytes, executable, operation, backend, destination, policy override, `FilePlan`, `Job`, control or result subject. Never deserialize by trying a second protocol. Broker message deduplication is an optimization, not the accounting boundary.

## Local exchange and ownership

1. A single fenced coordinator validates all profiles and grants, freezes the schedule and records pending cases before publishing. Publish confirmation is required; reconcile ambiguous publication from the ledger. Only one outstanding inspection initially, pull batch one, no prefetch. No publisher without an active grant.
2. A co-located reader presents the validated message and delivery identity on a private bounded Unix socket. Coordinator checks peer, ledger, limits and generation before issuing a unique attempt token and a read-only descriptor via descriptor passing. No path resolution from message data. Already finalized cases receive `settled` without an open. Ambiguous ownership stops admission.
3. Reader collects only 007/008 evidence. Local response binds run, case, epoch and token to either bounded validated inventory plus physical evidence, or a closed failure code, with stage counters. Preserve missing fields, conflicts and string UIDs. Keep raw tool output and any title-bearing evidence in memory only. Cap frame sizes before allocation; reject partial, stale or oversized frames. Neither reader nor child chooses policy or computes advice.
4. Coordinator rechecks identity and lease, applies [010](../../010-media-policy/contracts/advice.md) once per accepted evidence generation, projects closed codes, and conditionally finalizes the case. Return `settled` only after durable confirmation, `retry` only within remaining budget, otherwise stop. Reader ACKs only settled deliveries; no ACK on uncertain commit. Never send advice back to the reader. A recommendation named `transcode` is a report enum only.

## Fault protocol

Use finite `AckWait` with progress strictly before half the interval while both peers are healthy, within a hard attempt deadline. Stop children and invalidate token on missed heartbeat, socket loss or lease uncertainty. Delayed NAK with bounded backoff for transient errors; no infinite progress renewal. Before accepting redelivery fence the old token and verify prior children gone. On last permitted failure persist a terminal abstention and sanitized dead-letter entry in coordinator KV, alert and settle. Reconcile pending ledger entries against deadlines even if delivery stops at MaxDeliver; quarantine missing/invalid envelopes by opaque receipt and reason only, never republish raw bytes. Unknown protocol or forged scope is a safety stop. For a known retired epoch only, confirm the prior owner is fenced and record the outstanding case's redispatch obligation durably before settling the obsolete delivery without inspection. A lost receipt repeats this reconciliation, not the read. No dependency on production advisories.

On cancel the local supervisor closes admission and pulls, fences epoch, terminates the whole child group, escalates at the approved grace, verifies reaping and retains reconciled counts. Failure to prove termination locks out resume. No 005 intent. See [state transitions](../data-model.md).
