mod index;
mod lifecycle;
mod record;
mod supersession;
mod template;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use super::{ADR_POLICY, Repository, Violation};

const ADR_DIRECTORY: &str = "docs/decisions/";
const ADR_INDEX: &str = "docs/decisions/README.md";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PublishedIdentity {
    number: usize,
    path: &'static str,
    title: &'static str,
}

const PUBLISHED_ADRS: [PublishedIdentity; 142] = [
    PublishedIdentity {
        number: 1,
        path: "docs/decisions/0001-use-a-rust-workspace-with-multiple-deployables.md",
        title: "Use a Rust workspace with multiple deployables",
    },
    PublishedIdentity {
        number: 2,
        path: "docs/decisions/0002-use-portable-at-least-once-event-messaging.md",
        title: "Use portable at-least-once event messaging",
    },
    PublishedIdentity {
        number: 3,
        path: "docs/decisions/0003-add-dry-run-trade-execution.md",
        title: "Add dry-run trade execution",
    },
    PublishedIdentity {
        number: 4,
        path: "docs/decisions/0004-separate-application-ui-gitops-and-substrate-ownership.md",
        title: "Separate application, UI, GitOps, and substrate ownership",
    },
    PublishedIdentity {
        number: 5,
        path: "docs/decisions/0005-standardize-message-routing-and-retention.md",
        title: "Standardize message routing and retention",
    },
    PublishedIdentity {
        number: 6,
        path: "docs/decisions/0006-keep-inbound-coordination-persistence-neutral.md",
        title: "Keep inbound coordination persistence-neutral",
    },
    PublishedIdentity {
        number: 7,
        path: "docs/decisions/0007-enforce-workspace-capability-dependencies.md",
        title: "Enforce workspace capability dependencies",
    },
    PublishedIdentity {
        number: 8,
        path: "docs/decisions/0008-enforce-progressive-coding-harness-policy.md",
        title: "Enforce progressive coding-harness policy",
    },
    PublishedIdentity {
        number: 9,
        path: "docs/decisions/0009-fence-outbox-transitions-by-claim-generation.md",
        title: "Fence outbox transitions by claim generation",
    },
    PublishedIdentity {
        number: 10,
        path: "docs/decisions/0010-keep-delivery-metadata-transport-neutral.md",
        title: "Keep delivery metadata transport-neutral",
    },
    PublishedIdentity {
        number: 11,
        path: "docs/decisions/0011-bound-untrusted-envelopes-before-decoding.md",
        title: "Bound untrusted envelopes before decoding",
    },
    PublishedIdentity {
        number: 12,
        path: "docs/decisions/0012-keep-message-contract-diagnostics-payload-safe.md",
        title: "Keep message contract diagnostics payload-safe",
    },
    PublishedIdentity {
        number: 13,
        path: "docs/decisions/0013-select-durable-workflow-execution.md",
        title: "Select Temporal for durable workflow execution",
    },
    PublishedIdentity {
        number: 14,
        path: "docs/decisions/0014-use-sqlx-for-postgresql-inbox.md",
        title: "Use SQLx for the PostgreSQL inbox adapter",
    },
    PublishedIdentity {
        number: 15,
        path: "docs/decisions/0015-allow-atomic-sqlx-outbox-enqueue.md",
        title: "Allow atomic SQLx outbox enqueue",
    },
    PublishedIdentity {
        number: 16,
        path: "docs/decisions/0016-use-sqlx-throughout-the-postgresql-outbox.md",
        title: "Use SQLx throughout the PostgreSQL outbox",
    },
    PublishedIdentity {
        number: 17,
        path: "docs/decisions/0017-align-delivery-and-quarantine-bounds.md",
        title: "Align delivery and quarantine bounds",
    },
    PublishedIdentity {
        number: 18,
        path: "docs/decisions/0018-use-validated-message-failure-codes.md",
        title: "Use validated message failure codes",
    },
    PublishedIdentity {
        number: 19,
        path: "docs/decisions/0019-validate-outbox-timing-at-the-port.md",
        title: "Validate outbox timing at the port",
    },
    PublishedIdentity {
        number: 20,
        path: "docs/decisions/0020-retain-settlement-abandonment-diagnostics.md",
        title: "Retain settlement abandonment diagnostics",
    },
    PublishedIdentity {
        number: 21,
        path: "docs/decisions/0021-enforce-ci-security-and-secret-scanning.md",
        title: "Enforce CI security and secret scanning",
    },
    PublishedIdentity {
        number: 22,
        path: "docs/decisions/0022-bound-relay-publication-by-acquired-claims.md",
        title: "Bound relay publication by acquired claims",
    },
    PublishedIdentity {
        number: 23,
        path: "docs/decisions/0023-type-relay-configuration-and-runtime-failures.md",
        title: "Type relay configuration and runtime failures",
    },
    PublishedIdentity {
        number: 24,
        path: "docs/decisions/0024-define-synthetic-event-spine-acceptance-contracts.md",
        title: "Define synthetic event-spine acceptance contracts",
    },
    PublishedIdentity {
        number: 25,
        path: "docs/decisions/0025-derive-bounded-jetstream-topology-from-the-registry.md",
        title: "Derive bounded JetStream topology from the registry",
    },
    PublishedIdentity {
        number: 26,
        path: "docs/decisions/0026-compose-durable-acceptance-in-independent-processes.md",
        title: "Compose durable acceptance in independent processes",
    },
    PublishedIdentity {
        number: 27,
        path: "docs/decisions/0027-enforce-service-owned-semantic-command-ordering.md",
        title: "Enforce service-owned semantic command ordering",
    },
    PublishedIdentity {
        number: 28,
        path: "docs/decisions/0028-compose-authorized-recoverable-quarantine-replay.md",
        title: "Compose authorized recoverable quarantine replay",
    },
    PublishedIdentity {
        number: 29,
        path: "docs/decisions/0029-export-bounded-correlated-event-spine-observations.md",
        title: "Export bounded correlated event-spine observations",
    },
    PublishedIdentity {
        number: 30,
        path: "docs/decisions/0030-qualify-event-spine-failure-recovery.md",
        title: "Qualify event-spine failure recovery",
    },
    PublishedIdentity {
        number: 31,
        path: "docs/decisions/0031-define-the-supported-market-evidence-profile.md",
        title: "Define the supported market evidence profile",
    },
    PublishedIdentity {
        number: 32,
        path: "docs/decisions/0032-define-vendor-neutral-simulation-profiles.md",
        title: "Define vendor-neutral simulation profiles",
    },
    PublishedIdentity {
        number: 33,
        path: "docs/decisions/0033-freeze-deterministic-run-continuations.md",
        title: "Freeze deterministic run continuations",
    },
    PublishedIdentity {
        number: 34,
        path: "docs/decisions/0034-enforce-versioned-simulated-account-risk-policy.md",
        title: "Enforce versioned simulated-account risk policy",
    },
    PublishedIdentity {
        number: 35,
        path: "docs/decisions/0035-apply-dry-run-order-lifecycles-from-retained-facts.md",
        title: "Apply dry-run order lifecycles from retained facts",
    },
    PublishedIdentity {
        number: 36,
        path: "docs/decisions/0036-serialize-synthetic-account-admission-and-reservations.md",
        title: "Serialize synthetic account admission and reservations",
    },
    PublishedIdentity {
        number: 37,
        path: "docs/decisions/0037-commit-evidence-driven-simulation-execution.md",
        title: "Commit evidence-driven simulation execution",
    },
    PublishedIdentity {
        number: 38,
        path: "docs/decisions/0038-bind-synthetic-cash-settlement-to-explicit-policy.md",
        title: "Bind synthetic cash settlement to explicit policy",
    },
    PublishedIdentity {
        number: 39,
        path: "docs/decisions/0039-commit-account-settlement-as-a-canonical-postlude.md",
        title: "Commit account settlement as a canonical postlude",
    },
    PublishedIdentity {
        number: 40,
        path: "docs/decisions/0040-qualify-bounded-european-option-analytics.md",
        title: "Qualify bounded European option analytics",
    },
    PublishedIdentity {
        number: 41,
        path: "docs/decisions/0041-retain-owner-authored-account-audit-revisions.md",
        title: "Retain owner-authored account audit revisions",
    },
    PublishedIdentity {
        number: 42,
        path: "docs/decisions/0042-freeze-complete-synthetic-sensitivity-evaluations.md",
        title: "Freeze complete synthetic sensitivity evaluations",
    },
    PublishedIdentity {
        number: 43,
        path: "docs/decisions/0043-accept-complete-point-in-time-daily-series.md",
        title: "Accept complete point-in-time daily series",
    },
    PublishedIdentity {
        number: 44,
        path: "docs/decisions/0044-gate-acquisition-on-reviewed-rights-and-provider-authority.md",
        title: "Gate acquisition on reviewed rights and provider authority",
    },
    PublishedIdentity {
        number: 45,
        path: "docs/decisions/0045-freeze-versioned-evidence-artifacts-and-terminal-contracts.md",
        title: "Freeze versioned evidence artifacts and terminal contracts",
    },
    PublishedIdentity {
        number: 46,
        path: "docs/decisions/0046-bound-provider-http-and-preserve-exact-json-tokens.md",
        title: "Bound provider HTTP and preserve exact JSON tokens",
    },
    PublishedIdentity {
        number: 47,
        path: "docs/decisions/0047-store-scoped-evidence-with-create-only-integrity-checks.md",
        title: "Store scoped evidence with create-only integrity checks",
    },
    PublishedIdentity {
        number: 48,
        path: "docs/decisions/0048-persist-acquisition-admission-and-call-budgets.md",
        title: "Persist acquisition admission and call budgets",
    },
    PublishedIdentity {
        number: 49,
        path: "docs/decisions/0049-commit-terminal-acquisition-publication-atomically.md",
        title: "Commit terminal acquisition publication atomically",
    },
    PublishedIdentity {
        number: 50,
        path: "docs/decisions/0050-isolate-invented-daily-sources-and-reuse-frozen-replay.md",
        title: "Isolate invented daily sources and reuse frozen replay",
    },
    PublishedIdentity {
        number: 51,
        path: "docs/decisions/0051-bind-provider-page-dispatch-to-durable-permits.md",
        title: "Bind provider page dispatch to durable permits",
    },
    PublishedIdentity {
        number: 52,
        path: "docs/decisions/0052-freeze-instrument-selection-and-route-headers-before-payloads.md",
        title: "Freeze instrument selection and route headers before payloads",
    },
    PublishedIdentity {
        number: 53,
        path: "docs/decisions/0053-retire-evidence-with-opaque-denials-and-quiescent-cleanup.md",
        title: "Retire evidence with opaque denials and quiescent cleanup",
    },
    PublishedIdentity {
        number: 54,
        path: "docs/decisions/0054-compose-an-offline-only-acquisition-worker.md",
        title: "Compose an offline-only acquisition worker",
    },
    PublishedIdentity {
        number: 55,
        path: "docs/decisions/0055-reserve-reviewed-daily-credits-with-account-permits.md",
        title: "Reserve reviewed daily credits with account permits",
    },
    PublishedIdentity {
        number: 56,
        path: "docs/decisions/0056-preserve-native-dates-with-reviewed-bucket-provenance.md",
        title: "Preserve native dates with reviewed bucket provenance",
    },
    PublishedIdentity {
        number: 57,
        path: "docs/decisions/0057-capture-native-daily-provider-responses-under-durable-permits.md",
        title: "Capture native daily provider responses under durable permits",
    },
    PublishedIdentity {
        number: 58,
        path: "docs/decisions/0058-preserve-alpaca-source-instants-and-bound-historical-sip-pages.md",
        title: "Preserve Alpaca source instants and bound historical SIP pages",
    },
    PublishedIdentity {
        number: 59,
        path: "docs/decisions/0059-accept-native-daily-evidence-with-explicit-owner-lineage.md",
        title: "Accept native daily evidence with explicit owner lineage",
    },
    PublishedIdentity {
        number: 60,
        path: "docs/decisions/0060-persist-native-preparations-and-publish-through-shared-terminal-fences.md",
        title: "Persist native preparations and publish through shared terminal fences",
    },
    PublishedIdentity {
        number: 61,
        path: "docs/decisions/0061-separate-owner-reviewed-qualification-preflight-from-execution.md",
        title: "Separate owner-reviewed qualification preflight from execution",
    },
    PublishedIdentity {
        number: 62,
        path: "docs/decisions/0062-require-independent-postgresql-owner-grants-for-qualification.md",
        title: "Require independent PostgreSQL owner grants for qualification",
    },
    PublishedIdentity {
        number: 63,
        path: "docs/decisions/0063-compose-owner-authorized-finite-vendor-qualification.md",
        title: "Compose owner-authorized finite vendor qualification",
    },
    PublishedIdentity {
        number: 64,
        path: "docs/decisions/0064-bound-streaming-sessions-with-durable-account-fences.md",
        title: "Bound streaming sessions with durable account fences",
    },
    PublishedIdentity {
        number: 65,
        path: "docs/decisions/0065-separate-stream-capture-segments-from-evidence-readiness.md",
        title: "Separate stream capture segments from evidence readiness",
    },
    PublishedIdentity {
        number: 66,
        path: "docs/decisions/0066-publish-stream-capture-through-durable-lifecycle-fences.md",
        title: "Publish stream capture through durable lifecycle fences",
    },
    PublishedIdentity {
        number: 67,
        path: "docs/decisions/0067-bound-wss-frames-before-provider-decoding.md",
        title: "Bound WSS frames before provider decoding",
    },
    PublishedIdentity {
        number: 68,
        path: "docs/decisions/0068-qualify-iex-streams-with-exact-offline-subscriptions.md",
        title: "Qualify IEX streams with exact offline subscriptions",
    },
    PublishedIdentity {
        number: 69,
        path: "docs/decisions/0069-bound-offline-stream-supervision-with-unresolved-heads.md",
        title: "Bound offline stream supervision with unresolved heads",
    },
    PublishedIdentity {
        number: 70,
        path: "docs/decisions/0070-fence-stream-restores-with-durable-incident-barriers.md",
        title: "Fence stream restores with durable incident barriers",
    },
    PublishedIdentity {
        number: 71,
        path: "docs/decisions/0071-pin-iex-canonical-interpretation-to-complete-owner-profiles.md",
        title: "Pin IEX canonical interpretation to complete owner profiles",
    },
    PublishedIdentity {
        number: 72,
        path: "docs/decisions/0072-authenticate-stream-owner-inputs-and-reserve-namespaces.md",
        title: "Authenticate stream owner inputs and reserve namespaces",
    },
    PublishedIdentity {
        number: 73,
        path: "docs/decisions/0073-bind-native-stream-companions-to-publication-receipts.md",
        title: "Bind native stream companions to publication receipts",
    },
    PublishedIdentity {
        number: 74,
        path: "docs/decisions/0074-compose-finite-offline-streams-behind-durable-restore-fences.md",
        title: "Compose finite offline streams behind durable restore fences",
    },
    PublishedIdentity {
        number: 75,
        path: "docs/decisions/0075-support-linux-development-hosts.md",
        title: "Support Linux development hosts",
    },
    PublishedIdentity {
        number: 76,
        path: "docs/decisions/0076-version-deterministic-research-contracts.md",
        title: "Version deterministic research contracts",
    },
    PublishedIdentity {
        number: 77,
        path: "docs/decisions/0077-version-bounded-offline-history-recipes.md",
        title: "Version bounded offline history recipes",
    },
    PublishedIdentity {
        number: 78,
        path: "docs/decisions/0078-validate-frozen-research-evidence.md",
        title: "Validate frozen research evidence",
    },
    PublishedIdentity {
        number: 79,
        path: "docs/decisions/0079-version-raw-price-momentum.md",
        title: "Version raw-price momentum",
    },
    PublishedIdentity {
        number: 80,
        path: "docs/decisions/0080-render-ranked-research-outcomes.md",
        title: "Render ranked research outcomes",
    },
    PublishedIdentity {
        number: 81,
        path: "docs/decisions/0081-commit-research-completions-atomically.md",
        title: "Commit research completions atomically",
    },
    PublishedIdentity {
        number: 82,
        path: "docs/decisions/0082-admit-research-through-a-durable-local-gateway.md",
        title: "Admit research through a durable local Gateway",
    },
    PublishedIdentity {
        number: 83,
        path: "docs/decisions/0083-correlate-owner-approved-research-evidence.md",
        title: "Correlate owner-approved research evidence",
    },
    PublishedIdentity {
        number: 84,
        path: "docs/decisions/0084-run-receipt-first-research-workers.md",
        title: "Run receipt-first Research workers",
    },
    PublishedIdentity {
        number: 85,
        path: "docs/decisions/0085-project-immutable-research-outcomes.md",
        title: "Project immutable Research outcomes",
    },
    PublishedIdentity {
        number: 86,
        path: "docs/decisions/0086-persist-and-serve-scoped-research-projections.md",
        title: "Persist and serve scoped Research projections",
    },
    PublishedIdentity {
        number: 87,
        path: "docs/decisions/0087-query-research-through-the-local-gateway.md",
        title: "Query Research through the local Gateway",
    },
    PublishedIdentity {
        number: 88,
        path: "docs/decisions/0088-append-and-project-owner-artifact-lifecycle.md",
        title: "Append and project owner artifact lifecycle",
    },
    PublishedIdentity {
        number: 89,
        path: "docs/decisions/0089-verify-retained-research-with-read-only-replay.md",
        title: "Verify retained Research with read-only replay",
    },
    PublishedIdentity {
        number: 90,
        path: "docs/decisions/0090-qualify-four-process-research-and-history-shortfalls.md",
        title: "Qualify four-process Research and history shortfalls",
    },
    PublishedIdentity {
        number: 91,
        path: "docs/decisions/0091-define-immutable-strategy-policy-bundles.md",
        title: "Define immutable strategy policy bundles",
    },
    PublishedIdentity {
        number: 92,
        path: "docs/decisions/0092-retain-exact-local-strategy-approval-authority.md",
        title: "Retain exact local strategy approval authority",
    },
    PublishedIdentity {
        number: 93,
        path: "docs/decisions/0093-isolate-experimental-research-results.md",
        title: "Isolate experimental Research results",
    },
    PublishedIdentity {
        number: 94,
        path: "docs/decisions/0094-export-owner-bound-policy-evidence.md",
        title: "Export owner-bound policy evidence",
    },
    PublishedIdentity {
        number: 95,
        path: "docs/decisions/0095-enforce-independent-research-eligibility.md",
        title: "Enforce independent Research eligibility",
    },
    PublishedIdentity {
        number: 96,
        path: "docs/decisions/0096-enforce-exact-close-volume-liquidity.md",
        title: "Enforce exact close-volume liquidity",
    },
    PublishedIdentity {
        number: 97,
        path: "docs/decisions/0097-enforce-volatility-and-opening-gap-limits.md",
        title: "Enforce volatility and opening gap limits",
    },
    PublishedIdentity {
        number: 98,
        path: "docs/decisions/0098-enforce-independent-research-context.md",
        title: "Enforce independent Research context",
    },
    PublishedIdentity {
        number: 99,
        path: "docs/decisions/0099-reconcile-independent-research-proposals.md",
        title: "Reconcile independent Research proposals",
    },
    PublishedIdentity {
        number: 100,
        path: "docs/decisions/0100-project-versioned-research-decision-provenance.md",
        title: "Project versioned Research decision provenance",
    },
    PublishedIdentity {
        number: 101,
        path: "docs/decisions/0101-commit-validated-research-decisions-with-publication.md",
        title: "Commit validated Research decisions with publication",
    },
    PublishedIdentity {
        number: 102,
        path: "docs/decisions/0102-fence-fresh-research-with-audited-kill-switches.md",
        title: "Fence fresh Research with audited kill switches",
    },
    PublishedIdentity {
        number: 103,
        path: "docs/decisions/0103-apply-configured-retained-decision-invalidation.md",
        title: "Apply configured retained-decision invalidation",
    },
    PublishedIdentity {
        number: 104,
        path: "docs/decisions/0104-retain-experiment-selection-evidence.md",
        title: "Retain experiment selection evidence",
    },
    PublishedIdentity {
        number: 105,
        path: "docs/decisions/0105-require-reviewed-research-promotion-evidence.md",
        title: "Require reviewed Research promotion evidence",
    },
    PublishedIdentity {
        number: 106,
        path: "docs/decisions/0106-replay-retained-research-policy-decisions.md",
        title: "Replay retained Research policy decisions",
    },
    PublishedIdentity {
        number: 107,
        path: "docs/decisions/0107-enable-bounded-otlp-in-research.md",
        title: "Enable bounded loopback OTLP export in Research",
    },
    PublishedIdentity {
        number: 108,
        path: "docs/decisions/0108-enable-bounded-otlp-in-gateway-and-projector.md",
        title: "Enable bounded loopback OTLP in Gateway and the audit projector",
    },
    PublishedIdentity {
        number: 109,
        path: "docs/decisions/0109-bound-evidence-grounded-explanations.md",
        title: "Bound evidence-grounded explanations",
    },
    PublishedIdentity {
        number: 110,
        path: "docs/decisions/0110-require-marketdata-serving-reviews.md",
        title: "Require MarketData reviews for explanation serving",
    },
    PublishedIdentity {
        number: 111,
        path: "docs/decisions/0111-own-local-explanation-qualification-runtime.md",
        title: "Own the local explanation qualification runtime",
    },
    PublishedIdentity {
        number: 112,
        path: "docs/decisions/0112-version-verified-explanation-preparation.md",
        title: "Version verified explanation preparation",
    },
    PublishedIdentity {
        number: 113,
        path: "docs/decisions/0113-render-retained-explanation-intent.md",
        title: "Render retained explanation intent",
    },
    PublishedIdentity {
        number: 114,
        path: "docs/decisions/0114-render-reconciled-policy-measurements.md",
        title: "Render reconciled policy measurements",
    },
    PublishedIdentity {
        number: 115,
        path: "docs/decisions/0115-bind-reviewed-context-qualification.md",
        title: "Bind reviewed context qualification",
    },
    PublishedIdentity {
        number: 116,
        path: "docs/decisions/0116-freeze-complete-explanation-evaluation.md",
        title: "Freeze complete explanation evaluation",
    },
    PublishedIdentity {
        number: 117,
        path: "docs/decisions/0117-specify-owner-model-disclosure-policy.md",
        title: "Specify owner model-disclosure policy",
    },
    PublishedIdentity {
        number: 118,
        path: "docs/decisions/0118-retain-reviewed-explanation-qualification.md",
        title: "Retain reviewed explanation qualification",
    },
    PublishedIdentity {
        number: 119,
        path: "docs/decisions/0119-share-runtime-explanation-preparation.md",
        title: "Share runtime explanation preparation",
    },
    PublishedIdentity {
        number: 120,
        path: "docs/decisions/0120-compose-guarded-owned-explanations.md",
        title: "Compose guarded owned explanations",
    },
    PublishedIdentity {
        number: 121,
        path: "docs/decisions/0121-define-hosted-ai-explanation-review.md",
        title: "Define hosted AI explanation review",
    },
    PublishedIdentity {
        number: 122,
        path: "docs/decisions/0122-retain-payload-free-explanation-diagnostic-replays.md",
        title: "Retain payload-free explanation diagnostic replays",
    },
    PublishedIdentity {
        number: 123,
        path: "docs/decisions/0123-bound-the-chrono-maintenance-exception.md",
        title: "Bound the Chrono maintenance exception",
    },
    PublishedIdentity {
        number: 124,
        path: "docs/decisions/0124-measure-bounded-explanation-performance.md",
        title: "Measure bounded explanation performance",
    },
    PublishedIdentity {
        number: 125,
        path: "docs/decisions/0125-report-explanation-context-capacity.md",
        title: "Report explanation context capacity",
    },
    PublishedIdentity {
        number: 126,
        path: "docs/decisions/0126-bound-exploratory-explanation-profiling.md",
        title: "Bound exploratory explanation profiling",
    },
    PublishedIdentity {
        number: 127,
        path: "docs/decisions/0127-pin-owned-cuda-explanation-runtime.md",
        title: "Pin an owned CUDA explanation runtime",
    },
    PublishedIdentity {
        number: 128,
        path: "docs/decisions/0128-require-gpu-admission-for-performance-probes.md",
        title: "Require GPU admission for performance probes",
    },
    PublishedIdentity {
        number: 129,
        path: "docs/decisions/0129-configure-qualified-explanation-deadlines.md",
        title: "Configure qualified explanation deadlines",
    },
    PublishedIdentity {
        number: 130,
        path: "docs/decisions/0130-use-offline-models-for-explanation-review.md",
        title: "Use offline models for explanation review",
    },
    PublishedIdentity {
        number: 131,
        path: "docs/decisions/0131-publish-digest-bound-source-contracts.md",
        title: "Publish digest-bound source contracts",
    },
    PublishedIdentity {
        number: 132,
        path: "docs/decisions/0132-retain-frozen-evaluation-plans-and-reports.md",
        title: "Retain frozen evaluation plans and reports",
    },
    PublishedIdentity {
        number: 133,
        path: "docs/decisions/0133-authorize-local-account-history-by-peer-uid.md",
        title: "Authorize local account history by peer UID",
    },
    PublishedIdentity {
        number: 134,
        path: "docs/decisions/0134-rebuild-account-views-through-the-owner-socket.md",
        title: "Rebuild account views through the owner socket",
    },
    PublishedIdentity {
        number: 135,
        path: "docs/decisions/0135-serve-scoped-evaluation-reports-to-local-operators.md",
        title: "Serve scoped evaluation reports to local operators",
    },
    PublishedIdentity {
        number: 136,
        path: "docs/decisions/0136-publish-the-browser-research-read-contract.md",
        title: "Publish the browser Research read contract",
    },
    PublishedIdentity {
        number: 137,
        path: "docs/decisions/0137-authorize-browser-research-outcomes-with-current-owner-reviews.md",
        title: "Authorize browser Research outcomes with current owner reviews",
    },
    PublishedIdentity {
        number: 138,
        path: "docs/decisions/0138-serve-the-scoped-browser-research-read.md",
        title: "Serve the scoped browser Research read",
    },
    PublishedIdentity {
        number: 139,
        path: "docs/decisions/0139-own-browser-sessions-in-the-gateway.md",
        title: "Own browser sessions in the Gateway",
    },
    PublishedIdentity {
        number: 140,
        path: "docs/decisions/0140-keep-the-gateway-browser-listener-on-pod-loopback.md",
        title: "Keep the Gateway browser listener on pod loopback",
    },
    PublishedIdentity {
        number: 141,
        path: "docs/decisions/0141-attest-the-gateway-deployment-handoff.md",
        title: "Attest the Gateway deployment handoff",
    },
    PublishedIdentity {
        number: 142,
        path: "docs/decisions/0142-attest-gateway-browser-database-compatibility.md",
        title: "Attest Gateway browser database compatibility",
    },
];

const LATEST_PUBLISHED_ADR: usize = PUBLISHED_ADRS.len();

const REQUIRED_SECTIONS: [&str; 8] = [
    "TL;DR",
    "Context",
    "Decision",
    "Alternatives considered",
    "Consequences",
    "Compatibility and migration",
    "Security and operations",
    "Validation",
];

const METADATA_FIELDS: [&str; 6] = [
    "Status",
    "Date",
    "Milestone",
    "Deciders",
    "Supersedes",
    "Superseded by",
];

#[derive(Clone, Debug, Eq, PartialEq)]
struct Record {
    number: usize,
    path: String,
    status: Option<String>,
    status_line: usize,
    milestone: Option<String>,
    milestone_line: usize,
    supersedes: Vec<usize>,
    supersedes_line: usize,
    superseded_by: Option<usize>,
    superseded_by_line: usize,
}

impl Record {
    fn new(number: usize, path: String) -> Self {
        Self {
            number,
            path,
            status: None,
            status_line: 1,
            milestone: None,
            milestone_line: 1,
            supersedes: Vec::new(),
            supersedes_line: 1,
            superseded_by: None,
            superseded_by_line: 1,
        }
    }
}

pub(super) fn check(repository: &Repository) -> Vec<Violation> {
    let (records, mut violations) = record::read(repository);
    violations.extend(template::validate(repository));
    violations.extend(record::validate_milestones(repository, &records));
    violations.extend(validate_sequence(&records));
    violations.extend(index::validate(repository, &records));
    violations.extend(supersession::validate(&records));
    violations
}

fn validate_sequence(records: &BTreeMap<usize, Record>) -> Vec<Violation> {
    let mut violations = Vec::new();
    for (index, (number, record)) in records.iter().enumerate() {
        let expected = index + 1;
        if *number != expected {
            violations.push(adr_violation(
                &record.path,
                1,
                "adr.sequence",
                format!("ADR sequence expected {expected:04} before {number:04}"),
                "restore the missing historical decision or renumber only an unpublished record and its references",
            ));
            break;
        }
    }

    let latest = records.keys().next_back().copied().unwrap_or_default();
    if latest != LATEST_PUBLISHED_ADR {
        violations.push(adr_violation(
            ADR_INDEX,
            1,
            "adr.sequence",
            format!(
                "latest ADR is {latest:04}; repository policy records {LATEST_PUBLISHED_ADR:04}"
            ),
            "restore deleted history, or advance `LATEST_PUBLISHED_ADR` only while adding and indexing the next decision",
        ));
    }
    violations
}

fn adr_violation(
    path: impl Into<String>,
    line: usize,
    rule: &'static str,
    message: impl Into<String>,
    fix: impl Into<String>,
) -> Violation {
    Violation::new(path, line, rule, message, fix, ADR_POLICY)
}
