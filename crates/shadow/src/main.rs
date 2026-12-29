//! Static checks only. No source of trusted decisions or operational entry point.

use std::process::ExitCode;

use apsis_shadow::lower_hex;
use serde::Deserialize;
use sha2::{Digest, Sha256};

fn main() -> ExitCode {
    // Even a structurally consistent proposal cannot enable this binary.
    let _ = validate(None, b"", 0);
    ExitCode::FAILURE
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Scale {
    Pilot50,
    Pilot500,
    Catalogue,
}

// Supplied independently, never deserialized from a proposal. The decision pin
// covers the owner's reviewed purpose, environment, frame, thresholds, retention,
// abort and rollback terms. No other action (including writes) is representable.
struct ObservationGrant<'a> {
    reference: &'a str,
    operator: &'a str,
    stop_owner: &'a str,
    decision: &'a str,
    scale: Scale,
    ceiling: u32,
    starts_s: u64,
    expires_s: u64,
    revoked: bool,
    manifest_sha256: [u8; 32],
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
fn validate(grant: Option<&ObservationGrant<'_>>, bytes: &[u8], now_s: u64) -> bool {
    let Some(g) = grant else { return false };
    let cap = match g.scale {
        Scale::Pilot50 => 50,
        Scale::Pilot500 => 500,
        Scale::Catalogue => g.ceiling,
    };
    if g.revoked
        || !(g.starts_s..g.expires_s).contains(&now_s)
        || g.ceiling > cap
        || ![g.reference, g.operator, g.stop_owner]
            .into_iter()
            .all(|id| lower_hex(id, 32))
        || !lower_hex(g.decision, 64)
        || !bytes.trim_ascii_start().starts_with(b"{")
        || <[u8; 32]>::from(Sha256::digest(bytes)) != g.manifest_sha256
    {
        return false;
    }
    let Ok(m) = serde_json::from_slice::<Manifest>(bytes) else {
        return false;
    };
    let Some(remaining_ms) = (g.expires_s - now_s).checked_mul(1000) else {
        return false;
    };
    m.grant == g.reference
        && m.decision == g.decision
        && m.scale == g.scale
        && m.starts_s == g.starts_s
        && m.expires_s == g.expires_s
        && m.sample <= g.ceiling
        && m.valid()
        && m.budget.valid(m.sample, remaining_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ID: &str = "00000000000000000000000000000001";
    const PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn proposal() -> Value {
        let budget = json!({
            "entries": 4, "stats": 4, "files": 2, "concurrency": 1, "pulls": 1,
            "requests_per_s": 1, "bytes_per_s": 100, "logical_bytes": 200,
            "cpu_ms": 100, "rss_bytes": 1000, "descriptors": 4, "processes": 2,
            "child_output_bytes": 50, "stage_ms": 500, "run_ms": 2000,
            "queue_depth": 1, "queue_age_ms": 1000, "retries": 0, "grace_ms": 500,
            "owner": ID, "interval_ms": 100, "min_health_percent": 95, "max_latency_ms": 200
        });
        json!({
            "run": ID, "grant": ID, "decision": PIN, "scale": "pilot50",
            "starts_s": 10, "expires_s": 20, "scope": PIN, "seed": ID,
            "libraries": [{"id": "movies", "quotas": [1, 1]}], "sample": 2,
            "generation": PIN, "policy": PIN, "profile": PIN, "commit": "a".repeat(40),
            "closure": PIN, "tools": PIN, "schema": PIN, "mapping": PIN, "topology": PIN,
            "budget": budget
        })
    }

    fn fixture(bytes: &[u8]) -> ObservationGrant<'static> {
        ObservationGrant {
            reference: ID,
            operator: ID,
            stop_owner: ID,
            decision: PIN,
            scale: Scale::Pilot50,
            ceiling: 50,
            starts_s: 10,
            expires_s: 20,
            revoked: false,
            manifest_sha256: Sha256::digest(bytes).into(),
        }
    }

    #[test]
    fn requires_independent_current_exact_binding() {
        let bytes = proposal().to_string();
        let bytes = bytes.as_bytes();
        let mut grant = fixture(bytes);
        assert!(validate(Some(&grant), bytes, 10));
        assert!(!validate(None, bytes, 10));
        for now in [9, 18, 20] {
            assert!(!validate(Some(&grant), bytes, now));
        }
        grant.revoked = true;
        assert!(!validate(Some(&grant), bytes, 10));
        grant.revoked = false;
        grant.ceiling = 51;
        assert!(!validate(Some(&grant), bytes, 10));
        grant.ceiling = 50;
        grant.manifest_sha256[0] ^= 1;
        assert!(!validate(Some(&grant), bytes, 10));
    }

    #[test]
    fn even_pinned_invalid_proposals_fail() {
        for (path, value) in [
            ("/scale", json!("pilot500")),
            ("/policy", json!("")),
            ("/generation", Value::Null),
            ("/libraries/0/quotas", json!([u32::MAX, 3])),
            (
                "/libraries",
                json!([{"id":"tv","quotas":[1]}, {"id":"tv","quotas":[1]}]),
            ),
            ("/budget/concurrency", json!(2)),
            ("/budget/pulls", json!(0)),
            ("/budget/logical_bytes", json!(0)),
            ("/budget/retries", json!(u32::MAX)),
            ("/budget/run_ms", json!(u64::MAX)),
            ("/budget/min_health_percent", Value::Null),
        ] {
            let mut input = proposal();
            *input.pointer_mut(path).unwrap() = value;
            let bytes = serde_json::to_vec(&input).unwrap();
            assert!(!validate(Some(&fixture(&bytes)), &bytes, 10));
        }
    }
}
