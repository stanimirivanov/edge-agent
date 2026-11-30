//! Consume pages from the configured local account owner under ADR-0133.
use crate::{
    account::OwnerPage,
    error::{Error, Kind},
};
use edgeagent_contracts::audit::{AccountAuditFrame, MAX_AUDIT_BYTES};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::UnixStream,
    time::timeout,
};

const MAX_RESPONSE_BYTES: usize = 8 * (MAX_AUDIT_BYTES + 32) + 128;

pub(crate) struct Owner {
    socket: PathBuf,
    uid: u32,
    account: String,
    high_water: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page<'a> {
    version: u8,
    owner_revision: u64,
    #[serde(borrow)]
    records: Vec<Record<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<'a> {
    #[serde(borrow)]
    frame: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refusal {
    error: String,
}

impl Owner {
    pub(crate) fn new(socket: PathBuf, uid: u32, account: String) -> Result<Self, Error> {
        if !socket.is_absolute()
            || account.len() != 32
            || !account
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            || account.bytes().all(|byte| byte == b'0')
        {
            return Err(Error::new(Kind::Invalid));
        }
        Ok(Self {
            socket,
            uid,
            account,
            high_water: None,
        })
    }

    pub(crate) async fn fetch(
        &mut self,
        after: Option<u64>,
        limit: usize,
    ) -> Result<OwnerPage, Error> {
        let reply = timeout(Duration::from_secs(12), self.exchange(after, limit))
            .await
            .map_err(|error| Error::caused(Kind::Storage, error))??;
        let page: Page<'_> = serde_json::from_slice(&reply).map_err(|error| {
            let kind = match serde_json::from_slice::<Refusal>(&reply)
                .ok()
                .as_ref()
                .map(|r| r.error.as_str())
            {
                Some("denied") => Kind::Scope,
                Some("history_unavailable" | "high_water_changed") => Kind::Gap,
                Some("unavailable") => Kind::Storage,
                _ => Kind::Invalid,
            };
            Error::caused(kind, error)
        })?;
        if page.version != 1 || page.owner_revision > 8192 || page.records.len() > limit {
            return Err(Error::new(Kind::Invalid));
        }
        if self
            .high_water
            .is_some_and(|expected| expected != page.owner_revision)
        {
            return Err(Error::new(Kind::Gap));
        }
        let frames = page
            .records
            .into_iter()
            .map(|record| {
                let frame = AccountAuditFrame::decode(record.frame.get().as_bytes())
                    .map_err(|error| Error::caused(Kind::Corrupt, error))?;
                if frame.state().account != self.account {
                    return Err(Error::new(Kind::Scope));
                }
                Ok(frame)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.high_water = Some(page.owner_revision);
        Ok(OwnerPage {
            frames,
            owner_revision: page.owner_revision,
        })
    }

    async fn exchange(&self, after: Option<u64>, limit: usize) -> Result<Vec<u8>, Error> {
        let mut socket = UnixStream::connect(&self.socket)
            .await
            .map_err(unavailable)?;
        if socket.peer_cred().map_err(unavailable)?.uid() != self.uid {
            return Err(Error::new(Kind::Scope));
        }
        let request = serde_json::json!({
            "version": 1, "kind": "audit", "after": after,
            "limit": limit, "expected_high_water": self.high_water,
        });
        let request =
            serde_json::to_vec(&request).map_err(|error| Error::caused(Kind::Invalid, error))?;
        socket.write_all(&request).await.map_err(unavailable)?;
        socket.shutdown().await.map_err(unavailable)?;
        let mut reply = Vec::new();
        socket
            .take(MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut reply)
            .await
            .map_err(unavailable)?;
        if reply.len() > MAX_RESPONSE_BYTES {
            return Err(Error::new(Kind::Invalid));
        }
        Ok(reply)
    }
}

fn unavailable(error: std::io::Error) -> Error {
    Error::caused(Kind::Storage, error)
}
