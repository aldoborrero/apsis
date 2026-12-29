# Research: reuse and gaps

Static review only. Apsis `d5c40a9` includes [012](../012-unmanic-migration/spec.md). Its [example](../../crates/engine/examples/unmanic_sim.rs) checks request identity, comparable answers, conflict precedence, partition totals and readiness on compiled fixtures. The [simulation contract](../012-unmanic-migration/contracts/simulation.md) is not an exporter, deployed plugin, census, source of measured agreement or authorization. Retain the accounting, not the callback integration. An independent snapshot can disagree simply because it observed a different file generation.

## Existing boundaries

| Evidence | Decision and rejected shortcut |
| --- | --- |
| [005](../005-control-protocol/spec.md), [006](../006-web-console/spec.md), [operations](../../docs/apsis-operations.md) | No console, pause key, mark-done, ignore marker, retry intent or progress subscription. Production KV encodes paths reversibly. A read-only console credential would still reveal unrelated state. |
| [NATS](../../crates/common/src/nats.rs), [control](../../crates/common/src/control.rs) | `ensure_topology` provisions job resources; `worker-local` consumes `APSIS_JOBS`. Do not reuse bootstrap, connection defaults, `jobs.transcode.>`, `jobs.result`, `transcode_state`, `apsis.control.*` or `apsis.progress.>`. A subject prefix alone cannot constrain management APIs. A local queue would defer the critical ACL and replay tests. |
| [007](../007-media-intelligence/spec.md), [008](../008-matroska-reader/spec.md), [CLI capture](../../crates/cli/src/media.rs) | Preserve string UIDs, unmatched rows, declared vs inferred language, effective vs written values and budget failures. Reuse bounded descriptor inspection, not arbitrary path CLI invocation or logging raw JSON. Verify confinement, link count, child isolation and stage counters separately. |
| [ADR-0001](../../docs/adr/0001-retain-a-specialized-native-matroska-reader.md) | Accepted. Keep the narrow physical reader; probes do not prove absence or uniqueness. Four historical pilot cases hit a Segment child cap, not necessarily a cluster cap. Record the exact limit and cost; do not raise it, extrapolate throughput or treat prior access as permission. |
| [009](../009-media-preservation/spec.md), [010](../010-media-policy/contracts/advice.md), [011](../011-normalization/spec.md) | Reuse policy selection and sourced advice. Noop is neither preservation proof nor a writer skip decision. No packet comparison, copy, normalization or convergence trial here. Future copies need independent preservation review. |
| [012 rollback conditions](../012-unmanic-migration/quickstart.md) | Keep writer fencing and restoration outside observation. Stop the observer on contention; never pause the incumbent to make a measurement look better. |

## Homelab review prerequisite (different repository)

At local homelab revision `19d95a586e9489bd94eacf0de255e9aeae24e3f7`, `nix/hosts/lxc-apsis/system-configuration.nix` and `docs/hosts/rhea-lxcs.md` describe **a definition**, not evidence of deployment: system-manager on rhea CT 2007, distinct from Unmanic CT 2004. The pilot enables coordinator and root worker, `replace_original = true`, VAAPI with CPU fallback, privileged container guidance, test bind and shared fleet CT 5000 credentials. This is a writer even if the test library happens to be empty. Neither disabling replacement alone nor removing the GPU removes publication capability.

Before any activation require a separate homelab change review covering both files, package pin and evaluated service closure, host container definition, effective mount/device rules, network and broker policy, secret provisioning, restart targets and rollback generation. Replace rather than layer over the pilot: no old unit, timer, environment file, shared account, writer binary entry point or fallback enabled on boot, restart or rollback. The safe rollback is **off**, not the previous writer generation. Verify [isolation evidence](contracts/isolation.md) under a later grant. Do not edit or inspect live systems as part of this design.

## Remaining evidence

Actual mount semantics, immutable source availability, accounting precision, baseline compatibility, sustainable rates and permission behavior of the pinned client/server remain unverified. Missing safety or cost enforcement blocks admission; missing comparison evidence lowers coverage. No architecture proposal here supersedes the constitution or ratifies a new ADR.
