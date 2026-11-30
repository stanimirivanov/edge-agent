# Persistent Research projector and internal queries

## TL;DR

- The projector owns its schema, checkpoint/inbox and opaque applied-delivery marker.
- ACK only after commit; unresolved owner conflicts preserve the prior checkpoint as a gap.
- Internal GETs enforce a fixed trusted scope; absence means not observed, not rejection.
- Prepare schema/topology explicitly and rebuild only disposable projector state.

## Configuration and activation

The binary keeps its descriptor commands and adds `offline-track`, `offline-once`,
`offline-worker` and `serve`. All modes require loopback `EDGEAGENT_POSTGRES_URL`
(no query/fragment routing overrides), `EDGEAGENT_PROJECTOR_SCHEMA` (a `projector_`
prefix, lowercase ASCII/digits/underscore, at most 63 bytes) and
`EDGEAGENT_PROJECTOR_SCOPE` (1–64 ASCII letters/digits/period/underscore/hyphen).

Apply [projector migration 0001](../../services/audit-projector/migrations/0001_research_projection.sql),
[projector migration 0002](../../services/audit-projector/migrations/0002_explanation_checkpoint.sql)
and all inbox migrations to the same independent private schema before activation.
Startup never upgrades or creates it. Use a runtime role with required projection/
inbox/quarantine permissions, no DDL/TRUNCATE/trigger-disable privileges and no peer
owner-table access. All data here is a disposable projection, not Research ownership.

`offline-track` reads a bounded canonical Research Request record from closed stdin
and records an independently trusted anchor as pending. This is an operator-only
tracking assertion, not Gateway/business acceptance. `offline-once` reads one bounded
canonical Research owner envelope and projects it; its manual delivery key is not
a broker offset. Both inputs are capped at 262144 bytes before decoding.

`offline-worker` also requires loopback `EDGEAGENT_NATS_URL`, explicit
`EDGEAGENT_PROJECTOR_STREAM`, `EDGEAGENT_PROJECTOR_CONSUMER` and
`EDGEAGENT_PROJECTOR_MAX_MESSAGES` (1–16). Provision a durable pull consumer with all five
Research subjects (PUBLISHED, ABSTAINED, lifecycle CHANGED, decision DECISION and
explanation RECORDED), no broad single filter, explicit ACK,
at least 60-second ACK wait, three maximum deliveries and 1–32 pending ACKs. The
consumer validates actual subject against payload route before projection. SIGINT/
SIGTERM stop intake; each operation is bounded. No topology or deployment is created.

For Simulation account views, use the separate
[account catch-up and rebuild command](account-audit.md#projector-catch-up-and-rebuild)
with projector migration 0003 and a local owner socket.

For retained evaluations, use the separate
[operator report socket](frozen-evaluation.md#operator-report-reads) with
projector migration 0004 and a dedicated read-only login.

## Atomic projection and unresolved input

The [store](../../services/audit-projector/src/store.rs) validates existing Research
terminal publication identity, source, schema, scoped subject/partition, request
binding and canonical outcome bytes. Trusted owner data can supply the initial
request independently of checkpoint storage. A scoped row lock serializes competing
writers; READ COMMITTED, five-second lock and fifteen-second statement timeouts apply.
Checkpoint, inbox and successful applied-delivery key commit together. Duplicate
inbox deliveries commit no new domain/progress writes, including process/response
loss recovery. The key is opaque per-delivery evidence, not global consumer position
or an inferred stream high-water mark. Local view revision is zero/one before lifecycle, then one plus owner lifecycle count and any observed decision companion.

Conflicting authenticated owner data or source/ID envelope reuse commits one bounded
unresolved envelope/key while preserving the checkpoint/applied marker. The first
conflict is retained. Missing lifecycle predecessors can be backfilled and the retained
missing event retried to clear its gap atomically; other conflicts stay blocked.
An inbox identity conflict rolls back that transaction before a separate diagnostic
gap transaction. No new successful inbox receipt/progress is recorded for unresolved
work. It is NAKed after fifteen seconds, not ACKed or automatically discarded.
At the broker delivery ceiling it remains unresolved for operator intervention.
Malformed, foreign-scope and misrouted messages are quarantined before termination;
storage/corruption failures remain retryable and do not become successful projection.
See [Research lifecycle](research-lifecycle.md) for the owner route, backfill and upgrade rules.

## Historical explanation intake

The companion event must come from the Research route and bind the exact artifact
and decision in the scoped checkpoint. The projector also checks inherited
partition, correlation and trace metadata against the retained artifact inbox
proof. A companion with missing predecessors receives the ordinary delayed retry
without seeding a view, recording a receipt or blocking artifact reads.
Conflicting companions and invalid bindings go through quarantine. Exact
redelivery leaves both the checkpoint and delivery marker intact.

Apply migration 0002 and deploy EARP4-capable readers before enabling the fifth
consumer subject. The wider check supports the reducer's full checkpoint bound.
The status, outcome and decision routes have no dedicated companion fields or content. Before rolling
back to a reader that only supports EARP1–EARP3, stop intake and rebuild the
disposable projection from the original four subjects.

## Internal read API

`serve` requires explicit loopback `EDGEAGENT_PROJECTOR_LISTEN`, for example
`127.0.0.1:8081`. All local callers are trusted as the configured operator; do not
expose/tunnel this profile. Origin headers and nonlocal Host names are refused.
There is no HTTP write surface, CORS, public login or Gateway route in this slice.

| GET path | Result |
|---|---|
| `/internal/v1/research-requests/{scope}/{id}` | 200 metadata with `scope`, `request_id`, `projection_revision`, `status`, `applied_delivery_key` |
| `/internal/v1/research-requests/{scope}/{id}/outcome` | 200 exact canonical artifact/abstention record bytes for an intact non-gapped terminal view |

Metadata status also includes lifecycle `invalidated`, `expired`, `withdrawn` and
`corrected`, with optional last `lifecycle` fact. Closed outcome GETs return 410.
Initial metadata status is `pending`, `artifact`, `abstained` or `gap`. Pending is a known
tracked request with no terminal fact; it is not rejection. Not-yet-observed IDs
return 404 `not_observed`, also not authoritative rejection. A pending outcome is
202; a gapped outcome is 409 `gap`; foreign scope/Origin/Host is 403, invalid ID 400,
and corrupt/unavailable storage 503 `unavailable`. No raw SQL/payload diagnostic is
returned. Reads have a five-second deadline and bounded output. Terminal queries
restore the checkpoint and revalidate its original inbox publication before returning
bytes; missing/changed proof fails closed. Internal snapshots may lag the owner and
never establish current validity, entitlement, global currency or lifecycle status.

## Authorized explanation reads

Set `EDGEAGENT_PROJECTOR_RESEARCH_AUTHORITY_URL` to the literal loopback HTTP
origin of the [Research read authority](explanations.md#current-research-read-authorization)
and `EDGEAGENT_PROJECTOR_EXPLANATION_AUDIENCE` to the same reviewed audience ID.
Set both together. The origin accepts no credentials, path, query, fragment
or DNS name. Unset both to disable successful explanation reads.

GET `/internal/v1/research-requests/{scope}/{id}/explanation` returns 200 with
the exact canonical companion bytes only after the retained checkpoint and
companion inbox proof agree and Research freshly authorizes the same scope,
request, companion digest and audience. The projector accepts only the
documented empty, non-cacheable owner decisions. It sends no inbound headers,
follows no redirects and makes no automatic retries. At most four owner
checks run concurrently, with a six-second owner deadline and an eight-second
end-to-end bound.

All explanation responses are non-cacheable. Pending, missing, gapped and
closed views return 202, 404, 409 and 410 respectively. Foreign scope or
denial returns 403. Missing configuration, corrupted proof, owner unavailability
or an unexpected reply returns 503. Errors expose no companion content.

The v1 status revision counts only terminal, decision and lifecycle facts.
Internally, the reducer and checkpoint also count the explanation, while
the status wire contract keeps the revision Gateway already validates.

## Verification, rebuild and rollback

`cargo xtask verify --check projector-query-contracts --python python3` runs default
credential-free HTTP refusal, local configuration, descriptor and diagnostic tests.
With loopback PostgreSQL, run
`cargo xtask verify --check projector-postgres --python python3` for real pending/
terminal/unknown/gap/corruption/availability HTTP semantics, exact bytes, duplicate
process restart and checkpoint/inbox/marker rollback at statement, deferred commit
and observed killed-worker boundaries. With PostgreSQL/NATS, run
`cargo xtask verify --check projector-broker --python python3` for actual ACK,
duplicate worker restart, both owner routes, misroute quarantine and unresolved
conflict without progress advancement. Default verification protects exact ignored
proof discovery; local-platform CI includes these opt-in suites.

Canonical SQLx assembly includes the new migration; commit generated metadata and
report missing pinned CLI/Compose prerequisites accurately. Stop intake before a
rebuild: reset disposable projection/inbox and consumer progress together and replay
authenticated retained owner publications. Do not delete inbox proofs independently,
rewrite authoritative data, skip unresolved input or assume checksum equals storage
authentication. Rollback stops serving/intake and preserves disposable state until a
coordinated rebuild. [Gateway queries](gateway-queries.md) expose these observations
and [lifecycle transitions](research-lifecycle.md).

## M05 mandatory execution

[Validated publication](validated-publication.md) supersedes the staged activation
boundary: new completions require complete canonical configuration, sealed validation,
current exact approval and atomic companion retention/publication. Historical receipts
keep explicit legacy absence. Upgrade projector/Gateway metadata readers and add the
decision consumer subject before activation; retained outcomes remain byte-identical.
