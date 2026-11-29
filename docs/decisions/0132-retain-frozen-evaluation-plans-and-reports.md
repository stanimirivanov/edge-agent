# ADR-0132: Retain frozen evaluation plans and reports

- Status: Accepted
- Date: 2026-11-29
- Milestone: M08 - Durable projections and evaluation
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Commit the frozen plan before dispatching a synthetic evaluation. Retain one
canonical report per scoped plan after the complete owner census validates.
Recover an interrupted attempt through its owner traces without dispatching it
again.

## Context

[ADR-0042](0042-freeze-complete-synthetic-sensitivity-evaluations.md) defines the
pure evaluator. Simulation owners now export the exact account revisions and
same-commit run checkpoints. A report needs durable evidence of which plan was
registered and which owner traces produced its results.

## Decision

Keep immutable registrations and reports in the Audit Projector's private
database under a verified caller scope. A successful new registration is the
dispatch boundary for this finite composition. Persist the plan bytes, their
digest and the registration time before calling the case runner. A report
requires the complete frozen census and contains its ordered trace digests.
Preserve the owner's original traces in owner storage.

Cases may share an admission configuration. Their distinct execution plans and
profiles identify the changed economic factor. The evaluator still checks the
exact retained configuration and plan of every trace and all one-factor rules.

## Alternatives considered

Storing the report alone loses the pre-execution census. Redispatching an
incomplete registration can hide or repeat work when the first attempt's result
is unknown. Requiring different admission configurations would force an unrelated
change among cases that share funding, evidence and schedule.

## Consequences

### Positive

Reevaluation from the original owner traces preserves canonical report identity.

### Negative

A crash can leave an incomplete registration that requires owner reconciliation.

### Neutral or follow-up

The receipt governs this composition. It does not control independently invoked
owner operations or establish statistical or empirical claims.

## Compatibility and migration

The migration is additive. Preserve both tables across rollback and back up
their records independently of disposable projections. Existing plan, report and
owner audit wire encodings remain in use.

## Security and operations

Grant the evaluation role `SELECT` and `INSERT` on both tables. Provide owner
traces through trusted composition and scoped export. Do not grant access to
owner tables or publish plan or result bytes to logs.

## Validation

Prove registration from a second connection before any case worker runs. Use
four real synthetic owner traces, retain and replay the exact report, and verify
that an incomplete registration produces no report or repeat dispatch.
