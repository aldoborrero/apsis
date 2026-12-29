# Isolation and denial contract v1

Required evidence for a future review, not configuration to apply. Fail closed if any check is unavailable. Neither a service flag nor a successful connection proves isolation.

## Host and process boundary

- Require host attestation of an unprivileged user-mapped CT, approved source identity and recursively read-only, private binds with no writable aliases, nested overrides or propagation. Require no-atime or equivalent protection against read-induced source metadata changes. No guest remount capability. Verify from the service namespace before discovery, pulls and every restart: expected mount IDs, roots and filesystem, mount flags and read-only filesystem status, no alternate access. Reject missing binds (including an empty underlying directory), unknown filesystems or unverifiable semantics. Monitor drift and revalidate on each open. Never probe writes against real media.
- Separate non-root service users, no media write group, capabilities, privilege escalation, host sockets or inherited descriptors. Read-only system, bounded private transient memory for working state, no persistent output directory, cores or swap of sensitive buffers. Deny GPU devices including render nodes, device creation, hardware runtimes and encoder execution. Only allow pinned CPU inventory tools in a sandbox with the opened input, bounded pipes, no network, external references, sibling access or credential inheritance. Coordinator and reader egress limited to the dedicated broker; private local IPC authenticated by peer identity. No connection to CT 2004.
- Verify effective units and reboot behavior against the [homelab delta](../research.md). A separate supervisor stops the service group on failed checks, resource loss or cancellation. Require evidence that no writer can start, not simply that none is currently busy.

## Broker boundary

Use a dedicated shadow JetStream deployment and account, pinned authenticated TLS endpoint and server identity, separate expiring credentials per role, no default user, fallback URL, discovery outside the allowlist, account imports/exports, gateways, mirrors, leaf links or routes to fleet. Separate encrypted storage and quotas. Reject shared secrets even if names differ. Provision out of band; no administrative credentials in CT 2007. Verify account identity, effective grants, resource configuration and revision against independent provisioner attestation before admission and on reconnect. Disconnect on change.

One active run per isolation domain. Provision `SH_OBS_V1` (exact subject `shadow.v1.inspect`, work queue, file-backed, discard new), one explicit-ack filtered pull durable `SH_READ_V1`, and private KV `SH_RUN_V1` for coordinator checkpoints. Bound payload, bytes, age, replicas as approved, pending, batch, waiting pulls, delivery count and KV history. Retention must exceed the approved resume horizon; expiry or eviction invalidates resume. Never silently recreate missing state.

| Principal | Only allowed access |
| --- | --- |
| Provisioner | Offline shadow-only resource and grant lifecycle; absent at runtime. |
| Coordinator | Publish exact inspect subject with publish acknowledgement. Read and conditional-write only its run prefix in `SH_RUN_V1`; receive only its unique reply prefix. No pulls or job ACKs. |
| Reader | Request next only for `SH_OBS_V1/SH_READ_V1`, receive only its unique delivery inbox, publish lease progress and explicit ACK/NAK only to this consumer's delivery reply scope. No KV, job publishing or decision access. |
| Reviewer | Sanitized offline report only; no broker credentials. |

Translate this table to a reviewed allowlist for pinned versions. Include only required JetStream API subjects (e.g. `$JS.API.CONSUMER.MSG.NEXT.SH_OBS_V1.SH_READ_V1`), exact scoped ACK pattern, and disjoint unguessable inbox prefixes. No blanket `$JS.>`, `$KV.>`, `_INBOX.>`, service response grant or unrestricted subscribe. If a KV client needs broad direct reads, use a dedicated per-run bucket and narrowly scoped get API instead of cross-run rights. Bind without create/update. Protocol permissions cannot validate ACK verbs or enforce CAS; test client behavior and reconcile missing work independently. Never weaken grants to satisfy client discovery.

## Required synthetic denial matrix

Use only disposable fixtures and a **mock production** account, never production credentials or resources. First prove each allowed action and sentinel visibility for the rightful owner. Then test both directions for every identity at cold start, after client and broker restart, after credential revocation/rotation and on forced lease expiry/redelivery:

1. Attempt publish, subscribe (including wildcard), request/reply, inbox spoof, job/result, control, progress, durable bind/pull/ack, KV get/watch/put/delete, stream or consumer create/update/purge, account/system introspection and bridge creation outside scope. Include every production surface in [research](../research.md), peer-role and prior-run resources.
2. Require server permission rejection or verified account isolation with **zero** delivery, acknowledgement, mutation or state disclosure. Inspect independent sentinel state and permission events; timeout alone is not proof. Verify no duplicate side effects on the permitted path. Reject stale tokens, endpoint substitution, missing grants and broadened ACLs before reads.
3. Cross with synthetic writable submount, alias, missing root, privileged restart, exposed device and old writer unit. On disposable fake roots only, separately authorized write/rename/unlink/remount attempts must fail. Any unexpected success stops the suite and blocks promotion.
