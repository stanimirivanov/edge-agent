# ADR-0141: Attest the Gateway deployment handoff

- Status: Accepted
- Date: 2026-12-01
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Attach the Gateway deployment handoff as a versioned attestation whose
subject is the signed Gateway image digest. Include the browser session
runtime requirements and both exact Browser API schema digests.

## Context

[ADR-0131](0131-publish-digest-bound-source-contracts.md) requires source-owned
handoffs. [ADR-0140](0140-keep-the-gateway-browser-listener-on-pod-loopback.md)
qualifies the packaged Gateway browser profile and records the routing decision.
GitOps needs a machine-readable declaration for the exact image it selects.

## Decision

Use the tagged image release workflow and a Gateway-only v1 predicate. Generate
it from the tag's reviewed source and the protected OCI build digest. Derive
the image user, command and platform from the release inventory and bind the
source-owned browser runtime declaration. Hash both published schemas and
require a match with their manifests.

Attach the handoff to the signed digest in GHCR. Verify the attached predicate
using the expected release workflow, tag and commit, then match the recovered
subject and payload to the generated handoff.

## Alternatives considered

A separate release asset would add a second publication surface and a new
association for consumers to verify. Using the existing OCI attestation
mechanism gives the handoff a cryptographic subject and a retrieval path by
the selected digest.

## Consequences

GitOps can verify the handoff independently and use its requirements and pins
as promotion inputs. The backend release needs successful registry readback
before Gateway publication is considered complete.

## Compatibility and migration

The predicate version governs the handoff shape. Browser contracts retain their
independent schema identities and versions. Target-profile rollout, rollback
and database compatibility evidence are required before promotion.

## Security and operations

Use the existing release workflow permissions and GitHub-hosted signing
identity. The handoff describes configuration references and runtime needs.
Deployment supplies the secret values and reviews its trust inputs
independently of the attestation.

## Validation

Test generation and comparison at the CLI, including altered schema bytes
and mismatched verified predicates or subjects. Enforce the Gateway-only
attestation, digest binding, and verification order in workflow policy.
