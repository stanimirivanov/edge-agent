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

## Mixed-version upgrade and rollback

The compatibility gate builds the actual private `account-worker` from
`63b34f508a266ac7027d637fe64dfc41455ffc7d`, the last commit before owner trace
migration 0005. It builds Execution Simulator and Audit Projector from
`dbb8741c08193462c96be839cf0aeeec0eb389fd`, the last commit before the report
socket, alongside both current executables. Use a full checkout so the harness
can archive the pinned ancestors and build with their lockfiles.

| Phase | Qualified behavior on synthetic state |
|---|---|
| Before cutover | The historical worker commits audit-only history. The projector retains its checkpoint before migration 0004. |
| Additive upgrade and writer fence | Owner migration 0005 and projector migration 0004 preserve the old history and projection. The old worker retains read grants and its fresh write is refused. The current worker uses a separate append grant and commits the next revision with a same-commit continuation. |
| Mixed-version account reads | Each combination of previous and current simulator and projector reads the upgraded state. Fresh rebuilds match the retained checkpoint byte for byte. |
| Reader rollback | The previous projector resumes the existing checkpoint with the current owner. Resume the report socket with the current projector and read the same report bytes and digest. |

Keep the additive schema applied during reader rollback. The previous projector
supports account catch-up and predates the report socket. Keep report records in
the upgraded database while switching binaries. Consider retiring an old
writer's access only after all authorized writers have moved to the new
revision and rollback no longer requires that writer. Legacy audit records
remain readable while retained. Their absent run continuations stay absent.

The gate qualifies these source-pinned binaries against disposable PostgreSQL.
Deployed rollout, signed image identity and point-in-time recovery have
separate qualification boundaries.

## Local account history socket

[ADR-0133](../decisions/0133-authorize-local-account-history-by-peer-uid.md)
defines the opt-in `edgeagent-execution-simulator serve-account-history` mode.
Provision a dedicated socket directory and keep its pathname under trusted
operator control. The directory must exist and deny group and other writes.
The service binds a new socket with mode `0660`. Give the intended client
filesystem access and run it under the configured dedicated UID. Stop the
service before removing a stale socket. A preexisting path prevents startup.

| Setting | Value |
|---|---|
| `EDGEAGENT_ACCOUNT_HISTORY_SOCKET` | Absolute pathname for the new Unix socket. |
| `EDGEAGENT_ACCOUNT_HISTORY_UID` | Decimal numeric UID of the allowed caller, as seen by the owner. |
| `EDGEAGENT_ACCOUNT_HISTORY_PRINCIPAL` | Nonzero 32-digit lowercase hex principal in the existing account grants. |
| `EDGEAGENT_ACCOUNT_HISTORY_ACCOUNT` | 32-digit lowercase hex account identity. |
| `EDGEAGENT_ACCOUNT_HISTORY_CONFIGURATION` | 64-digit lowercase hex admission-configuration digest. |
| `EDGEAGENT_ACCOUNT_HISTORY_MANIFEST` | Owner-controlled regular file with the exact retained P05 canonical run manifest. |
| `EDGEAGENT_SIMULATOR_SCHEMA` | Private owner schema, starting with `sim_` and using lowercase ASCII letters, digits and underscores. |
| `EDGEAGENT_POSTGRES_URL` | Connection for a dedicated role with schema usage and SELECT on `simulation_account`, `simulation_account_grant` and `simulation_account_audit`. Apply migrations through 0005 before starting. |

Send one JSON object per connection, at most 512 bytes, then shut down the
write half and read the response through EOF. The owner serves one request at
a time with a ten-second connection deadline. For example:

```json
{"version":1,"kind":"audit","after":0,"limit":2,"expected_high_water":7}
```

Use `audit` for frames or `evaluation` for frames paired with same-commit
continuations. The limit is 1–8. Omit `after` (or send null) to start at genesis.
On success, the response contains `version: 1`, `owner_revision` and an ordered
`records` array. Each entry contains the canonical `frame` object and, for
evaluation only, the lowercase hexadecimal `checkpoint`. The cursor is
exclusive. A cursor exactly at the high-water returns an empty page.

Omit `expected_high_water` on the first read, then pin the observed revision
on subsequent reads of a fixed snapshot. With a pin mismatch, discard the
partial snapshot and restart. A refusal contains only `error` with code
`denied`, `invalid_request`, `high_water_changed`, `history_unavailable` or
`unavailable`. Treat a timeout, disconnect or incomplete response as a failed
page. Legacy rows without continuations still support audit reads and cause
evaluation reads of those rows to return `history_unavailable`.

## Projector catch-up and rebuild

Use `edgeagent-audit-projector offline-account-catch-up` with the existing
`EDGEAGENT_POSTGRES_URL`, `EDGEAGENT_PROJECTOR_SCHEMA` and
`EDGEAGENT_PROJECTOR_SCOPE` settings. Apply projector migration 0003 in the
private schema. The projector login needs schema usage and SELECT, INSERT and
UPDATE on `edgeagent_account_views`. It needs no simulator database access.

Set `EDGEAGENT_PROJECTOR_ACCOUNT_SOCKET` to the absolute owner socket path,
`EDGEAGENT_PROJECTOR_ACCOUNT_OWNER_UID` to the owner's numeric UID as observed
from the projector, and `EDGEAGENT_PROJECTOR_ACCOUNT` to the expected lowercase
hex account identity. Follow the protected directory and separate UID guidance
above. The projector checks the peer UID on each connection before sending a
request. The owner still checks the projector's current account grant.

The command reads genesis and pins the observed owner revision. It resumes at
the committed projector revision and commits each complete ordered page. On
success stdout contains the retained revision. A grant refusal, gap, changed
high-water or unavailable owner exits with a failure and leaves any committed
prefix usable on retry. To rebuild, prepare an empty projector schema and
repeat the command with the original scope and owner binding. Keep the
existing schema available until the rebuild is verified.
See [ADR-0134](../decisions/0134-rebuild-account-views-through-the-owner-socket.md).

## Verification

`cargo xtask verify --check account-history-processes` runs the packaged
owner command against disposable PostgreSQL with synthetic inputs and a
restricted reader login.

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
