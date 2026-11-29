# EdgeAgent contributor instructions

## Agent skills

Use the installed `mattpocock/skills` as the workflow for planning, issue
preparation, test-driven development, and review.

### Issue tracker

Use GitHub Issues. Read the [tracker conventions](docs/agents/issue-tracker.md)
before creating or updating issues or linking pull requests.

### Triage labels

Use the [five triage labels](docs/agents/triage-labels.md) when triaging issues.

### Domain docs

Read the [domain documentation map](docs/agents/domain.md) before work that
changes terminology, domain behavior, or an architecture decision.

## Technical constraints

- Read the [documentation map](docs/README.md) for the affected capability.
  Follow the [engineering standards](docs/development/engineering-standards.md)
  and [dependency rules](docs/architecture/dependency-rules.md) when changing
  Rust packages, public contracts, persisted state, or service boundaries.
- Keep domain policy independent of infrastructure. Each service owns its writes.
  Use supported contracts across services. Stateful consumers must handle
  at-least-once delivery idempotently.
- Compute market facts deterministically from point-in-time evidence. Preserve
  immutable artifacts and append lifecycle changes. Fail closed on invalid
  critical evidence. Treat external data and model output as untrusted. Execution
  is dry-run only. Keep private evidence, prompts, and credentials out of Git and logs.
- Run `cargo xtask verify`. Use `cargo xtask route PATH...` to find specialist
  checks and report any unavailable gate. See [contributor requirements](CONTRIBUTING.md)
  for verification, repository templates, and technical decision records.
