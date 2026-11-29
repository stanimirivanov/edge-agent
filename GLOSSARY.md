# EdgeAgent product and backend glossary

Shared vocabulary for research, explanations, dry-run execution, and the
contracts the backend publishes to other repositories.

## Language

### Research and evidence

**Evidence artifact**

A versioned record of data retained by its evidence owner for a defined use.
Its presence alone does not establish permission to disclose it.

**Research request**

A caller's request for deterministic research. The request ID identifies the
intent within its caller scope.

**Research artifact**

An immutable published research outcome containing the retained facts,
decision boundaries, and evidence references for a **Research request**.
_Avoid_ unqualified “artifact” when discussing deployment or evidence.

**Abstention**

A terminal research outcome that records why a **Research request** could not
produce a **Research artifact** under the required policy or evidence.

**Decision provenance**

The owner-retained account of the strategy, policy, and evidence that produced
a research decision.

**Artifact lifecycle fact**

An owner-authored record that changes the lifecycle of a **Research artifact**,
for example by expiring, invalidating, or correcting it. The original artifact
remains immutable.

**Explanation companion**

A validated presentation of an exact **Research artifact** and its retained
decision. It explains the facts without changing their meaning or authority.
_Avoid_ “research outcome” for the companion itself.

**Serving authorization**

A current owner decision about whether a caller can read a specific
**Explanation companion**. Permission to use evidence for research or disclose
it to a model is a separate decision.

### Observations and dry-run execution

**Projection**

A rebuildable view derived from retained owner facts. Its status describes
what the reader has observed and can lag the owner's state.

**Not observed**

A **Projection** has no observation for the requested identity. The
authoritative outcome may still exist or arrive later.
_Avoid_ “rejected” or “never existed.”

**Dry-run order**

An instruction to attempt simulated execution. Acceptance can reserve resources
before any **Simulated fill** occurs.

**Simulated fill**

A recorded execution of some or all of a **Dry-run order** under the simulator's
rules, with corresponding account effects.

**Simulation account**

The owner-managed state of virtual cash, positions, reservations, and risk for
dry-run execution.
_Avoid_ “brokerage account.”

**Account audit revision**

An owner-authored **Simulation account** record at genesis or a committed
revision, including the state needed to rebuild account, order, and risk views.

### Published contracts and releases

**Browser API contract**

A versioned Gateway contract that the backend has approved for browser use.
Its schema digest identifies the exact published schema consumed by the UI.

**Release artifact**

An immutable deployable published by a source repository with release evidence.
_Avoid_ “research artifact” for a deployable.

**Deployment handoff**

A source-owned, machine-readable declaration of a **Release artifact**'s
runtime and migration requirements, bound to that artifact's image digest.

## Sources

- [System architecture](docs/architecture/system-overview.md)
- [Gateway observations and explanation authorization](docs/development/gateway-queries.md)
- [Account audit](docs/development/account-audit.md)
- [Source contract decision](docs/decisions/0131-publish-digest-bound-source-contracts.md)
