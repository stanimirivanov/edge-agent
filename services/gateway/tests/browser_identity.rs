#[path = "support/browser_identity.rs"]
mod provider;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use edgeagent_gateway::browser_identity::{Identity, IdentityError};
use serde_json::{Value, json};

const NOW: u64 = 1_700_000_000;

fn fixed_clock() -> Option<Duration> {
    Some(Duration::from_secs(NOW))
}

fn active_claims() -> Value {
    json!({
        "active": true,
        "iss": provider::ISSUER,
        "aud": ["another-api", provider::API_AUDIENCE],
        "token_use": "access",
        "sub": provider::SUBJECT,
        "iat": NOW - 60,
        "nbf": NOW - 45,
        "exp": NOW + 60,
        "scope": "client-selected-scope",
    })
}

fn bearer() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("bEaReR  synthetic.+/="),
    );
    headers.insert(
        "x-edgeagent-scope",
        HeaderValue::from_static("browser-controlled"),
    );
    headers
}

#[tokio::test]
async fn sends_only_the_token_over_authenticated_https_and_maps_the_verified_subject()
-> Result<(), Box<dyn std::error::Error>> {
    let active_claims = active_claims().to_string();
    let provider = provider::Provider::start(Router::new().route(
        "/introspect",
        post(move |headers: HeaderMap, body: Bytes| async move {
            // RFC 6749 encodes each credential before constructing Basic auth.
            assert_eq!(
                headers[header::AUTHORIZATION],
                "Basic c3ludGhldGljJTNBY2xpZW50OmZpeHR1cmUlMkZzZWNyZXQrJTJC"
            );
            assert_eq!(
                headers[header::CONTENT_TYPE],
                "application/x-www-form-urlencoded"
            );
            assert_eq!(headers[header::ACCEPT_ENCODING], "identity");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
            assert!(!headers.contains_key("x-edgeagent-scope"));
            assert_eq!(
                body.as_ref(),
                b"token=synthetic.%2B%2F%3D&token_type_hint=access_token"
            );
            ([(header::CONTENT_TYPE, "application/json")], active_claims)
        }),
    ))
    .await?;
    let configuration = provider.configuration();
    let identity = Identity::parse(&|key| configuration.get(key).cloned())?;

    assert_eq!(identity.authenticate(&bearer(), fixed_clock).await, Ok(()));
    Ok(())
}

#[tokio::test]
async fn each_access_token_check_uses_current_introspection_and_only_maps_valid_claims()
-> Result<(), Box<dyn std::error::Error>> {
    let reply = Arc::new(Mutex::new(active_claims()));
    let state = reply.clone();
    let provider = provider::Provider::start(Router::new().route(
        "/introspect",
        post(move || async move {
            let body = state
                .lock()
                .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?
                .to_string();
            Ok::<_, axum::http::StatusCode>(([(header::CONTENT_TYPE, "application/json")], body))
        }),
    ))
    .await?;
    let configuration = provider.configuration();
    let identity = Identity::parse(&|key| configuration.get(key).cloned())?;
    let headers = bearer();
    assert_eq!(identity.authenticate(&headers, fixed_clock).await, Ok(()));

    for (field, value) in [
        ("token_use", json!("id")),
        ("token_use", json!("refresh")),
        ("token_use", Value::Null),
        ("active", json!(false)),
        ("iss", json!("https://other.invalid")),
        ("aud", json!(["another-api"])),
        ("exp", json!(NOW)),
        ("exp", Value::Null),
        ("iat", json!(NOW + 60)),
        ("iat", Value::Null),
        ("nbf", json!(NOW + 60)),
        ("sub", json!("")),
        ("sub", Value::Null),
    ] {
        let mut claims = active_claims();
        claims[field] = value;
        *reply.lock().map_err(|_| "poisoned synthetic reply")? = claims;
        assert_eq!(
            identity.authenticate(&headers, fixed_clock).await,
            Err(IdentityError::Unauthenticated),
            "{field}"
        );
    }

    let mut claims = active_claims();
    claims["iat"] = json!(NOW);
    claims["nbf"] = json!(NOW);
    *reply.lock().map_err(|_| "poisoned synthetic reply")? = claims.clone();
    assert_eq!(identity.authenticate(&headers, fixed_clock).await, Ok(()));
    assert_eq!(
        identity.authenticate(&headers, || None).await,
        Err(IdentityError::Unavailable)
    );

    claims["aud"] = json!(provider::API_AUDIENCE);
    claims["sub"] = json!("unmapped-subject");
    *reply.lock().map_err(|_| "poisoned synthetic reply")? = claims;
    assert_eq!(
        identity.authenticate(&headers, fixed_clock).await,
        Err(IdentityError::Forbidden)
    );
    Ok(())
}

#[tokio::test]
async fn refuses_unavailable_introspection_without_following_redirects_or_forwarding_bad_headers()
-> Result<(), Box<dyn std::error::Error>> {
    let response_index = Arc::new(AtomicUsize::new(0));
    let destination_hits = Arc::new(AtomicUsize::new(0));
    let state = response_index.clone();
    let hits = destination_hits.clone();
    let active_claims = active_claims().to_string();
    let provider = provider::Provider::start(
        Router::new()
            .route(
                "/introspect",
                post(move || async move {
                    match state.fetch_add(1, Ordering::SeqCst) {
                        0 => (
                            StatusCode::TEMPORARY_REDIRECT,
                            [(header::LOCATION, "/destination")],
                        )
                            .into_response(),
                        1 => (
                            StatusCode::UNAUTHORIZED,
                            "provider rejected its client credentials",
                        )
                            .into_response(),
                        2 => (
                            [(header::CONTENT_TYPE, "application/json")],
                            "{ invalid JSON",
                        )
                            .into_response(),
                        3 => (
                            [(header::CONTENT_TYPE, "application/json")],
                            " ".repeat(16 * 1024) + &active_claims,
                        )
                            .into_response(),
                        4 => {
                            ([(header::CONTENT_TYPE, "text/plain")], active_claims).into_response()
                        }
                        _ => (
                            [
                                (header::CONTENT_TYPE, "application/json"),
                                (header::CONTENT_ENCODING, "gzip"),
                            ],
                            active_claims,
                        )
                            .into_response(),
                    }
                }),
            )
            .route(
                "/destination",
                post(move || async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }),
            ),
    )
    .await?;
    let configuration = provider.configuration();
    let identity = Identity::parse(&|key| configuration.get(key).cloned())?;

    let mut ambiguous = bearer();
    ambiguous.append(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer another-token"),
    );
    for headers in [HeaderMap::new(), ambiguous] {
        assert_eq!(
            identity.authenticate(&headers, fixed_clock).await,
            Err(IdentityError::Unauthenticated)
        );
    }
    assert_eq!(response_index.load(Ordering::SeqCst), 0);

    for cause in [
        "redirect",
        "credential failure",
        "malformed JSON",
        "oversized response",
        "wrong response media type",
        "unsupported content encoding",
    ] {
        assert_eq!(
            identity.authenticate(&bearer(), fixed_clock).await,
            Err(IdentityError::Unavailable),
            "{cause}"
        );
    }
    assert_eq!(response_index.load(Ordering::SeqCst), 6);
    assert_eq!(destination_hits.load(Ordering::SeqCst), 0);

    let other_provider = provider::Provider::start(Router::new()).await?;
    let mut configuration = other_provider.configuration();
    configuration.insert(
        "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_URL",
        provider.endpoint.clone(),
    );
    let untrusted = Identity::parse(&|key| configuration.get(key).cloned())?;
    assert_eq!(
        untrusted.authenticate(&bearer(), fixed_clock).await,
        Err(IdentityError::Unavailable)
    );
    assert_eq!(response_index.load(Ordering::SeqCst), 6);
    Ok(())
}
