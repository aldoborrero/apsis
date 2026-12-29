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
            "$KV.SH_RUN_V1.{run}.>",
            "$JS.API.DIRECT.GET.KV_SH_RUN_V1.$KV.SH_RUN_V1.{run}.>",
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
