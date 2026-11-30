# ADR-0136: Publish the browser Research read contract

- Status: Accepted
- Date: 2026-11-30
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Publish a versioned OpenAPI document and exact-byte SHA-256 at a reviewed source
revision. The first read exposes an allowlisted Research outcome under verified
browser identity and current disclosure authorization.

## Context

[ADR-0131](0131-publish-digest-bound-source-contracts.md) establishes independent
browser contract identity. The UI needs a stable input for client generation.
The existing Gateway serves exact owner records to a trusted local operator.
Browser disclosure needs its own boundary and response vocabulary.

## Decision

Publish one same-origin read for the request's outcome. The Gateway derives
scope from verified browser identity. The published shape contains approved
ranking and evidence references, or a bounded Abstention reason. A closed
artifact exposes only the observed lifecycle status, request identity, and
effective time.

Use an OpenAPI 3.1 document and a sibling exact-byte SHA-256 manifest at an
immutable source revision. Use a separate identity and disclosure authorization
slice to activate the route and verify the runtime response against this schema.

## Alternatives considered

- Reusing canonical operator payloads would bind the browser to private record
  structure and operator authority.
- Publishing with the service image would couple client generation to
  unrelated runtime releases.
- Activating the read as part of publication would require an approved browser
  identity and outcome disclosure policy to be available in the same change.

## Consequences

The UI can verify and generate against a narrow, reproducible contract. The
authorization slice must establish current rights and implement the bounded
projection before serving responses.

## Compatibility and migration

Treat the versioned schema bytes as immutable. Publish a new version when the
schema changes and qualify coexistence before migrating clients. The source
publication requires no runtime or database migration.

## Security and operations

The browser supplies only the request identifier. Current authorization gates
all outcome disclosure, including closure metadata. Authenticated unknown
requests are looked up only within the derived caller scope. Use fixed response
codes and no-store headers. Dereference and evidence access require their own
authorized contracts.

## Validation

Verify the exact SHA-256 and pinned version. Exercise synthetic response
fixtures against the schema, including refusal of private fields, ambiguous
observations, unsafe numeric values, and evidence on closed outcomes. Qualify
identity, scope isolation and current rights with the later runtime adapter.
