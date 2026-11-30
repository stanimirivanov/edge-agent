# ADR-0134: Rebuild account views through the owner socket

- Status: Accepted
- Date: 2026-11-30
- Milestone: M08 - Durable projections and evaluation
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Audit Projector catches up account views through the authenticated owner
socket. Use the same replay in an empty projector schema to rebuild a view.

## Context

The simulator owns the account, order and risk histories. The projector owns
the disposable view and its checkpoint. ADR-0133 defines the local owner
socket and the account grant at the page boundary.

## Decision

Bind the finite catch-up command to one configured caller scope, one account,
one protected socket path and one kernel-verified owner UID. Start with the
original genesis and pin the owner revision for the continuation requests.
Validate page and frame formats before replay. Commit each valid page using
the existing checkpoint transaction. If a page fails, keep the prior committed
prefix and let a new invocation resume it.

Run the same command into an explicitly prepared empty projector schema to
rebuild. Verify the rebuilt checkpoint before switching any reader to it.
Keep the original schema available during recovery.

## Alternatives considered

- Owner-table reads would introduce shared credentials and bypass the owner's
  current grant check.
- Deleting the current view before rebuild would remove the last usable
  checkpoint while owner history is still being verified.

## Consequences

Catch-up runs on demand. If the owner advances while pages are being read,
a new invocation observes its new revision. Duplicate frames that reach the
same storage transaction are idempotent.

## Compatibility and migration

Use the existing v1 audit export and projector migration 0003. Rollback stops
the optional command. Any valid persisted view remains available for later
catch-up or rebuild.

## Security and operations

Use a projector role limited to its own schema. Keep the owner socket in a
protected pathname with a dedicated owner UID and use the existing owner grant
to authorize the projector UID. The command emits only the retained revision.

## Validation

Use real owner and projector processes with synthetic PostgreSQL histories.
Prove failure leaves a prior checkpoint intact, overlapping identical pages
apply once, and a fresh schema rebuild yields the same checkpoint bytes.
