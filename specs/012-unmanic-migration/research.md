# Decisions and limits

- `git show e66544d:integrations/unmanic/policy_lab.py` (PR #9): retain the two callback roles, identical request return and separate sanitized failure summary. Reject source inspection, subprocess transport, logging and plugin packaging. A shared Rust borrow makes request mutation impossible here.
- [010](../010-media-policy/reference.toml) and `media/policy/decision.rs`: use exact reference selection/revision and model the status/operation projection only. Neither host queue membership nor a command means an operation. Use independently scripted legacy answers with an explicit revision and shared vocabulary instead of guessing equivalence. No claims about deployed parity.
- [011](../011-normalization/spec.md) is lab-only evidence, not proof of losslessness for a pilot population. No census, acceptable loss budget, coverage or error thresholds are approved. Report unresolved evidence even for perfect synthetic agreement.
- [Operations](../../docs/apsis-operations.md) remains authoritative. Nothing here changes the current writer. A real census, copy trial, infrastructure change, pilot or switch each requires separate scoped authorization.
