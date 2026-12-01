#[path = "support/browser_identity.rs"]
mod browser_identity_support;

use axum::{
    Router,
    extract::Request,
    response::IntoResponse,
    routing::{get, post},
};
use browser_identity_support::{API_AUDIENCE, ISSUER, Provider, SUBJECT};
use edgeagent_contracts::research::ResearchRecord;
use edgeagent_gateway::browser::{BrowserConfig, router};
use serde_json::{Value, json};
use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt as _,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const PATH: &str = "/browser/v1/research-requests/browser-1/outcome";
const AUTH: &str = "Authorization: Bearer synthetic-token\r\n";

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Server(SocketAddr, tokio::task::JoinHandle<()>);

impl Server {
    async fn start(router: Router) -> TestResult<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        Ok(Self(
            address,
            tokio::spawn(async move {
                let _ = axum::serve(listener, router).await;
            }),
        ))
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &str,
    ) -> TestResult<(String, Vec<u8>)> {
        let mut socket = TcpStream::connect(self.0).await?;
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: research.example.test\r\nConnection: close\r\n{headers}\r\n"
        );
        socket.write_all(request.as_bytes()).await?;
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(8), socket.read_to_end(&mut bytes)).await??;
        let split = bytes
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .ok_or("missing response headers")?;
        Ok((
            String::from_utf8(bytes[..split].to_vec())?,
            bytes[split + 4..].to_vec(),
        ))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.1.abort();
    }
}

fn expect(reply: (String, Vec<u8>), status: u16, expected: Value) -> TestResult {
    assert!(
        reply.0.starts_with(&format!("HTTP/1.1 {status} ")),
        "{}",
        reply.0
    );
    assert!(
        reply
            .0
            .to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    assert!(
        !reply
            .0
            .to_ascii_lowercase()
            .contains("access-control-allow-origin")
    );
    assert_eq!(serde_json::from_slice::<Value>(&reply.1)?, expected);
    Ok(())
}

#[tokio::test]
async fn browser_get_checks_identity_and_reauthorizes_the_exact_projected_artifact() -> TestResult {
    let temp = Workspace(
        std::env::temp_dir().join(format!("edgeagent-gateway-browser-{}", std::process::id())),
    );
    fs::create_dir(&temp.0)?;
    let owner = temp.0.join("owner");
    let owner_input = temp.0.join("owner.input");
    let owner_decision = temp.0.join("owner.decision");
    fs::write(
        &owner,
        "#!/bin/sh\n/bin/cat >\"$0.input\"\nexit \"$(/bin/cat \"$0.decision\")\"\n",
    )?;
    fs::set_permissions(&owner, fs::Permissions::from_mode(0o700))?;
    fs::write(&owner_decision, "0")?;

    let now = i64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis(),
    )?;
    let ResearchRecord::Artifact(mut artifact) = ResearchRecord::decode(include_bytes!(
        "../../../crates/contracts/fixtures/research/v1/artifact.json"
    ))?
    else {
        return Err("missing artifact fixture".into());
    };
    artifact.request.scope = "configured".into();
    artifact.request.request_id = "browser-1".into();
    artifact.request.decision_at_ms = now;
    artifact.expires_at_ms = now + 60_000;
    let record = ResearchRecord::Artifact(artifact.clone());
    let digest = record.digest()?;
    let projector_calls = Arc::new(AtomicUsize::new(0));
    let pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = projector_calls.clone();
    let pending_response = pending.clone();
    let projection = record.canonical_bytes()?;
    let projector = Server::start(Router::new().route(
        "/internal/v1/research-requests/configured/browser-1/outcome",
        get(move |incoming: Request| {
            let observed = observed.clone();
            let projection = projection.clone();
            let pending = pending_response.clone();
            async move {
                observed.fetch_add(1, Ordering::SeqCst);
                assert!(!incoming.headers().contains_key("authorization"));
                assert!(!incoming.headers().contains_key("x-caller-scope"));
                if pending.load(Ordering::SeqCst) {
                    return (
                        axum::http::StatusCode::ACCEPTED,
                        [("content-type", "application/json")],
                        r#"{"status":"pending"}"#,
                    )
                        .into_response();
                }
                ([("content-type", "application/json")], projection).into_response()
            }
        }),
    ))
    .await?;
    let provider = Provider::start(Router::new().route(
        "/introspect",
        post(move || async move {
            (
                [("content-type", "application/json")],
                json!({"active":true,"iss":ISSUER,"aud":API_AUDIENCE,"sub":SUBJECT,
                    "token_use":"access","iat":now/1000-1,"exp":now/1000+60})
                .to_string(),
            )
        }),
    ))
    .await?;
    let mut profile = provider.configuration();
    profile.extend([
        ("EDGEAGENT_GATEWAY_BROWSER_LISTEN", "127.0.0.1:0".into()),
        (
            "EDGEAGENT_GATEWAY_BROWSER_ORIGIN",
            "https://research.example.test".into(),
        ),
        ("EDGEAGENT_GATEWAY_BROWSER_SCOPE", "configured".into()),
        (
            "EDGEAGENT_GATEWAY_BROWSER_AUDIENCE",
            "11111111111111111111111111111111".into(),
        ),
        (
            "EDGEAGENT_GATEWAY_PROJECTOR_URL",
            format!("http://{}", projector.0),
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
    let gateway = Server::start(router(BrowserConfig::parse(|name| {
        profile.get(name).cloned()
    })?))
    .await?;
    let missing = gateway.request("GET", PATH, "").await?;
    assert!(
        missing
            .0
            .to_ascii_lowercase()
            .contains("www-authenticate: bearer")
    );
    expect(missing, 401, json!({"status":"unauthenticated"}))?;
    expect(
        gateway
            .request("GET", &format!("{PATH}?scope=forged"), AUTH)
            .await?,
        400,
        json!({"status":"invalid_request"}),
    )?;
    expect(
        gateway
            .request(
                "GET",
                PATH,
                &format!("{AUTH}Origin: https://foreign.example.test\r\n"),
            )
            .await?,
        403,
        json!({"status":"forbidden"}),
    )?;
    assert!(
        gateway
            .request("HEAD", PATH, AUTH)
            .await?
            .0
            .starts_with("HTTP/1.1 405 ")
    );
    assert!(
        gateway
            .request(
                "GET",
                "/v1/research-requests/configured/browser-1/outcome",
                AUTH
            )
            .await?
            .0
            .starts_with("HTTP/1.1 404 ")
    );
    assert_eq!(projector_calls.load(Ordering::SeqCst), 0);
    assert!(!owner_input.exists());

    expect(
        gateway
            .request("GET", PATH, &format!("{AUTH}X-Caller-Scope: forged\r\n"))
            .await?,
        200,
        json!({
            "status":"artifact", "request_id":"browser-1", "artifact_digest":digest,
            "decision_at_ms":now, "expires_at_ms":now+60000,
            "ranking":artifact.ranking, "evidence":artifact.evidence,
        }),
    )?;
    let checked: Value = serde_json::from_slice(&fs::read(&owner_input)?)?;
    assert_eq!(checked["scope"], "configured");
    assert_eq!(
        checked["subject"],
        json!({"kind":"artifact","request_id":"browser-1","digest":digest})
    );
    assert_eq!(
        checked["browser_contract"],
        "834a3eb812d0f631b9a8503a27d34f7268d06e83fd2f6b070adcbd1f61c514f0"
    );
    fs::write(&owner_decision, "77")?;
    expect(
        gateway.request("GET", PATH, AUTH).await?,
        403,
        json!({"status":"forbidden"}),
    )?;
    fs::write(&owner_decision, "75")?;
    expect(
        gateway.request("GET", PATH, AUTH).await?,
        503,
        json!({"status":"unavailable"}),
    )?;
    assert_eq!(projector_calls.load(Ordering::SeqCst), 3);
    pending.store(true, Ordering::SeqCst);
    fs::write(&owner_decision, "77")?;
    expect(
        gateway.request("GET", PATH, AUTH).await?,
        403,
        json!({"status":"forbidden"}),
    )?;
    let checked: Value = serde_json::from_slice(&fs::read(&owner_input)?)?;
    assert_eq!(checked["subject"], json!({"kind":"observation"}));
    fs::write(&owner_decision, "0")?;
    expect(
        gateway.request("GET", PATH, AUTH).await?,
        202,
        json!({"status":"pending"}),
    )?;
    Ok(())
}
