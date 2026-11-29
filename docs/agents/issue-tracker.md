# Issue tracker

Use GitHub Issues through the `gh` CLI. Confirm the owning repository with
`gh repo view OWNER/REPO --json nameWithOwner` before the first write.
Use `--repo OWNER/REPO` for workspace-level and cross-repository commands.

This checkout uses [`stanimirivanov/edge-agent`](https://github.com/stanimirivanov/edge-agent/issues).

## Conventions

- Read the accepted issue and reuse it for the same work. For approved new work,
  create a scoped issue with observable acceptance criteria and verification.
  Use the owning repository's issue form or contributor requirements.
- Use native GitHub sub-issues and blocking dependencies where available.
  Otherwise use `Part of` or `Blocked by` with issue links. Qualify cross-repository
  references as `OWNER/REPO#N`.
- For a new implementation branch, start from up-to-date `main` and use
  `feature/issue-N` or `fix/issue-N`. Prefix commits and the PR title with
  `[#N]`. Include `Closes #N` for the dedicated issue and record the checks and
  outcomes. Revisions use the existing issue and PR branch.
- Read, list, comment, label, and close issues with the corresponding
  `gh issue` command. Leave a reason when closing through triage. Tracker and
  repository writes require user or workflow authorization.

## Pull requests as a triage surface

**PRs as a request surface: no.**

Publish specs and tickets as issues. Fetch the full issue body, labels and
comments when a skill asks for the relevant ticket.
