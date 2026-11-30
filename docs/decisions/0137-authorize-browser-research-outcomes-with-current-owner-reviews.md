# ADR-0137: Authorize browser Research outcomes with current owner reviews

- Status: Accepted
- Date: 2026-11-30
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Gateway verifies browser identity and derives a caller scope from protected
configuration. Research checks current outcome disclosure rights for the
reviewed browser audience. MarketData independently authorizes every evidence
contribution to a published artifact under a distinct browser-outcome review.

## Context

[ADR-0136](0136-publish-the-browser-research-read-contract.md) publishes a
bounded outcome read. A Projection can lag revocation or a lifecycle change.
Research use authorizes automated processing.
[ADR-0110](0110-require-marketdata-serving-reviews.md) covers derived
explanations and [ADR-0117](0117-specify-owner-model-disclosure-policy.md)
covers a model recipient. Browser ranks and evidence references need a
separately reviewed purpose.

## Decision

### Browser identity

Gateway verifies an access token against the configured identity provider's
authenticated HTTPS [token introspection endpoint](https://www.rfc-editor.org/rfc/rfc7662.html).
Require an active access token with the expected issuer and API audience,
a subject, valid time bounds, and a provider profile that distinguishes access
tokens from ID and refresh tokens. Resolve the verified issuer and subject to
one scope in operator-controlled configuration. Resolve the logical browser
audience from trusted configuration for that scope. OAuth scopes and request
fields confer no application scope or disclosure authority. An invalid
identity yields 401, an unmapped subject or denied read yields 403, and an
unavailable required authority yields 503.

### Ownership of the read

Research owns current grants for this browser purpose. A grant names the
scope, logical browser audience, and exact browser schema digest. Require
observation permission before exposing pending, absent, or gap states.
Require separate current permission for the exact canonical artifact or
Abstention, or for the exact owner lifecycle fact. Lifecycle permission covers
status and effective time only. Abstention permission covers the allowlisted
reason and cutoff. Their grants must explicitly review those disclosures.

For a published artifact, Research authenticates the exact outcome, retained
decision, and complete evidence census. Every contributing evidence acquisition
must pass a fresh MarketData check, including evidence used in ranking but
absent from a display row. Research rechecks its grant and outcome lifecycle
after the evidence checks. Gateway serves the allowlisted Projection only
when it agrees with Research on the exact outcome or lifecycle fact. Refuse
an incomplete or inconsistent view and refuse a published artifact at or
beyond its expiry bound. An observed expiry fact is required for a 410 expiry
response. A current denial takes precedence over projected content.

### MarketData review and fresh check

MarketData owns an append-only, schema-owner-administered review. Key each
review by the sealed rights scope, logical browser audience, and exact schema
digest for the browser-outcome purpose. Derive the rights scope as SHA-256 of
canonical JSON plus LF, with kind
`market-data.browser-outcome-rights-scope.v1` and the sealed string fields
`rights`, `principal`, `account`, `source`, `instrument`, `listing`,
`endpoint`, `audience`, `storage`, `semantics_id`, `semantics_revision`,
`precision`, and `market_scope` in its data. Include the full sealed rights
pin. The operator reviews all fields the pinned schema may disclose across
that scope. Agreements requiring narrower controls deny until supported.

Record the authenticated reviewer, agreement reference, consecutive revision,
allow, deny or revoke decision, and inclusive start and exclusive expiry.
Choose the latest revision before checking validity. Superseded or missing
rights, unusable storage, and retired evidence refuse. Resolve the acquisition,
publication hash and evidence object against retained owner records. Check
underlying current rights, intact retention and the explicit browser review
on each request.

The internal request carries a fresh challenge and the exact Research scope,
request, artifact, decision, cutoff, acquisition, publication hash, evidence
digest, browser audience, and schema digest. The allow snapshot echoes that
request with the owner rights scope, positive review revision, check time,
exclusive expiry, and review and retention bounds. Decode at most 2 KiB for
requests and 4 KiB for snapshots. Use canonical JSON with one final LF and
reject other versions, encodings, and fields.

## Alternatives considered

Reusing explanation or acquisition rights would extend approvals to a
different disclosure. Using a Projection grant would couple current authority
to event delivery. Using a cached allow would delay the effect of revocation.

## Consequences

The typed snapshot records a single authenticated MarketData check. Its
contents confer no independent authority. The caller must use a fresh
challenge, verify the reply from the configured owner, and check its exact
binding and time. Owner revocation affects subsequent checks. A successful
check cannot recall bytes already delivered.

## Compatibility and migration

The new internal contract is additive. The published browser schema and
digest remain valid. Land the owner review ledger and current checks before
Gateway can activate the route. Existing grants establish only their
original purposes. Later activation requires an installed identity provider,
isolated authenticated owner connections, and an explicit browser profile.

## Security and operations

Keep tokens, private review records, and owner diagnostics out of browser
responses and logs. Send tokens only to the configured HTTPS introspection
endpoint, with no redirects or response caching. Authenticate each owner
connection independently, with no cross-service database reads. Keep
browser responses same-origin and use `Cache-Control: no-store`. Disable
the route for rollback and retain the review history.

## Validation

Test exact canonical bytes, purpose separation, all subject and recipient
substitutions, and review and retention boundaries in both JSON map-order
modes. Before activation, prove the verified identity mapping, per-read owner
checks, revocation, stale Projection refusal and compatibility with the
published OpenAPI contract using synthetic evidence.
