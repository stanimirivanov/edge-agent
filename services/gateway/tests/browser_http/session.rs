use super::*;
use axum::http::HeaderMap;
use std::{collections::HashMap, sync::atomic::AtomicU64};
use tokio::sync::Notify;
use url::Url;

const ORIGIN: &str = "https://research.example.test";
const SESSION: &str = "/browser/v1/session";
const SIGN_IN: &str = "/browser/v1/session/sign-in";
const CALLBACK: &str = "/browser/v1/session/callback";
const LOGIN_CLIENT: &str = "synthetic-browser-login";
const LOGIN_SECRET: &str = "invented-login-secret";

fn issuer(headers: &HeaderMap) -> String {
    format!(
        "https://{}",
        headers
            .get("host")
            .and_then(|host| host.to_str().ok())
            .unwrap_or_default()
    )
}

async fn discovery(headers: HeaderMap) -> impl IntoResponse {
    let realm = issuer(&headers);
    (
        [("content-type", "application/json")],
        json!({
            "issuer": realm,
            "authorization_endpoint": format!("{realm}/auth"),
            "token_endpoint": format!("{realm}/token"),
            "jwks_uri": format!("{realm}/keys"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["client_secret_basic"]
        })
        .to_string(),
    )
}

struct SessionGateway {
    gateway: Server,
    provider: Provider,
    workspace: Workspace,
    clock: Arc<AtomicU64>,
    profile: HashMap<&'static str, String>,
}

impl SessionGateway {
    async fn start(provider_router: Router, label: &str) -> TestResult<Self> {
        Self::with_projector(provider_router, label, "http://127.0.0.1:1".into()).await
    }

    async fn with_projector(
        provider_router: Router,
        label: &str,
        projector: String,
    ) -> TestResult<Self> {
        let temp = Workspace(std::env::temp_dir().join(format!(
            "edgeagent-gateway-session-{}-{label}",
            std::process::id()
        )));
        fs::create_dir(&temp.0)?;
        let owner = temp.0.join("owner");
        fs::write(
            &owner,
            "#!/bin/sh\n/bin/cat >\"$0.input\"\n/usr/bin/cmp -s \"$0.input\" \"$0.expected\" || exit 77\n",
        )?;
        fs::set_permissions(&owner, fs::Permissions::from_mode(0o700))?;
        let provider = Provider::start(
            provider_router.route("/.well-known/openid-configuration", get(discovery)),
        )
        .await?;
        let mut profile = provider.configuration();
        profile.extend([
            ("EDGEAGENT_GATEWAY_BROWSER_LISTEN", "127.0.0.1:0".into()),
            ("EDGEAGENT_GATEWAY_BROWSER_ORIGIN", ORIGIN.into()),
            ("EDGEAGENT_GATEWAY_BROWSER_SCOPE", "configured".into()),
            ("EDGEAGENT_GATEWAY_BROWSER_AUDIENCE", AUDIENCE.into()),
            ("EDGEAGENT_GATEWAY_BROWSER_AUTH_MODE", "session".into()),
            (
                "EDGEAGENT_GATEWAY_BROWSER_LOGIN_CLIENT_ID",
                LOGIN_CLIENT.into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_LOGIN_CLIENT_SECRET",
                LOGIN_SECRET.into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_ISSUER",
                provider.endpoint.trim_end_matches("/introspect").into(),
            ),
            ("EDGEAGENT_GATEWAY_PROJECTOR_URL", projector),
            (
                "EDGEAGENT_GATEWAY_BROWSER_SUBJECTS",
                json!([SUBJECT, "another-mapped-subject"]).to_string(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_BINARY",
                owner.to_string_lossy().into_owned(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_BINARY",
                owner.to_string_lossy().into_owned(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_ROOT",
                temp.0.to_string_lossy().into_owned(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_SCHEMA",
                "research_browser".into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_DATABASE_URL",
                "postgresql://test@127.0.0.1/test".into(),
            ),
            (
                "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_DATABASE_URL",
                "postgresql://test@127.0.0.1/test".into(),
            ),
        ]);
        let clock = Arc::new(AtomicU64::new(NOW_MS));
        let gateway = Self::server(&profile, clock.clone()).await?;
        Ok(Self {
            gateway,
            provider,
            workspace: temp,
            clock,
            profile,
        })
    }

    async fn server(
        profile: &HashMap<&'static str, String>,
        clock: Arc<AtomicU64>,
    ) -> TestResult<Server> {
        Server::start(router(BrowserConfig::parse_with_clock(
            |name| profile.get(name).cloned(),
            move || Some(Duration::from_millis(clock.load(Ordering::SeqCst))),
        )?))
        .await
    }
}

fn response_header<'a>(reply: &'a str, name: &str) -> TestResult<&'a str> {
    reply
        .lines()
        .filter_map(|line| line.split_once(": "))
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
        .ok_or_else(|| format!("missing response header {name}: {reply}").into())
}

#[tokio::test]
async fn session_requires_explicit_browser_bound_sign_in() -> TestResult {
    let app = SessionGateway::start(Router::new(), "signin").await?;
    expect(
        app.gateway.request("GET", SESSION, "").await?,
        401,
        json!({"status":"sign_in_required"}),
    )?;
    expect(
        app.gateway
            .request(
                "GET",
                &format!("{SIGN_IN}?return_to=https://elsewhere.test"),
                "",
            )
            .await?,
        400,
        json!({"status":"invalid_request"}),
    )?;
    let (headers, body) = app.gateway.request("GET", SIGN_IN, "").await?;
    assert!(headers.starts_with("HTTP/1.1 303 "), "{headers}");
    assert!(body.is_empty());
    assert_eq!(response_header(&headers, "cache-control")?, "no-store");
    let cookie = response_header(&headers, "set-cookie")?;
    assert!(cookie.starts_with("__Host-edgeagent_login="));
    assert!(cookie.contains("; Secure; HttpOnly; SameSite=Lax"));
    assert!(cookie.contains("; Path=/"));
    let redirect = Url::parse(response_header(&headers, "location")?)?;
    assert_eq!(redirect.path(), "/auth");
    assert_eq!(
        redirect.origin().ascii_serialization(),
        app.provider.endpoint.trim_end_matches("/introspect")
    );
    let query: HashMap<_, _> = redirect.query_pairs().collect();
    assert_eq!(query.get("response_type").map(AsRef::as_ref), Some("code"));
    assert_eq!(query.get("scope").map(AsRef::as_ref), Some("openid"));
    assert_eq!(
        query.get("client_id").map(AsRef::as_ref),
        Some(LOGIN_CLIENT)
    );
    assert_eq!(
        query.get("redirect_uri").map(AsRef::as_ref),
        Some(format!("{ORIGIN}{CALLBACK}").as_str())
    );
    assert_eq!(
        query.get("code_challenge_method").map(AsRef::as_ref),
        Some("S256")
    );
    for field in ["state", "nonce", "code_challenge"] {
        assert_eq!(query.get(field).map(|value| value.len()), Some(43));
    }
    assert!(query.get("state") != query.get("nonce"));
    assert!(!headers.contains(LOGIN_SECRET));
    Ok(())
}

const SIGN_OUT: &str = "/browser/v1/session/sign-out";
const LOGIN_COOKIE: &str = "__Host-edgeagent_login";
const ID_COOKIE: &str = "__Host-edgeagent_session";
const ACCESS_TOKEN: &str = "invented-provider-access";
const REFRESH_TOKEN: &str = "invented-provider-refresh";
const TOKEN_KID: &str = "invented-provider-key";
const NOW_SEC: u64 = NOW_MS / 1000;

struct OidcFixture {
    key: ring::signature::RsaKeyPair,
    nonce: Mutex<String>,
    challenge: Mutex<String>,
    exchanges: AtomicUsize,
    introspections: AtomicUsize,
    exchange_arrived: Notify,
    continue_exchange: Notify,
}

impl OidcFixture {
    fn new() -> TestResult<Arc<Self>> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let key = include_str!("../fixtures/browser-oidc-rsa-vector.txt")
            .lines()
            .last()
            .ok_or("missing published key")?;
        Ok(Arc::new(Self {
            key: ring::signature::RsaKeyPair::from_pkcs8(&STANDARD.decode(key)?)
                .map_err(|_| "invalid public RSA fixture")?,
            nonce: Mutex::default(),
            challenge: Mutex::default(),
            exchanges: AtomicUsize::new(0),
            introspections: AtomicUsize::new(0),
            exchange_arrived: Notify::new(),
            continue_exchange: Notify::new(),
        }))
    }

    fn router(self: &Arc<Self>) -> Router {
        use ring::{rsa::PublicKeyComponents, signature::KeyPair as _};
        let keys = self.clone();
        let token = self.clone();
        let introspection = self.clone();
        Router::new()
            .route("/keys", get(move || async move {
                use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
                let key = PublicKeyComponents::<Vec<u8>>::from(keys.key.public_key());
                json_response(json!({"keys":[{
                    "kid": TOKEN_KID, "kty": "RSA", "alg": "RS256", "use": "sig",
                    "n": URL_SAFE_NO_PAD.encode(key.n), "e": URL_SAFE_NO_PAD.encode(key.e)
                }]}))
            }))
            .route("/token", post(move |headers: HeaderMap, body: Bytes| async move {
                let response = token.exchange(&headers, &body).map_or_else(
                    |_| StatusCode::BAD_REQUEST.into_response(),
                    |body| json_response(body).into_response(),
                );
                if url::form_urlencoded::parse(&body)
                    .any(|(key, value)| key == "code" && value == "delayed")
                {
                    token.exchange_arrived.notify_one();
                    token.continue_exchange.notified().await;
                }
                response
            }))
            .route("/introspect", post(move |headers: HeaderMap, body: Bytes| async move {
                introspection.introspections.fetch_add(1, Ordering::SeqCst);
                assert!(matches!(headers.get("authorization"), Some(value) if
                    value == "Basic c3ludGhldGljJTNBY2xpZW50OmZpeHR1cmUlMkZzZWNyZXQrJTJC"
                ));
                let values: HashMap<_, _> = url::form_urlencoded::parse(&body).collect();
                assert_eq!(values.get("token_type_hint").map(AsRef::as_ref), Some("access_token"));
                let token = values.get("token").map(AsRef::as_ref);
                let token_use = match token {
                    Some(ACCESS_TOKEN | "wrong-subject" | "mismatched-subject" | "wrong-access-issuer" | "wrong-access-audience") => "access",
                    Some("id-token-in-access-slot") => "id",
                    Some(REFRESH_TOKEN) => "refresh",
                    _ => return json_response(json!({"active":false})),
                };
                json_response(json!({
                    "active": true,
                    "iss": if token == Some("wrong-access-issuer") { ISSUER.into() } else { issuer(&headers) },
                    "aud": if token == Some("wrong-access-audience") { LOGIN_CLIENT } else { API_AUDIENCE },
                    "sub": match token {
                        Some("wrong-subject") => "wrong-subject",
                        Some("mismatched-subject") => "another-mapped-subject",
                        _ => SUBJECT,
                    },
                    "iat": NOW_SEC - 1, "exp": NOW_SEC + 30, "token_use": token_use
                }))
            }))
    }

    fn exchange(&self, headers: &HeaderMap, body: &[u8]) -> TestResult<Value> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use sha2::{Digest, Sha256};
        self.exchanges.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(headers.get("authorization"), Some(value) if
            value == "Basic c3ludGhldGljLWJyb3dzZXItbG9naW46aW52ZW50ZWQtbG9naW4tc2VjcmV0"
        ));
        let form: HashMap<_, _> = url::form_urlencoded::parse(body).collect();
        assert_eq!(
            form.get("grant_type").map(AsRef::as_ref),
            Some("authorization_code")
        );
        assert_eq!(
            form.get("redirect_uri").map(AsRef::as_ref),
            Some(format!("{ORIGIN}{CALLBACK}").as_str())
        );
        let verifier = form.get("code_verifier").ok_or("no PKCE verifier")?;
        let challenge = self.challenge.lock().map_err(|_| "fixture unavailable")?;
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            *challenge
        );
        let code = form.get("code").ok_or("missing code")?.as_ref();
        let nonce = self.nonce.lock().map_err(|_| "fixture unavailable")?;
        let issuer = issuer(headers);
        let mut jwt_headers = json!({"typ":"JWT","alg":"RS256","kid":TOKEN_KID});
        if code == "critical-extension" {
            jwt_headers["crit"] = json!(["other"]);
            jwt_headers["other"] = json!(true);
        }
        if code == "token-key-location" {
            jwt_headers["jku"] = json!("https://untrusted.example.test/keys");
        }
        if code == "unknown-key" {
            jwt_headers["kid"] = json!("untrusted-kid");
        }
        let jwt_claims = json!({
            "iss": if code == "wrong-id-issuer" { ISSUER } else { &issuer },
            "aud": if code == "wrong-id-audience" { API_AUDIENCE } else { LOGIN_CLIENT },
            "sub": SUBJECT, "typ": "ID", "azp": LOGIN_CLIENT,
            "iat": NOW_SEC - 1,
            "exp": if code == "expired-id" { NOW_SEC } else { NOW_SEC + 30 },
            "nonce": if code == "wrong-nonce" { "wrong-nonce" } else { &nonce },
        });
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&jwt_headers)?),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&jwt_claims)?)
        );
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &ring::signature::RSA_PKCS1_SHA256,
                &ring::rand::SystemRandom::new(),
                signing_input.as_bytes(),
                &mut signature,
            )
            .map_err(|_| "fixture signing failed")?;
        if code == "invalid-signature" {
            signature[0] ^= 1;
        }
        let access_token = match code {
            "use-id-token" => "id-token-in-access-slot",
            "use-refresh-token" => REFRESH_TOKEN,
            "wrong-subject"
            | "mismatched-subject"
            | "wrong-access-issuer"
            | "wrong-access-audience" => code,
            _ => ACCESS_TOKEN,
        };
        Ok(json!({
            "token_type": "Bearer", "expires_in": 30, "access_token": access_token,
            "id_token": format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature)),
            "refresh_token": REFRESH_TOKEN
        }))
    }
}

fn json_response(body: Value) -> impl IntoResponse {
    ([("content-type", "application/json")], body.to_string())
}

struct Login {
    cookie: String,
    state: String,
}

impl Login {
    async fn start(app: &SessionGateway, fixture: &OidcFixture) -> TestResult<Self> {
        Self::start_with_cookie(app, fixture, "").await
    }

    async fn start_with_cookie(
        app: &SessionGateway,
        fixture: &OidcFixture,
        incoming_cookie: &str,
    ) -> TestResult<Self> {
        let (headers, _) = app.gateway.request("GET", SIGN_IN, incoming_cookie).await?;
        let cookie = response_header(&headers, "set-cookie")?
            .split(';')
            .next()
            .ok_or("missing attempt cookie")?
            .into();
        let redirect = Url::parse(response_header(&headers, "location")?)?;
        let query: HashMap<_, _> = redirect.query_pairs().collect();
        *fixture.nonce.lock().map_err(|_| "fixture unavailable")? =
            query.get("nonce").ok_or("missing nonce")?.to_string();
        *fixture
            .challenge
            .lock()
            .map_err(|_| "fixture unavailable")? = query
            .get("code_challenge")
            .ok_or("missing challenge")?
            .to_string();
        Ok(Self {
            cookie,
            state: query.get("state").ok_or("missing state")?.to_string(),
        })
    }

    fn callback(&self, code: &str) -> String {
        format!(
            "{CALLBACK}?code={code}&state={}&session_state=invented-realm-session",
            self.state
        )
    }

    fn cookie_header(&self) -> String {
        format!("Cookie: {}\r\n", self.cookie)
    }

    async fn finish(&self, app: &SessionGateway) -> TestResult<String> {
        let (headers, _) = app
            .gateway
            .request("GET", &self.callback("valid"), &self.cookie_header())
            .await?;
        assert!(headers.starts_with("HTTP/1.1 303 "), "{headers}");
        let cookie = response_header(&headers, "set-cookie")?
            .split(';')
            .next()
            .ok_or("missing session cookie")?;
        assert!(cookie.starts_with(ID_COOKIE));
        Ok(format!("Cookie: {cookie}\r\n"))
    }
}

#[tokio::test]
async fn session_consumes_only_the_originating_browser_callback_and_keeps_tokens_server_side()
-> TestResult {
    let fixture = OidcFixture::new()?;
    let app = SessionGateway::start(fixture.router(), "callback").await?;
    let login = Login::start(&app, &fixture).await?;
    let path = login.callback("valid");
    for (request_path, headers) in [
        (path.clone(), String::new()),
        (
            format!("{CALLBACK}?code=valid&state=wrong"),
            login.cookie_header(),
        ),
        (
            format!("{path}&iss=https://wrong.example.test"),
            login.cookie_header(),
        ),
    ] {
        expect(
            app.gateway.request("GET", &request_path, &headers).await?,
            400,
            json!({"status":"invalid_callback"}),
        )?;
    }
    assert_eq!(fixture.exchanges.load(Ordering::SeqCst), 0);
    let (headers, body) = app
        .gateway
        .request("GET", &path, &login.cookie_header())
        .await?;
    assert!(headers.starts_with("HTTP/1.1 303 "), "{headers} {body:?}");
    assert!(body.is_empty());
    assert!(!headers.contains(LOGIN_COOKIE), "{headers}");
    assert_eq!(response_header(&headers, "location")?, "/research");
    assert_eq!(response_header(&headers, "referrer-policy")?, "no-referrer");
    let cookie = response_header(&headers, "set-cookie")?;
    let pair = cookie.split(';').next().ok_or("missing session cookie")?;
    let (name, value) = pair.split_once('=').ok_or("malformed cookie")?;
    assert_eq!(name, ID_COOKIE);
    assert_eq!(value.len(), 43);
    assert!(cookie.contains("; Secure; HttpOnly; SameSite=Lax; Max-Age=30"));
    for secret in [ACCESS_TOKEN, REFRESH_TOKEN, LOGIN_SECRET] {
        assert!(!headers.contains(secret));
    }
    expect(
        app.gateway
            .request("GET", &path, &login.cookie_header())
            .await?,
        400,
        json!({"status":"invalid_callback"}),
    )?;
    assert_eq!(fixture.exchanges.load(Ordering::SeqCst), 1);
    expect(
        app.gateway
            .request("GET", SESSION, &format!("Cookie: {pair}\r\n"))
            .await?,
        200,
        json!({"status":"authenticated"}),
    )?;
    assert_eq!(fixture.introspections.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn session_callback_refuses_untrusted_id_and_access_tokens() -> TestResult {
    let fixture = OidcFixture::new()?;
    let app = SessionGateway::start(fixture.router(), "refusals").await?;
    for code in [
        "wrong-id-issuer",
        "wrong-id-audience",
        "expired-id",
        "wrong-nonce",
        "invalid-signature",
        "critical-extension",
        "token-key-location",
        "unknown-key",
        "use-id-token",
        "use-refresh-token",
        "wrong-access-issuer",
        "wrong-access-audience",
        "mismatched-subject",
        "wrong-subject",
    ] {
        let login = Login::start(&app, &fixture).await?;
        let path = login.callback(code);
        let reply = app
            .gateway
            .request("GET", &path, &login.cookie_header())
            .await?;
        assert!(!reply.0.contains(ID_COOKIE), "{code}");
        let (status, error) = if code == "wrong-subject" {
            (403, "access_denied")
        } else {
            (400, "invalid_callback")
        };
        expect(reply, status, json!({"status":error}))?;
        expect(
            app.gateway
                .request("GET", &path, &login.cookie_header())
                .await?,
            400,
            json!({"status":"invalid_callback"}),
        )?;
    }
    assert_eq!(fixture.exchanges.load(Ordering::SeqCst), 14);
    assert_eq!(fixture.introspections.load(Ordering::SeqCst), 6);
    Ok(())
}

#[tokio::test]
async fn session_sign_out_revokes_session_from_late_callback_response() -> TestResult {
    let fixture = OidcFixture::new()?;
    let app = SessionGateway::start(fixture.router(), "late-callback").await?;
    let login = Login::start(&app, &fixture).await?;
    let late_cookie = login.finish(&app).await?;
    // The browser dispatched sign-out before receiving the callback's Set-Cookie.
    let (headers, body) = app
        .gateway
        .request(
            "POST",
            SIGN_OUT,
            &format!("{}Origin: {ORIGIN}\r\n", login.cookie_header()),
        )
        .await?;
    assert!(headers.starts_with("HTTP/1.1 204 "), "{headers}");
    assert!(body.is_empty());
    expect(
        app.gateway.request("GET", SESSION, &late_cookie).await?,
        401,
        json!({"status":"sign_in_required"}),
    )?;
    expect(
        app.gateway.request("GET", PATH, &late_cookie).await?,
        401,
        json!({"status":"unauthenticated"}),
    )?;
    assert_eq!(fixture.introspections.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn session_superseded_callback_preserves_newer_attempt_cookie() -> TestResult {
    let fixture = OidcFixture::new()?;
    let app = SessionGateway::start(fixture.router(), "superseded-callback").await?;
    let old = Login::start(&app, &fixture).await?;
    let callback = old.callback("delayed");
    let old_cookie = old.cookie_header();
    let replace_attempt = async {
        fixture.exchange_arrived.notified().await;
        let newer = Login::start_with_cookie(&app, &fixture, &old_cookie).await;
        fixture.continue_exchange.notify_one();
        newer
    };
    let (stale, newer) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            app.gateway.request("GET", &callback, &old_cookie),
            replace_attempt,
        )
    })
    .await?;
    let stale = stale?;
    assert!(!stale.0.contains(LOGIN_COOKIE), "{}", stale.0);
    expect(stale, 400, json!({"status":"invalid_callback"}))?;
    let cookie = newer?.finish(&app).await?;
    expect(
        app.gateway.request("GET", SESSION, &cookie).await?,
        200,
        json!({"status":"authenticated"}),
    )?;
    Ok(())
}

#[tokio::test]
async fn session_research_read_rechecks_disclosure_and_fences_expiry_and_sign_out() -> TestResult {
    let ResearchRecord::Artifact(mut artifact) = ResearchRecord::decode(include_bytes!(
        "../../../../crates/contracts/fixtures/research/v1/artifact.json"
    ))?
    else {
        return Err("missing artifact fixture".into());
    };
    let now = i64::try_from(NOW_MS)?;
    artifact.request.scope = "configured".into();
    artifact.request.request_id = "browser-1".into();
    artifact.request.decision_at_ms = now;
    artifact.expires_at_ms = now + 60_000;
    let record = ResearchRecord::Artifact(artifact.clone());
    let digest = record.digest()?;
    let payload = record.canonical_bytes()?;
    let arrived = Arc::new(Notify::new());
    let continue_read = Arc::new(Notify::new());
    let pause = Arc::new(AtomicUsize::new(0));
    let projector = Server::start(Router::new().route(
        "/internal/v1/research-requests/configured/browser-1/outcome",
        get({
            let arrived = arrived.clone();
            let continue_read = continue_read.clone();
            let pause = pause.clone();
            move |incoming: Request| async move {
                assert!(!incoming.headers().contains_key("authorization"));
                assert!(!incoming.headers().contains_key("cookie"));
                assert!(!incoming.headers().contains_key("x-caller-scope"));
                if pause.load(Ordering::SeqCst) != 0 {
                    arrived.notify_one();
                    continue_read.notified().await;
                }
                (
                    StatusCode::OK,
                    [("content-type", "application/json")],
                    payload,
                )
            }
        }),
    ))
    .await?;
    let oidc = OidcFixture::new()?;
    let app =
        SessionGateway::with_projector(oidc.router(), "reads", format!("http://{}", projector.0))
            .await?;
    let allowed = app.workspace.0.join("owner.expected");
    let owner_input = app.workspace.0.join("owner.input");
    let reviewed = owner_read(artifact_subject(&digest)?)?;
    fs::write(&allowed, &reviewed)?;

    let no_session = app.gateway.request("GET", PATH, "").await?;
    assert!(
        !no_session
            .0
            .to_ascii_lowercase()
            .contains("www-authenticate")
    );
    expect(no_session, 401, json!({"status":"unauthenticated"}))?;
    let cookie = Login::start(&app, &oidc).await?.finish(&app).await?;
    expect(
        app.gateway
            .request("GET", PATH, &format!("{cookie}{AUTH}"))
            .await?,
        400,
        json!({"status":"invalid_request"}),
    )?;
    expect(
        app.gateway
            .request("GET", SESSION, &format!("{cookie}{AUTH}"))
            .await?,
        400,
        json!({"status":"invalid_request"}),
    )?;
    assert_eq!(oidc.introspections.load(Ordering::SeqCst), 1);
    assert!(!owner_input.exists());

    expect(
        app.gateway
            .request("GET", PATH, &format!("{cookie}X-Caller-Scope: forged\r\n"))
            .await?,
        200,
        json!({
            "status":"artifact", "request_id":"browser-1", "artifact_digest":digest,
            "decision_at_ms":now, "expires_at_ms":now+60000,
            "ranking":artifact.ranking, "evidence":artifact.evidence,
        }),
    )?;
    assert_eq!(fs::read(&owner_input)?, reviewed);
    fs::remove_file(&allowed)?;
    expect(
        app.gateway.request("GET", PATH, &cookie).await?,
        403,
        json!({"status":"forbidden"}),
    )?;
    fs::write(&allowed, &reviewed)?;
    assert_eq!(oidc.introspections.load(Ordering::SeqCst), 3);

    for origin in ["", "Origin: https://foreign.example.test\r\n"] {
        expect(
            app.gateway
                .request("POST", SIGN_OUT, &format!("{cookie}{origin}"))
                .await?,
            403,
            json!({"status":"access_denied"}),
        )?;
    }

    pause.store(1, Ordering::SeqCst);
    let expired = async {
        arrived.notified().await;
        let denied = fs::remove_file(&allowed);
        app.clock.store(NOW_MS + 30_000, Ordering::SeqCst);
        continue_read.notify_one();
        denied
    };
    let (read, denied) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(app.gateway.request("GET", PATH, &cookie), expired)
    })
    .await?;
    denied?;
    expect(read?, 401, json!({"status":"unauthenticated"}))?;
    expect(
        app.gateway.request("GET", SESSION, &cookie).await?,
        401,
        json!({"status":"sign_in_required"}),
    )?;
    assert_eq!(oidc.introspections.load(Ordering::SeqCst), 4);

    fs::write(&allowed, &reviewed)?;
    app.clock.store(NOW_MS, Ordering::SeqCst);
    let cookie = Login::start(&app, &oidc).await?.finish(&app).await?;
    let fresh_process = SessionGateway::server(&app.profile, app.clock.clone()).await?;
    expect(
        fresh_process.request("GET", SESSION, &cookie).await?,
        401,
        json!({"status":"sign_in_required"}),
    )?;
    let sign_out = async {
        arrived.notified().await;
        let reply = app
            .gateway
            .request("POST", SIGN_OUT, &format!("{cookie}Origin: {ORIGIN}\r\n"))
            .await;
        continue_read.notify_one();
        reply
    };
    let (read, sign_out) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(app.gateway.request("GET", PATH, &cookie), sign_out)
    })
    .await?;
    let (headers, body) = sign_out?;
    assert!(headers.starts_with("HTTP/1.1 204 "), "{headers}");
    assert!(body.is_empty());
    assert_eq!(response_header(&headers, "cache-control")?, "no-store");
    let deleted = response_header(&headers, "set-cookie")?;
    assert!(deleted.starts_with("__Host-edgeagent_session=;"));
    assert!(deleted.ends_with("Max-Age=0"));
    expect(read?, 401, json!({"status":"unauthenticated"}))?;
    expect(
        app.gateway.request("GET", SESSION, &cookie).await?,
        401,
        json!({"status":"sign_in_required"}),
    )?;
    assert_eq!(oidc.introspections.load(Ordering::SeqCst), 6);
    Ok(())
}
