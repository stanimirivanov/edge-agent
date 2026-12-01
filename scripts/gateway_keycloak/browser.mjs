import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, randomBytes, X509Certificate } from "node:crypto";
import { readFile, unlink, writeFile } from "node:fs/promises";
import { request } from "node:https";
import { createRequire } from "node:module";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const [modulePath, fixturePath, proofDir] = process.argv.slice(2);
const { chromium } = createRequire(import.meta.url)(modulePath);
const fixture = JSON.parse(await readFile(fixturePath, "utf8"));
const origin = new URL(fixture.redirect_uri).origin;
const ca = await readFile(fixture.ca_file);
const leaf = new X509Certificate(await readFile(fixture.tls_cert_file));
const spki = createHash("sha256")
  .update(leaf.publicKey.export({ type: "spki", format: "der" }))
  .digest("base64");
const cookieName = "__Host-edgeagent_session";
const sessionPath = "/browser/v1/session";
const expected = fixture.outcome ?? {
  request_id: "browser-1",
  ranking: [{ instrument: "AAA", score_ppm: 10000 }],
};
const outcomePath = `/browser/v1/research-requests/${expected.request_id}/outcome`;
const signOutPath = `${sessionPath}/sign-out`;
const ownerDenial = join(proofDir, "deny");

async function setOwnerDenied(denied) {
  if (!fixture.market_review) {
    if (denied) await writeFile(ownerDenial, "");
    else await unlink(ownerDenial);
    return;
  }
  const { binary, environment, agreement, ...review } = fixture.market_review;
  execFileSync(binary, ["offline-browser-outcome-review", agreement], {
    input: JSON.stringify({
      agreement,
      audience: review.audience,
      browser_contract: review.browser_contract,
      decision: denied ? "revoke" : "allow",
      expires_at_ms: review.expires_at_ms,
      revision: denied ? 2 : 3,
      valid_from_ms: review.valid_from_ms,
    }) + "\n",
    env: environment,
    stdio: ["pipe", "ignore", "ignore"],
    timeout: 10000,
  });
}

function tlsRequest(url, { headers = {}, method = "GET", form } = {}) {
  return new Promise((resolve, reject) => {
    const connection = request(url, { ca, headers, method, timeout: 5000 }, (reply) => {
      const chunks = [];
      reply.on("data", (chunk) => chunks.push(chunk));
      reply.on("end", () =>
        resolve({ status: reply.statusCode, body: Buffer.concat(chunks).toString("utf8") }),
      );
      reply.on("error", reject);
    });
    connection.on("timeout", () => connection.destroy(new Error("Fixture TLS deadline")));
    connection.on("error", reject);
    connection.end(form?.toString());
  });
}

function protocolEndpoint(endpoint) {
  return `${fixture.issuer}/protocol/openid-connect/${endpoint}`;
}

async function postForm(endpoint, clientId, secret, fields) {
  const credentials = Buffer.from(`${clientId}:${secret}`).toString("base64");
  const form = new URLSearchParams(fields);
  const response = await tlsRequest(protocolEndpoint(endpoint), {
    method: "POST",
    headers: {
      "Authorization": `Basic ${credentials}`,
      "Content-Type": "application/x-www-form-urlencoded",
      "Content-Length": Buffer.byteLength(form.toString()),
    },
    form,
  });
  assert.equal(response.status, 200);
  return JSON.parse(response.body);
}

async function issueTokens(context, scope) {
  const page = await context.newPage();
  const verifier = randomBytes(32).toString("base64url");
  const state = randomBytes(32).toString("base64url");
  const auth = new URL(protocolEndpoint("auth"));
  auth.search = new URLSearchParams({
    client_id: fixture.login_client,
    redirect_uri: fixture.redirect_uri,
    response_type: "code",
    scope,
    state,
    nonce: randomBytes(32).toString("base64url"),
    code_challenge_method: "S256",
    code_challenge: createHash("sha256").update(verifier).digest("base64url"),
  });
  try {
    await page.route((url) => url.href.startsWith(`${fixture.redirect_uri}?`), (route) =>
      route.fulfill({ status: 200, body: "Synthetic token test callback" })
    );
    await page.goto(auth.href);
    const callback = new URL(page.url());
    assert.ok(callback.searchParams.get("state") === state, "Provider returned expected state");
    const code = callback.searchParams.get("code");
    assert.ok(code, "Provider returned a code to the registered callback");
    return await postForm("token", fixture.login_client, fixture.login_secret, {
      grant_type: "authorization_code",
      redirect_uri: fixture.redirect_uri,
      code_verifier: verifier,
      code,
    });
  } finally {
    await page.close();
  }
}

async function checkIntrospection(context) {
  const login = await issueTokens(context, "openid");
  const offline = await issueTokens(context, "openid offline_access");
  const idClaims = JSON.parse(Buffer.from(login.id_token.split(".")[1], "base64url").toString("utf8"));
  assert.equal(idClaims.typ, "ID");
  assert.equal(idClaims.aud, fixture.login_client);
  const access = await postForm(
    "token/introspect", fixture.introspection_client, fixture.introspection_secret,
    { token: login.access_token, token_type_hint: "access_token" },
  );
  assert.equal(access.active, true);
  assert.equal(access.iss, fixture.issuer);
  assert.equal(access.sub, fixture.subject);
  assert.equal(access.token_use, "access");
  assert.ok([access.aud].flat().includes(fixture.audience), "Dedicated API audience");
  for (const token of [login.id_token, login.refresh_token, offline.refresh_token]) {
    assert.ok(token, "Token-class probe received a fixture token");
    const refused = await postForm(
      "token/introspect", fixture.introspection_client, fixture.introspection_secret,
      { token, token_type_hint: "access_token" },
    );
    assert.equal(refused.active, false);
  }
  const foreignAudience = await postForm(
    "token/introspect", fixture.login_client, fixture.login_secret,
    { token: login.access_token, token_type_hint: "access_token" },
  );
  assert.equal(foreignAudience.active, false);
}

async function browserRead(page, path, init) {
  return page.evaluate(async ({ path, init }) => {
    const reply = await fetch(path, { ...init, redirect: "error", cache: "no-store" });
    return {
      status: reply.status,
      cacheControl: reply.headers.get("cache-control"),
      body: reply.headers.get("content-type")?.startsWith("application/json")
        ? await reply.json()
        : null,
    };
  }, { path, init });
}

function expectState(response, status, body) {
  assert.equal(response.status, status);
  assert.equal(response.cacheControl, "no-store");
  if (body !== undefined) assert.deepEqual(response.body, body);
}

async function waitForExpiry(page, cookie) {
  const deadline = Date.now() + 65000;
  const headers = { Cookie: `${cookieName}=${cookie.value}` };
  while (Date.now() < deadline) {
    const observed = await browserRead(page, sessionPath);
    if (observed.status === 401 &&
        (await tlsRequest(`${origin}${sessionPath}`, { headers })).status === 401) {
      expectState(observed, 401, { status: "sign_in_required" });
      assert.equal((await tlsRequest(`${origin}${outcomePath}`, { headers })).status, 401);
      return;
    }
    assert.ok([200, 401].includes(observed.status), "Session status stays usable before expiry");
    await delay(500);
  }
  assert.fail("Gateway kept accepting the session beyond the Keycloak access-token lifespan");
}

const browser = await chromium.launch({
  args: [`--ignore-certificate-errors-spki-list=${spki}`],
});
try {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.setDefaultTimeout(15000);
  let callback;
  page.on("request", (incoming) => {
    if (incoming.url().startsWith(`${fixture.redirect_uri}?`)) callback = incoming;
  });
  await page.goto(`${origin}/research`);
  expectState(await browserRead(page, sessionPath), 401, { status: "sign_in_required" });
  expectState(await browserRead(page, outcomePath), 401, { status: "unauthenticated" });

  await page.getByRole("link", { name: "Sign in" }).click();
  assert.equal(new URL(page.url()).origin, new URL(fixture.issuer).origin);
  await page.locator("#username").fill(fixture.username);
  await page.locator("#password").fill(fixture.password);
  await page.locator("#kc-login").click();
  await page.waitForURL(`${origin}/research`);
  assert.ok(callback, "Real Keycloak callback was observed");
  const attempt = (await callback.allHeaders()).cookie;
  assert.ok(attempt?.includes("__Host-edgeagent_login="), "Browser-bound attempt cookie");
  assert.ok(
    (await tlsRequest(callback.url(), { headers: { Cookie: attempt } })).status >= 400,
    "Callback cannot replay",
  );

  const cookie = (await context.cookies(origin)).find((candidate) => candidate.name === cookieName);
  assert.ok(cookie?.secure && cookie.httpOnly);
  assert.equal(cookie.path, "/");
  assert.equal(cookie.sameSite, "Lax");
  assert.ok(!cookie.value.includes("."), "The session credential is opaque");
  const credential = { Cookie: `${cookieName}=${cookie.value}` };
  expectState(await browserRead(page, sessionPath), 200, { status: "authenticated" });
  const outcome = await browserRead(page, outcomePath);
  expectState(outcome, 200);
  assert.equal(outcome.body.status, "artifact");
  assert.equal(outcome.body.request_id, expected.request_id);
  assert.deepEqual(outcome.body.ranking, expected.ranking);

  expectState(await browserRead(page, outcomePath, {
    headers: { Authorization: "Bearer fixture-caller-supplied" },
  }), 400, { status: "invalid_request" });
  await setOwnerDenied(true);
  expectState(await browserRead(page, outcomePath), 403, { status: "forbidden" });
  await setOwnerDenied(false);
  expectState(await browserRead(page, outcomePath), 200);
  assert.ok((await tlsRequest(`${origin}${signOutPath}`, {
    headers: { ...credential, Origin: "https://foreign.invalid" },
    method: "POST",
  })).status >= 400, "Foreign Origin cannot sign out this session");
  expectState(await browserRead(page, sessionPath), 200, { status: "authenticated" });

  expectState(await browserRead(page, signOutPath, { method: "POST" }), 204, null);
  assert.ok(!(await context.cookies(origin)).some((candidate) => candidate.name === cookieName));
  assert.equal((await tlsRequest(`${origin}${outcomePath}`, { headers: credential })).status, 401);
  await page.getByRole("link", { name: "Sign in" }).click();
  await page.waitForURL(`${origin}/research`);
  expectState(await browserRead(page, sessionPath), 200, { status: "authenticated" });
  const next = (await context.cookies(origin)).find((candidate) => candidate.name === cookieName);
  assert.ok(next, "Keycloak session permits a new explicit sign-in without re-entering credentials");
  assert.ok(next.value !== cookie.value, "The new session uses a different cookie");
  await waitForExpiry(page, next);
  await checkIntrospection(context);
  console.log("Pinned Keycloak browser proof passed: sign-in, scoped read, owner denial, local sign-out and expiry.");
} finally {
  await browser.close();
}
