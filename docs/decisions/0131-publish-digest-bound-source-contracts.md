# ADR-0131: Publish digest-bound source contracts

- Status: Accepted
- Date: 2026-11-29
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Publish an independently versioned browser-approved Gateway schema that UI
releases can pin by digest. Publish a machine-readable deployment handoff bound
to each promoted source image digest so GitOps can verify the target profile
against the requirements for that image.

## Context

[ADR-0004](0004-separate-application-ui-gitops-and-substrate-ownership.md)
assigns API semantics and backend releases to the source repository, client
consumption to the UI, and promotion to GitOps. It leaves open how a generated
client identifies the exact contract and how a release carries the deployment
requirements GitOps must verify. The existing Gateway queries operate under a
configured local operator and are outside the browser-approved contract.

## Decision

- The backend publishes an explicitly browser-approved Gateway schema with a
  contract version and a digest of the published schema. Version the contract
  independently of the backend image. The UI pins that exact digest for client
  generation and release evidence. A local or internal route enters the browser
  contract only through explicit review of its semantics and authorization.
- Each source owner publishes a machine-readable deployment handoff bound to
  the exact image digest before that image is eligible for workload promotion.
  The backend owns its runtime requirements, supported interfaces, migration
  ordering and state compatibility, including the conditions for running an
  older image. The UI owns the inputs for its release, including the pinned
  Gateway schema identity. GitOps verifies the handoff against the target profile.
- The artifact formats, publication mechanism, and verifier are implementation
  work. The handoffs must identify what was declared for each exact release.

## Alternatives considered

### Bind the client to the backend image or a mutable schema reference

- Benefits: Fewer identifiers for consumers to track.
- Costs and risks: The generated client cannot prove which schema it used,
  and unrelated image releases force unnecessary contract changes.
- Reason not selected: The API contract has its own compatibility lifecycle.

### Use human-reviewed links as the deployment handoff

- Benefits: Faster to start with existing release evidence.
- Costs and risks: Reviewers can select requirements for the wrong image or
  miss an input that matters during rollback.
- Reason not selected: GitOps needs requirements it can validate for the exact
  selected image without copying source-owned deployment assumptions.

## Consequences

### Positive

The UI and backend can release independently when their contract evidence
supports coexistence. GitOps can retain the precise source requirements used
for a promotion or rollback.

### Negative

Source pipelines must publish and maintain independently verifiable contract
and deployment evidence. A release missing its required handoff is ineligible
for workload promotion.

### Neutral or follow-up

Publication tooling, the browser surface, and deployment validation arrive in
their respective implementation slices.

## Compatibility and migration

Review compatibility for the browser contracts that must coexist during a
rollout. Publish support for both contracts before switching clients if neither
release order is safe. Declare the database states each backend image can safely
run against so GitOps can evaluate a rollback against the current state.

## Security and operations

Keep browser authorization in the Gateway and authoritative services. Handoffs
contain public release identity and non-secret requirements. Privileged
operational access and data restore retain their independent authorization.

## Validation

Future contract checks must show that a published schema matches its digest
and that the generated client uses it. Future promotion checks must refuse a
missing handoff or an image digest mismatch and verify the declared
compatibility for the target profile.
