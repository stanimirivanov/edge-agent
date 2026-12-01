# Browser Research outcome contract

## TL;DR

- Pin the versioned [OpenAPI document](../../crates/contracts/browser/research-outcome/1.0.0/openapi.json)
  and its [SHA-256 manifest](../../crates/contracts/browser/research-outcome/1.0.0/manifest.json)
  at the same reviewed source commit.
- The dedicated `serve-browser` profile activates the one scoped read using
  the reviewed identity and owner authorization boundary.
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

## Gateway browser profile

Run `edgeagent-gateway serve-browser` in the trusted local installation.
Provision the scoped Audit Projector and the prepared Research and MarketData
owner profiles first. Terminate browser TLS at the same-origin proxy and
route the published GET to the dedicated loopback listener.

| Setting | Required value |
| --- | --- |
| `EDGEAGENT_GATEWAY_BROWSER_LISTEN` | Loopback socket address. |
| `EDGEAGENT_GATEWAY_BROWSER_ORIGIN` | Exact public HTTPS origin, without a trailing slash. |
| `EDGEAGENT_GATEWAY_BROWSER_SCOPE` and `EDGEAGENT_GATEWAY_BROWSER_AUDIENCE` | One operator-selected Research scope and reviewed logical browser audience. |
| `EDGEAGENT_GATEWAY_BROWSER_ISSUER` and `EDGEAGENT_GATEWAY_BROWSER_API_AUDIENCE` | Exact issuer and API audience expected in introspection. |
| `EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_URL` | HTTPS token introspection endpoint. |
| `EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CLIENT_ID` and `EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CLIENT_SECRET` | Protected client credentials for the endpoint. |
| `EDGEAGENT_GATEWAY_BROWSER_SUBJECTS` | JSON array of allowed subjects for the configured issuer. |
| `EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CA_PEM` | Optional PEM trust roots as text. Defaults to the system trust store. |
| `EDGEAGENT_GATEWAY_PROJECTOR_URL` | Audit Projector's literal loopback HTTP origin. |
| `EDGEAGENT_GATEWAY_BROWSER_RESEARCH_BINARY`, `EDGEAGENT_GATEWAY_BROWSER_RESEARCH_DATABASE_URL`, and `EDGEAGENT_GATEWAY_BROWSER_RESEARCH_SCHEMA` | Installed Research executable and prepared private Research schema. |
| `EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_BINARY`, `EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_ROOT`, and `EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_DATABASE_URL` | Installed offline MarketData executable, owner directory, and private store. |

In the default bearer profile, use an `Authorization: Bearer …` header.
The optional [Gateway session profile](browser-sessions.md) authenticates
the same read using a server-held access token. The provider must return an active
token of use `access` with the exact issuer, API audience, a mapped subject,
and valid issuance and expiry. The browser route requires a fresh Research
decision even when the Projection reports pending, absent, or gap. When the
Projection's terminal fact no longer matches Research, the owner refuses
the disclosure with 403, including when a projected artifact is already
expired. After a successful owner check, Gateway verifies the artifact's
expiry bound before responding. Every contract response has `Cache-Control: no-store`.

For a healthy read, send an active mapped token and request a known, reviewed
synthetic outcome through the same-origin proxy. Confirm the expected 200
response and `Cache-Control: no-store`. Pending, absent, and gap responses
also require current Research observation permission.

Each 503 emits a `gateway browser unavailable category=…` line to the
Gateway process's stderr. It contains only one of these categories.

| Category | Condition |
| --- | --- |
| `capacity` | All eight concurrent browser request slots are in use. |
| `introspection` | The HTTPS identity provider's reply or the token-check clock is unusable. |
| `projection` | Audit Projector could not provide a valid scoped response. |
| `owner` | The Research owner check did not produce a usable decision within its bound. |
| `expiry` | A Research-authorized artifact reached its expiry or Gateway could not verify its freshness. |
| `deadline` | The overall browser request exceeded 30 seconds. |

Cancellation or timeout of an outstanding Research invocation terminates its
dedicated Linux process group, including the MarketData check it launched.

The approved boundary is documented in
[ADR-0138](../decisions/0138-serve-the-scoped-browser-research-read.md) and
[ADR-0137](../decisions/0137-authorize-browser-research-outcomes-with-current-owner-reviews.md).
The [owner authorization contract](../../crates/contracts/src/browser_outcome_authorization.rs)
binds MarketData's fresh check to its exact subject and browser audience.
See the [local operator profile](gateway-queries.md) for the other Gateway
listener. Verify the browser profile with
`cargo xtask verify --check gateway-browser-runtime --check browser-research-contracts --python python3`.
