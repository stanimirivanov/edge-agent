//! Dedicated Keycloak realm transport and Authorization Code grant.

use crate::{
    browser::Unavailable,
    browser_identity::{CLIENT_ID, HttpError, Identity, bounded_json, https_url, valid_text},
};
use axum::http::header;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fmt, time::Duration};
use url::{Url, form_urlencoded};

const LOGIN_CLIENT_ID: &str = "EDGEAGENT_GATEWAY_BROWSER_LOGIN_CLIENT_ID";
const LOGIN_CLIENT_SECRET: &str = "EDGEAGENT_GATEWAY_BROWSER_LOGIN_CLIENT_SECRET";
const MAX_METADATA_BYTES: usize = 32 * 1024;
const MAX_TOKEN_RESPONSE_BYTES: usize = 32 * 1024;
const MAX_ID_TOKEN_BYTES: usize = 8 * 1024;

pub(super) struct Oidc {
    issuer: Url,
    redirect_uri: String,
    client_id: String,
    client_secret: String,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    response_types_supported: Vec<String>,
    id_token_signing_alg_values_supported: Vec<String>,
    code_challenge_methods_supported: Vec<String>,
    token_endpoint_auth_methods_supported: Vec<String>,
}

pub(super) struct Endpoints {
    pub(super) authorization: Url,
    token: Url,
    jwks: Url,
}

#[derive(Deserialize)]
struct TokenResponse {
    token_type: String,
    access_token: String,
    id_token: String,
}

impl fmt::Debug for TokenResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TokenResponse")
            .finish_non_exhaustive()
    }
}

pub(super) struct LoginIdentity {
    pub(super) subject: String,
    pub(super) access_token: String,
}

impl fmt::Debug for LoginIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginIdentity")
            .finish_non_exhaustive()
    }
}

pub(super) enum ExchangeError {
    Invalid,
    Unavailable(Unavailable),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JwtHeader {
    alg: String,
    typ: String,
    kid: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn is_only(&self, expected: &str) -> bool {
        match self {
            Self::One(audience) => audience == expected,
            Self::Many(audiences) => audiences.as_slice() == [expected],
        }
    }
}

#[derive(Deserialize)]
struct IdClaims {
    iss: String,
    aud: Audience,
    sub: String,
    typ: String,
    azp: Option<String>,
    nonce: String,
    iat: u64,
    exp: u64,
    nbf: Option<u64>,
    at_hash: Option<String>,
}

#[derive(Deserialize)]
struct KeySet {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kid: Option<String>,
    kty: String,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    key_ops: Option<Vec<String>>,
    n: Option<String>,
    e: Option<String>,
}

impl Oidc {
    pub(super) fn parse(
        read: &impl Fn(&str) -> Option<String>,
        origin: &str,
        identity: &Identity,
    ) -> Result<Self, &'static str> {
        let require = |name| read(name).filter(|value| valid_text(value)).ok_or(name);
        let client_id = require(LOGIN_CLIENT_ID)?;
        let client_secret = require(LOGIN_CLIENT_SECRET)?;
        if read(CLIENT_ID).as_deref() == Some(&client_id) {
            return Err("browser login and introspection clients must be distinct");
        }
        let issuer = https_url(identity.issuer()).ok_or("invalid browser login issuer")?;
        if issuer.as_str().trim_end_matches('/') != identity.issuer() {
            return Err(
                "browser login issuer requires an exact HTTPS URL without a trailing slash",
            );
        }
        let provider = Self {
            issuer,
            redirect_uri: format!("{origin}{}", super::CALLBACK),
            client_id,
            client_secret,
            http: identity.http_client(),
        };
        if provider
            .pin_endpoint(identity.endpoint().as_str())
            .is_none()
        {
            return Err(
                "browser session introspection must stay within the configured HTTPS issuer",
            );
        }
        Ok(provider)
    }

    pub(super) fn issuer(&self) -> &str {
        self.issuer.as_str().trim_end_matches('/')
    }

    pub(super) async fn discover(&self) -> Option<Endpoints> {
        let metadata_url = format!("{}/.well-known/openid-configuration", self.issuer());
        let body = bounded_json(self.http.get(metadata_url), MAX_METADATA_BYTES)
            .await
            .ok()?;
        let document: Discovery = serde_json::from_slice(&body).ok()?;
        let supports = |values: &[String], name: &str| values.iter().any(|value| value == name);
        if document.issuer != self.issuer()
            || !supports(&document.response_types_supported, "code")
            || !supports(&document.id_token_signing_alg_values_supported, "RS256")
            || !supports(&document.code_challenge_methods_supported, "S256")
            || !supports(
                &document.token_endpoint_auth_methods_supported,
                "client_secret_basic",
            )
        {
            return None;
        }
        Some(Endpoints {
            authorization: self.pin_endpoint(&document.authorization_endpoint)?,
            token: self.pin_endpoint(&document.token_endpoint)?,
            jwks: self.pin_endpoint(&document.jwks_uri)?,
        })
    }

    fn pin_endpoint(&self, value: &str) -> Option<Url> {
        let url = https_url(value)?;
        let path = self.issuer.path().trim_end_matches('/');
        (url.as_str() == value
            && url.origin() == self.issuer.origin()
            && url
                .path()
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/'))
            && !url.path().contains('%'))
        .then_some(url)
    }

    pub(super) fn authorize_url(
        &self,
        mut url: Url,
        state: &str,
        nonce: &str,
        code_challenge: &str,
    ) -> Url {
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("scope", "openid")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.redirect_uri)
            .append_pair("state", state)
            .append_pair("nonce", nonce)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        url
    }

    pub(super) async fn exchange(
        &self,
        endpoints: Endpoints,
        code: &str,
        verifier: &str,
        nonce: &str,
        now: impl FnOnce() -> Option<Duration>,
    ) -> Result<LoginIdentity, ExchangeError> {
        let encode =
            |value: &str| form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>();
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("code_verifier", verifier)
            .append_pair("redirect_uri", &self.redirect_uri)
            .finish();
        let request = self
            .http
            .post(endpoints.token)
            .basic_auth(encode(&self.client_id), Some(encode(&self.client_secret)))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form);
        let bytes = bounded_json(request, MAX_TOKEN_RESPONSE_BYTES)
            .await
            .map_err(|error| match error {
                HttpError::BadRequest => ExchangeError::Invalid,
                HttpError::Unavailable => ExchangeError::Unavailable(Unavailable::Exchange),
            })?;
        let response: TokenResponse = serde_json::from_slice(&bytes)
            .map_err(|_| ExchangeError::Unavailable(Unavailable::Exchange))?;
        if !response.token_type.eq_ignore_ascii_case("Bearer") {
            return Err(ExchangeError::Invalid);
        }

        let request = self.http.get(endpoints.jwks);
        let bytes = bounded_json(request, MAX_METADATA_BYTES)
            .await
            .map_err(|_| ExchangeError::Unavailable(Unavailable::SigningKeys))?;
        let keys: KeySet = serde_json::from_slice(&bytes)
            .map_err(|_| ExchangeError::Unavailable(Unavailable::SigningKeys))?;
        let claims = verify_id_token(&response.id_token, keys).ok_or(ExchangeError::Invalid)?;
        let now = now()
            .ok_or(ExchangeError::Unavailable(Unavailable::Clock))?
            .as_secs();
        if claims.iss != self.issuer()
            || !claims.aud.is_only(&self.client_id)
            || claims
                .azp
                .as_ref()
                .is_some_and(|azp| azp != &self.client_id)
            || claims.typ != "ID"
            || !valid_text(&claims.sub)
            || claims.sub.len() > 255
            || claims.nonce != nonce
            || claims.iat > now
            || claims.nbf.is_some_and(|starts| starts > now)
            || claims.exp <= now
            || claims.at_hash.is_some_and(|hash| {
                hash != URL_SAFE_NO_PAD
                    .encode(&Sha256::digest(response.access_token.as_bytes())[..16])
            })
        {
            return Err(ExchangeError::Invalid);
        }
        Ok(LoginIdentity {
            subject: claims.sub,
            access_token: response.access_token,
        })
    }
}

fn verify_id_token(token: &str, keys: KeySet) -> Option<IdClaims> {
    if token.len() > MAX_ID_TOKEN_BYTES {
        return None;
    }
    let (signed, signature) = token.rsplit_once('.')?;
    let (protected, payload) = signed.split_once('.')?;
    let protected = URL_SAFE_NO_PAD.decode(protected).ok()?;
    let header: JwtHeader = serde_json::from_slice(&protected).ok()?;
    if header.alg != "RS256" || header.typ != "JWT" || !valid_text(&header.kid) {
        return None;
    }
    let mut keys = keys
        .keys
        .into_iter()
        .filter(|key| key.kid.as_ref() == Some(&header.kid));
    let key = keys.next()?;
    if keys.next().is_some()
        || key.kty != "RSA"
        || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
        || key.usage.as_deref().is_some_and(|usage| usage != "sig")
        || key
            .key_ops
            .as_ref()
            .is_some_and(|ops| ops.as_slice() != ["verify"])
    {
        return None;
    }
    let public = RsaPublicKeyComponents {
        n: URL_SAFE_NO_PAD.decode(key.n?).ok()?,
        e: URL_SAFE_NO_PAD.decode(key.e?).ok()?,
    };
    public
        .verify(
            &RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).ok()?,
        )
        .ok()?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::{LoginIdentity, TokenResponse};

    #[test]
    fn provider_token_debug_redacts_credentials_and_private_identity() {
        let id_token_bytes = b"synthetic-private-id-token";
        let response = TokenResponse {
            token_type: "Bearer".into(),
            access_token: "synthetic-private-access-token".into(),
            id_token: String::from_utf8_lossy(id_token_bytes).into_owned(),
        };
        assert_eq!(format!("{response:?}"), "TokenResponse { .. }");
        let identity = LoginIdentity {
            subject: "synthetic-private-subject".into(),
            access_token: response.access_token,
        };
        assert_eq!(format!("{identity:?}"), "LoginIdentity { .. }");
    }
}
