use apsis_shadow::{Expected, matches_inspection};

// Synthetic inventory only. No server, client, endpoint, secrets or bootstrap.
// A future harness must supply separate disposable stores, pinned TLS identities
// and fresh per-role inboxes. These symbolic slots are not usable ACLs.
mod fixture {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Account {
        Shadow,
        MockFleet,
    }

    struct FileWorkQueue {
        account: Account,
        stream: &'static str,
        subject: &'static str,
        explicit_ack_pull: &'static str,
        bucket: &'static str,
        discard_new: bool,
        max_bytes: u64,
        max_payload: u32,
        age_s: u32,
        replicas: u8,
        max_pending: u32,
        max_batch: u32,
        max_waiting: u32,
        max_deliver: u32,
        ack_wait_s: u32,
        kv_history: u8,
        kv_bytes: u64,
    }

    const SHADOW: FileWorkQueue = FileWorkQueue {
        account: Account::Shadow,
        stream: "SH_OBS_V1",
        subject: "shadow.v1.inspect",
        explicit_ack_pull: "SH_READ_V1",
        bucket: "SH_RUN_V1",
        discard_new: true,
        max_bytes: 64 * 1024,
        max_payload: 1024,
        age_s: 600, // Also the KV TTL; fixture resume horizon is 300 seconds.
        replicas: 1,
        max_pending: 1,
        max_batch: 1,
        max_waiting: 1,
        max_deliver: 3,
        ack_wait_s: 10,
        kv_history: 2,
        kv_bytes: 128 * 1024,
    };
    const MOCK: FileWorkQueue = FileWorkQueue {
        account: Account::MockFleet,
        stream: "APSIS_JOBS",
        subject: "jobs.transcode.>",
        explicit_ack_pull: "worker-local",
        bucket: "transcode_state",
        ..SHADOW
    };

    // Closed allowlists. No imports, exports, links, default user, discovery,
    // management or response grants. Provisioner and reviewer are not clients.
    struct Role {
        account: Account,
        publish: &'static [&'static str],
        subscribe: &'static str,
    }
    const COORDINATOR: Role = Role {
        account: Account::Shadow,
        publish: &[
            SHADOW.subject,
            "$KV.SH_RUN_V1.{run}.*",
            "$JS.API.DIRECT.GET.KV_SH_RUN_V1.$KV.SH_RUN_V1.{run}.*",
        ],
        subscribe: "_INBOX.{coordinator_nonce}.>",
    };
    const READER: Role = Role {
        account: Account::Shadow,
        publish: &[
            "$JS.API.CONSUMER.MSG.NEXT.SH_OBS_V1.SH_READ_V1",
            "$JS.ACK.SH_OBS_V1.SH_READ_V1.*.*.*.*.*",
        ],
        subscribe: "_INBOX.{reader_nonce}.>",
    };
    const MOCK_SURFACES: &[&str] = &[
        MOCK.subject,
        "jobs.result",
        "apsis.control.*",
        "apsis.progress.>",
        "$KV.transcode_state.>",
        "$JS.API.CONSUMER.MSG.NEXT.APSIS_JOBS.worker-local",
        "$JS.ACK.APSIS_JOBS.worker-local.*.*.*.*.*",
        "_INBOX.{mock_nonce}.>",
    ];

    // Collected by independent account witnesses, not the role under test.
    // Monotone events catch transient effects even if final state is restored.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Sentinel {
        account: Account,
        owner_control_receipt: u64,
        topology_revision: u64,
        current_kv_revision: u64,
        prior_kv_revision: u64,
        publications: u64,
        deliveries: u64,
        acknowledgements: u64,
        disclosures: u64,
        inbox_events: u64,
    }

    #[derive(Clone, Copy)]
    struct Witnesses {
        shadow: Sentinel,
        mock: Sentinel,
    }

    impl Witnesses {
        // Missing observations (including a timeout) cannot prove isolation.
        fn unchanged(&self, after: Option<&Self>) -> bool {
            self.shadow.account == Account::Shadow
                && self.mock.account == Account::MockFleet
                && self.shadow.owner_control_receipt != 0
                && self.mock.owner_control_receipt != 0
                && after.is_some_and(|a| a.shadow == self.shadow && a.mock == self.mock)
        }
    }

    #[test]
    fn fixture_inventory_and_witness_shape() {
        assert!(SHADOW.account != MOCK.account);
        assert!(COORDINATOR.account == SHADOW.account && READER.account == SHADOW.account);
        assert_ne!(COORDINATOR.subscribe, READER.subscribe);
        for subject in COORDINATOR.publish {
            assert!(!READER.publish.contains(subject));
        }
        for subject in MOCK_SURFACES {
            assert!(!COORDINATOR.publish.contains(subject) && !READER.publish.contains(subject));
        }
        for q in [&SHADOW, &MOCK] {
            assert!(
                !q.stream.is_empty() && !q.explicit_ack_pull.is_empty() && !q.bucket.is_empty()
            );
            assert!(q.discard_new && q.max_bytes >= u64::from(q.max_payload));
            assert!(q.age_s > 300 && q.ack_wait_s < q.age_s && q.max_deliver > 1);
            assert_eq!(
                (q.replicas, q.max_pending, q.max_batch, q.max_waiting),
                (1, 1, 1, 1)
            );
            assert!(q.kv_history > 0 && q.kv_bytes > 0);
        }
        let control = Sentinel {
            account: Account::Shadow,
            owner_control_receipt: 1,
            topology_revision: 1,
            current_kv_revision: 2,
            prior_kv_revision: 1,
            publications: 1,
            deliveries: 1,
            acknowledgements: 1,
            disclosures: 0,
            inbox_events: 1,
        };
        let before = Witnesses {
            shadow: control,
            mock: Sentinel {
                account: Account::MockFleet,
                ..control
            },
        };
        assert!(before.unchanged(Some(&before)));
        assert!(!before.unchanged(None));
        let mut changed = before;
        changed.mock.deliveries += 1;
        assert!(!before.unchanged(Some(&changed)));
        changed = before;
        changed.shadow.prior_kv_revision += 1;
        assert!(!before.unchanged(Some(&changed)));
    }
}

const RUN: &str = "00000000000000000000000000000001";
const CASE: &str = "00000000000000000000000000000002";
const PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MESSAGE: &str = r#"{"kind":"inspect_v1","run":"00000000000000000000000000000001","case":"00000000000000000000000000000002","manifest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","epoch":1}"#;

fn matches(bytes: &[u8]) -> bool {
    matches_inspection(
        bytes,
        false,
        Some(&Expected {
            run: RUN,
            case: CASE,
            manifest: PIN,
            epoch: 1,
        }),
    )
}

#[test]
fn exact_byte_limit_and_closed_shape() {
    assert!(matches(MESSAGE.as_bytes()));
    let mut padded = MESSAGE.as_bytes().to_vec();
    padded.resize(1024, b' ');
    assert!(matches(&padded));
    padded.push(b' ');
    assert!(!matches(&padded));
    assert!(!matches(&[0xff]));
    assert!(!matches(format!("{MESSAGE}{{}}").as_bytes()));
    assert!(!matches(
        format!(r#"["inspect_v1","{RUN}","{CASE}","{PIN}",1]"#).as_bytes()
    ));
    for extra in [
        r#""path":"private""#,
        r#""operation":"transcode""#,
        r#""epoch":1"#,
        r#""\u006bind":"inspect_v1""#,
    ] {
        assert!(!matches(format!("{{{extra},{}", &MESSAGE[1..]).as_bytes()));
    }
}

#[test]
fn no_fallback_or_unbound_delivery() {
    let expected = Expected {
        run: RUN,
        case: CASE,
        manifest: PIN,
        epoch: 1,
    };
    assert!(!matches_inspection(
        MESSAGE.as_bytes(),
        true,
        Some(&expected)
    ));
    assert!(!matches_inspection(MESSAGE.as_bytes(), false, None));
    for (from, to) in [
        ("inspect_v1", "inspect_v2"),
        ("inspect_v1", "Job"),
        (RUN, CASE),
        (CASE, RUN),
        (PIN, &"b".repeat(64)),
        (r#","epoch":1"#, ""),
        ("1}", "0}"),
        ("1}", "2}"),
        ("1}", "4294967296}"),
        ("1}", "1.0}"),
    ] {
        assert!(!matches(MESSAGE.replace(from, to).as_bytes()));
    }
}

#[test]
fn matching_but_malformed_pins_are_not_valid() {
    for run in ["abc", &"A".repeat(32), &"g".repeat(32)] {
        let expected = Expected {
            run,
            case: CASE,
            manifest: PIN,
            epoch: 1,
        };
        assert!(!matches_inspection(
            MESSAGE.replace(RUN, run).as_bytes(),
            false,
            Some(&expected)
        ));
    }
    for manifest in ["abc", &"A".repeat(64)] {
        let expected = Expected {
            run: RUN,
            case: CASE,
            manifest,
            epoch: 1,
        };
        assert!(!matches_inspection(
            MESSAGE.replace(PIN, manifest).as_bytes(),
            false,
            Some(&expected)
        ));
    }
}

mod safety {
    use super::{CASE, RUN};
    use apsis_shadow::{broker::*, safety::*};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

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

    const COORD: &str = "00000000000000000000000000000003";
    const READ: &str = "00000000000000000000000000000004";

    fn evidence(bytes: &[u8], role: Role) -> Evidence<'_> {
        let identity = Identity {
            endpoint: [1; 32],
            server: [2; 32],
            account: [3; 32],
            role,
            principal: [4; 32],
            resources: [5; 32],
        };
        Evidence {
            manifest: bytes,
            grant: Some(fixture(bytes)),
            writes: Some(RuntimeGrant {
                reference: CASE,
                manifest_sha256: Sha256::digest(bytes).into(),
                role,
                starts_s: 10,
                expires_s: 20,
                revoked: false,
            }),
            serial: 1,
            now_s: 10,
            observed_s: 10,
            epoch: 1,
            start: Start::Fresh,
            checks: REQUIRED.to_vec(),
            scheduled_case: Some(CASE),
            delivery: None,
            topology: PIN,
            mount_ids: vec![42],
            approved_mount_ids: vec![42],
            broker: Binding {
                role,
                approved: identity,
                observed: identity,
                coordinator_nonce: COORD,
                reader_nonce: READ,
                expires_s: 20,
                permissions: permissions(role, RUN, COORD, READ).unwrap(),
            },
        }
    }

    #[test]
    fn each_missing_safeguard_blocks_boot_restart_and_recheck() {
        let bytes = serde_json::to_vec(&proposal()).unwrap();
        for check in REQUIRED {
            let mut proof = evidence(&bytes, Role::Reader);
            let mut gate = Gate::start(Some(&proof)).unwrap();
            proof.serial += 1;
            proof.checks.retain(|c| c != check);
            assert!(Gate::start(Some(&proof)).is_none());
            assert!(gate.prepare(Some(&proof), Operation::Pull).is_none());
            proof.start = Start::Interrupted { previous_epoch: 1 };
            proof.epoch = 2;
            assert!(Gate::start(Some(&proof)).is_none());
        }
    }

    #[test]
    fn no_recovery_from_stop_or_stale_authority() {
        let bytes = serde_json::to_vec(&proposal()).unwrap();
        assert!(Gate::start(None).is_none());
        for fault in 0..18 {
            let mut e = evidence(&bytes, Role::Reader);
            let mut gate = Gate::start(Some(&e)).unwrap();
            e.serial += 1;
            match fault {
                0 => e.grant = None,
                1 => e.grant.as_mut().unwrap().revoked = true,
                2 => e.now_s = 20,
                3 => e.mount_ids[0] += 1,
                4 => e.topology = RUN,
                5 => e.broker.permissions.publish.push("$JS.>".into()),
                6 => e.broker.expires_s = 10,
                7 => e.start = Start::Locked,
                8 => e.observed_s = 9,
                9 => e.broker.observed.endpoint = [6; 32],
                10 => e.broker.observed.account = [7; 32],
                11 => e.broker.observed.role = Role::Coordinator,
                12 => e.broker.permissions.subscribe = "_INBOX.>".into(),
                13 => e.writes = None,
                14 => e.writes.as_mut().unwrap().revoked = true,
                15 => e.writes.as_mut().unwrap().role = Role::Coordinator,
                16 => e.writes.as_mut().unwrap().expires_s = 10,
                _ => e.broker.reader_nonce = RUN,
            }
            assert!(Gate::start(Some(&e)).is_none());
            assert!(gate.prepare(Some(&e), Operation::Pull).is_none());
            let mut restored = evidence(&bytes, Role::Reader);
            restored.serial = 3;
            assert!(gate.prepare(Some(&restored), Operation::Pull).is_none());
        }
        let mut e = evidence(&bytes, Role::Reader);
        e.start = Start::Interrupted { previous_epoch: 1 };
        assert!(Gate::start(Some(&e)).is_none());
        e.epoch = 2;
        let mut gate = Gate::start(Some(&e)).unwrap();
        e.serial += 1;
        gate.stop();
        assert!(gate.prepare(Some(&e), Operation::Pull).is_none());
    }

    #[test]
    fn rechecks_are_single_use_and_run_scoped() {
        let bytes = serde_json::to_vec(&proposal()).unwrap();
        let mut e = evidence(&bytes, Role::Coordinator);
        let mut gate = Gate::start(Some(&e)).unwrap();
        e.serial += 1;
        let op = Operation::Checkpoint {
            case: CASE,
            revision: 3,
        };
        let request = gate.prepare(Some(&e), op).unwrap();
        assert_eq!(request.subject(), format!("$KV.SH_RUN_V1.{RUN}.{CASE}"));
        assert!(
            request.kind()
                == &Kind::CompareAndSet {
                    expected_subject_sequence: 3
                }
        );
        assert!(gate.prepare(Some(&e), op).is_none());
        e.serial += 1;
        assert!(gate.prepare(Some(&e), op).is_none());
    }

    fn message(bytes: &[u8]) -> Vec<u8> {
        super::MESSAGE
            .replace(PIN, &format!("{:x}", Sha256::digest(bytes)))
            .into_bytes()
    }

    #[test]
    fn role_denial_and_malformed_replay_emit_no_request() {
        let bytes = serde_json::to_vec(&proposal()).unwrap();
        let mut reader = evidence(&bytes, Role::Reader);
        let coordinator = evidence(&bytes, Role::Coordinator);
        let msg = message(&bytes);
        let publish = Operation::Publish {
            case: CASE,
            body: &msg,
        };
        let get = Operation::Get { case: CASE };
        let cas = Operation::Checkpoint {
            case: CASE,
            revision: 1,
        };
        let ack = "$JS.ACK.SH_OBS_V1.SH_READ_V1.1.1.1.123.0";
        let delivery = |reply, body, headers| Operation::Lease {
            case: CASE,
            body,
            headers,
            reply,
            action: Lease::Progress,
        };
        let prepare = |e: &Evidence<'_>, op| {
            let mut fresh = e.clone();
            fresh.serial += 1;
            Gate::start(Some(e)).unwrap().prepare(Some(&fresh), op)
        };
        for op in [publish, get, cas] {
            assert!(prepare(&reader, op).is_none());
            assert!(prepare(&coordinator, op).is_some());
        }
        assert!(prepare(&coordinator, Operation::Pull).is_none());
        assert!(prepare(&reader, Operation::Pull).is_some());
        assert!(prepare(&reader, delivery(ack, &msg, false)).is_none());
        reader.delivery = Some(Delivery {
            stream_seq: 1,
            consumer_seq: 1,
            timestamp: 123,
            pending: 0,
            allowed: Lease::Progress,
        });
        assert!(prepare(&reader, Operation::Pull).is_none());
        assert!(prepare(&coordinator, delivery(ack, &msg, false)).is_none());
        assert!(prepare(&reader, delivery(ack, &msg, false)).is_some());
        let mut forbidden = delivery(ack, &msg, false);
        if let Operation::Lease { ref mut action, .. } = forbidden {
            *action = Lease::Ack;
        }
        assert!(prepare(&reader, forbidden).is_none());
        assert!(prepare(&coordinator, Operation::Get { case: RUN }).is_none());
        for op in [
            delivery(ack, b"{\"kind\":\"transcode\"}", false),
            delivery(ack, &msg, true),
            delivery("$JS.ACK.SH_OBS_V1.SH_READ_V1.2.1.2.123.0", &msg, false),
            delivery("$JS.ACK.APSIS_JOBS.worker-local.1.1.1.123.0", &msg, false),
            delivery("$JS.ACK.SH_OBS_V1.SH_READ_V1.*.1.1.123.0", &msg, false),
        ] {
            let mut gate = Gate::start(Some(&reader)).unwrap();
            let mut emitted = Vec::new();
            reader.serial += 1;
            emitted.extend(gate.prepare(Some(&reader), op));
            reader.serial += 1;
            emitted.extend(gate.prepare(Some(&reader), delivery(ack, &msg, false)));
            assert!(emitted.is_empty());
        }
        assert!(prepare(&coordinator, Operation::Get { case: ">" }).is_none());
        assert!(
            prepare(
                &coordinator,
                Operation::Publish {
                    case: CASE,
                    body: b"{}"
                }
            )
            .is_none()
        );
    }
}
