//! Internal MarketData checks for the browser Research outcome disclosure purpose.
//! Wire validation establishes neither transport identity nor current permission.

use crate::{
    evidence::{EvidenceDigest, EvidenceId},
    messaging::canonical_json,
    research::token,
};
use serde::{Deserialize, Serialize};

pub mod research;

/// Maximum canonical owner request size in bytes.
pub const MAX_REQUEST_BYTES: usize = 2048;
/// Maximum canonical single-read owner snapshot size in bytes.
pub const MAX_PERMIT_BYTES: usize = 4096;

/// One evidence contribution to a browser outcome. MarketData resolves its own
/// rights and retention from the exact retained acquisition and publication.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Fresh operation challenge, unique to this owner check.
    pub operation: EvidenceId,
    pub scope: String,
    pub request_id: String,
    pub artifact: EvidenceDigest,
    pub decision: EvidenceDigest,
    pub decision_at_ms: i64,
    pub acquisition: EvidenceId,
    /// Hash of the exact retained owner publication envelope.
    pub publication: EvidenceDigest,
    /// Digest of the retained evidence object.
    pub evidence: EvidenceDigest,
    /// Logical browser audience selected by trusted service configuration.
    pub audience: EvidenceId,
    /// SHA-256 of the exact published browser schema the disclosure uses.
    pub browser_contract: EvidenceDigest,
}

/// A fresh allow observation from MarketData, with an exclusive time bound.
/// The caller must authenticate the response and use it only for this check.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permit {
    pub request: Request,
    /// Owner-derived digest of the sealed browser-outcome rights scope.
    pub rights_scope: EvidenceDigest,
    pub review_revision: i64,
    pub checked_at_ms: i64,
    pub expires_at_ms: i64,
    pub review_until_ms: i64,
    pub retention_until_ms: i64,
}

#[derive(Debug)]
pub struct Error;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid browser outcome authorization contract")
    }
}

impl std::error::Error for Error {}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
enum RequestWire<T> {
    #[serde(rename = "market-data.browser-outcome.request.v1")]
    V1(T),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
enum PermitWire<T> {
    #[serde(rename = "market-data.browser-outcome.permit.v1")]
    V1(T),
}

fn encode(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = canonical_json::to_vec(value).map_err(|_| Error)?;
    bytes.push(b'\n');
    if bytes.len() > limit {
        return Err(Error);
    }
    Ok(bytes)
}

fn nonzero(digest: &EvidenceDigest) -> bool {
    digest.as_str().bytes().any(|byte| byte != b'0')
}

impl Request {
    /// Validate the binding and encode it as canonical JSON followed by one LF.
    ///
    /// # Errors
    /// Refuses invalid identity, digest, time or size.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        if [&self.scope, &self.request_id]
            .into_iter()
            .any(|value| !token(value) || matches!(value.as_str(), "." | ".."))
            || self.decision_at_ms < 0
            || [
                &self.artifact,
                &self.decision,
                &self.publication,
                &self.evidence,
                &self.browser_contract,
            ]
            .into_iter()
            .any(|digest| !nonzero(digest))
        {
            return Err(Error);
        }
        encode(&RequestWire::V1(self), MAX_REQUEST_BYTES)
    }

    /// Read a bounded, exact v1 browser-outcome authorization request.
    ///
    /// # Errors
    /// Refuses malformed or noncanonical bytes and other purposes or versions.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(Error);
        }
        let RequestWire::V1(value): RequestWire<Self> =
            serde_json::from_slice(bytes).map_err(|_| Error)?;
        if value.canonical_bytes()? != bytes {
            return Err(Error);
        }
        Ok(value)
    }
}

impl Permit {
    /// Validate and encode the exact single-read owner observation.
    ///
    /// # Errors
    /// Refuses an invalid subject, review revision, validity interval or size.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        self.request.canonical_bytes()?;
        if !nonzero(&self.rights_scope)
            || self.review_revision <= 0
            || self.checked_at_ms < self.request.decision_at_ms
            || self.checked_at_ms >= self.expires_at_ms
            || self.expires_at_ms > self.review_until_ms.min(self.retention_until_ms)
        {
            return Err(Error);
        }
        encode(&PermitWire::V1(self), MAX_PERMIT_BYTES)
    }

    /// Read a bounded, exact v1 browser-outcome owner snapshot.
    ///
    /// # Errors
    /// Refuses malformed or noncanonical bytes and other purposes or versions.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PERMIT_BYTES {
            return Err(Error);
        }
        let PermitWire::V1(value): PermitWire<Self> =
            serde_json::from_slice(bytes).map_err(|_| Error)?;
        if value.canonical_bytes()? != bytes {
            return Err(Error);
        }
        Ok(value)
    }

    /// Compare the full subject and fresh challenge at the caller's trusted time.
    /// Even a matching snapshot requires an authenticated current owner exchange.
    ///
    /// # Errors
    /// Refuses malformed, foreign, premature or expired observations.
    pub fn bind(&self, expected: &Request, now_ms: i64) -> Result<(), Error> {
        self.canonical_bytes()?;
        if self.request != *expected || now_ms < self.checked_at_ms || now_ms >= self.expires_at_ms
        {
            return Err(Error);
        }
        Ok(())
    }
}
