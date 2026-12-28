# Media integration roadmap

These six specifications describe the integration work after [Foundations](https://github.com/aldoborrero/apsis/pull/10) and [Spec Kit integration](https://github.com/aldoborrero/apsis/pull/11). They are requirements for review, not a record of completed implementation or permission to operate on a library.

| Order | User outcome | Depends on | Starting evidence in [PR #9](https://github.com/aldoborrero/apsis/pull/9) |
| --- | --- | --- | --- |
| [007 Media intelligence](007-media-intelligence/spec.md) | See every track and the evidence for its language | Existing CLI v1 | `95bd969`, `8e08624`, `9fed96d` |
| [008 Matroska reader](008-matroska-reader/spec.md) | Trust physical observations before optimizing I/O | 007 inventory boundaries | `0c040d5`, `520d0b0`, `0b20a7b` |
| [009 Preservation](009-media-preservation/spec.md) | Identify losses and veto incomplete comparisons | 007; 008 for physical claims | `0136b52`, `bf71391`, `69fdf71`, `fb84db5` |
| [010 Media policy](010-media-policy/spec.md) | Explain one advisory operation or why to stop | 007–009; [004](004-rich-profiles-cel/spec.md) defines profile scope | `c055a04`, `07adc4e`, `0762146`, `754b19f` |
| [011 Normalization](011-normalization/spec.md) | Prove a narrow edit on a disposable synthetic copy | 009 and 010 | `e58f22c`, `e66544d` |
| [012 Unmanic readiness](012-unmanic-migration/spec.md) | Compare decisions without influencing the host | 010 for simulation; 011 for readiness review | `6a8503e`, `dc04745`, `ac75069` |

## What to reuse

[PR #9 at e66544d](https://github.com/aldoborrero/apsis/tree/e66544d2f4790b91624320c335f74debb7cbf87c) is a reference implementation, not a merge sequence. Some commits span several features. Check the [media contract](https://github.com/aldoborrero/apsis/blob/e66544d2f4790b91624320c335f74debb7cbf87c/docs/media-v1.md) and [policy examples](https://github.com/aldoborrero/apsis/blob/e66544d2f4790b91624320c335f74debb7cbf87c/docs/unmanic-policy.md) against each draft. Reconcile packaging and tool requirements with the current `main` rather than replaying the old build changes.

- **007 vs 009:** keep all observations in 007. Comparing before and after is 009. A manifest embedded in the earlier CLI contract is not permission to certify preservation in 007.
- **008:** consult [ADR-0001](../docs/adr/0001-retain-a-specialized-native-matroska-reader.md) (accepted for physical evidence only). The historical 50-movie pilot recorded 44 reviews, two blocked inventories and four segment-limit failures. The 502,864 logical lookups for 932,437 requested bytes were not physical disk reads. Do not extrapolate those causes to the earlier census or treat reviews as successful no-ops.
- **010 vs 004:** reuse the existing profile and conditional-override requirements, not a second language. Document any proposed change to the single planning authority before proceeding.
- **011 and 012:** experiments on disposable inputs and simulated callbacks do not establish production safety. Real scans, deployments, GPU work, writer handover and replacement are separate decisions.

## Working on one feature

The [007 inventory](007-media-intelligence/tasks.md) and [008 engine reader](008-matroska-reader/tasks.md) have separate boundaries. The [008 measurements](008-matroska-reader/research.md) do not describe the cost of the 007 CLI. The next feature to plan is [009 preservation](009-media-preservation/spec.md). From the repository root, select the feature in the environment that launches the agent; the feature pointer is local to each checkout.

```sh
export SPECIFY_FEATURE_DIRECTORY=specs/009-media-preservation
.specify/scripts/bash/check-prerequisites.sh --paths-only
```

Read `spec.md` and `checklists/requirements.md`. Use `/speckit.clarify` if the scope changes. Before `/speckit.plan`, look up [relevant ADRs](../docs/adr/README.md) using the intended source paths. Record the baseline, gaps, test cases and constitution check in the plan. Generate tasks from a reviewed plan, not from the commit list. A checked requirements item does not mean a product test has passed.
