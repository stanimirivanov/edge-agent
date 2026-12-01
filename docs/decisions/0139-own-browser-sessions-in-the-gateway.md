# ADR-0139: Own browser sessions in the Gateway

- Status: Accepted
- Date: 2026-12-01
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

An opt-in same-origin listener owns browser sessions established through a
dedicated Keycloak realm. The browser holds an opaque cookie. Gateway holds a
bounded, short-lived access token and checks current identity and disclosure
for each protected read.

## Context

[ADR-0136](0136-publish-the-browser-research-read-contract.md) establishes the
independently pinned Research read. [ADR-0137](0137-authorize-browser-research-outcomes-with-current-owner-reviews.md)
defines verified identity and current disclosure requirements.
[ADR-0138](0138-serve-the-scoped-browser-research-read.md) provisions a dedicated
browser listener with a bearer profile. A browser needs an explicit sign-in and
a bounded session while keeping OAuth tokens inside the authorized services.

## Decision

Publish the [Gateway session controls](../development/browser-sessions.md) as
their own versioned OpenAPI document and exact-byte digest. A separate opt-in
mode registers sign-in, callback, status and local sign-out on the browser
listener. The Authorization Code grant uses S256 PKCE and a confidential login
client. Discovery, token exchange, JWKS and introspection use HTTPS in the
configured realm. The callback is registered to the exact browser origin and
always returns to the fixed Research path.

Store random login state, nonce, PKCE verifier and browser-bound attempt ID for
three minutes at most. Consume a matched attempt once before exchange. Retain
its association with the issued session until the attempt expires or local
sign-out, including when the sign-out request carries only the attempt cookie.
Verify the signed Keycloak ID token using a unique RSA signing key from realm JWKS.
Check the algorithm, issuer, exact client audience, authorized party if supplied,
time, subject, nonce, and access-token hash if supplied. Authenticate the access
token with a distinct confidential introspection client. Require the exact ID
token subject and the configured API audience. Login binds the resulting
identity to a random, host-only session cookie.

Store access tokens in the Gateway process. Bound the number of sessions and
pending attempts and bound concurrent provider requests. Authenticate the
current access token before each protected read. Continue to use the verified
issuer and exact mapped subject to derive scope and the current Research and
MarketData decisions to authorize disclosure. Serialize response construction
with local sign-out and sample session expiry at the same point.

## Alternatives considered

Passing OAuth credentials to browser code would expose them to the application
runtime. Shared storage would require its own access, availability and
revocation rules. Rolling refresh would require longer-lived credential
retention and refresh concurrency control. The initial profile uses single
instance storage and requires explicit sign-in after the access token expires.

## Consequences

Gateway restart clears sessions. Process capacity and provider availability
can require retry. Local sign-out deletes the Gateway session and leaves the
user's realm session available for later explicit sign-in. Gateway ignores
provider refresh tokens. The cookie profile refuses incoming Authorization;
the bearer-only listener remains separately configurable.

## Compatibility and migration

The Research outcome publication retains its original bytes and status
semantics. The session API is independently versioned. No database migration
or shared storage is required.

## Security and operations

Use a dedicated realm, exact redirect URI and protected credentials for each
client. Prefix the cookies with `__Host-` and require `Secure`, `HttpOnly` and
`SameSite=Lax`. Protect logout with exact Origin checking. Return bounded
status bodies with no-store framing. Keep provider messages and OAuth
credentials out of responses and process logs.

The profile uses ring's established RS256 verification over a restricted
Keycloak JWT and JWKS format. Provider URI and signing key selection stay
inside the Gateway. Unsupported JOSE header parameters fail validation.
The [dependency rules](../architecture/dependency-rules.md) record the
direct dependency rationale and replacement boundary.

## Validation

Protect the session digest, the Research outcome digest and exact HTTP test
identities in the default verification gate. Exercise the dedicated realm
with an isolated pinned Keycloak and real browser in focused verification.
