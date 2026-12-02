# Gateway browser sessions

## TL;DR

- Use the dedicated same-origin `edgeagent-gateway serve-browser` listener
  with `EDGEAGENT_GATEWAY_BROWSER_AUTH_MODE=session`.
- Pin the [Browser Session API](../../crates/contracts/browser/session/1.0.0/openapi.json)
  and its [SHA-256 manifest](../../crates/contracts/browser/session/1.0.0/manifest.json)
  at one reviewed source revision. Pin the [Research API](browser-research-contract.md)
  separately.
- Gateway stores access tokens in bounded process memory and checks current
  identity and disclosure authorization on each protected read.

## Install the session profile

Configure the [Gateway Research profile](browser-research-contract.md#gateway-browser-profile),
including the authorized subjects, logical Research audience, Projection and
Research owner. Continue to route the published Research GET through the
dedicated loopback listener. In session mode, also route these paths from the
exact public HTTPS origin to that listener.

| Method and path | Behavior |
| --- | --- |
| `GET /browser/v1/session` | Returns `200 authenticated` or `401 sign_in_required`. |
| `GET /browser/v1/session/sign-in` | Starts a browser-bound attempt and returns `303` to the realm. |
| `GET /browser/v1/session/callback` | Completes the single-use attempt, sets the session cookie and returns `303` to `/research`. |
| `POST /browser/v1/session/sign-out` | Ends the browser session and any pending sign-in. An exact Origin is required. Returns `204`. |

| Setting | Session profile value |
| --- | --- |
| `EDGEAGENT_GATEWAY_BROWSER_AUTH_MODE` | `session`. An unset value or `bearer` selects the bearer-only profile. |
| `EDGEAGENT_GATEWAY_BROWSER_ISSUER` | Exact canonical Keycloak realm HTTPS issuer, without a trailing slash. Discovery uses its `/.well-known/openid-configuration` suffix. |
| `EDGEAGENT_GATEWAY_BROWSER_LOGIN_CLIENT_ID` and `EDGEAGENT_GATEWAY_BROWSER_LOGIN_CLIENT_SECRET` | Credentials for the confidential Authorization Code client, distinct from the existing introspection client. |
| `EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CA_PEM` | Optional PEM trust roots shared by discovery, token exchange, JWKS and introspection. Otherwise Gateway uses the system trust store. |

Register the exact `{EDGEAGENT_GATEWAY_BROWSER_ORIGIN}/browser/v1/session/callback`
URI on the confidential login client. Enable Authorization Code with S256 PKCE,
`client_secret_basic`, and RS256 ID token signing. Give the ID token the login
client as its sole audience. Give the access token the configured API audience
and map `token_use=access` for access-token introspection only. Supply the
dedicated introspection client with its own credentials, and grant it access
to introspect the issued access tokens. The introspection, authorization,
token and JWKS URLs belong to the configured HTTPS realm. Gateway forbids
provider redirects and trusts the advertised key only from the realm JWKS.

Allow the reverse proxy to forward the callback query and multiple Set-Cookie
header fields. Omit callback query strings, cookies, Authorization and
provider response content from proxy logging and tracing. Keep these paths
free of cross-origin access rules and disable proxy caching.

## Session and Research behavior

Only the browser receives the opaque session cookie. Both cookies use the
`__Host-` prefix with `Secure`, `HttpOnly`, `SameSite=Lax`, and `Path=/`.
A login attempt lasts up to three minutes. Each browser process holds up to
256 attempts and 256 sessions and returns a bounded `503 unavailable` at
capacity. A completed attempt remains associated with its session until
the attempt expires or the browser signs out. Its cookie expires independently
so an earlier callback response cannot overwrite a newer attempt cookie.
A session is usable until its access token expires, the browser signs
out locally, or Gateway restarts. Protected HTTP requests verify access
through fresh introspection, and a response is eligible only while the
original session is current. The realm session stays available after local
sign-out and may complete another explicit sign-in.

The session listener refuses caller-supplied Authorization. Invalid or
replayed callbacks return `400 invalid_callback`. A refused identity or
origin returns `403 access_denied` on a session path. The current [Research
contract](browser-research-contract.md#outcome-read) expresses required sign-in
as `401 unauthenticated` and current disclosure denial as `403 forbidden`.
Research and MarketData retain their current disclosure checks. Browser
responses use `Cache-Control: no-store`.

## Verify the publication and runtime

Compare `sha256sum openapi.json` with `sha256` in the session manifest at the
same exact source commit. The contract identity is
`edgeagent.gateway.browser.session`, version `1.0.0`. Publish a new version
for changes to these bytes.

```text
cargo xtask verify --check browser-session-contracts --check browser-research-contracts --check gateway-browser-runtime
```

The default gate exercises both listener profiles with synthetic HTTP and
HTTPS fixtures. Qualify the session profile separately with a real browser
and a pinned isolated Keycloak realm using invented identities and outcomes.

### Isolated Keycloak browser qualification

Test the runner's TLS and cleanup behavior without Docker.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s scripts/gateway_keycloak
```

Run from the backend repository root with Docker, OpenSSL, Python 3, Node.js,
and the UI workspace's Playwright package and Chromium installed.

```sh
cargo build --locked -p edgeagent-gateway
playwright_module=$(cd ../edge-agent-ui/apps/web-e2e && node -p 'require.resolve("@playwright/test")')
python3 scripts/gateway_keycloak/verify.py \
  --gateway-binary "${CARGO_TARGET_DIR:-target}/debug/edgeagent-gateway" \
  --playwright-module "$playwright_module"
```

The runner starts Keycloak 26.8.2 by image digest, the Gateway binary, and a
fixture same-origin HTTPS proxy. Keycloak and the browser listener use
separate hosts on loopback. The fixture certificate is pinned for Chromium.
Gateway verifies the private CA and the realm hostname. The fixture uses an
invented identity, a synthetic Projection reply, and an owner double that
checks the exact Research subject.

The journey exercises sign-in, callback replay, a scoped Research result,
current owner denial, local sign-out and cookie replay, and natural
access-token expiry. A separate code exchange in the same realm checks
active access introspection and refusal of ID, refresh, and offline tokens.
The runner removes its container and private fixture credentials.

## Qualify the packaged Gateway browser profile

The Gateway OCI image ships the matching Research and MarketData executables
at `/edgeagent-owner/edgeagent-research` and
`/edgeagent-owner/edgeagent-market-data`. Set the browser owner binary settings
to those paths. The same-origin HTTPS proxy routes the browser paths to the
dedicated loopback listener in the Gateway pod's network namespace. See
[ADR-0140](../decisions/0140-keep-the-gateway-browser-listener-on-pod-loopback.md).

The standard container smoke gate checks both executable descriptors with
networking disabled and a read-only filesystem. It also checks the observed
migration pair and authorizes a synthetic Research artifact through the owners
packaged in the Gateway image. See the [PostgreSQL compatibility contract](releases.md#postgresql-owner-compatibility).
For the full packaged browser journey,
run from the repository root with Docker, OpenSSL, Node.js, and the UI workspace's
Playwright and Chromium installed.

```sh
playwright_module=$(cd ../edge-agent-ui/apps/web-e2e && node -p 'require.resolve("@playwright/test")')
EDGEAGENT_GATEWAY_PROOF_PLAYWRIGHT="$playwright_module" make image-smoke PYTHON=python3
```

The packaged proof uses isolated PostgreSQL, JetStream, and Keycloak, with a
synthetic Research artifact projected by the actual Audit Projector. The Gateway
process and its owner checks run in the built image. The test revokes and restores
the MarketData review between protected reads. It also exercises sign-in,
callback replay, local sign-out and access-token expiry. Linux host networking
gives the fixture proxy and image a common loopback. The invoking non-root
identity owns the writable synthetic MarketData fixture. GitOps separately
qualifies pod networking, storage permissions and ingress in the target profile.

## Roll back the session profile

Remove the session routes from the proxy and stop the session listener.
Restore the bearer configuration when that profile is required. Restarting
clears process-held session state. The independently published Research
contract and its disclosure grants continue to apply.
