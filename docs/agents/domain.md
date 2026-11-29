# Domain docs

Use the [product and backend glossary](../../GLOSSARY.md), including terms
shared with GitOps and UI. Read the
[product vision](../product/vision.md) and [documentation map](../README.md) for
the affected capability.

Read relevant ADRs in [docs/decisions](../decisions/README.md). This is the
canonical ADR path. Use established terms in issues, code and tests. Surface
any conflict with an accepted ADR and record a superseding decision through the
existing ADR lifecycle when needed.

## Contract boundaries

- [Research outcomes](../development/research-contracts.md) are authored by
  Research. Published artifacts and abstentions are canonical outcomes. Later
  lifecycle facts carry changes to the artifact's state.
- [Explanation companions](../development/explanations.md) are presentation
  records bound to a Research artifact. Current serving authorization governs
  access to a retained companion.
- [Gateway queries](../development/gateway-queries.md) serve scoped observations
  from the Audit Projector. Projection state can lag owner state. The current
  local-operator surface precedes an explicitly approved browser contract.
- [Account audit](../development/account-audit.md) documents ExecutionSimulator's
  owner export and disposable account, order, and risk views. Order and fill
  messages carry transitions. The audit export carries revision state needed
  to rebuild those views.
