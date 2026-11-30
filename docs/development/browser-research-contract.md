# Browser Research outcome contract

## TL;DR

- Pin the versioned [OpenAPI document](../../crates/contracts/browser/research-outcome/1.0.0/openapi.json)
  and its [SHA-256 manifest](../../crates/contracts/browser/research-outcome/1.0.0/manifest.json)
  at the same reviewed source commit.
- The first contract describes one scoped read. Runtime activation requires
  the separately approved browser identity and disclosure boundary.
- Verify with `cargo xtask verify --check browser-research-contracts --python python3`.

## Pin the publication

Retrieve the two files from a trusted exact Git commit. Compare the manifest's
contract identity `edgeagent.gateway.browser.research-outcome` and its version
`1.0.0` to the intended pin. Verify `sha256sum openapi.json` against `sha256` in
the manifest using the exact retrieved bytes. Pin the source revision and digest
in the UI before generating the client. OpenAPI's `info.version` identifies the
publication independently of backend image versions. Changes to the published
bytes need a new contract version.

## Outcome read

The browser contract defines `GET /browser/v1/research-requests/{request_id}/outcome`.
The sole input is a bounded request identifier. The Gateway derives scope from
verified browser identity and requires current disclosure authorization. The
OpenAPI authorization extension records these requirements independently of the
identity mechanism selected during activation.

| HTTP status | Body | Meaning |
| --- | --- | --- |
| 200 | `artifact` | Published outcome with approved ranking, exact artifact digest, cutoff, expiry bound, and evidence references. |
| 200 | `abstained` | Terminal outcome with the request's decision cutoff and a stable reason. |
| 202 | `pending` | The scoped Projection has observed a request awaiting an outcome. |
| 400 | `invalid_request` | Malformed request identifier. |
| 401 | `unauthenticated` | Verified browser identity is required. |
| 403 | `forbidden` | Authorization refused the disclosure. |
| 404 | `not_observed` | No observation in the authorized Projection for this request. |
| 409 | `gap` | The Projection reports a gap. |
| 410 | `expired`, `invalidated`, `withdrawn`, or `corrected` | Observed lifecycle status, request ID, and effective time. |
| 503 | `unavailable` | The Gateway cannot establish an authorized, consistent view. |

All responses require `Cache-Control: no-store`. The response carries scoped
observations. Owner validity and current disclosure rights require separate
authoritative checks. The decision cutoff, configured expiry bound, evidence
availability, and observed lifecycle effective time have distinct meanings.
The runtime must fail closed when it cannot establish disclosure rights, the
artifact is beyond its validity bound, or it cannot represent the facts within
the contract. Scores and Unix milliseconds use integers in the exact JavaScript
integer range. Evidence digests are identifiers with no dereference capability.

## MarketData reviews

Apply MarketData migration 0014 after 0013 in the owner schema. Fresh
`offline-init` installations apply the ordered migrations. The owner uses
`edgeagent-market-data offline-browser-outcome-review ACQUISITION_ID` with
the existing offline profile and schema-owner database identity. Supply one
canonical JSON record on stdin, with sorted keys and a final LF. Its fields
are `agreement`, `audience`, `browser_contract`, `decision`,
`expires_at_ms`, `revision`, and `valid_from_ms`. The agreement and
audience are nonzero lowercase hex evidence IDs, and the browser contract
is the reviewed schema SHA-256. MarketData derives the rights scope from
the sealed admission for the acquisition. The command writes no stdout.

Start at revision 1. Append the next revision to allow, deny, or revoke.
An exact retry of the latest revision by the same actor succeeds. The latest
review governs even if its validity interval has ended or has yet to start.
The history retains the database session actor and timestamp.

The trusted local caller invokes
`edgeagent-market-data offline-browser-outcome-permit ACQUISITION_ID` with
the canonical owner request on stdin and the configured Research scope.
The owner verifies the exact retained publication and storage object, then
checks current rights, retention and review before returning the bounded
snapshot. Exit 77 means denied, 75 unavailable, and 65 invalid input or
owner data. Refusals provide no usable snapshot. The installed command uses
invented offline evidence. Research integration must authenticate this owner
exchange and validate the rest of the outcome under ADR-0137.

Run `cargo xtask verify --check research-evidence-processes --python python3`
against isolated PostgreSQL to qualify these commands. To roll back the
commands, stop their callers and keep migration 0014 and its review history.

## Research disclosure grants

Apply Research migration 0014 after 0013 in the Research schema. As the
schema owner, invoke `edgeagent-research offline-browser-outcome-grant`
with one bounded JSON object on stdin. Provide `read`, `revision`,
`valid_from_ms`, `expires_at_ms`, and `revoked`. Supply the normal
offline Research scope, schema and PostgreSQL settings.

The `read` object names `scope`, `audience`, `browser_contract`, and
`subject`. Use `{"kind":"observation"}` for scoped Projection
observations. For `artifact`, `abstention`, and `lifecycle` subjects,
also supply `request_id` and the SHA-256 `digest` of the exact canonical
Research record. Use the latest consecutive grant revision and an inclusive
start and exclusive end. The ledger records the owner session actor and
timestamp. An exact same-actor retry succeeds. A newer revoked, future or
expired revision refuses the read.

The trusted local read caller runs
`edgeagent-research offline-browser-outcome-authorize` with that `read`
object. Set `EDGEAGENT_RESEARCH_BROWSER_AUDIENCE` and
`EDGEAGENT_RESEARCH_BROWSER_CONTRACT` in the protected caller profile.
Research checks the terminal fact against its retained state. For an
artifact, configure the existing MarketData owner process installation.
Research checks the one retained acquisition snapshot that supplies the
whole evidence census, then rechecks its grant and lifecycle and verifies
the exact MarketData permit again. Incomplete evidence binding refuses
the read. Observation, Abstention and lifecycle grants authorize their
bounded facts without disclosing MarketData evidence.

Use a bounded process invocation of the installed binary with a controlled
environment. Exit 0 and empty stdout authorize only that call. Exit 77
means denied, 65 means invalid input, and 75 means unavailable or unusable
owner state. The browser GET is a separate consumer. To roll back, stop
callers and retain the additive grant ledger.

## Boundaries and verification

The source publication contains schema and digest only. Consult
[ADR-0136](../decisions/0136-publish-the-browser-research-read-contract.md) for
the activation boundary and
[ADR-0137](../decisions/0137-authorize-browser-research-outcomes-with-current-owner-reviews.md)
for current ownership, disclosure reviews, and verified identity mapping.
The [owner authorization contract](../../crates/contracts/src/browser_outcome_authorization.rs)
binds a fresh MarketData check to its exact subject and browser audience.
Run `cargo test --locked -p edgeagent-contracts --test browser_outcome_authorization`
for its canonical wire and binding checks. The existing
[local operator queries](gateway-queries.md) have a different trust profile.
The publication gate checks the schema digest, operation surface and synthetic
responses. Runtime authorization and Gateway-to-browser conformance will be
qualified when the route is enabled.
