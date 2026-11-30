# Frozen-run sensitivity evaluation

## TL;DR

- P13 compares every declared synthetic baseline/cost/latency/liquidity case.
- Freeze and retain the plan before evaluating a strictly later holdout.
- Supply authenticated complete P12 exports and same-commit P05 continuations.
- Open/incomplete runs abstain; results are exact descriptive accounting only.
- No model/provider/broker calls or empirical performance claims.

Read [ADR-0042](../decisions/0042-freeze-complete-synthetic-sensitivity-evaluations.md),
[ADR-0132](../decisions/0132-retain-frozen-evaluation-plans-and-reports.md),
[deterministic runs](deterministic-runs.md), [execution](evidence-execution.md),
[settlement](option-settlement.md) and [owner audit](account-audit.md).

## Composition and frozen evidence

`audit_domain::evaluation::EvaluationPlan` borrows the P05 manifest and freezes
selection cutoff, inclusive holdout and 4..=16 `EvaluationCase`s. Baseline comes
first; all cost, latency and liquidity axes must occur. One-factor cases change
only their fee pair, virtual delay pair or participation ceiling respectively.
Profile semantic revision stays fixed. The admission configuration may be
shared. Execution identities and profiles must differ between cases, and the
complete declared census is required.
All zeros are explicit, never recommended defaults.

Cases are isolated hypothetical forks of the same logical funded account.
Keep each case in separate owner storage. The synthetic conformance runner uses
four private PostgreSQL schemas with the same initial account state.

Reconstruct checked manifest descriptors and verify retained artifact bytes.
Manifest configuration must pin population/universe (including delistings),
strategy, calendar, reference/corporate-action basis, rights, financial policies
and environment. The same manifest binds evidence, ordering, code and seed across
cases. Freeze case-specific complete owner configurations and execution/postlude
bindings separately. A declaration is not proof these opaque artifacts contain
the right semantics; composition must inspect/verify them. Hashes cannot prevent
someone running experiments before registering a plan. Authenticate/timestamp
append-only registration and retain every attempted experiment separately.

The entire manifest starts inside the holdout and all availability times must
fit it. Selection ends strictly before its start. There is no implicit warmup,
training, retrospective readiness rewrite or optimizer. P05 permits loading
payloads only from consumed inputs; P09 additionally rejects retroactive
pre-activation liquidity. P10 final synthetic fixings belong to the retained
postlude configuration, not an ordinary quote used as a final mark.

## Evaluation and failure semantics

For each case supply `EvaluationTrace` with genesis through every contiguous
owner revision, expected high-water, and each frame's atomically retained P05
checkpoint. Inside the [ExecutionSimulator owner adapter](account-audit.md#historical-evaluation-export),
`export_evaluation_trace` provides both in authenticated bounded pages. Start at
genesis and require the expected final revision and the same owner high-water
across all pages. The evaluator still checks the complete chain, chronology and
case bindings. This adapter does not activate public transport or assemble and
retain evaluation reports.

`evaluate` checks common account/funding/inventory/valuation/risk genesis, case
bindings, P12 hash-chain and financial reconciliation, virtual time/cursor
progress, unconsumed genesis continuation, nonfuture risk marks and final input
exhaustion at the declared end. It requires all positions closed with known zero
cost and all orders terminal with no remaining holds. Risk breach does not hide
an experiment: it remains a reported flag. Missing/foreign/conflicting history,
unknown basis, unfinished input or open exposure returns a payload-free typed
error and no report. Input limits are 8193 frames and 16 MiB encoded history per
case; output is bounded to 64 KiB. No background work or side effects occur.

Checked snapshots prove chain/accounting integrity, not that a dishonest owner
ran the declared algorithm. The synthetic fixture independently executes P09
`Order::simulate`/`LiquidityExecution`/`FillAccounting` and P10
`SettlementPolicy::calculate_account`. It is not a provider-qualified backtester
or recomputation of production journals from arbitrary exported snapshots.

## Report meaning and limits

Apply projector migration 0004 and grant the evaluation runtime role `SELECT`
and `INSERT` on the plan and report tables. `EvaluationStore::run` commits the
exact scoped plan bytes, digest and registration time before calling the finite
case runner. The typed evaluator validates the complete owner census before the
store retains the canonical JSON, its digest, and the trace identities in the
report. Keep the original traces in owner storage.

A completed registration returns its retained report on retry. An incomplete
registration requires reconciliation of the original owner traces through
`retain`. It cannot dispatch again. The records survive read-model rebuilds
and are part of backup and rollback planning.

Each result includes profile and full trace hashes, transition count (excluding
genesis), order identities, filled shares and contracts separately, cumulative
execution/settlement fees and exact realized net USD cents. Net reconciles final
cash against initial cash PLUS initial inventory book cost. Fee-exclusive gross
cash flow sums absolute per-revision cash movement including settlement; it is
not normalized trade turnover. Peak-to-trough cash-plus-book-cost decline is
explicitly `book_drawdown_cents`, NOT market-to-market drawdown. Conservative
P06 risk marks are never used as fresh equity marks. Baseline differences remain
in declared case order; no best-case selection or monotonic-profit claim.

One path and its revisions are not independent statistical samples. Output says
`not_estimated_single_synthetic_path`; no confidence interval, Sharpe, annualized
return, calibration or regime claim is fabricated. Independent empirical paths,
qualified marks, chronological population coverage, sensitivity beyond fees /
virtual delays / participation (spread, queue/slippage), public storage/export,
performance and deployed restore qualification remain follow-through.

## Operator report reads

Start `edgeagent-audit-projector serve-evaluation-reports` with the existing
`EDGEAGENT_POSTGRES_URL`, `EDGEAGENT_PROJECTOR_SCHEMA` and
`EDGEAGENT_PROJECTOR_SCOPE` settings. Apply projector migration 0004 and
provision a dedicated read-only login with schema usage and SELECT on
`edgeagent_evaluation_plans` and `edgeagent_evaluation_reports`.
Set `EDGEAGENT_PROJECTOR_EVALUATION_SOCKET` to an absolute path in a
[protected local socket directory](account-audit.md#local-account-history-socket).
Set `EDGEAGENT_PROJECTOR_EVALUATION_OPERATOR_UID` to the dedicated operator's
numeric UID as reported to the server. See
[ADR-0135](../decisions/0135-serve-scoped-evaluation-reports-to-local-operators.md).

Send one JSON request of at most 512 bytes and shut down the write half.
The scope is the configured caller scope and the plan digest is 64 lowercase
hex characters. The connection has a ten-second deadline.

```json
{"version":1,"scope":"offline","plan_digest":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}
```

Read to EOF. The first line is a JSON header containing `version: 1` and
`status`. A `complete` header includes `report_digest` (SHA-256, lowercase hex)
and `evidence: "single_synthetic_path"`. All bytes after the first newline
are the original canonical report, bounded to 64 KiB. Compare their SHA-256
to the header and treat a truncated body or missing delimiter as a failed read.

The other statuses contain only the header. `unknown` means no plan in this
scope. `incomplete` means the plan is registered and a report has yet to be
retained. `denied` means a UID or scope mismatch. `invalid_request` covers
malformed or unsupported input. `unavailable` covers a storage failure or
invalid retained evidence. Operator access carries the original evaluation
limitations and confers no authority to publish a performance claim.

## Verification

```bash
cargo xtask verify --check frozen-evaluation-contracts
cargo xtask verify
```

Six named default proofs cover exact calculator outcomes, byte-identical repeated
and checkpoint-resumed reports, frozen census/identity, chronology/checkpoint
failures, partial/foreign/conflicting/open histories and payload-safe diagnostics.
The harness rejects removed, renamed, duplicated or unregistered proofs. Fixtures
are invented; no PostgreSQL, Docker, NATS, public cloud or paid services required.

`cargo xtask verify --check account-admission-processes` also runs the durable
retention proof with disposable PostgreSQL and synthetic case workers. It checks
registration before case execution, exact owner-export replay, and refusal to
publish or redispatch an incomplete registration.

The same proof takes one logical archive of the four finished owner schemas and
the projector schema while the synthetic writers are quiescent. Restore it on a
fresh PostgreSQL instance from the fixture image and reapply separate owner-read
and projector grants. Verify every owner revision and checkpoint, the completed
report and its digest, the incomplete registration, and a clean rebuild of the
account projection. This covers a coordinated logical restore of the synthetic
records. Point-in-time and deployed profile recovery require separate proofs.

Before taking the archive, the same proof reads the retained report through the
actual current projector executable, rehearses the
[mixed-version reader matrix](account-audit.md#mixed-version-upgrade-and-rollback)
against the upgraded database, and restarts the current report socket. Its
exact report bytes and digest survive both the executable rollback and the
subsequent logical restore.
