# ADR-0140: Keep the Gateway browser listener on pod loopback

- Status: Accepted
- Date: 2026-12-01
- Milestone: M11 - Trusted user experience
- Deciders: EdgeAgent maintainers
- Supersedes:
- Superseded by:

## TL;DR

Keep the session-enabled Gateway browser listener on literal loopback. Place
its same-origin proxy in the Gateway pod's network namespace and ship its
Research and MarketData owner executables in the Gateway image.

## Context

[ADR-0138](0138-serve-the-scoped-browser-research-read.md) gives browser queries a
dedicated loopback listener with a current owner check.
[ADR-0139](0139-own-browser-sessions-in-the-gateway.md) adds the session profile.
The local qualification establishes the browser and owner interfaces that the
portable profile must preserve.

## Decision

GitOps places the same-origin proxy in the Gateway pod and sends browser API
requests through that proxy to the dedicated loopback listener. The Gateway
image includes the matching Research and MarketData owner executables from the
same source build under `/edgeagent-owner/`. The owner commands keep their
existing configuration and authorization requirements.

## Alternatives considered

Giving the browser listener its own pod-facing address would add a network
exposure and an access-control boundary. Mounting owner executables at runtime
would let the deployment combine owner and Gateway binaries from different
builds.

## Consequences

The proxy and listener share a pod lifecycle. GitOps owns the proxy configuration
and qualifies the loopback paths to the Audit Projector and owner dependencies
when composing the portable profile.

## Compatibility and migration

The packaged profile uses the existing Browser Session and Research outcome
contracts and owner migrations. Both owner executable paths are explicit
configuration inputs. Session state remains local to the Gateway process.

## Security and operations

Ingress targets the proxy. The dedicated browser listener is accessible only
within its network namespace. Use the existing exact browser origin, Keycloak
realm, and current owner authorization checks along that path.

## Validation

The [packaged browser proof](../development/browser-sessions.md#qualify-the-packaged-gateway-browser-profile)
runs Keycloak and current owner checks with an invented artifact and the built
Gateway image. Qualification uses a common loopback for the proxy and image.
