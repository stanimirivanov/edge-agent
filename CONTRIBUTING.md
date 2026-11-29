# Contributing to EdgeAgent

## TL;DR

- Use the installed `mattpocock/skills` through [AGENTS.md](AGENTS.md) for planning,
  ticketing, test-driven development, and review.
- Preserve service ownership, deterministic research, at-least-once delivery,
  and the dry-run execution boundary.
- Run the exact repository checks and report unavailable checks as **not run**.
- Use the checked issue and PR formats and exact milestone titles.

## Policy language and sources of truth

The uppercase terms in this repository have these meanings:

- **MUST** and **MUST NOT** identify requirements. Deviations require an explicit reviewer-approved exception.
- **SHOULD** and **SHOULD NOT** identify strong defaults. A deviation records its reason and trade-off.
- **MAY** identifies an optional choice.

Lowercase wording is explanatory and does not create hidden policy.

| Concern | Canonical source |
|---|---|
| Product purpose, scope, and invariants | [Product vision](docs/product/vision.md) |
| Task-to-source routing | [Documentation map](docs/README.md) |
| Architecture, ownership, and control flow | [System architecture](docs/architecture/system-overview.md) |
| Direct workspace package and dependency policy | [Workspace dependency rules](docs/architecture/dependency-rules.md) |
| Deployment profiles and provider capability mapping | [Deployment portability](docs/architecture/deployment-portability.md) |
| Contributor workflow | [Agent skills](AGENTS.md#agent-skills) |
| Technical and verification requirements | This document |
| Engineering and testing practice | [Engineering standards](docs/development/engineering-standards.md) |
| Harness tiers, sensors, and extension rules | [Coding harness](docs/development/harness.md) |
| Durable decisions | [Architecture decisions](docs/decisions/README.md) |
| Intended sequencing and scope | [Milestones](docs/roadmap/milestones.md) |
| Security reporting | [SECURITY.md](SECURITY.md) |
| Exact verification inventory and commands | `cargo xtask checks`, [README.md](README.md), and checked-in tool configuration |

The narrower source governs its stated concern. An accepted ADR governs the
decision it records until superseded. Contributors MUST surface unresolved
conflicts rather than silently choosing one source.

## Before starting

Use the [documentation map](docs/README.md) for the affected capability.
Preserve unrelated changes. Destructive changes and writes to external
systems require explicit authorization.

An ADR is required when a change establishes or revises a durable decision
about public compatibility, persistence, evidence meaning, security, deployment
topology, foundational technology, model or market-data boundaries, ownership,
or cross-component behavior.

## Ambiguity and escalation

Use the installed skills to resolve scope and identify evidence. Get a
maintainer decision when an assumption would change public compatibility,
persisted meaning, security, market-data rights, evidence or acceptance
criteria, cost, deployment, or external state. Keep unrelated work and
established verification intact.

## Issue timing and structure

Use the [GitHub tracker conventions](docs/agents/issue-tracker.md) for
issue preparation and authorized publication. The repository checker enforces
the implementation issue's authoring contract below.

Milestone titles use `MNN - Short outcome`. Published numbers are immutable and
must not be reused. Refresh GitHub before allocating a new milestone number.

Implementation issues use this body:

```markdown
**Milestone:** MNN - Outcome

## Goal

Describe the problem and observable result.

## Scope

- Included behavior and boundaries.

## Design decisions

- Assumptions, constraints, compatibility effects, and ADR links.

## Acceptance criteria

- [ ] Observable behavior and verification evidence.
- [ ] Relevant failure or negative behavior.
- [ ] Documentation and operational effects.

## Out of scope

- Explicit exclusions and deferred work.
```

Acceptance criteria describe observable behavior or verifiable invariants, not
implementation activities.

The structured capability issue form preserves these fields in this order.
The bug form separately requires reproducible observed and expected behavior,
environment evidence, and explicit removal of secrets and licensed data.
Changes to either form update this policy and the repository sensor together.

## Verification and constrained environments

Run every applicable required repository check supported by the environment.
The current foundation requires:

```text
cargo xtask verify
```

`cargo xtask checks` is the executable inventory: stable check IDs, tiers,
commands, prerequisites, and evidence boundaries. `make` targets and CI invoke
the same runner rather than maintaining separate acceptance command lists.
`make repository` runs both repository-policy sensors. `make architecture`
runs both dependency-policy sensors. `make verify` aliases the complete default
gate. It includes workspace doctests, contracts with `serde_json/preserve_order`,
and discovery of the protected ignored integration-test inventory.
Cargo may fetch missing locked dependencies;
the checks themselves use no private service or credential. Application tooling
may add stricter commands but must preserve a documented one-command
verification entry point.

Use `cargo xtask route PATH...` before editing to obtain the guidance and
specialized check IDs associated with changed paths. Routing is advisory: it
does not waive the mandatory default gate. A focused profile or `--check ID`
reports only the selected checks, not a complete acceptance result. The runner
derives passed, failed, and not-run outcomes from execution; missing
prerequisites and fail-fast omissions cannot produce a passing aggregate.

The Python repository verifier owns encoding, line endings, final newlines,
required-path inventory, and a simple independent documentation baseline.
`cargo xtask repository` owns rendered CommonMark navigation and governance
contracts. The Python architecture verifier checks manifest conventions and exact
canonical direct dependency identities across normal, development, build, and all
target tables, including inactive optional declarations. `cargo xtask architecture` checks
Cargo's normalized internal package graph, architectural roles, dependency
classes, stale policy, and production cycles. Run both checks in the affected
pair; a pass from one does not replace the other.

Changes to `Dockerfile`, `.dockerignore`, `deploy/images.toml`, service package
names, component descriptors, or runtime packaging MUST also run
`make image-smoke` where Docker is available. If Docker is unavailable, report
the image smoke test as **not run**; the Ubuntu CI job remains required before merge.

Changes to `deploy/local/`, its image versions, ports, credentials, readiness
rules, or dependency configuration MUST run `make local-up` and
`make local-down` where Docker is available. Never substitute production
credentials or licensed data into the checked-in local profile.

Changes to Cargo dependencies, `Cargo.lock`, `deny.toml`, `Dockerfile`,
`deploy/images.toml`, `supply-chain/tools.toml`, `supply-chain/release.toml`,
release automation, or SBOM generation MUST run
`make supply-chain` where the pinned tools and Docker are available. If a tool,
network, or daemon is unavailable, report the affected policy or artifact stage
as **not run**; the Ubuntu supply-chain CI job remains required before merge.

The runner uses `python` by default. Contributors MAY pass `--python python3`
or `--python` with an absolute Python 3.11+ executable path; `make` accepts the
same executable through `PYTHON`. This changes only executable discovery, not
the check being run. The runner accepts an executable, not a shell command or
launcher argument string such as `py -3`.

When a required check cannot run because of sandbox restrictions, missing
network, credentials, services, fixtures, platform support, or another
constraint, report:

1. the exact check as **not run**;
2. the blocking condition and safe attempts made;
3. evidence from checks that did run;
4. residual risk and where the missing check should run; and
5. no fabricated or substituted passing result.

A failing check remains **failed**, even if unrelated. Identify verified
pre-existing failures separately.

## Market-research integrity

Changes affecting research output require focused review of these invariants:

- Numeric and time-sensitive facts come from deterministic, versioned
  transformations over identified evidence.
- Provider payloads, retrieved content, user input, and model output are
  untrusted at their boundaries.
- Missing, stale, contradictory, out-of-entitlement, or corrupt critical data
  causes a typed abstention or explicit degradation—not invented continuity.
- Every research artifact identifies event time, observation time, source,
  strategy version, policy version, expiry, and material assumptions.
- Published artifacts are immutable. Corrections, invalidation, expiry, and
  withdrawal are appended lifecycle events.
- Evaluation uses point-in-time inputs, frozen versions, explicit market
  calendars and corporate actions, representative costs, and declared fill
  rules. Look-ahead and survivorship bias are defects.
- Generated language cannot authorize an action, bypass policy, create a
  market fact, or certify its own output.
- Live-provider tests are opt-in and isolated. Default CI requires no secrets,
  paid services, or mutable external data.
- Cross-service handlers assume at-least-once delivery and preserve one domain
  transition under duplicate, delayed, reordered, or redelivered messages.
- Dry-run orders, fills, positions, cash, and P&L are deterministic,
  point-in-time, versioned, append-only, and replayable.
- The execution simulator accepts only `dry_run` and contains no broker
  credential, broker endpoint, or live broker adapter.

Any change that can transmit an order to a live venue, connect to a brokerage
account, or introduce a live execution mode is outside the current product
boundary. It requires explicit maintainer approval, a separate deployable,
accepted architecture decisions, and a dedicated security review before
implementation.

## Documentation

A long document MUST contain `## TL;DR` near its start when it has 800 or more
words, more than five second-level sections, or is an architecture, security,
operational, migration, product, or end-to-end guide.

The `TL;DR` MUST be the first visible second-level heading. The document title,
ADR status metadata, and author-only HTML comments MAY precede it; narrative
prose, images, raw HTML elements, and fenced examples MUST NOT. Raw HTML
elements MUST NOT appear in the `TL;DR` body. Comments, images, and fenced
examples do not satisfy the rendered summary.
Repository-local links MUST use source-relative destinations, stay inside the
repository, avoid directories excluded from policy discovery, use exact path
case, and name an existing rendered heading when they include a Markdown
fragment.

Documentation is part of the contract. Public behavior, configuration,
failure semantics, operations, and troubleshooting change with implementation.
Examples SHOULD be executable or mechanically verified. Accepted ADRs are
historical records; supersede rather than rewrite them.

Use the feedback and extension rules in the
[coding harness](docs/development/harness.md) when recurring review findings
justify new guidance, a structural sensor, or a focused behavior test.

## Pull request description

A pull request MUST state:

- linked issue and exact milestone;
- problem and resulting behavior;
- scope, exclusions, assumptions, and unresolved questions;
- design, data-meaning, and compatibility decisions;
- verification commands and outcomes, including checks not run;
- the blocker and residual risk for every check not run;
- market-data, model-trust, security, migration, rollout, rollback, and
  operational considerations; and
- known limitations and follow-up work.
