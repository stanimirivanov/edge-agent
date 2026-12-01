//! The separately provisioned browser Research outcome read listener.
use crate::{
    admission::valid_path_segment,
    browser_identity::{Identity, IdentityError},
    browser_owner::{BrowserOwner, OwnerRefusal},
    query::ProjectorClient,
};
use axum::{
    Router,
    extract::{Path, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

const SCHEMA_MANIFEST: &str =
    include_str!("../../../crates/contracts/browser/research-outcome/1.0.0/manifest.json");
const OUTCOME_PATH: &str = "/browser/v1/research-requests/{request_id}/outcome";

#[derive(Deserialize)]
struct SchemaManifest {
    sha256: String,
}

/// Validated opt-in, single-scope profile behind a same-origin TLS proxy.
pub struct BrowserConfig {
    listen: SocketAddr,
    state: Arc<BrowserState>,
}

struct BrowserState {
    scope: String,
    origin: String,
    identity: Identity,
    projector: ProjectorClient,
    owner: BrowserOwner,
    slots: Semaphore,
}

impl BrowserConfig {
    /// Validate the complete profile without echoing credentials.
    /// # Errors
    /// Rejects missing or untrusted endpoint configuration.
    pub fn parse(read: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        let require = |name: &'static str| read(name).filter(|v| !v.is_empty()).ok_or(name);
        let listen = require("EDGEAGENT_GATEWAY_BROWSER_LISTEN")?
            .parse::<SocketAddr>()
            .map_err(|_| "invalid browser listener")?;
        if !listen.ip().is_loopback() {
            return Err("browser listener requires loopback");
        }
        let origin = require("EDGEAGENT_GATEWAY_BROWSER_ORIGIN")?;
        let url = url::Url::parse(&origin).map_err(|_| "invalid browser origin")?;
        if url.scheme() != "https"
            || url.host().is_none()
            || url.origin().ascii_serialization() != origin
        {
            return Err("browser origin requires an exact HTTPS origin");
        }
        let scope = require("EDGEAGENT_GATEWAY_BROWSER_SCOPE")?;
        let audience = require("EDGEAGENT_GATEWAY_BROWSER_AUDIENCE")?;
        let schema: SchemaManifest = serde_json::from_str(SCHEMA_MANIFEST)
            .map_err(|_| "invalid browser contract manifest")?;
        let owner = BrowserOwner::parse(&read, &scope, &audience, &schema.sha256)?;
        let identity = Identity::parse(&read)?;
        let projector = ProjectorClient::new(&require("EDGEAGENT_GATEWAY_PROJECTOR_URL")?)
            .map_err(|_| "invalid browser projector origin")?;
        Ok(Self {
            listen,
            state: Arc::new(BrowserState {
                scope,
                origin,
                identity,
                projector,
                owner,
                slots: Semaphore::new(8),
            }),
        })
    }
}

/// Compose only the approved browser read on this listener.
pub fn router(config: BrowserConfig) -> Router {
    Router::new()
        .route(
            OUTCOME_PATH,
            get(outcome).head(|| async {
                (
                    StatusCode::METHOD_NOT_ALLOWED,
                    [(header::CACHE_CONTROL, "no-store")],
                )
            }),
        )
        .with_state(config.state)
}

/// Serve the explicitly configured browser profile on its dedicated loopback listener.
/// # Errors
/// Returns only static listener errors.
pub async fn serve(config: BrowserConfig) -> Result<(), &'static str> {
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .map_err(|_| "browser listener unavailable")?;
    axum::serve(listener, router(config))
        .with_graceful_shutdown(crate::runtime::shutdown())
        .await
        .map_err(|_| "browser Gateway failed")
}

fn reply(status: StatusCode, body: Value) -> Response {
    let mut response = (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "application/json"),
        ],
        body.to_string(),
    )
        .into_response();
    if status == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
    }
    response
}

fn refusal(status: StatusCode, reason: &str) -> Response {
    reply(status, json!({"status": reason}))
}

fn unavailable() -> Response {
    refusal(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}

async fn outcome(
    State(state): State<Arc<BrowserState>>,
    path: Result<Path<String>, PathRejection>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Ok(Path(id)) = path else {
        return refusal(StatusCode::BAD_REQUEST, "invalid_request");
    };
    if uri.query().is_some() || !valid_path_segment(&id) {
        return refusal(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let mut origin = headers.get_all(header::ORIGIN).iter();
    if origin
        .next()
        .is_some_and(|value| value.as_bytes() != state.origin.as_bytes())
        || origin.next().is_some()
    {
        return refusal(StatusCode::FORBIDDEN, "forbidden");
    }
    let Ok(_slot) = state.slots.try_acquire() else {
        return unavailable();
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        match state.identity.authenticate(&headers).await {
            Ok(()) => {}
            Err(IdentityError::Unauthenticated) => {
                return refusal(StatusCode::UNAUTHORIZED, "unauthenticated");
            }
            Err(IdentityError::Forbidden) => return refusal(StatusCode::FORBIDDEN, "forbidden"),
            Err(IdentityError::Unavailable) => return unavailable(),
        }
        let Ok(projected) = state.projector.browser_outcome(&state.scope, &id).await else {
            return unavailable();
        };
        match state.owner.authorize(projected.subject.clone()).await {
            Ok(()) => {}
            Err(OwnerRefusal::Denied) => return refusal(StatusCode::FORBIDDEN, "forbidden"),
            Err(OwnerRefusal::Unavailable) => return unavailable(),
        }
        if projected.ensure_fresh().is_err() {
            return unavailable();
        }
        reply(projected.status, projected.body)
    })
    .await
    .unwrap_or_else(|_| unavailable())
}
