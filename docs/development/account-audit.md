# Revisioned account audit replay

## TL;DR

- ExecutionSimulator retains genesis and every committed account revision.
- Owner exports, not peer SQL reads, feed disposable account/order/risk views.
- Duplicates are no-ops; gaps require backfill; conflicts fail without mutation.
- Checkpoints retain duplicate receipts; their checksum is not authentication.
- Synthetic finite-run qualification only; no public query or broker activation.

Read [ADR-0041](../decisions/0041-retain-owner-authored-account-audit-revisions.md)
before changing capture, replay or export compatibility.

## Capture and ownership

The `contracts::audit` export DTO is distinct from the existing outcome messages.
Those facts do not contain genesis funding, complete positions, holds or risk
continuations; attempting to reconstruct those values would invent history.
`simulation-postgres` captures a full checked revision after authoritative effects
and before the inbox transaction commits. Initial revision zero is captured under
the account-root lock on the first successful canonical mutation, after bootstrap
is complete. Both records roll back with a failed first command. Execution
bootstrap cannot edit inventory/book costs once history has started.

The append-only runtime log includes frozen run/configuration and optional
execution/settlement plan bindings; account/input revision; exact cash and
cumulative balanced postings; journal-replayed order status and quantities;
remaining reservations; inventory and explicit optional book costs; risk-policy
digest/revision/original breach/checkpoint; original valuation timestamps,
artifact digests and conservative gross/loss carry. Carry is not a new market
mark. Projection code never invokes admission or risk decisions.

`export_audit` is an ExecutionSimulator-owned adapter API bound to a verified
principal and original context. A service composition must authenticate and
authorize before calling it. It is not an endpoint or an invitation to grant
AuditProjector access to private tables. The read model consumes checked owner
records through an internal composition boundary. Public transport, deployed
projector wiring, and browser APIs remain unactivated.

## Replay and recovery

Start `AccountProjection` with an authenticated revision-zero frame and explicit
capacity. Apply only contiguous revisions bound to the same account/run/config/
plans/policy. Each predecessor names the SHA-256 of canonical checked content.
Exact duplicates remain no-ops even after capacity exhaustion. Different content
at a retained revision, a changed predecessor, foreign scope or financial drift
leaves the entire view and receipt list unchanged. Out-of-order delivery returns
`Gap`: fetch the missing prefix through the owner API, then retry the record.
There is no unbounded gap buffer or speculative latest-state replacement.

Views report their revision and lag against an owner-provided high-water mark,
not an unsupported wall-clock freshness claim. Owner pages bound the exclusive
cursor and immutable results to the observed high-water. An empty page before
that mark is missing history, not completion. Genesis plus all revisions rebuilds
the same view as checkpoint/resume. Snapshots replace read-model state; they do
not reapply financial effects to the simulator.

`AccountStore` persists checkpoint bytes and the applied revision together in
projector-owned storage. `checkpoint` retains state and all duplicate fingerprints. `restore`
checks version, size, integrity, receipt census, latest digest and balances.
Restore requires the authenticated original genesis and rejects a changed account,
run, configuration, plan, policy or funding baseline before exposing a view.
Authenticate and fence checkpoint storage separately. The checksum cannot detect an
authorized rollback or maliciously rewritten checkpoint. Replay never confers
financial authority and cannot reset sticky breaches or refresh valuations.

Apply projector migration 0003 to the private projector schema before using
the account store. Grant the projector role `SELECT`, `INSERT`, and `UPDATE`
on `edgeagent_account_views`. Bind the reader to a verified owner, original
account/run context and the configured caller scope before invoking the store.
The projector uses only the owner export and its own database grants.

After a gap, catch up through bounded owner pages up to the first observed
high-water, then retry the delivery. Each page commits its view and progress
together. Owner reads happen between database transactions. Restart uses a new
store against the same checkpoint and original owner genesis. To rebuild, prepare
empty projector storage and replay the same scoped owner export. Keep the old
projection available until the replacement has reached the required revision.

## Bounds and compatibility

Records are versioned `edgeagent.account-audit.v1` owner exports, not new registry
CloudEvents. Existing admission/execution/settlement v1 schemas remain unchanged.
Decode rejects unknown versions/fields before use and bounds input at 1 MiB.
At most 4096 orders/positions and 32 valuations fit in one state; byte exhaustion
fails closed rather than truncating history. Pages contain 1..=8 records (up to
8 MiB); checkpoints fit within 3 MiB. Explicit projection capacity is 1..=8193
revisions including genesis, covering the finite base schedule and postlude.

Capture replays existing bound order journals one at a time and aggregates retained
financial receipts. This favors correctness for bounded synthetic runs, not a
claim of hot-account throughput. Existing transaction budgets still apply;
production load/incremental capture qualification belongs to M10. No new dependency
or private journal representation leaks into the export contract.

Migration 0004 is additive; apply it before rolling workers and grant runtime
SELECT/INSERT only on `simulation_account_audit`. Do not grant UPDATE/DELETE.
Existing accounts with nonzero revisions and no retained genesis cannot enroll
by copying their current balance: new mutations fail `audit_history_missing`.
Run them to completion with the old version or start a separately identified,
explicitly funded new run. No financial backfill or reconstruction is guessed.
Rollback pauses ingress and preserves all immutable records. An older writer
must not resume a logged run because it would omit later revisions.

## Historical evaluation export

Migration 0005 adds nullable checkpoint and pair-digest columns to the audit
table. Apply it before upgrading writers. New genesis and transition rows capture
the root's exact run checkpoint in the same transaction as the audit frame. The
pair digest binds the checkpoint to the frame's account, run, configuration and
revision. It detects mismatched retained bytes. The verified principal and owner
storage remain the authority.

`export_evaluation_trace` is a distinct internal owner adapter read. It requires
the original account configuration and the existing verified account grant on
each page. It returns up to eight contiguous frame/checkpoint pairs and the owner
revision, following the same exclusive cursor as `export_audit`. Evaluation must
start at genesis and reach its expected final revision at a stable owner revision.
Missing history or invalid checkpoints refuse the page. Existing audit-only rows
remain readable through `export_audit`. Their continuation history cannot be
reconstructed from the current root. Start a fully retained run for evaluation.

Keep runtime access to the audit table append-only. Apply the additive migration
with the existing grant boundary. Rollback can leave the columns in place. If an
older writer commits audit-only rows, the resulting history is ineligible for
evaluation. This export stays inside the account owner boundary.

The compatibility proof loads legacy V1 rows before owner migration 0005 and
persists a projection before projector migration 0004. The migrations preserve
the audit-only export and the checkpoint. Older rows remain ineligible for
evaluation. The rehearsal keeps read grants for the legacy role and revokes its
audit `INSERT` grant at cutover. PostgreSQL then refuses the old write shape.
Keep the additive schema and preserved records when rolling readers back. This
proof exercises the legacy SQL shape and V1 export with synthetic credentials.

## Verification

`cargo xtask verify` includes protected `account-audit-contracts` discovery and
six named default replay/contract proofs. `cargo xtask verify --check
account-admission-processes` uses the disposable PostgreSQL Compose service and
adds real restricted-worker rebuild, rollback, crash/lost-result and risk-view
reconciliation. `cargo xtask verify --check sqlx-metadata` verifies checked
queries against migration 0004.

The account backup proof drives a synthetic dry-run account through a partial fill
and cancellation. The Compose service's native `pg_dump` backs up the fixture
schema, and `pg_restore` loads it into a fresh database on that same service.
The proof rebuilds the projection through the owner export, compares all revisions
and the final checkpoint, and checks that redelivering the final revision has no
effect. The archive is held in memory and the temporary database is dropped on
completion. The proof uses deterministic inputs and makes no inference requests.

The fresh-instance proof uses the same fixture and archive format. It starts a
separate container from the exact image used by the Compose service and restores
the schema with `--no-owner --no-acl`. The fixture owner creates the restricted
role on the target with schema usage, read access to the account and caller grant
tables, and `SELECT`/`INSERT` on the audit log. The worker logs in using that role.
The owner export rejects an ungranted caller, and PostgreSQL rejects `UPDATE`
and `DELETE` on retained audit records. The authorized export yields the same
revisions and checkpoint, including duplicate handling. The proof removes the
target container and its disposable volume. Cluster role backup, point-in-time
recovery, and deployed restore procedures require separate verification.
