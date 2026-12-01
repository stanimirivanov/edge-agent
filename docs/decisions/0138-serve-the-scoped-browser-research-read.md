# ADR-0138: Serve the scoped browser Research read

- Status: Accepted
- Date: 2026-12-01
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Expose the approved GET through an opt-in Gateway browser listener. Verify
identity over HTTPS and use the exact Research owner check for every response
that carries a scoped observation or terminal fact.

## Context

[ADR-0136](0136-publish-the-browser-research-read-contract.md) publishes the
browser schema and [ADR-0137](0137-authorize-browser-research-outcomes-with-current-owner-reviews.md)
defines its identity and authorization boundaries. The Research and MarketData
owner commands are available in the offline installation. Existing Gateway
admission and operator queries run under a different authority.

## Decision

Run `edgeagent-gateway serve-browser` with a separate loopback listener behind
the trusted same-origin TLS proxy. The listener serves the single browser GET.
The deployment routes only that path to it. Require a canonical HTTPS browser
origin in configuration. When a request sends Origin, it must match.

Configure one HTTPS issuer and introspection endpoint, an API audience,
authenticated client credentials, an exact allowlist of subjects, and one
Research scope and logical browser audience per browser process. The trusted
profile maps each allowed issuer and subject to that scope and audience.
Require the provider's introspection response to distinguish access tokens
with `token_use: access`. Check issuer, subject, audience and validity each
time. The OAuth scope and any caller-supplied scope headers confer no authority.

Fetch the bounded scoped Audit Projection and construct the approved response.
Check Research authority for each scoped observation or exact terminal fact.
The configured Research subprocess receives only the necessary owner profile
and exact subject. An empty successful result authorizes that invocation.
Research independently invokes MarketData for a published artifact. Refuse a
stale fact or inconsistent Projection. Recheck the published artifact's expiry
before emitting the response.

## Alternatives considered

Sharing the operator listener would make proxy exposure depend on routing
rules for privileged paths. Accepting identity headers would move verification
out of Gateway and require a separately qualified trusted forwarding boundary.
Retaining allow decisions would delay the effect of revocation.

## Consequences

An unconfigured browser listener is absent. Each installed browser process
uses the scoped Projector and owner profile selected by its operator.
Authentication and owner availability directly affect each authorized read.

## Compatibility and migration

The published OpenAPI schema bytes are immutable. The existing operator profile
and wire formats continue to serve their own consumers. Install and populate
the owner migrations and reviews before activating the browser profile. Stop
the browser listener or remove its proxy route for rollback.

## Security and operations

Treat the loopback Projector, installed binaries, executable locations and
configuration as private deployment dependencies. Proxy client traffic over
TLS and isolate the listener and credentials from untrusted local processes.
Transfer access tokens only to the configured HTTPS introspection service.
Emit payload-free refusals and prevent response caching.

## Validation

Verify the browser route with a synthetic HTTPS identity provider, scoped
Projection fixtures and owner-process replies. The protected repository
gate also verifies the exact published schema and the existing owner tests
exercise fresh Research and MarketData authorization with synthetic evidence.
