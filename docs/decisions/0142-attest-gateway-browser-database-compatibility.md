# ADR-0142: Attest Gateway browser database compatibility

- Status: Accepted
- Date: 2026-12-02
- Milestone: M09 - Multi-cloud deployment profiles
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Publish an exact pair of Research and MarketData migration fingerprints in the
Gateway deployment handoff v2. Qualify the pair with the packaged browser owner
commands and synthetic PostgreSQL. Rollback admission also requires an
independent observation of the target databases and target-profile evidence.

## Context

[ADR-0141](0141-attest-the-gateway-deployment-handoff.md) attaches the runtime
requirements and browser contract pins to the Gateway image. A successful
browser rehearsal without owner PostgreSQL leaves open which migration state a
candidate Gateway can read after a rollout.

## Decision

Use the handoff v2 predicate for future releases. Derive one fingerprint per
owner from the ordered migration identities and exact SQL checksums for its
schema, including its Inbox and Outbox migrations. Use the exact pair as the
compatibility unit. The release workflow binds the declaration to the image
digest, source tag and full source revision through the authenticated handoff.
The [release guide](../development/releases.md#postgresql-owner-compatibility)
defines the observation and fingerprint formats.

## Alternatives considered

A maximum migration version loses changes within a version and cannot express
the exact state of both owners. Version ranges would assert untested states.
Maintaining another signed artifact would create a second release verification
path for the same image.

## Consequences

A consumer can compare an independent, complete observation to the declared
pair. A missing, altered or additional migration record prevents a match.
GitOps continues to own the target-profile and rollback decisions.

## Compatibility and migration

The published v0.1.0 handoff remains verifiable as v1 and describes its
historical runtime and Browser API pins. The browser schema digests and
owner authorization rules retain their existing contract. Research and
MarketData continue to prepare their PostgreSQL schemas. Gateway runs no
migrations.

## Security and operations

The image smoke prerequisite uses statement logs only on its disposable
synthetic PostgreSQL instance. The proof checks a fresh supervisor-generated
fixture nonce before schema preparation and again before reading the statement
log. It keeps the resulting receipts inside the proof.
Current owner preparation paths provide no durable production observation
under this decision. A future GitOps gate needs a trusted source of complete
owner observations and separate target-profile qualification.

## Validation

Exercise generation and verification through the handoff CLI. Refuse altered
attestations, substituted subjects and individual owner mismatches. Qualify
both observed migration histories and read a granted artifact through the
Research and MarketData executables packaged in the Gateway image.
