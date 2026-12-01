//! The separately provisioned browser Research outcome read listener.
use crate::{
    admission::valid_path_segment,
    browser_identity::{Identity, IdentityError},
    browser_owner::{BrowserOwner, OwnerRefusal},
    browser_session::{self, BrowserSession, SessionError},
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
use std::{
    io::Write as _,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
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

pub(crate) struct BrowserState {
    scope: String,
    pub(crate) origin: String,
    pub(crate) identity: Identity,
    pub(crate) session: Option<BrowserSession>,
    projector: ProjectorClient,
    owner: BrowserOwner,
    pub(crate) slots: Semaphore,
    pub(crate) now: Box<dyn Fn() -> Option<Duration> + Send + Sync>,
}

impl BrowserConfig {
    /// Validate the complete profile without echoing credentials.
    /// # Errors
    /// Rejects missing or untrusted endpoint configuration.
    pub fn parse(read: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        Self::parse_with_clock(read, || SystemTime::now().duration_since(UNIX_EPOCH).ok())
    }

    /// Validate the profile and use the provided clock for Unix time.
    /// # Errors
    /// Rejects missing or untrusted endpoint configuration.
    pub fn parse_with_clock(
        read: impl Fn(&str) -> Option<String>,
        now: impl Fn() -> Option<Duration> + Send + Sync + 'static,
    ) -> Result<Self, &'static str> {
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
        let session = match read("EDGEAGENT_GATEWAY_BROWSER_AUTH_MODE").as_deref() {
            None | Some("bearer") => None,
            Some("session") => Some(BrowserSession::parse(&read, &origin, &identity)?),
            Some(_) => return Err("invalid EDGEAGENT_GATEWAY_BROWSER_AUTH_MODE"),
        };
        let projector = ProjectorClient::new(&require("EDGEAGENT_GATEWAY_PROJECTOR_URL")?)
            .map_err(|_| "invalid browser projector origin")?;
        Ok(Self {
            listen,
            state: Arc::new(BrowserState {
                scope,
                origin,
                identity,
                session,
                projector,
                owner,
                slots: Semaphore::new(8),
                now: Box::new(now),
            }),
        })
    }
}

/// Compose the browser Research read and the opt-in session routes.
pub fn router(config: BrowserConfig) -> Router {
    let routes = Router::new().route(
        OUTCOME_PATH,
        get(outcome).head(|| async {
            (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::CACHE_CONTROL, "no-store")],
            )
        }),
    );
    let routes = if config.state.session.is_some() {
        browser_session::routes(routes)
    } else {
        routes
    };
    routes.with_state(config.state)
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
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "application/json"),
        ],
        body.to_string(),
    )
        .into_response()
}

fn refusal(status: StatusCode, reason: &str) -> Response {
    reply(status, json!({"status": reason}))
}

enum Unavailable {
    Capacity,
    Introspection,
    Projection,
    Owner,
    Expiry,
    Deadline,
}

impl Unavailable {
    fn response(self) -> Response {
        let category = match self {
            Self::Capacity => "capacity",
            Self::Introspection => "introspection",
            Self::Projection => "projection",
            Self::Owner => "owner",
            Self::Expiry => "expiry",
            Self::Deadline => "deadline",
        };
        let _ = writeln!(
            std::io::stderr(),
            "gateway browser unavailable category={category}"
        );
        refusal(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    }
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
    if state.session.is_some() && headers.contains_key(header::AUTHORIZATION) {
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
        return Unavailable::Capacity.response();
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        let checked = if let Some(session) = &state.session {
            match session
                .authenticate(&state.identity, &headers, state.now.as_ref())
                .await
            {
                Ok(checked) => Some((session, checked)),
                Err(error) => return session_refusal(error),
            }
        } else {
            if let Err(error) = state
                .identity
                .authenticate(&headers, state.now.as_ref())
                .await
            {
                return bearer_refusal(error);
            }
            None
        };
        let Ok(projected) = state.projector.browser_outcome(&state.scope, &id).await else {
            return Unavailable::Projection.response();
        };
        match state.owner.authorize(projected.subject.clone()).await {
            Ok(()) => {}
            Err(OwnerRefusal::Denied) => return refusal(StatusCode::FORBIDDEN, "forbidden"),
            Err(OwnerRefusal::Unavailable) => return Unavailable::Owner.response(),
        }
        let build = |now| {
            if projected.ensure_fresh(|| now).is_err() {
                return Unavailable::Expiry.response();
            }
            reply(projected.status, projected.body)
        };
        match checked {
            Some((session, checked)) => session
                .respond(&checked, state.now.as_ref(), |now| build(Some(now)))
                .unwrap_or_else(session_refusal),
            None => build((state.now)()),
        }
    })
    .await
    .unwrap_or_else(|_| Unavailable::Deadline.response())
}

fn bearer_refusal(error: IdentityError) -> Response {
    match error {
        IdentityError::Unauthenticated => {
            let mut response = refusal(StatusCode::UNAUTHORIZED, "unauthenticated");
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer"),
            );
            response
        }
        IdentityError::Forbidden => refusal(StatusCode::FORBIDDEN, "forbidden"),
        IdentityError::Unavailable => Unavailable::Introspection.response(),
    }
}

fn session_refusal(error: SessionError) -> Response {
    match error {
        SessionError::SignInRequired => refusal(StatusCode::UNAUTHORIZED, "unauthenticated"),
        SessionError::Denied => refusal(StatusCode::FORBIDDEN, "forbidden"),
        SessionError::Unavailable => Unavailable::Introspection.response(),
    }
}
