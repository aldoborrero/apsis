//! Pure admission checks over independent evidence. No host or broker access.

use crate::{
    broker::{Binding, Operation, Request},
    lower_hex,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scale {
    Pilot50,
    Pilot500,
    Catalogue,
}

// Supplied independently, never deserialized from a proposal. The decision pin
// covers the owner's reviewed purpose, environment, frame, thresholds, retention,
// abort and rollback terms. No other action (including writes) is representable.
#[derive(Clone, PartialEq, Eq)]
pub struct ObservationGrant<'a> {
    pub reference: &'a str,
    pub operator: &'a str,
    pub stop_owner: &'a str,
    pub decision: &'a str,
    pub scale: Scale,
    pub ceiling: u32,
    pub starts_s: u64,
    pub expires_s: u64,
    pub revoked: bool,
    pub manifest_sha256: [u8; 32],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    run: String,
    grant: String,
    decision: String,
    scale: Scale,
    starts_s: u64,
    expires_s: u64,
    scope: String,
    seed: String,
    libraries: Vec<Library>,
    sample: u32,
    generation: String,
    policy: String,
    profile: String,
    commit: String,
    closure: String,
    tools: String,
    schema: String,
    mapping: String,
    topology: String,
    baseline: Option<String>,
    budget: Budget,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    id: String,
    // Ordered size strata within this library.
    quotas: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    entries: u32,
    stats: u32,
    files: u32,
    concurrency: u32,
    pulls: u32,
    requests_per_s: u32,
    bytes_per_s: u64,
    logical_bytes: u64,
    cpu_ms: u64,
    rss_bytes: u64,
    descriptors: u32,
    processes: u32,
    child_output_bytes: u64,
    stage_ms: u64,
    run_ms: u64,
    queue_depth: u32,
    queue_age_ms: u64,
    retries: u32,
    grace_ms: u64,
    owner: String,
    interval_ms: u64,
    min_health_percent: u32,
    max_latency_ms: u64,
}

impl Budget {
    fn valid(&self, sample: u32, remaining_ms: u64) -> bool {
        self.concurrency == 1
            && self.pulls == 1
            && self.files == sample
            && self.entries >= sample
            && self.stats >= sample
            && self.requests_per_s > 0
            && self.bytes_per_s > 0
            && self.logical_bytes > 0
            && self.cpu_ms > 0
            && self.rss_bytes > 0
            && self.descriptors > 0
            && self.processes > 0
            && self.child_output_bytes > 0
            && self.stage_ms > 0
            && self.stage_ms <= self.run_ms
            && self.queue_depth > 0
            && self.queue_age_ms > 0
            && self
                .retries
                .checked_add(1)
                .and_then(|n| n.checked_mul(sample))
                .is_some()
            && self.grace_ms > 0
            && self
                .run_ms
                .checked_add(self.grace_ms)
                .is_some_and(|n| n <= remaining_ms)
            && lower_hex(&self.owner, 32)
            && (1..=self.run_ms).contains(&self.interval_ms)
            && (1..=100).contains(&self.min_health_percent)
            && self.max_latency_ms > 0
    }
}

impl Manifest {
    fn valid(&self) -> bool {
        if !lower_hex(&self.run, 32)
            || !lower_hex(&self.seed, 32)
            || !lower_hex(&self.commit, 40)
            || ![
                &self.scope,
                &self.generation,
                &self.policy,
                &self.profile,
                &self.closure,
                &self.tools,
                &self.schema,
                &self.mapping,
                &self.topology,
            ]
            .into_iter()
            .all(|pin| lower_hex(pin, 64))
            || self
                .baseline
                .as_ref()
                .is_some_and(|pin| !lower_hex(pin, 64))
        {
            return false;
        }
        let mut total = 0_u32;
        for (i, library) in self.libraries.iter().enumerate() {
            if !matches!(
                library.id.as_str(),
                "movies" | "tv" | "documentaries" | "kids" | "anime"
            ) || self.libraries[..i]
                .iter()
                .any(|prior| prior.id == library.id)
                || library.quotas.is_empty()
                || library.quotas.contains(&0)
            {
                return false;
            }
            let Some(sum) = library
                .quotas
                .iter()
                .copied()
                .try_fold(total, u32::checked_add)
            else {
                return false;
            };
            total = sum;
        }
        total > 0 && total == self.sample
    }
}

// Compare exact reviewed bytes, not a reserialized or self-declared digest.
#[must_use]
pub fn validate(grant: Option<&ObservationGrant<'_>>, bytes: &[u8], now_s: u64) -> bool {
    checked_manifest(grant, bytes, now_s).is_some()
}

fn checked_manifest(
    grant: Option<&ObservationGrant<'_>>,
    bytes: &[u8],
    now_s: u64,
) -> Option<Manifest> {
    let g = grant?;
    let cap = match g.scale {
        Scale::Pilot50 => 50,
        Scale::Pilot500 => 500,
        Scale::Catalogue => g.ceiling,
    };
    if bytes.len() > 64 * 1024
        || g.revoked
        || !(g.starts_s..g.expires_s).contains(&now_s)
        || g.ceiling > cap
        || ![g.reference, g.operator, g.stop_owner]
            .into_iter()
            .all(|id| lower_hex(id, 32))
        || !lower_hex(g.decision, 64)
        || !bytes.trim_ascii_start().starts_with(b"{")
        || <[u8; 32]>::from(Sha256::digest(bytes)) != g.manifest_sha256
    {
        return None;
    }
    let m = serde_json::from_slice::<Manifest>(bytes).ok()?;
    let remaining_ms = (g.expires_s - now_s).checked_mul(1000)?;
    (m.grant == g.reference
        && m.decision == g.decision
        && m.scale == g.scale
        && m.starts_s == g.starts_s
        && m.expires_s == g.expires_s
        && m.sample <= g.ceiling
        && m.valid()
        && m.budget.valid(m.sample, remaining_ms))
    .then_some(m)
}

// Positive evidence only. No defaults or deserialization from the manifest.
macro_rules! safeguards {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Check { $($name),+ }
        pub const REQUIRED: &[Check] = &[$(Check::$name),+];
    };
}

safeguards! {
    UserMappedUnprivilegedContainer, ApprovedRootsAndFilesystem, ServiceNamespaceVerified,
    RecursiveReadOnly, PrivateNoPropagation, NoWritableAliases, NoNestedOverrides,
    FilesystemReadOnly, NoAtime, NoRemount, DistinctNonRootUsers, NoWriteGroups,
    NoCapabilities, NoPrivilegeEscalation, NoHostSockets, NoInheritedDescriptors,
    ReadOnlySystem, BoundedPrivateMemory, NoPersistentOutput, NoCoresOrSwap,
    NoGpuOrRenderNodes, NoDeviceCreation, NoHardwareRuntimeOrEncoder,
    PinnedCpuToolsOnly, ChildSandbox, ChildInputDescriptorOnly, ChildPipesBounded,
    ChildNoNetwork, ChildNoExternalReferences, ChildNoSiblings, ChildNoCredentials,
    BrokerOnlyEgress, AuthenticatedLocalPeers, NoAmbientCredentials,
    WriterAbsentIncludingBootAndRollback, IndependentSupervisor, GroupReapingVerified,
    NoCancellationOrLockout, ExclusiveOwner, PriorOwnerAbsent, FrameAndLedgerVerified, BudgetHistoryIntact,
    LimitsEnforced, HealthAndDriftMonitored, ProvisionerIdentityVerified,
    PinnedTlsServerAndAccount, NoDiscoveryOrFallback, NoBridgesOrDefaultUser,
    ExpiringDistinctRoleSecrets, NoAdminOrResponseGrants, EncryptedQuotaBoundStorage,
    ExactResourcesAndRetention, IndependentEffectiveAclReview, NoOutstandingPull,
}

/// Supplied by an independent supervisor, never inferred from an empty cache.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Fresh,
    Interrupted { previous_epoch: u32 },
    Locked,
}

/// Independent permission for this role's bounded broker mutations only.
/// Never authorizes host, media, evidence, provisioning or administration writes.
#[derive(Clone, PartialEq, Eq)]
pub struct RuntimeGrant<'a> {
    pub reference: &'a str,
    pub manifest_sha256: [u8; 32],
    pub role: crate::broker::Role,
    pub starts_s: u64,
    pub expires_s: u64,
    pub revoked: bool,
}

/// Trusted adapter inputs, not a way to acquire or authenticate attestations.
/// Topology covers reviewed mounts, units, broker identity, policy and resources.
#[derive(Clone)]
pub struct Evidence<'a> {
    /// Strictly increasing supervisor attestation number within the session.
    pub serial: u64,
    pub writes: Option<RuntimeGrant<'a>>,
    pub manifest: &'a [u8],
    pub grant: Option<ObservationGrant<'a>>,
    pub now_s: u64,
    pub observed_s: u64,
    pub epoch: u32,
    pub start: Start,
    pub checks: Vec<Check>,
    pub topology: &'a str,
    pub approved_mount_ids: Vec<u64>,
    pub mount_ids: Vec<u64>,
    pub broker: Binding<'a>,
    /// From the fenced ledger and consumer, not from the untrusted envelope.
    pub scheduled_case: Option<&'a str>,
    pub delivery: Option<crate::broker::Delivery>,
}

/// Deliberately non-cloneable. Any uncertainty consumes the active session.
/// A durable stop record and process-group enforcement belong to the supervisor.
pub struct Gate<'a> {
    active: Option<Session<'a>>,
}

struct Session<'a> {
    serial: u64,
    writes: RuntimeGrant<'a>,
    grant: ObservationGrant<'a>,
    broker: Binding<'a>,
    mounts: Vec<u64>,
    start: Start,
    epoch: u32,
    last_s: u64,
}

impl Evidence<'_> {
    #[cfg(target_os = "linux")]
    pub(crate) fn limits(&self) -> Option<(String, u64, u64, u64)> {
        let manifest = self.verify()?;
        let b = manifest.budget;
        Some((manifest.run, b.run_ms, b.stage_ms, b.grace_ms))
    }

    fn verify(&self) -> Option<Manifest> {
        let manifest = checked_manifest(self.grant.as_ref(), self.manifest, self.now_s)?;
        let writes = self.writes.as_ref()?;
        if self.serial == 0
            || writes.revoked
            || !lower_hex(writes.reference, 32)
            || writes.reference == manifest.grant
            || writes.role != self.broker.role
            || writes.manifest_sha256 != self.grant.as_ref()?.manifest_sha256
            || !(writes.starts_s..writes.expires_s).contains(&self.now_s)
        {
            return None;
        }
        let epoch_ok = match self.start {
            Start::Fresh => self.epoch == 1,
            Start::Interrupted { previous_epoch } => {
                previous_epoch != 0 && previous_epoch.checked_add(1) == Some(self.epoch)
            }
            Start::Locked => false,
        };
        let mut checks = self.checks.clone();
        checks.sort_unstable();
        let mut mounts = self.mount_ids.clone();
        mounts.sort_unstable();
        mounts.dedup();
        (epoch_ok
            && self.observed_s == self.now_s
            && checks == REQUIRED
            && manifest.topology == self.topology
            && self.mount_ids == self.approved_mount_ids
            && mounts.len() == manifest.libraries.len()
            && mounts.len() == self.mount_ids.len()
            && !mounts.contains(&0)
            && self.broker.valid(&manifest.run, self.now_s))
        .then_some(manifest)
    }
}

impl Session<'_> {
    fn current(&self, e: &Evidence<'_>) -> bool {
        e.serial > self.serial
            && e.writes.as_ref() == Some(&self.writes)
            && e.grant.as_ref() == Some(&self.grant)
            && e.broker == self.broker
            && e.mount_ids == self.mounts
            && e.start == self.start
            && e.epoch == self.epoch
            && e.now_s >= self.last_s
    }
}

impl<'a> Gate<'a> {
    #[cfg(target_os = "linux")]
    pub(crate) fn current(&self, e: &Evidence<'_>) -> bool {
        self.active
            .as_ref()
            .is_some_and(|session| session.current(e))
    }

    #[must_use]
    pub fn start(input: Option<&Evidence<'a>>) -> Option<Self> {
        let e = input?;
        e.verify()?;
        Some(Self {
            active: Some(Session {
                serial: e.serial,
                writes: e.writes.clone()?,
                grant: e.grant.clone()?,
                broker: e.broker.clone(),
                mounts: e.mount_ids.clone(),
                start: e.start,
                epoch: e.epoch,
                last_s: e.now_s,
            }),
        })
    }

    pub fn stop(&mut self) {
        self.active = None;
    }

    /// Recheck before every operation, including reconnect. No implicit retry.
    #[must_use]
    pub fn prepare(&mut self, input: Option<&Evidence<'_>>, op: Operation<'_>) -> Option<Request> {
        let mut session = self.active.take()?;
        let e = input?;
        let manifest = e.verify()?;
        if !session.current(e) {
            return None;
        }
        let digest = format!("{:x}", Sha256::digest(e.manifest));
        let request = session.broker.prepare(
            &manifest.run,
            &digest,
            session.epoch,
            e.scheduled_case,
            e.delivery,
            op,
        )?;
        session.serial = e.serial;
        session.last_s = e.now_s;
        self.active = Some(session);
        Some(request)
    }
}
