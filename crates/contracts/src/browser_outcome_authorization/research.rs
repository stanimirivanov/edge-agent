//! Research owner read and grant commands for the browser outcome purpose.
use super::{Error, nonzero};
use crate::{
    evidence::{EvidenceDigest, EvidenceId},
    research::token,
};
use serde::{Deserialize, Serialize};

pub const MAX_COMMAND_BYTES: usize = 2048;

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Subject {
    Observation,
    Artifact {
        request_id: String,
        digest: EvidenceDigest,
    },
    Abstention {
        request_id: String,
        digest: EvidenceDigest,
    },
    Lifecycle {
        request_id: String,
        digest: EvidenceDigest,
    },
}

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub scope: String,
    pub audience: EvidenceId,
    pub browser_contract: EvidenceDigest,
    pub subject: Subject,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub read: Read,
    pub revision: i64,
    pub valid_from_ms: i64,
    pub expires_at_ms: i64,
    pub revoked: bool,
}

impl Read {
    /// Validated subject coordinates for the owner grant key. An observation
    /// has no terminal fact or request coordinate.
    /// # Errors
    /// Refuses unsafe scope, request identity, or digest.
    pub fn subject_key(&self) -> Result<(&'static str, &str, &str), Error> {
        let valid_token = |value: &str| token(value) && !matches!(value, "." | "..");
        if !valid_token(&self.scope) || !nonzero(&self.browser_contract) {
            return Err(Error);
        }
        let (kind, id, digest) = match &self.subject {
            Subject::Observation => return Ok(("observation", "", "")),
            Subject::Artifact { request_id, digest } => ("artifact", request_id, digest),
            Subject::Abstention { request_id, digest } => ("abstention", request_id, digest),
            Subject::Lifecycle { request_id, digest } => ("lifecycle", request_id, digest),
        };
        if !valid_token(id) || !nonzero(digest) {
            return Err(Error);
        }
        Ok((kind, id, digest.as_str()))
    }
}
