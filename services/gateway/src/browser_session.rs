//! Browser-bound login attempts and process-local Gateway sessions.

mod oidc;

use crate::{
    browser::{BrowserState, Unavailable, origin_allowed},
    browser_identity::{Identity, IdentityError},
};
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use oidc::{Endpoints, ExchangeError, Oidc};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};
use url::form_urlencoded;

const SESSION: &str = "/browser/v1/session";
const SIGN_IN: &str = "/browser/v1/session/sign-in";
const CALLBACK: &str = "/browser/v1/session/callback";
const SIGN_OUT: &str = "/browser/v1/session/sign-out";
const RETURN_PATH: &str = "/research";
const ATTEMPT_COOKIE: &str = "__Host-edgeagent_login";
const SESSION_COOKIE: &str = "__Host-edgeagent_session";
const ATTEMPT_SECONDS: u64 = 180;
const MAX_ATTEMPTS: usize = 256;
const MAX_SESSIONS: usize = 256;
const MAX_CALLBACK_BYTES: usize = 8192;
const CALLBACK_DEADLINE: Duration = Duration::from_secs(12);

pub(crate) struct BrowserSession {
    provider: Oidc,
    store: Mutex<Store>,
}

#[derive(Default)]
struct Store {
    attempts: HashMap<String, Attempt>,
    sessions: HashMap<String, Arc<Credential>>,
}

struct Attempt {
    expires: u64,
    pending: Option<PendingAttempt>,
    // Logout may still carry the attempt cookie after the session is issued.
    issued_session: Option<String>,
}

struct PendingAttempt {
    state: String,
    nonce: String,
    verifier: String,
    endpoints: Endpoints,
}

struct Credential {
    access_token: String,
    subject: String,
    expires: u64,
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Credential").finish_non_exhaustive()
    }
}

pub(crate) struct CheckedSession<'a> {
    id: &'a str,
    credential: Arc<Credential>,
    expires: u64,
}

impl From<IdentityError> for SessionError {
    fn from(error: IdentityError) -> Self {
        match error {
            IdentityError::Unauthenticated => Self::SignInRequired,
            IdentityError::Forbidden => Self::Denied,
            IdentityError::Unavailable => Self::Unavailable(Unavailable::Introspection),
        }
    }
}

pub(crate) enum SessionError {
    SignInRequired,
    Denied,
    Unavailable(Unavailable),
}

impl SessionError {
    fn response(self) -> Response {
        match self {
            Self::SignInRequired => json_status(StatusCode::UNAUTHORIZED, "sign_in_required"),
            Self::Denied => json_status(StatusCode::FORBIDDEN, "access_denied"),
            Self::Unavailable(category) => unavailable(category),
        }
    }
}

impl Store {
    fn prune(&mut self, now: Duration) {
        self.attempts
            .retain(|_, attempt| attempt.expires > now.as_secs());
        self.sessions
            .retain(|_, credential| credential.expires > now.as_secs());
    }
}

impl BrowserSession {
    pub(crate) fn parse(
        read: &impl Fn(&str) -> Option<String>,
        origin: &str,
        identity: &Identity,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            provider: Oidc::parse(read, origin, identity)?,
            store: Mutex::default(),
        })
    }

    pub(crate) async fn authenticate<'a>(
        &self,
        identity: &Identity,
        headers: &'a HeaderMap,
        now: impl Fn() -> Option<Duration>,
    ) -> Result<CheckedSession<'a>, SessionError> {
        let id = cookie(headers, SESSION_COOKIE).ok_or(SessionError::SignInRequired)?;
        let credential = {
            let mut store = self
                .store
                .lock()
                .map_err(|_| SessionError::Unavailable(Unavailable::Store))?;
            store.prune(now().ok_or(SessionError::Unavailable(Unavailable::Clock))?);
            store
                .sessions
                .get(id)
                .cloned()
                .ok_or(SessionError::SignInRequired)?
        };
        let latest = identity
            .authenticate_token(&credential.access_token, now)
            .await?;
        if latest.subject != credential.subject {
            return Err(SessionError::SignInRequired);
        }
        let expires = latest.expires.min(credential.expires);
        Ok(CheckedSession {
            id,
            credential,
            expires,
        })
    }

    pub(crate) fn respond(
        &self,
        checked: &CheckedSession<'_>,
        now: impl FnOnce() -> Option<Duration>,
        response: impl FnOnce(Duration) -> Response,
    ) -> Result<Response, SessionError> {
        // Serialize response construction with sign-out and sample expiry at that point.
        let store = self
            .store
            .lock()
            .map_err(|_| SessionError::Unavailable(Unavailable::Store))?;
        let now = now().ok_or(SessionError::Unavailable(Unavailable::Clock))?;
        if now.as_secs() >= checked.expires
            || !store
                .sessions
                .get(checked.id)
                .is_some_and(|credential| Arc::ptr_eq(credential, &checked.credential))
        {
            return Err(SessionError::SignInRequired);
        }
        Ok(response(now))
    }
}

pub(crate) fn routes(routes: Router<Arc<BrowserState>>) -> Router<Arc<BrowserState>> {
    routes
        .route(SESSION, get(status).head(method_not_allowed))
        .route(SIGN_IN, get(sign_in).head(method_not_allowed))
        .route(CALLBACK, get(callback).head(method_not_allowed))
        .route(SIGN_OUT, post(sign_out))
        .method_not_allowed_fallback(method_not_allowed)
}

async fn method_not_allowed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response()
}

fn check_request(
    state: &BrowserState,
    uri: &Uri,
    headers: &HeaderMap,
    allow_query: bool,
    require_origin: bool,
) -> Option<Response> {
    if (!allow_query && uri.query().is_some()) || headers.contains_key(header::AUTHORIZATION) {
        return Some(json_status(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    if !origin_allowed(headers, &state.origin, require_origin) {
        return Some(json_status(StatusCode::FORBIDDEN, "access_denied"));
    }
    None
}

async fn status(State(state): State<Arc<BrowserState>>, uri: Uri, headers: HeaderMap) -> Response {
    if let Some(refusal) = check_request(&state, &uri, &headers, false, false) {
        return refusal;
    }
    let Some(session) = &state.session else {
        return unavailable(Unavailable::SessionConfiguration);
    };
    let Ok(_slot) = state.slots.try_acquire() else {
        return unavailable(Unavailable::Capacity);
    };
    let checked = match session
        .authenticate(&state.identity, &headers, state.now.as_ref())
        .await
    {
        Ok(checked) => checked,
        Err(error) => return error.response(),
    };
    session
        .respond(&checked, state.now.as_ref(), |_| {
            json_status(StatusCode::OK, "authenticated")
        })
        .unwrap_or_else(SessionError::response)
}

async fn sign_in(State(state): State<Arc<BrowserState>>, uri: Uri, headers: HeaderMap) -> Response {
    if let Some(refusal) = check_request(&state, &uri, &headers, false, false) {
        return refusal;
    }
    let Some(session) = &state.session else {
        return unavailable(Unavailable::SessionConfiguration);
    };
    let Ok(_slot) = state.slots.try_acquire() else {
        return unavailable(Unavailable::Capacity);
    };
    let Some(endpoints) = session.provider.discover().await else {
        return unavailable(Unavailable::Discovery);
    };
    let (Some(id), Some(csrf), Some(nonce), Some(verifier)) =
        (random_id(), random_id(), random_id(), random_id())
    else {
        return unavailable(Unavailable::Entropy);
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let location =
        session
            .provider
            .authorize_url(endpoints.authorization.clone(), &csrf, &nonce, &challenge);
    let Ok(mut store) = session.store.lock() else {
        return unavailable(Unavailable::Store);
    };
    let Some(now) = (state.now)() else {
        return unavailable(Unavailable::Clock);
    };
    store.prune(now);
    if let Some(previous) = cookie(&headers, ATTEMPT_COOKIE)
        && store
            .attempts
            .get(previous)
            .is_some_and(|attempt| attempt.issued_session.is_none())
    {
        store.attempts.remove(previous);
    }
    if store.attempts.len() >= MAX_ATTEMPTS || store.attempts.contains_key(&id) {
        return unavailable(Unavailable::Capacity);
    }
    store.attempts.insert(
        id.clone(),
        Attempt {
            expires: now.as_secs().saturating_add(ATTEMPT_SECONDS),
            pending: Some(PendingAttempt {
                state: csrf,
                nonce,
                verifier,
                endpoints,
            }),
            issued_session: None,
        },
    );
    redirect(location.as_str(), &[(ATTEMPT_COOKIE, &id, ATTEMPT_SECONDS)])
}

struct CallbackQuery<'a> {
    state: Cow<'a, str>,
    code: Option<Cow<'a, str>>,
}

fn callback_query<'a>(uri: &'a Uri, issuer: &str) -> Option<CallbackQuery<'a>> {
    let query = uri.query()?;
    if query.len() > MAX_CALLBACK_BYTES {
        return None;
    }
    let mut fields = HashMap::new();
    for (name, value) in form_urlencoded::parse(query.as_bytes()) {
        if !matches!(
            name.as_ref(),
            "state"
                | "code"
                | "iss"
                | "session_state"
                | "error"
                | "error_description"
                | "error_uri"
        ) || fields.insert(name, value).is_some()
        {
            return None;
        }
    }
    if fields.remove("iss").is_some_and(|iss| iss != issuer) {
        return None;
    }
    let state = fields.remove("state")?;
    let code = fields.remove("code");
    let error = fields.remove("error");
    if code.is_some() == error.is_some()
        || code.as_ref().is_some_and(|code| {
            code.is_empty()
                || code.len() > 4096
                || !code.bytes().all(|byte| byte.is_ascii_graphic())
        })
    {
        return None;
    }
    Some(CallbackQuery { state, code })
}

async fn callback(
    State(state): State<Arc<BrowserState>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = check_request(&state, &uri, &headers, true, false) {
        return refusal;
    }
    let Some(session) = &state.session else {
        return unavailable(Unavailable::SessionConfiguration);
    };
    let (Some(id), Some(query)) = (
        cookie(&headers, ATTEMPT_COOKIE),
        callback_query(&uri, session.provider.issuer()),
    ) else {
        return invalid_callback();
    };
    let Ok(_slot) = state.slots.try_acquire() else {
        return unavailable(Unavailable::Capacity);
    };
    let pending = {
        let Ok(mut store) = session.store.lock() else {
            return unavailable(Unavailable::Store);
        };
        let Some(now) = (state.now)() else {
            return unavailable(Unavailable::Clock);
        };
        store.prune(now);
        let Some(attempt) = store.attempts.get_mut(id) else {
            return invalid_callback();
        };
        let Some(pending) = attempt
            .pending
            .take_if(|pending| pending.state == query.state)
        else {
            return invalid_callback();
        };
        pending
    };

    let result = tokio::time::timeout(
        CALLBACK_DEADLINE,
        exchange(&state, session, query.code.as_deref(), pending),
    )
    .await
    .unwrap_or(Err(CallbackError::Unavailable(Unavailable::Deadline)));
    let Ok(mut store) = session.store.lock() else {
        return unavailable(Unavailable::Store);
    };
    let Some(now) = (state.now)() else {
        return unavailable(Unavailable::Clock);
    };
    store.prune(now);
    let Some((id, mut attempt)) = store.attempts.remove_entry(id) else {
        return invalid_callback();
    };
    let credential = match result {
        Ok(credential) => credential,
        Err(refusal) => return refusal.response(),
    };
    let Some(session_id) = random_id() else {
        return unavailable(Unavailable::Entropy);
    };
    let expires_in = credential.expires.saturating_sub(now.as_secs());
    if expires_in == 0 {
        return invalid_callback();
    }
    if let Some(previous) = cookie(&headers, SESSION_COOKIE) {
        store.sessions.remove(previous);
    }
    if store.sessions.len() >= MAX_SESSIONS || store.sessions.contains_key(&session_id) {
        return unavailable(Unavailable::Capacity);
    }
    store
        .sessions
        .insert(session_id.clone(), Arc::new(credential));
    attempt.issued_session = Some(session_id.clone());
    store.attempts.insert(id, attempt);
    redirect(RETURN_PATH, &[(SESSION_COOKIE, &session_id, expires_in)])
}

enum CallbackError {
    Invalid,
    Denied,
    Unavailable(Unavailable),
}

impl CallbackError {
    fn response(self) -> Response {
        match self {
            Self::Invalid => invalid_callback(),
            Self::Denied => json_status(StatusCode::FORBIDDEN, "access_denied"),
            Self::Unavailable(category) => unavailable(category),
        }
    }
}

async fn exchange(
    state: &BrowserState,
    session: &BrowserSession,
    code: Option<&str>,
    pending: PendingAttempt,
) -> Result<Credential, CallbackError> {
    let code = code.ok_or(CallbackError::Invalid)?;
    let login = session
        .provider
        .exchange(
            pending.endpoints,
            code,
            &pending.verifier,
            &pending.nonce,
            state.now.as_ref(),
        )
        .await
        .map_err(|error| match error {
            ExchangeError::Invalid => CallbackError::Invalid,
            ExchangeError::Unavailable(category) => CallbackError::Unavailable(category),
        })?;
    let access = state
        .identity
        .authenticate_token(&login.access_token, state.now.as_ref())
        .await
        .map_err(|error| match error {
            IdentityError::Unauthenticated => CallbackError::Invalid,
            IdentityError::Forbidden => CallbackError::Denied,
            IdentityError::Unavailable => CallbackError::Unavailable(Unavailable::Introspection),
        })?;
    if access.subject != login.subject {
        return Err(CallbackError::Invalid);
    }
    Ok(Credential {
        access_token: login.access_token,
        subject: access.subject,
        expires: access.expires,
    })
}

async fn sign_out(
    State(state): State<Arc<BrowserState>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = check_request(&state, &uri, &headers, false, true) {
        return refusal;
    }
    let Some(session) = &state.session else {
        return unavailable(Unavailable::SessionConfiguration);
    };
    let Ok(mut store) = session.store.lock() else {
        return unavailable(Unavailable::Store);
    };
    if let Some(now) = (state.now)() {
        store.prune(now);
    }
    if let Some(id) = cookie(&headers, SESSION_COOKIE) {
        store.sessions.remove(id);
    }
    if let Some(id) = cookie(&headers, ATTEMPT_COOKIE)
        && let Some(attempt) = store.attempts.remove(id)
        && let Some(issued) = attempt.issued_session
    {
        store.sessions.remove(&issued);
    }
    let mut response = (
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response();
    set_cookie(&mut response, SESSION_COOKIE, "", 0);
    clear_attempt(response)
}

fn random_id() -> Option<String> {
    let mut bytes = [0; 32];
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
        .ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut matches = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .filter_map(|(key, value)| (key == name).then_some(value));
    let value = matches.next()?;
    (matches.next().is_none()
        && value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
    .then_some(value)
}

fn redirect(location: &str, cookies: &[(&str, &str, u64)]) -> Response {
    let Ok(location) = HeaderValue::from_str(location) else {
        return unavailable(Unavailable::Redirect);
    };
    let mut response = (
        StatusCode::SEE_OTHER,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
    )
        .into_response();
    response.headers_mut().insert(header::LOCATION, location);
    for &(name, value, max_age) in cookies {
        set_cookie(&mut response, name, value, max_age);
    }
    response
}

fn set_cookie(response: &mut Response, name: &str, value: &str, max_age: u64) {
    let value =
        format!("{name}={value}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={max_age}");
    if let Ok(value) = HeaderValue::from_str(&value) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
}

fn clear_attempt(mut response: Response) -> Response {
    set_cookie(&mut response, ATTEMPT_COOKIE, "", 0);
    response
}

fn json_status(status: StatusCode, reason: &str) -> Response {
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CONTENT_TYPE, "application/json"),
        ],
        json!({"status": reason}).to_string(),
    )
        .into_response()
}

fn invalid_callback() -> Response {
    json_status(StatusCode::BAD_REQUEST, "invalid_callback")
}

fn unavailable(category: Unavailable) -> Response {
    category.log();
    json_status(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
}

#[cfg(test)]
mod tests {
    use super::Credential;

    #[test]
    fn session_credential_debug_redacts_token_and_private_identity() {
        let credential = Credential {
            access_token: "synthetic-private-access-token".into(),
            subject: "synthetic-private-subject".into(),
            expires: 0,
        };
        assert_eq!(format!("{credential:?}"), "Credential { .. }");
    }
}
