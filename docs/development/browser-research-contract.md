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
