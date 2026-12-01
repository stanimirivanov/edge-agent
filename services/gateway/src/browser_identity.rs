//! Authenticate fresh browser identities against the protected introspection profile.

use std::{collections::HashSet, sync::Arc, time::Duration};

use axum::http::{HeaderMap, StatusCode, header};
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject as _},
};
use serde::Deserialize;
use url::{Url, form_urlencoded};

const ENDPOINT: &str = "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_URL";
const ISSUER: &str = "EDGEAGENT_GATEWAY_BROWSER_ISSUER";
const AUDIENCE: &str = "EDGEAGENT_GATEWAY_BROWSER_API_AUDIENCE";
pub(crate) const CLIENT_ID: &str = "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CLIENT_ID";
const CLIENT_SECRET: &str = "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CLIENT_SECRET";
const SUBJECTS: &str = "EDGEAGENT_GATEWAY_BROWSER_SUBJECTS";
const CA_PEM: &str = "EDGEAGENT_GATEWAY_BROWSER_INTROSPECTION_CA_PEM";
const MAX_TOKEN_BYTES: usize = 8 * 1024;
const MAX_INTROSPECTION_BYTES: usize = 16 * 1024;

/// A checked identity enables only the service's single configured browser profile.
pub struct Identity {
    endpoint: Url,
    issuer: String,
    audience: String,
    subjects: HashSet<String>,
    client_id: String,
    client_secret: String,
    client: reqwest::Client,
}

/// Identity failures that can safely be mapped to the browser contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentityError {
    Unauthenticated,
    Forbidden,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn contains(&self, expected: &str) -> bool {
        match self {
            Self::One(audience) => audience == expected,
            Self::Many(audiences) => audiences.iter().any(|audience| audience == expected),
        }
    }
}

pub(crate) struct Verified {
    pub(crate) subject: String,
    pub(crate) expires: u64,
}

#[derive(Deserialize)]
struct Introspection {
    active: bool,
    iss: Option<String>,
    aud: Option<Audience>,
    sub: Option<String>,
    token_use: Option<String>,
    iat: Option<u64>,
    exp: Option<u64>,
    nbf: Option<u64>,
}

impl Identity {
    /// Validate the operator identity profile and configure the HTTPS client.
    ///
    /// # Errors
    /// Returns only the setting name or a static client initialization error.
    pub fn parse(get: &impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        let required = |key| get(key).filter(|value| valid_text(value)).ok_or(key);
        let endpoint = https_url(&required(ENDPOINT)?).ok_or(ENDPOINT)?;
        let issuer = required(ISSUER)?;
        https_url(&issuer).ok_or(ISSUER)?;
        let audience = required(AUDIENCE)?;
        let client_id = required(CLIENT_ID)?;
        let client_secret = required(CLIENT_SECRET)?;
        let values: Vec<String> =
            serde_json::from_str(&get(SUBJECTS).ok_or(SUBJECTS)?).map_err(|_| SUBJECTS)?;
        let mut subjects = HashSet::new();
        for value in values {
            if !valid_text(&value) || !subjects.insert(value) {
                return Err(SUBJECTS);
            }
        }
        if subjects.is_empty() {
            return Err(SUBJECTS);
        }
        let client = introspection_client(get(CA_PEM).as_deref())?;
        Ok(Self {
            endpoint,
            issuer,
            audience,
            subjects,
            client_id: form_urlencoded::byte_serialize(client_id.as_bytes()).collect(),
            client_secret: form_urlencoded::byte_serialize(client_secret.as_bytes()).collect(),
            client,
        })
    }

    pub(crate) fn issuer(&self) -> &str {
        &self.issuer
    }

    pub(crate) fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    pub(crate) fn http_client(&self) -> reqwest::Client {
        self.client.clone()
    }

    /// Authenticate a request afresh and sample time since the Unix epoch after introspection.
    ///
    /// # Errors
    /// Distinguishes invalid identity, an unmapped subject, and unavailable introspection.
    pub async fn authenticate(
        &self,
        headers: &HeaderMap,
        now: impl FnOnce() -> Option<Duration>,
    ) -> Result<(), IdentityError> {
        let token = bearer(headers).ok_or(IdentityError::Unauthenticated)?;
        self.authenticate_token(token, now).await.map(|_| ())
    }

    pub(crate) async fn authenticate_token(
        &self,
        token: &str,
        now: impl FnOnce() -> Option<Duration>,
    ) -> Result<Verified, IdentityError> {
        if !valid_access_token(token) {
            return Err(IdentityError::Unauthenticated);
        }
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("token", token)
            .append_pair("token_type_hint", "access_token")
            .finish();
        let request = self
            .client
            .post(self.endpoint.clone())
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body);
        let body = bounded_json(request, MAX_INTROSPECTION_BYTES)
            .await
            .map_err(|_| IdentityError::Unavailable)?;
        let checked: Introspection =
            serde_json::from_slice(&body).map_err(|_| IdentityError::Unavailable)?;
        let now = now().ok_or(IdentityError::Unavailable)?.as_secs();
        let expires = checked.exp.ok_or(IdentityError::Unauthenticated)?;
        if !checked.active
            || checked.iss.as_deref() != Some(&self.issuer)
            || checked.token_use.as_deref() != Some("access")
            || !checked.iat.is_some_and(|issued| issued <= now)
            || now >= expires
            || checked.nbf.is_some_and(|starts| now < starts)
            || !checked
                .aud
                .is_some_and(|audience| audience.contains(&self.audience))
        {
            return Err(IdentityError::Unauthenticated);
        }
        let subject = checked
            .sub
            .filter(|subject| valid_text(subject))
            .ok_or(IdentityError::Unauthenticated)?;
        if !self.subjects.contains(&subject) {
            return Err(IdentityError::Forbidden);
        }
        Ok(Verified { subject, expires })
    }
}

pub(crate) fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

pub(crate) fn https_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (value.starts_with("https://")
        && !value.contains(|character: char| character.is_whitespace() || character == '\\')
        && url.host().is_some()
        && url.port() != Some(0)
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn introspection_client(ca_pem: Option<&str>) -> Result<reqwest::Client, &'static str> {
    let mut anchors = RootCertStore::empty();
    if let Some(pem) = ca_pem {
        for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            anchors.add(cert.map_err(|_| CA_PEM)?).map_err(|_| CA_PEM)?;
        }
        if anchors.is_empty() {
            return Err(CA_PEM);
        }
    } else {
        anchors.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if anchors.is_empty() {
            return Err("browser introspection requires trusted roots");
        }
    }

    let unavailable = "browser introspection client unavailable";
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| unavailable)?
    .with_root_certificates(anchors)
    .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .tls_sslkeylogfile(false)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .referer(false)
        .http1_only()
        .http1_max_headers(32)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(1))
        .timeout(Duration::from_secs(4))
        .pool_max_idle_per_host(2)
        .build()
        .map_err(|_| unavailable)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let values = headers.get_all(header::AUTHORIZATION);
    let mut values = values.iter();
    let value = values.next()?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim_start_matches(' ');
    (values.next().is_none() && scheme.eq_ignore_ascii_case("bearer")).then_some(token)
}

fn valid_access_token(token: &str) -> bool {
    let unpadded = token.trim_end_matches('=');
    !unpadded.is_empty()
        && token.len() <= MAX_TOKEN_BYTES
        && unpadded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
}

pub(crate) enum HttpError {
    BadRequest,
    Unavailable,
}

pub(crate) async fn bounded_json(
    request: reqwest::RequestBuilder,
    maximum: usize,
) -> Result<Vec<u8>, HttpError> {
    let mut response = request
        .header(header::ACCEPT, "application/json")
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "no-store")
        .send()
        .await
        .map_err(|_| HttpError::Unavailable)?;
    if response.status() == StatusCode::BAD_REQUEST {
        return Err(HttpError::BadRequest);
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    if response.status() != StatusCode::OK
        || response.headers().contains_key(header::CONTENT_ENCODING)
        || !content_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(HttpError::Unavailable);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| HttpError::Unavailable)? {
        if body.len() + chunk.len() > maximum {
            return Err(HttpError::Unavailable);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
