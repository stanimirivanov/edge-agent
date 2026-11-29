# ADR-0133: Authorize local account history by peer UID

- Status: Accepted
- Date: 2026-11-29
- Milestone: M08 - Durable projections and evaluation
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Execution Simulator can serve read-only account history through a Linux Unix
socket. The owner maps one kernel-verified UID to one configured principal and
checks the current account grant on every page.

## Context

Account audit revisions and evaluation continuations remain in the owner
database. A peer such as Audit Projector needs a supported way to read bounded
pages without database credentials. An account grant confers access only after
the owner has verified the caller's identity.

## Decision

Opt in with the `serve-account-history` command. Bind one account, exact
configuration, retained run manifest and UID-to-principal mapping at startup.
Accept one bounded, versioned request per socket connection, read the UID from
the kernel and resolve the grant in PostgreSQL. Return exact contiguous audit
frames and, for evaluation reads, the same-commit continuations validated
against the original run. An expected high-water that differs from the observed
revision refuses the entire page. Unavailable or invalid records likewise
refuse the page.

## Alternatives considered

- Giving the projector database access would cross the owner's private storage
  boundary and spread the grant and validation rules across services.
- Loopback TCP would require a separate credential scheme to distinguish callers
  on the same host.

## Consequences

The consumer can use the existing owner history through an explicit service
boundary. The socket supports co-located processes with distinct, controlled
OS identities. Grant removal applies to subsequent page checks. A read that
passed its grant check can still finish. Shared UIDs share the same authority.

## Compatibility and migration

Use the existing tables and encodings. Legacy audit-only history remains
readable as audit frames. Evaluation still requires an original continuation.
Disabling the optional command rolls back the transport without changing the
database. Projector activation and deployed workload identity are separate.

## Security and operations

Provision a service-controlled socket directory and a separate reader role
with only the required schema usage and table reads. The request carries
pagination and page kind. Account and principal identifiers are selected by
the owner and never accepted from the request. Do not proxy the socket or
share the authorized UID with unrelated workloads.

## Validation

Run the protected account history process gate against disposable PostgreSQL
and synthetic records. Verify successful scoped paging, exact retained
continuations, denial of a mismatched UID and a revoked grant, and refusal on
changed high-water, invalid requests and unusable history.
