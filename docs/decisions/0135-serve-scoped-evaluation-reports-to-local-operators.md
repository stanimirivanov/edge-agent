# ADR-0135: Serve scoped evaluation reports to local operators

- Status: Accepted
- Date: 2026-11-30
- Milestone: M08 - Durable projections and evaluation
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Expose exact retained evaluation reports to one configured operator UID and
scope through a protected local Unix socket.

## Context

ADR-0132 retains an immutable report per scoped frozen plan. An operator
needs to distinguish a completed report from a pending registration and
retrieve it without owning projector database credentials. The existing
loopback Research views serve a different audience.

## Decision

Run a separate read-only Audit Projector command and bind one dedicated Linux
UID to one configured caller scope. Verify the kernel peer UID before accepting
the request, then match the requested scope before querying one exact plan
digest. Resolve the registration and report together. Validate retained
digests, the report's plan binding and its synthetic evidence class before
sending the original bytes.

Return metadata-only outcomes for incomplete, unknown, denied, invalid and
unavailable requests. Completed responses include the exact digest and mark
the result as a single synthetic path. Review for performance claims has its own
authority and follows a separate milestone slice.

## Alternatives considered

- Adding a route to the trusted loopback Research server would make local
  connectivity the only operator check and mix the two audiences.
- Granting operators direct database access would expose the private
  persistence schema and bypass the scoped read contract.

## Consequences

Operators need the configured UID and filesystem access to the socket. The
same plan digest can be independently registered in different scopes. Read
access to one scope confers no access to other scopes.

## Compatibility and migration

The command uses projector migration 0004 and existing v1 report bytes.
Stopping the optional command rolls back the transport.

## Security and operations

Give the service login read-only grants on the two evaluation tables. Keep
the socket directory under operator control and use a dedicated caller UID.
The service handles one bounded request per connection and writes no report
or plan content to runtime logs.

## Validation

Exercise the packaged command against disposable PostgreSQL. Check byte identity,
evidence labels, scope and UID denial, missing and incomplete registrations,
mismatched plan binding and a revoked database read grant.
